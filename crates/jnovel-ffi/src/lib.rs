mod commands;

use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Once, RwLock};
use std::time::Duration;

use jnovel_core::{EngineEvent, RollingFileLogger, TaskManager};
use jnovel_sources::build_sources_from_config;
use tokio::runtime::Builder as RuntimeBuilder;

use crate::commands::{EngineRequest, EngineResponse, EngineState, load_startup_config};

pub const JNOVEL_API_VERSION: u32 = 1;

static TRACING_INIT: Once = Once::new();

type EventCallback = extern "C" fn(*const c_char, *mut c_void);

struct CallbackSink {
    callback: Option<EventCallback>,
    /// Stored as usize to allow Send + Sync; caller guarantees validity until `jnovel_engine_destroy` returns.
    user_data: usize,
}

impl CallbackSink {
    fn emit(&self, event: &EngineEvent) {
        let Some(cb) = self.callback else {
            return;
        };
        let Ok(payload) = serde_json::to_string(event) else {
            return;
        };
        let Ok(cstr) = CString::new(payload) else {
            return;
        };
        cb(cstr.as_ptr(), self.user_data as *mut c_void);
    }
}

pub struct JnovelEngine {
    state: EngineState,
}

fn init_tracing(log_level: &str) {
    let filter = log_level.to_string();
    TRACING_INIT.call_once(|| {
        let env_filter = tracing_subscriber::EnvFilter::try_new(filter)
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .with_ansi(false)
            .try_init();
    });
}

fn response_to_cstr(resp: EngineResponse) -> *mut c_char {
    let json = serde_json::to_string(&resp).unwrap_or_else(|_| {
        r#"{"ok":false,"api_version":1,"error":{"code":"serialize_error","message":"failed to serialize response"}}"#.to_string()
    });
    match CString::new(json) {
        Ok(c) => c.into_raw(),
        Err(_) => CString::new(
            r#"{"ok":false,"api_version":1,"error":{"code":"nul_byte","message":"response contained interior nul byte"}}"#,
        )
        .expect("static fallback string has no nul bytes")
        .into_raw(),
    }
}

unsafe fn read_optional_cstr(ptr: *const c_char) -> Result<Option<String>, String> {
    if ptr.is_null() {
        return Ok(None);
    }
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|e| format!("invalid utf-8 input: {e}"))?;
    Ok(Some(s.to_string()))
}

/// Returns the ABI contract version compiled into `jnovel_ffi`.
#[unsafe(no_mangle)]
pub extern "C" fn jnovel_api_version() -> u32 {
    JNOVEL_API_VERSION
}

/// Creates a new `JnovelEngine` instance owning its Tokio runtime.
///
/// # Safety
/// - `config_json`, if non-null, must point to a valid NUL-terminated UTF-8 string.
/// - `user_data` must remain valid until `jnovel_engine_destroy` returns, or be null.
/// - `event_cb`, if provided, must be thread-safe and must not re-enter `jnovel_invoke_json`
///   or block indefinitely.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jnovel_engine_create(
    config_json: *const c_char,
    event_cb: Option<extern "C" fn(*const c_char, *mut c_void)>,
    user_data: *mut c_void,
) -> *mut JnovelEngine {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let cfg_str = unsafe { read_optional_cstr(config_json) }.ok().flatten();
        let (config, warning) = load_startup_config(cfg_str.as_deref());
        init_tracing(&config.log_level);

        let runtime = RuntimeBuilder::new_multi_thread()
            .worker_threads(4)
            .thread_name("jnovel-rt")
            .enable_all()
            .build()
            .ok()?;

        let sink = Arc::new(CallbackSink {
            callback: event_cb,
            user_data: user_data as usize,
        });
        let emitter_sink = Arc::clone(&sink);
        let tasks = TaskManager::new(
            config.scheduler.max_concurrent_tasks,
            Arc::new(move |ev| emitter_sink.emit(&ev)),
        );
        let (sources, rule_warnings) = build_sources_from_config(&config);

        let file_logger = RollingFileLogger::open(std::path::Path::new(&config.data_dir)).ok();
        let state = EngineState {
            config: RwLock::new(config),
            sources: RwLock::new(sources),
            rule_warnings: RwLock::new(rule_warnings),
            logs: RwLock::new(VecDeque::new()),
            file_logger,
            tasks,
            runtime,
        };
        if let Some(w) = warning {
            state.push_log("warn", "jnovel_ffi::config", &w);
        }
        state.push_log(
            "info",
            "jnovel_ffi",
            &format!("jnovel engine initialized (api_version={JNOVEL_API_VERSION})"),
        );
        Some(Box::into_raw(Box::new(JnovelEngine { state })))
    }));

    result.ok().flatten().unwrap_or(std::ptr::null_mut())
}

