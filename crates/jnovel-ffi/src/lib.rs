use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use jnovel_core::{ENGINE_VERSION, EngineConfig, EngineEvent, NovelSource, source_info};
use jnovel_export::supported_formats;
use jnovel_sources::default_sources;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};

pub const JNOVEL_API_VERSION: u32 = 1;

static TRACING_INIT: Once = Once::new();

type EventCallback = extern "C" fn(*const c_char, *mut c_void);

struct CallbackSink {
    callback: Option<EventCallback>,
    /// Stored as usize to allow Send + Sync; caller must keep the target alive until
    /// `jnovel_engine_destroy` returns.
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
    config: EngineConfig,
    runtime: Runtime,
    event_sink: Arc<CallbackSink>,
    tasks: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    next_task_seq: AtomicU64,
    sources: Vec<Arc<dyn NovelSource>>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum EngineRequest {
    Ping,
    SourcesList,
    FormatsList,
    SmokeTask {
        #[serde(default = "default_smoke_steps")]
        steps: u64,
        #[serde(default = "default_smoke_interval_ms")]
        interval_ms: u64,
    },
    TaskCancel {
        task_id: String,
    },
}

fn default_smoke_steps() -> u64 {
    5
}

fn default_smoke_interval_ms() -> u64 {
    120
}

#[derive(Debug, Serialize)]
struct EngineResponse {
    ok: bool,
    api_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ErrorBody>,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    code: String,
    message: String,
}

impl EngineResponse {
    fn ok(data: Value) -> Self {
        Self {
            ok: true,
            api_version: JNOVEL_API_VERSION,
            data: Some(data),
            error: None,
        }
    }

    fn err(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            api_version: JNOVEL_API_VERSION,
            data: None,
            error: Some(ErrorBody {
                code: code.to_string(),
                message: message.into(),
            }),
        }
    }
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

impl JnovelEngine {
    fn handle_request(&self, req: EngineRequest) -> EngineResponse {
        match req {
            EngineRequest::Ping => EngineResponse::ok(json!({
                "pong": true,
                "engine_version": ENGINE_VERSION,
                "rust_edition": "2024",
                "js_sandbox": "boa_engine (planned M3)",
                "bridge": "jnovel-ffi (cdylib + csbindgen)",
                "data_dir": self.config.data_dir,
                "download_dir": self.config.download_dir,
                "max_concurrent_tasks": self.config.max_concurrent_tasks
            })),
            EngineRequest::SourcesList => {
                let list: Vec<_> = self.sources.iter().map(|s| source_info(s.as_ref())).collect();
                EngineResponse::ok(json!({ "sources": list }))
            }
            EngineRequest::FormatsList => {
                EngineResponse::ok(json!({ "formats": supported_formats() }))
            }
            EngineRequest::SmokeTask { steps, interval_ms } => {
                let task_id = self.spawn_smoke_task(steps.clamp(1, 50), interval_ms.clamp(10, 1000));
                EngineResponse::ok(json!({ "task_id": task_id }))
            }
            EngineRequest::TaskCancel { task_id } => {
                let cancelled = self.cancel_task(&task_id);
                EngineResponse::ok(json!({ "task_id": task_id, "cancelled": cancelled }))
            }
        }
    }

