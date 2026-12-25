use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use jnovel_core::{
    BookCacheStore, BookMetaRecord, BookRef, ChapterJournalEntry, ChapterStatus,
    DEFAULT_UPDATE_REPO_NAME, DEFAULT_UPDATE_REPO_OWNER, DownloadMode, DownloadRange,
    ENGINE_VERSION, EngineEvent, EventThrottle, HistoryEntry, HttpClient, HttpClientConfig,
    JnovelConfig, NovelSource, PipelineConfig, RequestCtx, RollingFileLogger, SearchOptions,
    SourceError, TaskManager, apply_range, check_github_release_update, dismiss_release_tag,
    list_cached_books, load_config_with_recovery, load_history, now_ms, parse_smart_input,
    record_history, redact_sensitive, resolve_chapter_payload, run_per_chapter_pipeline,
    save_config_atomic, scan_updates_cached, source_info, update_title_tracking_previous,
};
use jnovel_export::{
    AudiobookOptions, CleanOptions, ExportBook, ExportChapter, ExportFormat, ExportOptions,
    SpeechConfig, export_book, extract_image_urls, generate_audiobook, parse_conversion_mode,
    supported_formats,
};
use jnovel_sources::{
    QimaoSkeletonSource, aggregated_search, build_sources_from_config, import_rules_from_url,
    parse_rules_json, select_best_cover, validate_rule,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::runtime::Runtime;

use crate::JNOVEL_API_VERSION;

const MAX_LOG_ENTRIES: usize = 500;

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub timestamp_ms: u64,
    pub level: String,
    pub target: String,
    pub message: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum EngineRequest {
    Ping,
    ParseInput {
        raw: String,
    },
    Search {
        query: String,
        #[serde(default = "default_search_limit")]
        limit: usize,
        #[serde(default = "default_true")]
        filter_noise: bool,
        #[serde(default)]
        source_id: Option<String>,
    },
    BookDetail {
        source_id: String,
        book_id: String,
        #[serde(default)]
        url: Option<String>,
    },
    BookToc {
        source_id: String,
        book_id: String,
        #[serde(default)]
        url: Option<String>,
    },
    TaskSubmit {
        source_id: String,
        book_id: String,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        format: Option<ExportFormat>,
        #[serde(default)]
        conversion: Option<String>,
        #[serde(default)]
        txt_encoding: Option<String>,
        #[serde(default)]
        output_dir: Option<String>,
        #[serde(default)]
        mode: DownloadMode,
        #[serde(default)]
        range: DownloadRange,
        #[serde(default)]
        embed_images: Option<bool>,
        #[serde(default)]
        archive_existing: Option<bool>,
    },
    TaskPause {
        task_id: String,
    },
    TaskResume {
        task_id: String,
    },
    TaskList,
    LibraryList,
    LibraryCheckUpdates {
        #[serde(default)]
        source_id: Option<String>,
        #[serde(default)]
        book_id: Option<String>,
    },
    LibrarySetIgnoreUpdates {
        source_id: String,
        book_id: String,
        ignore: bool,
    },
    LibraryDelete {
        source_id: String,
        book_id: String,
    },
    SourcesList,
    SourcesTestLatency {
        #[serde(default)]
        source_id: Option<String>,
    },
    SourcesImportValidate {
        raw_json: String,
    },
    SourcesSaveRule {
        raw_json: String,
    },
    SourcesImportUrl {
        url: String,
    },
    CoverSelectBest {
        candidates: Vec<String>,
    },
    AppCheckUpdate {
        #[serde(default)]
        owner: Option<String>,
        #[serde(default)]
        repo: Option<String>,
    },
    AppDismissUpdate {
        tag: String,
    },
    AudiobookSubmit {
        source_id: String,
        book_id: String,
        #[serde(default)]
        conversion: Option<String>,
        #[serde(default)]
        output_dir: Option<String>,
        #[serde(default)]
        range: DownloadRange,
        #[serde(default)]
        speech: SpeechConfig,
    },
    SourcesSetEnabled {
        source_id: String,
        enabled: bool,
    },
    FormatsList,
    ConfigGet,
    ConfigSet {
        config: Box<JnovelConfig>,
    },
    HistoryList {
        #[serde(default = "default_history_limit")]
        limit: usize,
    },
    LogsRecent {
        #[serde(default = "default_logs_limit")]
        limit: usize,
    },
    SmokeTask {
        #[serde(default = "default_smoke_steps")]
        steps: u64,
        #[serde(default = "default_smoke_interval_ms")]
        interval_ms: u64,
    },
}

fn default_search_limit() -> usize {
    30
}
fn default_true() -> bool {
    true
}
fn default_history_limit() -> usize {
    100
}
fn default_logs_limit() -> usize {
    200
}
fn default_smoke_steps() -> u64 {
    5
}
fn default_smoke_interval_ms() -> u64 {
    120
}

#[derive(Debug, Serialize)]
pub struct EngineResponse {
    pub ok: bool,
    pub api_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

impl EngineResponse {
    pub fn ok(data: Value) -> Self {
        Self {
            ok: true,
            api_version: JNOVEL_API_VERSION,
            data: Some(data),
            error: None,
        }
    }

    pub fn err(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            api_version: JNOVEL_API_VERSION,
            data: None,
            error: Some(ErrorBody {
                code: code.to_string(),
                message: redact_sensitive(&message.into()),
            }),
        }
    }
}

pub struct EngineState {
    pub config: RwLock<JnovelConfig>,
    pub sources: RwLock<Vec<Arc<dyn NovelSource>>>,
    pub rule_warnings: RwLock<Vec<String>>,
    pub logs: RwLock<VecDeque<LogEntry>>,
    pub file_logger: Option<RollingFileLogger>,
    pub tasks: TaskManager,
    pub runtime: Runtime,
}

impl EngineState {
    pub fn push_log(&self, level: &str, target: &str, message: &str) {
        let redacted = redact_sensitive(message);
        if let Some(ref logger) = self.file_logger {
            logger.write_line(level, target, &redacted);
        }
        if let Ok(mut guard) = self.logs.write() {
            guard.push_back(LogEntry {
                timestamp_ms: now_ms(),
                level: level.to_string(),
                target: target.to_string(),
                message: redacted.clone(),
            });
            while guard.len() > MAX_LOG_ENTRIES {
                guard.pop_front();
            }
        }
        self.tasks.emit(EngineEvent::Log {
            level: level.to_string(),
            target: target.to_string(),
            message: redacted,
        });
    }

    pub fn config_path(cfg: &JnovelConfig) -> PathBuf {
        Path::new(&cfg.data_dir).join("config.toml")
    }

    pub fn current_config(&self) -> JnovelConfig {
        self.config.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn reload_sources(&self, cfg: &JnovelConfig) -> Vec<String> {
        let (built, warnings) = build_sources_from_config(cfg);
        if let Ok(mut s) = self.sources.write() {
            *s = built;
        }
        if let Ok(mut w) = self.rule_warnings.write() {
            *w = warnings.clone();
        }
        warnings
    }

    pub fn all_sources(&self) -> Vec<Arc<dyn NovelSource>> {
        self.sources.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn find_source(&self, source_id: &str) -> Option<Arc<dyn NovelSource>> {
        self.all_sources().into_iter().find(|s| s.id() == source_id)
    }

    fn request_ctx(&self, cfg: &JnovelConfig) -> RequestCtx {
        RequestCtx {
            timeout_ms: cfg.network.timeout_ms,
            proxy_url: if cfg.network.proxy_url.trim().is_empty() {
                None
            } else {
                Some(cfg.network.proxy_url.clone())
            },
            allow_private_network: cfg.network.allow_private_network,
        }
    }

    pub fn dispatch(&self, req: EngineRequest) -> EngineResponse {
        match req {
            EngineRequest::Ping => {
                let cfg = self.current_config();
                let sources = self.all_sources();
                EngineResponse::ok(json!({
                    "pong": true,
                    "engine_version": ENGINE_VERSION,
                    "rust_edition": "2024",
                    "js_sandbox": "boa_engine 0.22 (pure Rust)",
                    "bridge": "jnovel-ffi (cdylib + csbindgen)",
                    "data_dir": cfg.data_dir,
                    "download_dir": cfg.download_dir,
                    "max_concurrent_tasks": cfg.scheduler.max_concurrent_tasks,
                    "source_count": sources.len()
                }))
            }
            EngineRequest::ParseInput { raw } => {
                let sources = self.all_sources();
                let rule_prefixes: Vec<(String, String)> = sources
                    .iter()
                    .filter(|s| s.kind() == "rule_engine" && s.enabled())
                    .map(|s| (s.id().to_string(), s.note().to_string()))
                    .collect();
                let qimao_enabled = sources
                    .iter()
                    .any(|s| s.id() == "qimao-skeleton" && s.enabled());
                let parsed = parse_smart_input(&raw, &rule_prefixes, qimao_enabled);
                EngineResponse::ok(json!({ "parsed": parsed }))
            }
            EngineRequest::Search {
                query,
                limit,
                filter_noise,
                source_id,
            } => {
                let cfg = self.current_config();
                let ctx = self.request_ctx(&cfg);
                let opts = SearchOptions {
                    limit: limit.clamp(1, 100),
                    page: 1,
                };
                let candidates: Vec<Arc<dyn NovelSource>> = match source_id.as_deref() {
                    Some(id) if !id.trim().is_empty() => match self.find_source(id) {
                        Some(s) => vec![s],
                        None => {
                            return EngineResponse::err(
                                "source_not_found",
                                format!("unknown source '{id}'"),
                            );
                        }
                    },
                    _ => self.all_sources(),
                };
                let (hits, errors) = self.runtime.block_on(aggregated_search(
                    &candidates,
                    &query,
                    &opts,
                    &ctx,
                    filter_noise,
                ));
                let errs: Vec<Value> = errors
                    .into_iter()
                    .map(|(sid, msg)| json!({ "source_id": sid, "error": redact_sensitive(&msg) }))
                    .collect();
                EngineResponse::ok(json!({ "hits": hits, "errors": errs }))
            }
            EngineRequest::BookDetail {
                source_id,
                book_id,
                url,
            } => {
                let Some(src) = self.find_source(&source_id) else {
                    return EngineResponse::err(
                        "source_not_found",
                        format!("unknown source '{source_id}'"),
                    );
                };
                let cfg = self.current_config();
                let ctx = self.request_ctx(&cfg);
                let book_ref = BookRef {
                    source_id,
                    book_id,
                    url,
                };
                match self
                    .runtime
                    .block_on(src.fetch_book_detail(&book_ref, &ctx))
                {
                    Ok(detail) => EngineResponse::ok(json!({ "detail": detail })),
                    Err(e) => EngineResponse::err("source_error", e.to_string()),
                }
            }
            EngineRequest::BookToc {
                source_id,
                book_id,
                url,
            } => {
                let Some(src) = self.find_source(&source_id) else {
                    return EngineResponse::err(
                        "source_not_found",
                        format!("unknown source '{source_id}'"),
                    );
                };
                let cfg = self.current_config();
                let ctx = self.request_ctx(&cfg);
                let book_ref = BookRef {
                    source_id,
                    book_id,
                    url,
                };
                match self.runtime.block_on(src.fetch_toc(&book_ref, &ctx)) {
                    Ok(chapters) => EngineResponse::ok(json!({ "chapters": chapters })),
                    Err(e) => EngineResponse::err("source_error", e.to_string()),
                }
            }
            EngineRequest::TaskSubmit {
                source_id,
                book_id,
                url,
                format,
                conversion,
                txt_encoding,
                output_dir,
                mode,
                range,
                embed_images,
                archive_existing,
            } => {
                if self.find_source(&source_id).is_none() {
                    return EngineResponse::err(
                        "source_not_found",
                        format!("unknown source '{source_id}'"),
                    );
                }
                let task_id = self.spawn_download_task(DownloadTaskArgs {
                    source_id,
                    book_id,
                    url,
                    format,
                    conversion,
                    txt_encoding,
                    output_dir,
                    mode,
                    range,
                    embed_images,
                    archive_existing,
                });
                EngineResponse::ok(json!({ "task_id": task_id }))
            }
            EngineRequest::TaskPause { task_id } => {
                let ok = self.tasks.pause(&task_id);
                EngineResponse::ok(json!({ "task_id": task_id, "paused": ok }))
            }
            EngineRequest::TaskResume { task_id } => {
                let ok = self.tasks.resume(&task_id);
                EngineResponse::ok(json!({ "task_id": task_id, "resumed": ok }))
            }
            EngineRequest::TaskList => EngineResponse::ok(json!({ "tasks": self.tasks.list() })),
            EngineRequest::LibraryList => {
                let cfg = self.current_config();
                let books = list_cached_books(Path::new(&cfg.data_dir));
                EngineResponse::ok(json!({ "books": books }))
            }
            EngineRequest::LibraryCheckUpdates { source_id, book_id } => {
                let cfg = self.current_config();
                let ctx = self.request_ctx(&cfg);
                let sources = self.all_sources();
                let results = self.runtime.block_on(scan_updates_cached(
                    Path::new(&cfg.data_dir),
                    &sources,
                    &ctx,
                    source_id.as_deref(),
                    book_id.as_deref(),
                    false,
                ));
                EngineResponse::ok(json!({ "updates": results }))
            }
            EngineRequest::LibrarySetIgnoreUpdates {
                source_id,
                book_id,
                ignore,
            } => {
                let cfg = self.current_config();
                let Ok(store) =
                    BookCacheStore::open(Path::new(&cfg.data_dir), &source_id, &book_id)
                else {
                    return EngineResponse::err("io_error", "failed to open cache store");
                };
                let Ok(snap) = store.load_snapshot() else {
                    return EngineResponse::err("io_error", "failed to read cache metadata");
                };
                let Some(mut meta) = snap.meta else {
                    return EngineResponse::err("not_found", "cached book metadata not found");
                };
                meta.ignore_updates = ignore;
                meta.updated_at_ms = now_ms();
                if let Err(e) = store.save_meta(&meta) {
                    return EngineResponse::err("io_error", e.to_string());
                }
                EngineResponse::ok(json!({ "updated": true, "ignore_updates": ignore }))
            }
            EngineRequest::LibraryDelete { source_id, book_id } => {
                let cfg = self.current_config();
                match BookCacheStore::open(Path::new(&cfg.data_dir), &source_id, &book_id)
                    .and_then(|s| s.remove_cache_dir())
                {
                    Ok(()) => EngineResponse::ok(json!({ "deleted": true })),
                    Err(e) => EngineResponse::err("io_error", e.to_string()),
                }
            }
            EngineRequest::SourcesList => {
                let list: Vec<_> = self
                    .all_sources()
                    .iter()
                    .map(|s| source_info(s.as_ref()))
                    .collect();
                let warnings = self
                    .rule_warnings
                    .read()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                EngineResponse::ok(json!({ "sources": list, "warnings": warnings }))
            }
            EngineRequest::SourcesTestLatency { source_id } => {
                let cfg = self.current_config();
                let ctx = self.request_ctx(&cfg);
                let mut results = Vec::new();
                for src in self.all_sources() {
                    if let Some(ref only_id) = source_id
                        && src.id() != only_id
                    {
                        continue;
                    }
                    let target_url = if src.kind() == "rule_engine" {
                        src.note().to_string()
                    } else if src.id() == "tomato" {
                        "https://fanqienovel.com/".to_string()
                    } else if src.id() == "wikisource" {
                        "https://zh.wikisource.org/".to_string()
                    } else if !cfg.sources.qimao.api_base_url.trim().is_empty() {
                        cfg.sources.qimao.api_base_url.clone()
                    } else {
                        results.push(json!({
                            "source_id": src.id(),
                            "ok": false,
                            "latency_ms": Value::Null,
                            "error": "not configured"
                        }));
                        continue;
                    };
                    let client = match HttpClient::new(HttpClientConfig {
                        timeout_ms: 5_000,
                        max_retries: 0,
                        proxy_url: ctx.proxy_url.clone(),
                        allow_private_network: cfg.network.allow_private_network,
                        ..HttpClientConfig::default()
                    }) {
                        Ok(c) => c,
                        Err(e) => {
                            results.push(json!({
                                "source_id": src.id(),
                                "ok": false,
                                "latency_ms": Value::Null,
                                "error": e.to_string()
                            }));
                            continue;
                        }
                    };
                    match self.runtime.block_on(client.probe_latency_ms(&target_url)) {
                        Ok(ms) => results.push(json!({
                            "source_id": src.id(),
                            "ok": true,
                            "latency_ms": ms,
                            "error": Value::Null
                        })),
                        Err(e) => results.push(json!({
                            "source_id": src.id(),
                            "ok": false,
                            "latency_ms": Value::Null,
                            "error": redact_sensitive(&e.to_string())
                        })),
                    }
                }
                EngineResponse::ok(json!({ "results": results }))
            }
            EngineRequest::SourcesImportValidate { raw_json } => {
                match parse_rules_json(&raw_json) {
                    Ok(rules) => {
                        let checks: Vec<Value> = rules
                            .iter()
                            .map(|r| {
                                let errors = validate_rule(r);
                                json!({
                                    "id": r.id,
                                    "name": r.name,
                                    "valid": errors.is_empty(),
                                    "errors": errors
                                })
                            })
                            .collect();
                        let all_valid = checks.iter().all(|c| c["valid"] == true);
                        EngineResponse::ok(json!({ "valid": all_valid, "rules": checks }))
                    }
                    Err(e) => EngineResponse::err("invalid_rule", e.to_string()),
                }
            }
            EngineRequest::SourcesSaveRule { raw_json } => {
                let rules = match parse_rules_json(&raw_json) {
                    Ok(r) if !r.is_empty() => r,
                    Ok(_) => {
                        return EngineResponse::err("invalid_rule", "rule JSON array is empty");
                    }
                    Err(e) => return EngineResponse::err("invalid_rule", e.to_string()),
                };
                for r in &rules {
                    let errs = validate_rule(r);
                    if !errs.is_empty() {
                        return EngineResponse::err(
                            "invalid_rule",
                            format!("rule '{}' validation failed: {}", r.id, errs.join("; ")),
                        );
                    }
                }

                let mut cfg = self.current_config();
                let rules_dir = Path::new(&cfg.data_dir).join("rules");
                if let Err(e) = fs::create_dir_all(&rules_dir) {
                    return EngineResponse::err("io_error", e.to_string());
                }
                let mut saved_files = Vec::new();
                for r in &rules {
                    let path = rules_dir.join(format!("{}.json", r.id));
                    let pretty = serde_json::to_string_pretty(r).unwrap_or_default();
                    if let Err(e) = fs::write(&path, pretty) {
                        return EngineResponse::err("io_error", e.to_string());
                    }
                    saved_files.push(path.to_string_lossy().into_owned());
                }

                let dir_str = rules_dir.to_string_lossy().into_owned();
                if !cfg.sources.rule_paths.iter().any(|p| p == &dir_str) {
                    cfg.sources.rule_paths.push(dir_str);
                }
                let _ = save_config_atomic(&Self::config_path(&cfg), &cfg);
                if let Ok(mut g) = self.config.write() {
                    *g = cfg.clone();
                }
                let warnings = self.reload_sources(&cfg);
                self.push_log(
                    "info",
                    "jnovel_ffi::sources",
                    &format!("saved {} rule(s)", saved_files.len()),
                );
                EngineResponse::ok(json!({ "saved_files": saved_files, "warnings": warnings }))
            }
            EngineRequest::SourcesImportUrl { url } => {
                let mut cfg = self.current_config();
                let ctx = self.request_ctx(&cfg);
                let rules_dir = Path::new(&cfg.data_dir).join("rules");
                match self
                    .runtime
                    .block_on(import_rules_from_url(&url, &rules_dir, &ctx))
                {
                    Ok(outcome) => {
                        let dir_str = rules_dir.to_string_lossy().into_owned();
                        if !cfg.sources.rule_paths.iter().any(|p| p == &dir_str) {
                            cfg.sources.rule_paths.push(dir_str);
                            let _ = save_config_atomic(&Self::config_path(&cfg), &cfg);
                            if let Ok(mut g) = self.config.write() {
                                *g = cfg.clone();
                            }
                        }
                        let mut reload_warnings = self.reload_sources(&cfg);
                        let mut all_warnings = outcome.warnings;
                        all_warnings.append(&mut reload_warnings);
                        EngineResponse::ok(json!({
                            "imported": outcome.imported,
                            "skipped": outcome.skipped,
                            "saved_files": outcome.saved_files,
                            "warnings": all_warnings
                        }))
                    }
                    Err(e) => EngineResponse::err("import_error", e.to_string()),
                }
            }
            EngineRequest::CoverSelectBest { candidates } => {
                let cfg = self.current_config();
                let ctx = self.request_ctx(&cfg);
                let best = self.runtime.block_on(select_best_cover(&candidates, &ctx));
                EngineResponse::ok(json!({ "best": best }))
            }
            EngineRequest::AppCheckUpdate { owner, repo } => {
                let cfg = self.current_config();
                let proxy = if cfg.network.proxy_url.trim().is_empty() {
                    None
                } else {
                    Some(cfg.network.proxy_url.clone())
                };
                let o = owner.as_deref().unwrap_or(DEFAULT_UPDATE_REPO_OWNER);
                let r = repo.as_deref().unwrap_or(DEFAULT_UPDATE_REPO_NAME);
                match self.runtime.block_on(check_github_release_update(
                    Path::new(&cfg.data_dir),
                    ENGINE_VERSION,
                    o,
                    r,
                    proxy,
                    cfg.network.allow_private_network,
                )) {
                    Ok(report) => EngineResponse::ok(json!({ "report": report })),
                    Err(e) => EngineResponse::err("update_check_error", e.to_string()),
                }
            }
            EngineRequest::AppDismissUpdate { tag } => {
                let cfg = self.current_config();
                match dismiss_release_tag(Path::new(&cfg.data_dir), &tag) {
                    Ok(()) => EngineResponse::ok(json!({ "dismissed": true, "tag": tag })),
                    Err(e) => EngineResponse::err("io_error", e.to_string()),
                }
            }
            EngineRequest::AudiobookSubmit {
                source_id,
                book_id,
                conversion,
                output_dir,
                range,
                speech,
            } => {
                let cfg = self.current_config();
                let cache =
                    match BookCacheStore::open(Path::new(&cfg.data_dir), &source_id, &book_id) {
                        Ok(c) => c,
                        Err(e) => return EngineResponse::err("io_error", e.to_string()),
                    };
                let snap = match cache.load_snapshot() {
                    Ok(s) => s,
                    Err(e) => return EngineResponse::err("io_error", e.to_string()),
                };
                let Some(meta) = snap.meta else {
                    return EngineResponse::err("not_found", "请先下载书籍正文缓存后再生成有声书");
                };
                let mut ordered: Vec<_> = snap
                    .chapters
                    .into_values()
                    .filter(|c| c.status == ChapterStatus::Ok && c.content_xhtml.is_some())
                    .collect();
                ordered.sort_by_key(|c| c.index);
                let refs: Vec<_> = ordered
                    .iter()
                    .map(|c| jnovel_core::ChapterRef {
                        id: c.chapter_id.clone(),
                        index: c.index,
                        title: c.title.clone(),
                        volume: c.volume.clone(),
                        url: None,
                    })
                    .collect();
                let selected_ids: std::collections::HashSet<_> = apply_range(&refs, &range)
                    .into_iter()
                    .map(|c| c.id)
                    .collect();
                let chapters: Vec<ExportChapter> = ordered
                    .into_iter()
                    .filter(|c| selected_ids.contains(&c.chapter_id))
                    .map(|c| ExportChapter {
                        id: c.chapter_id,
                        title: c.title,
                        volume: c.volume,
                        content_xhtml: c.content_xhtml.unwrap_or_default(),
                        inline_images: Vec::new(),
                    })
                    .collect();
                if chapters.is_empty() {
                    return EngineResponse::err("empty_cache", "没有可用于合成的已缓存章节");
                }

                let book = ExportBook {
                    source_id: meta.source_id.clone(),
                    book_id: meta.book_id.clone(),
                    title: meta.title.clone(),
                    author: meta.author.clone(),
                    intro: meta.intro.clone(),
                    source_name: source_id.clone(),
                    status: meta.status.clone(),
                    cover_bytes: None,
                };
                let opts = AudiobookOptions {
                    speech,
                    conversion: parse_conversion_mode(
                        conversion
                            .as_deref()
                            .unwrap_or(&cfg.export.chinese_conversion),
                    ),
                    clean: CleanOptions::default(),
                    resume_existing: true,
                };
                let out_dir = output_dir
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(&cfg.download_dir));
                let label = format!("有声书《{}》", meta.title);
                let (task_id, cancel, pause) =
                    self.tasks.allocate_task("tts", label, &source_id, &book_id);
                let tasks = self.tasks.clone();
                let tid = task_id.clone();
                let sem = self.tasks.semaphore();
                let total = chapters.len() as u64;

                self.runtime.spawn(async move {
                    let Ok(_permit) = sem.acquire_owned().await else {
                        tasks.mark_cancelled(&tid, "engine shutting down");
                        return;
                    };
                    tasks.mark_running(&tid, total);
                    match generate_audiobook(
                        &book,
                        &chapters,
                        &opts,
                        &out_dir,
                        &cancel,
                        &pause,
                        |cur, tot, msg| {
                            let pct = if tot == 0 {
                                100.0
                            } else {
                                (cur as f32 / tot as f32) * 100.0
                            };
                            tasks.update_progress(&tid, "tts", cur as u64, tot as u64, pct, msg);
                        },
                    )
                    .await
                    {
                        Ok(report) => tasks.mark_completed(
                            &tid,
                            &format!(
                                "有声书合成完成（生成 {} 章，跳过 {} 章，失败 {} 章）",
                                report.generated, report.skipped_existing, report.failed
                            ),
                            Some(report.output_dir.to_string_lossy().into_owned()),
                        ),
                        Err(SourceError::Cancelled) => {
                            tasks.mark_cancelled(&tid, "cancelled by caller")
                        }
                        Err(err) => tasks.mark_failed(&tid, &redact_sensitive(&err.to_string())),
                    }
                });

                EngineResponse::ok(json!({ "task_id": task_id }))
            }
            EngineRequest::SourcesSetEnabled { source_id, enabled } => {
                let mut cfg = self.current_config();
                if source_id == "tomato" {
                    cfg.sources.tomato.enabled = enabled;
                } else if source_id == "qimao-skeleton" {
                    cfg.sources.qimao.enabled = enabled;
                } else {
                    cfg.sources.disabled_rule_ids.retain(|id| id != &source_id);
                    if !enabled {
                        cfg.sources.disabled_rule_ids.push(source_id.clone());
                    }
                }
                let _ = save_config_atomic(&Self::config_path(&cfg), &cfg);
                if let Ok(mut g) = self.config.write() {
                    *g = cfg.clone();
                }
                let _ = self.reload_sources(&cfg);
                EngineResponse::ok(json!({ "source_id": source_id, "enabled": enabled }))
            }
            EngineRequest::FormatsList => {
                EngineResponse::ok(json!({ "formats": supported_formats() }))
            }
            EngineRequest::ConfigGet => {
                let cfg = self.current_config();
                EngineResponse::ok(json!({ "config": cfg }))
            }
            EngineRequest::ConfigSet { config } => {
                let config = *config;
                let path = Self::config_path(&config);
                if let Err(e) = save_config_atomic(&path, &config) {
                    return EngineResponse::err("config_error", e.to_string());
                }
                if let Ok(mut g) = self.config.write() {
                    *g = config.clone();
                }
                let warnings = self.reload_sources(&config);
                self.push_log(
                    "info",
                    "jnovel_ffi::config",
                    "configuration updated and sources reloaded",
                );
                EngineResponse::ok(json!({ "saved": true, "warnings": warnings }))
            }
            EngineRequest::HistoryList { limit } => {
                let cfg = self.current_config();
                let entries = load_history(Path::new(&cfg.data_dir), limit);
                EngineResponse::ok(json!({ "history": entries }))
            }
            EngineRequest::LogsRecent { limit } => {
                let guard = self.logs.read().ok();
                let entries: Vec<LogEntry> = guard
                    .map(|q| {
                        let skip = q.len().saturating_sub(limit.max(1));
                        q.iter().skip(skip).cloned().collect()
                    })
                    .unwrap_or_default();
                EngineResponse::ok(json!({ "logs": entries }))
            }
            EngineRequest::SmokeTask { steps, interval_ms } => {
                let task_id =
                    self.spawn_smoke_task(steps.clamp(1, 50), interval_ms.clamp(10, 1000));
                EngineResponse::ok(json!({ "task_id": task_id }))
            }
        }
    }

    fn spawn_smoke_task(&self, steps: u64, interval_ms: u64) -> String {
        let (task_id, cancel, pause) =
            self.tasks
                .allocate_task("smoke", "FFI 异步连通性自检", "system", "smoke");
        let tasks = self.tasks.clone();
        let tid = task_id.clone();

        self.runtime.spawn(async move {
            tasks.mark_running(&tid, steps);
            let mut cancelled = false;
            for step in 1..=steps {
                if !pause.wait_if_paused(&cancel).await {
                    cancelled = true;
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(interval_ms)) => {}
                    _ = cancel.cancelled() => {
                        cancelled = true;
                        break;
                    }
                }
                let pct = (step as f32 / steps as f32) * 100.0;
                tasks.update_progress(
                    &tid,
                    "verify",
                    step,
                    steps,
                    pct,
                    &format!("步骤 {step}/{steps} 完成"),
                );
            }
            if cancelled {
                tasks.mark_cancelled(&tid, "cancelled by caller");
            } else {
                tasks.mark_completed(
                    &tid,
                    &format!("Rust Tokio 异步任务完成（共 {steps} 步）"),
                    None,
                );
            }
        });
        task_id
    }

    fn spawn_download_task(&self, args: DownloadTaskArgs) -> String {
        let label = format!("下载 {}:{}", args.source_id, args.book_id);
        let (task_id, cancel, pause) =
            self.tasks
                .allocate_task("dl", label, &args.source_id, &args.book_id);
        let cfg = self.current_config();
        let src_opt = self.find_source(&args.source_id);
        let tasks = self.tasks.clone();
        let tid = task_id.clone();
        let ctx = self.request_ctx(&cfg);
        let sem = self.tasks.semaphore();

        self.runtime.spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                tasks.mark_cancelled(&tid, "engine shutting down");
                return;
            };
            if cancel.is_cancelled() {
                tasks.mark_cancelled(&tid, "cancelled before start");
                return;
            }
            let Some(src) = src_opt else {
                tasks.mark_failed(&tid, &format!("unknown source '{}'", args.source_id));
                return;
            };

            let res =
                execute_download_and_export(src, &cfg, &ctx, &args, &tid, &tasks, &cancel, &pause)
                    .await;

            match res {
                Ok((summary, out_path)) => tasks.mark_completed(&tid, &summary, Some(out_path)),
                Err(SourceError::Cancelled) => tasks.mark_cancelled(&tid, "cancelled by caller"),
                Err(err) => tasks.mark_failed(&tid, &redact_sensitive(&err.to_string())),
            }
        });

        task_id
    }
}