/// Invokes a JSON command against the engine and returns a newly allocated UTF-8 JSON string.
/// The caller must free the returned pointer with `jnovel_string_free`.
///
/// # Safety
/// - `engine` must be a valid pointer returned by `jnovel_engine_create` and not yet destroyed.
/// - `req_json` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jnovel_invoke_json(
    engine: *mut JnovelEngine,
    req_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if engine.is_null() {
            return EngineResponse::err("null_engine", "engine handle is null");
        }
        let raw = match unsafe { read_optional_cstr(req_json) } {
            Ok(Some(s)) => s,
            Ok(None) => return EngineResponse::err("null_request", "request json is null"),
            Err(msg) => return EngineResponse::err("invalid_utf8", msg),
        };
        let req: EngineRequest = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => {
                return EngineResponse::err("invalid_request", format!("bad request json: {e}"));
            }
        };
        let engine_ref = unsafe { &*engine };
        engine_ref.state.dispatch(req)
    }));

    let resp = match result {
        Ok(r) => r,
        Err(_) => EngineResponse::err("panic", "unexpected panic trapped at FFI boundary"),
    };
    response_to_cstr(resp)
}

/// Requests cancellation of a running task by ID.
/// Returns `1` if the task was found and flagged, `0` if not found, `-1` on invalid input.
///
/// # Safety
/// - `engine` must be valid or null.
/// - `task_id` must be a valid NUL-terminated UTF-8 string or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jnovel_cancel_task(
    engine: *mut JnovelEngine,
    task_id: *const c_char,
) -> i32 {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if engine.is_null() {
            return -1;
        }
        let Ok(Some(id)) = (unsafe { read_optional_cstr(task_id) }) else {
            return -1;
        };
        let engine_ref = unsafe { &*engine };
        if engine_ref.state.tasks.cancel(&id) {
            1
        } else {
            0
        }
    }));
    result.unwrap_or(-1)
}

/// Frees a string previously returned by `jnovel_invoke_json`.
/// Passing null is a safe no-op.
///
/// # Safety
/// - `ptr` must be null or a pointer returned by `jnovel_invoke_json` that has not been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jnovel_string_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(CString::from_raw(ptr));
    }));
}