    fn spawn_smoke_task(&self, steps: u64, interval_ms: u64) -> String {
        let seq = self.next_task_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let task_id = format!("smoke-{seq}");
        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.tasks.lock() {
            guard.insert(task_id.clone(), Arc::clone(&cancel_flag));
        }

        let sink = Arc::clone(&self.event_sink);
        let tasks = Arc::clone(&self.tasks);
        let task_id_for_task = task_id.clone();
        self.runtime.spawn(async move {
            sink.emit(&EngineEvent::TaskStarted {
                task_id: task_id_for_task.clone(),
                label: "FFI 异步连通性自检".to_string(),
                total_steps: steps,
            });
            sink.emit(&EngineEvent::Log {
                level: "info".to_string(),
                target: "jnovel_ffi::smoke".to_string(),
                message: format!("started {task_id_for_task} ({steps} steps, {interval_ms}ms)"),
            });

            let mut cancelled = false;
            for step in 1..=steps {
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(interval_ms)).await;
                if cancel_flag.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let percent = (step as f32 / steps as f32) * 100.0;
                sink.emit(&EngineEvent::TaskProgress {
                    task_id: task_id_for_task.clone(),
                    stage: "verify".to_string(),
                    current: step,
                    total: steps,
                    percent,
                    message: format!("步骤 {step}/{steps} 完成"),
                });
            }

            if cancelled {
                sink.emit(&EngineEvent::TaskCancelled {
                    task_id: task_id_for_task.clone(),
                    reason: "cancelled by caller".to_string(),
                });
            } else {
                sink.emit(&EngineEvent::TaskCompleted {
                    task_id: task_id_for_task.clone(),
                    summary: format!("Rust Tokio 异步任务完成（共 {steps} 步）"),
                    output_path: None,
                });
            }

            if let Ok(mut guard) = tasks.lock() {
                guard.remove(&task_id_for_task);
            }
        });

        task_id
    }