struct DownloadTaskArgs {
    source_id: String,
    book_id: String,
    url: Option<String>,
    format: Option<ExportFormat>,
    conversion: Option<String>,
    txt_encoding: Option<String>,
    output_dir: Option<String>,
    mode: DownloadMode,
    range: DownloadRange,
    embed_images: Option<bool>,
    archive_existing: Option<bool>,
}

#[allow(clippy::too_many_arguments)]
async fn execute_download_and_export(
    src: Arc<dyn NovelSource>,
    cfg: &JnovelConfig,
    ctx: &RequestCtx,
    args: &DownloadTaskArgs,
    task_id: &str,
    tasks: &TaskManager,
    cancel: &tokio_util::sync::CancellationToken,
    pause: &jnovel_core::PauseController,
) -> Result<(String, String), SourceError> {
    let book_ref = BookRef {
        source_id: args.source_id.clone(),
        book_id: args.book_id.clone(),
        url: args.url.clone(),
    };

    tasks.mark_running(task_id, 100);
    tasks.update_progress(task_id, "metadata", 0, 100, 1.0, "正在获取书籍信息与目录…");

    let detail = src.fetch_book_detail(&book_ref, ctx).await?;
    let toc = src.fetch_toc(&book_ref, ctx).await?;
    if toc.is_empty() {
        return Err(SourceError::Network("empty table of contents".to_string()));
    }
    let selected = apply_range(&toc, &args.range);

    let data_dir = Path::new(&cfg.data_dir);
    let cache = BookCacheStore::open(data_dir, &args.source_id, &args.book_id)?;
    let existing_meta = cache.load_snapshot().ok().and_then(|s| s.meta);
    let mut meta = existing_meta.unwrap_or_else(|| BookMetaRecord {
        source_id: args.source_id.clone(),
        book_id: args.book_id.clone(),
        title: detail.title.clone(),
        author: detail.author.clone(),
        intro: detail.intro.clone(),
        cover_url: detail.cover_url.clone(),
        status: detail.status.clone(),
        latest_chapter: toc.last().map(|c| c.title.clone()),
        total_chapters: toc.len(),
        last_exported_path: None,
        last_export_format: None,
        ignore_updates: false,
        updated_at_ms: now_ms(),
        previous_titles: Vec::new(),
    });
    update_title_tracking_previous(&mut meta, &detail.title);
    meta.author = detail.author.clone();
    meta.intro = detail.intro.clone();
    meta.cover_url = detail.cover_url.clone();
    meta.status = detail.status.clone();
    meta.latest_chapter = toc.last().map(|c| c.title.clone());
    meta.total_chapters = toc.len();
    meta.updated_at_ms = now_ms();
    cache.save_meta(&meta)?;

    let hints = src.crawl_hints().unwrap_or_default();
    let mut throttle = EventThrottle::new(cfg.scheduler.progress_throttle_ms);
    let mut chapters_ok = 0usize;
    let mut chapters_failed = 0usize;

    if src.capabilities().bulk_archive && args.source_id == "qimao-skeleton" {
        let qimao = QimaoSkeletonSource::from_config(
            cfg.sources.qimao.clone(),
            ctx.proxy_url.clone(),
            cfg.network.allow_private_network,
        );
        let decrypted = qimao
            .download_and_decrypt_archive(&book_ref, cache.dir(), ctx, |stage, cur, tot, pct| {
                if throttle.should_emit(pct, stage == "decrypt" && cur == tot) {
                    tasks.update_progress(
                        task_id,
                        stage,
                        cur,
                        tot,
                        pct,
                        &format!("{stage}: {cur}/{tot}"),
                    );
                }
            })
            .await?;
        let mut journal = cache.open_journal_writer()?;
        for ch in &selected {
            if let Some(text) = resolve_chapter_payload(&decrypted, &ch.id) {
                journal.append(&ChapterJournalEntry {
                    chapter_id: ch.id.clone(),
                    index: ch.index,
                    title: ch.title.clone(),
                    volume: ch.volume.clone(),
                    status: ChapterStatus::Ok,
                    content_xhtml: Some(text.to_string()),
                    error: None,
                    timestamp_ms: now_ms(),
                })?;
                chapters_ok += 1;
            } else {
                chapters_failed += 1;
            }
        }
        journal.flush()?;
    } else {
        let pipe_cfg = PipelineConfig {
            concurrency: hints.concurrency.max(1),
            batch_size: hints.batch_size.max(1),
            min_interval_ms: hints.min_interval_ms.max(cfg.network.min_interval_ms),
            max_interval_ms: hints
                .max_interval_ms
                .max(cfg.network.max_interval_ms)
                .max(hints.min_interval_ms),
            deferred_retries: hints.deferred_retries,
            deferred_retry_delay_ms: hints.deferred_retry_delay_ms,
            mode: args.mode,
        };
        let report = run_per_chapter_pipeline(
            Arc::clone(&src),
            &book_ref,
            &selected,
            &cache,
            ctx,
            &pipe_cfg,
            cancel,
            pause,
            |cur, tot, msg| {
                let pct = if tot == 0 {
                    70.0
                } else {
                    5.0 + (cur as f32 / tot as f32) * 70.0
                };
                if throttle.should_emit(pct, cur == tot) {
                    tasks.update_progress(task_id, "download", cur, tot, pct, msg);
                }
            },
        )
        .await?;
        chapters_ok = report.fetched_ok + report.skipped_cached;
        chapters_failed = report.failed;
    }

    if cancel.is_cancelled() {
        return Err(SourceError::Cancelled);
    }

    tasks.update_progress(task_id, "cover", 72, 100, 72.0, "正在获取封面…");

    let media_http = HttpClient::new(HttpClientConfig {
        timeout_ms: 10_000,
        max_retries: 1,
        proxy_url: ctx.proxy_url.clone(),
        allow_private_network: cfg.network.allow_private_network,
        ..HttpClientConfig::default()
    })
    .ok();

    // Optional cover fetch (best-effort, SSRF-guarded, capped at 10 MB).
    let cover_bytes =
        if let (Some(cover_url), Some(c)) = (detail.cover_url.as_ref(), media_http.as_ref()) {
            c.fetch_bytes(cover_url, 10 * 1024 * 1024, Some(cancel))
                .await
                .ok()
        } else {
            None
        };

    let format = args
        .format
        .unwrap_or(match cfg.export.default_format.as_str() {
            "txt" => ExportFormat::Txt,
            "chapter_txt" => ExportFormat::ChapterTxt,
            "html_zip" => ExportFormat::HtmlZip,
            "pdf" => ExportFormat::Pdf,
            _ => ExportFormat::Epub,
        });
    let embed_images = args.embed_images.unwrap_or(cfg.export.embed_images);
    let fetch_inline = embed_images && matches!(format, ExportFormat::Epub | ExportFormat::HtmlZip);

    tasks.update_progress(
        task_id,
        "images",
        80,
        100,
        80.0,
        "正在准备正文图片与清洗内容…",
    );

    let snap = cache.load_snapshot()?;
    let mut image_cache: HashMap<String, Option<Vec<u8>>> = HashMap::new();
    let mut export_chapters = Vec::new();
    for ch in &selected {
        if let Some(entry) = snap.chapters.get(&ch.id)
            && entry.status == ChapterStatus::Ok
            && let Some(ref body) = entry.content_xhtml
        {
            let mut inline_images = Vec::new();
            if fetch_inline && let Some(c) = media_http.as_ref() {
                let urls: Vec<String> = extract_image_urls(body, ch.url.as_deref())
                    .into_iter()
                    .take(12)
                    .collect();
                let mut to_fetch = Vec::new();
                for u in &urls {
                    if !image_cache.contains_key(u) {
                        to_fetch.push(u.clone());
                    }
                }
                if !to_fetch.is_empty() {
                    use futures_util::stream::{self, StreamExt};
                    let fetched: Vec<(String, Option<Vec<u8>>)> = stream::iter(to_fetch)
                        .map(|img_url| {
                            let client = c.clone();
                            let tok = cancel.clone();
                            async move {
                                let bytes = client
                                    .fetch_bytes(&img_url, 5 * 1024 * 1024, Some(&tok))
                                    .await
                                    .ok();
                                (img_url, bytes)
                            }
                        })
                        .buffer_unordered(4)
                        .collect()
                        .await;
                    if image_cache.len() > 64 {
                        image_cache.clear();
                    }
                    for (u, bytes) in fetched {
                        image_cache.insert(u, bytes);
                    }
                }
                for img_url in &urls {
                    if let Some(Some(bytes)) = image_cache.get(img_url) {
                        inline_images.push(bytes.clone());
                    }
                }
            }
            export_chapters.push(ExportChapter {
                id: ch.id.clone(),
                title: if entry.title.is_empty() {
                    ch.title.clone()
                } else {
                    entry.title.clone()
                },
                volume: ch.volume.clone(),
                content_xhtml: body.clone(),
                inline_images,
            });
        }
    }

    tasks.update_progress(task_id, "export", 90, 100, 90.0, "正在打包导出电子书…");

    let conversion = parse_conversion_mode(
        args.conversion
            .as_deref()
            .unwrap_or(&cfg.export.chinese_conversion),
    );
    let mut filter_tags_css = vec![
        "script".to_string(),
        "style".to_string(),
        "noscript".to_string(),
    ];
    for t in hints.filter_tags_css {
        if !filter_tags_css.contains(&t) {
            filter_tags_css.push(t);
        }
    }
    let clean = CleanOptions {
        filter_text_regex: hints.filter_text_regex,
        filter_tags_css,
        normalize_title: true,
        paragraph_tag_closed: hints.paragraph_tag_closed,
        paragraph_tag: hints.paragraph_tag,
    };
    let opts = ExportOptions {
        format,
        conversion,
        txt_encoding: args
            .txt_encoding
            .clone()
            .unwrap_or_else(|| cfg.export.txt_encoding.clone()),
        first_line_indent_em: cfg.export.first_line_indent_em,
        embed_images,
        archive_existing: args.archive_existing.unwrap_or(cfg.export.archive_existing),
        clean,
    };

    let out_dir = args
        .output_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&cfg.download_dir));

    let export_meta = ExportBook {
        source_id: detail.source_id,
        book_id: detail.book_id,
        title: detail.title.clone(),
        author: detail.author.clone(),
        intro: detail.intro,
        source_name: src.name().to_string(),
        status: detail.status,
        cover_bytes,
    };
    let out_path = export_book(&export_meta, &export_chapters, &opts, &out_dir)?;
    let out_path_str = out_path.to_string_lossy().into_owned();

    let fmt_str = match format {
        ExportFormat::Txt => "txt",
        ExportFormat::ChapterTxt => "chapter_txt",
        ExportFormat::Epub => "epub",
        ExportFormat::HtmlZip => "html_zip",
        ExportFormat::Pdf => "pdf",
    };
    meta.last_exported_path = Some(out_path_str.clone());
    meta.last_export_format = Some(fmt_str.to_string());
    meta.updated_at_ms = now_ms();
    let _ = cache.save_meta(&meta);
    let _ = record_history(
        data_dir,
        &HistoryEntry {
            timestamp_ms: now_ms(),
            source_id: args.source_id.clone(),
            book_id: args.book_id.clone(),
            title: detail.title,
            author: detail.author,
            format: fmt_str.to_string(),
            output_path: out_path_str.clone(),
            chapters_ok,
            chapters_failed,
        },
    );

    let summary = format!("已导出 {fmt_str}（成功 {chapters_ok} 章，失败 {chapters_failed} 章）");
    Ok((summary, out_path_str))
}

pub fn load_startup_config(cfg_json: Option<&str>) -> (JnovelConfig, Option<String>) {
    let mut cfg = match cfg_json {
        Some(s) if !s.trim().is_empty() => {
            if let Ok(full) = serde_json::from_str::<JnovelConfig>(s) {
                full
            } else if let Ok(ec) = serde_json::from_str::<jnovel_core::EngineConfig>(s) {
                JnovelConfig::from_engine_config(ec)
            } else {
                JnovelConfig::default()
            }
        }
        _ => JnovelConfig::default(),
    };

    let path = EngineState::config_path(&cfg);
    let mut warning = None;
    if path.exists() {
        let (disk_cfg, warn) = load_config_with_recovery(&path);
        warning = warn;
        cfg = disk_cfg;
    }
    (cfg, warning)
}