/// Signals all running tasks to cancel and destroys the engine handle.
/// Passing null is a safe no-op.
///
/// # Safety
/// - `engine` must be null or a pointer returned by `jnovel_engine_create` that has not been destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jnovel_engine_destroy(engine: *mut JnovelEngine) {
    if engine.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let boxed = Box::from_raw(engine);
        boxed.state.tasks.cancel_all();
        boxed.state.runtime.shutdown_timeout(Duration::from_secs(2));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    struct Capture {
        events: Mutex<Vec<EngineEvent>>,
    }

    extern "C" fn capture_cb(json_ptr: *const c_char, user_data: *mut c_void) {
        if json_ptr.is_null() || user_data.is_null() {
            return;
        }
        let s = unsafe { CStr::from_ptr(json_ptr) }.to_str().unwrap();
        let ev: EngineEvent = serde_json::from_str(s).unwrap();
        let cap = unsafe { &*(user_data as *const Capture) };
        cap.events.lock().unwrap().push(ev);
    }

    fn invoke(engine: *mut JnovelEngine, payload: Value) -> Value {
        let c_req = CString::new(payload.to_string()).unwrap();
        let ptr = unsafe { jnovel_invoke_json(engine, c_req.as_ptr()) };
        assert!(!ptr.is_null());
        let text = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
        unsafe { jnovel_string_free(ptr) };
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn ffi_ping_sources_formats_config_and_null_safety() {
        assert_eq!(jnovel_api_version(), JNOVEL_API_VERSION);
        unsafe {
            jnovel_string_free(std::ptr::null_mut());
            jnovel_engine_destroy(std::ptr::null_mut());
            assert_eq!(
                jnovel_cancel_task(std::ptr::null_mut(), std::ptr::null()),
                -1
            );
        }

        let err_resp = invoke(std::ptr::null_mut(), json!({ "cmd": "ping" }));
        assert_eq!(err_resp["ok"], false);
        assert_eq!(err_resp["error"]["code"], "null_engine");

        let tmp = tempfile::tempdir().unwrap();
        let cfg = json!({
            "data_dir": tmp.path().to_string_lossy(),
            "download_dir": tmp.path().join("dl").to_string_lossy(),
            "max_concurrent_tasks": 3
        });
        let c_cfg = CString::new(cfg.to_string()).unwrap();
        let engine = unsafe { jnovel_engine_create(c_cfg.as_ptr(), None, std::ptr::null_mut()) };
        assert!(!engine.is_null());

        let ping = invoke(engine, json!({ "cmd": "ping" }));
        assert_eq!(ping["ok"], true);
        assert_eq!(ping["data"]["pong"], true);

        let sources = invoke(engine, json!({ "cmd": "sources_list" }));
        assert_eq!(sources["ok"], true);
        assert!(sources["data"]["sources"].as_array().unwrap().len() >= 2);

        let formats = invoke(engine, json!({ "cmd": "formats_list" }));
        assert_eq!(formats["ok"], true);
        assert_eq!(formats["data"]["formats"].as_array().unwrap().len(), 5);

        let parsed = invoke(
            engine,
            json!({ "cmd": "parse_input", "raw": "https://fanqienovel.com/page/7123456789" }),
        );
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["data"]["parsed"]["kind"], "book_url");

        let invalid = invoke(
            engine,
            json!({ "cmd": "sources_import_validate", "raw_json": r#"{"id":"","name":"","url":"bad"}"# }),
        );
        assert_eq!(invalid["ok"], true);
        assert_eq!(invalid["data"]["valid"], false);

        let logs = invoke(engine, json!({ "cmd": "logs_recent", "limit": 20 }));
        assert_eq!(logs["ok"], true);
        assert!(!logs["data"]["logs"].as_array().unwrap().is_empty());

        unsafe { jnovel_engine_destroy(engine) };
    }

    #[test]
    fn ffi_smoke_task_emits_events_and_completes() {
        let capture = Box::new(Capture {
            events: Mutex::new(Vec::new()),
        });
        let capture_ptr = Box::into_raw(capture);
        let tmp = tempfile::tempdir().unwrap();
        let c_cfg =
            CString::new(json!({ "data_dir": tmp.path().to_string_lossy() }).to_string()).unwrap();

        let engine = unsafe {
            jnovel_engine_create(
                c_cfg.as_ptr(),
                Some(capture_cb),
                capture_ptr.cast::<c_void>(),
            )
        };
        let start = invoke(
            engine,
            json!({ "cmd": "smoke_task", "steps": 3, "interval_ms": 15 }),
        );
        let task_id = start["data"]["task_id"].as_str().unwrap().to_string();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let done = unsafe { &*capture_ptr }.events.lock().unwrap().iter().any(
                |e| matches!(e, EngineEvent::TaskCompleted { task_id: id, .. } if id == &task_id),
            );
            if done {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "smoke task timed out");
            std::thread::sleep(Duration::from_millis(15));
        }

        unsafe {
            jnovel_engine_destroy(engine);
            drop(Box::from_raw(capture_ptr));
        }
    }

    #[test]
    fn ffi_smoke_task_supports_cancellation() {
        let capture = Box::new(Capture {
            events: Mutex::new(Vec::new()),
        });
        let capture_ptr = Box::into_raw(capture);
        let tmp = tempfile::tempdir().unwrap();
        let c_cfg =
            CString::new(json!({ "data_dir": tmp.path().to_string_lossy() }).to_string()).unwrap();

        let engine = unsafe {
            jnovel_engine_create(
                c_cfg.as_ptr(),
                Some(capture_cb),
                capture_ptr.cast::<c_void>(),
            )
        };
        let start = invoke(
            engine,
            json!({ "cmd": "smoke_task", "steps": 20, "interval_ms": 80 }),
        );
        let task_id = start["data"]["task_id"].as_str().unwrap().to_string();
        let c_id = CString::new(task_id.clone()).unwrap();
        assert_eq!(unsafe { jnovel_cancel_task(engine, c_id.as_ptr()) }, 1);

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let cancelled = unsafe { &*capture_ptr }.events.lock().unwrap().iter().any(
                |e| matches!(e, EngineEvent::TaskCancelled { task_id: id, .. } if id == &task_id),
            );
            if cancelled {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "cancel event timed out"
            );
            std::thread::sleep(Duration::from_millis(15));
        }

        unsafe {
            jnovel_engine_destroy(engine);
            drop(Box::from_raw(capture_ptr));
        }
    }
}