    fn cancel_task(&self, task_id: &str) -> bool {
        if let Ok(guard) = self.tasks.lock()
            && let Some(flag) = guard.get(task_id)
        {
            flag.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }

    fn cancel_all(&self) {
        if let Ok(guard) = self.tasks.lock() {
            for flag in guard.values() {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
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
pub extern "C" fn jnovel_engine_create(
    config_json: *const c_char,
    event_cb: Option<extern "C" fn(*const c_char, *mut c_void)>,
    user_data: *mut c_void,
) -> *mut JnovelEngine {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let cfg_str = unsafe { read_optional_cstr(config_json) }.ok().flatten();
        let config: EngineConfig = match cfg_str.as_deref() {
            Some(s) if !s.trim().is_empty() => serde_json::from_str(s).unwrap_or_default(),
            _ => EngineConfig::default(),
        };

        init_tracing(&config.log_level);

        let runtime = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("jnovel-rt")
            .enable_all()
            .build()
            .ok()?;

        let engine = JnovelEngine {
            config,
            runtime,
            event_sink: Arc::new(CallbackSink {
                callback: event_cb,
                user_data: user_data as usize,
            }),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            next_task_seq: AtomicU64::new(0),
            sources: default_sources(),
        };
        tracing::info!("jnovel engine initialized (api_version={JNOVEL_API_VERSION})");
        Some(Box::into_raw(Box::new(engine)))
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
pub extern "C" fn jnovel_invoke_json(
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
            Err(e) => return EngineResponse::err("invalid_request", format!("bad request json: {e}")),
        };
        let engine_ref = unsafe { &*engine };
        engine_ref.handle_request(req)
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
pub extern "C" fn jnovel_cancel_task(engine: *mut JnovelEngine, task_id: *const c_char) -> i32 {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if engine.is_null() {
            return -1;
        }
        let Ok(Some(id)) = (unsafe { read_optional_cstr(task_id) }) else {
            return -1;
        };
        let engine_ref = unsafe { &*engine };
        if engine_ref.cancel_task(&id) { 1 } else { 0 }
    }));
    result.unwrap_or(-1)
}

/// Frees a string previously returned by `jnovel_invoke_json`.
/// Passing null is a safe no-op.
///
/// # Safety
/// - `ptr` must be null or a pointer returned by `jnovel_invoke_json` that has not been freed yet.
#[unsafe(no_mangle)]
pub extern "C" fn jnovel_string_free(ptr: *mut c_char) {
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
pub extern "C" fn jnovel_engine_destroy(engine: *mut JnovelEngine) {
    if engine.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let boxed = Box::from_raw(engine);
        boxed.cancel_all();
        boxed.runtime.shutdown_timeout(Duration::from_secs(2));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let ptr = jnovel_invoke_json(engine, c_req.as_ptr());
        assert!(!ptr.is_null());
        let text = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
        jnovel_string_free(ptr);
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn ffi_ping_sources_formats_and_null_safety() {
        assert_eq!(jnovel_api_version(), JNOVEL_API_VERSION);
        jnovel_string_free(std::ptr::null_mut());
        jnovel_engine_destroy(std::ptr::null_mut());
        assert_eq!(jnovel_cancel_task(std::ptr::null_mut(), std::ptr::null()), -1);

        let err_resp = invoke(std::ptr::null_mut(), json!({ "cmd": "ping" }));
        assert_eq!(err_resp["ok"], false);
        assert_eq!(err_resp["error"]["code"], "null_engine");

        let engine = jnovel_engine_create(std::ptr::null(), None, std::ptr::null_mut());
        assert!(!engine.is_null());

        let ping = invoke(engine, json!({ "cmd": "ping" }));
        assert_eq!(ping["ok"], true);
        assert_eq!(ping["data"]["pong"], true);

        let sources = invoke(engine, json!({ "cmd": "sources_list" }));
        assert_eq!(sources["ok"], true);
        assert_eq!(sources["data"]["sources"].as_array().unwrap().len(), 3);

        let formats = invoke(engine, json!({ "cmd": "formats_list" }));
        assert_eq!(formats["ok"], true);
        assert_eq!(formats["data"]["formats"].as_array().unwrap().len(), 3);

        jnovel_engine_destroy(engine);
    }

    #[test]
    fn ffi_smoke_task_emits_events_and_completes() {
        let capture = Box::new(Capture {
            events: Mutex::new(Vec::new()),
        });
        let capture_ptr = Box::into_raw(capture);

        let engine = jnovel_engine_create(
            std::ptr::null(),
            Some(capture_cb),
            capture_ptr.cast::<c_void>(),
        );
        assert!(!engine.is_null());

        let start = invoke(
            engine,
            json!({ "cmd": "smoke_task", "steps": 3, "interval_ms": 15 }),
        );
        assert_eq!(start["ok"], true);
        let task_id = start["data"]["task_id"].as_str().unwrap().to_string();

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let done = unsafe { &*capture_ptr }
                .events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, EngineEvent::TaskCompleted { task_id: id, .. } if id == &task_id));
            if done {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "smoke task timed out");
            std::thread::sleep(Duration::from_millis(15));
        }

        let events = unsafe { &*capture_ptr }.events.lock().unwrap().clone();
        assert!(events.iter().any(|e| matches!(e, EngineEvent::TaskStarted { .. })));
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, EngineEvent::TaskProgress { .. }))
                .count(),
            3
        );

        jnovel_engine_destroy(engine);
        unsafe { drop(Box::from_raw(capture_ptr)) };
    }

    #[test]
    fn ffi_smoke_task_supports_cancellation() {
        let capture = Box::new(Capture {
            events: Mutex::new(Vec::new()),
        });
        let capture_ptr = Box::into_raw(capture);

        let engine = jnovel_engine_create(
            std::ptr::null(),
            Some(capture_cb),
            capture_ptr.cast::<c_void>(),
        );
        let start = invoke(
            engine,
            json!({ "cmd": "smoke_task", "steps": 20, "interval_ms": 80 }),
        );
        let task_id = start["data"]["task_id"].as_str().unwrap().to_string();
        let c_id = CString::new(task_id.clone()).unwrap();
        assert_eq!(jnovel_cancel_task(engine, c_id.as_ptr()), 1);

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            let cancelled = unsafe { &*capture_ptr }
                .events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, EngineEvent::TaskCancelled { task_id: id, .. } if id == &task_id));
            if cancelled {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "cancel event timed out");
            std::thread::sleep(Duration::from_millis(15));
        }

        jnovel_engine_destroy(engine);
        unsafe { drop(Box::from_raw(capture_ptr)) };
    }
}
