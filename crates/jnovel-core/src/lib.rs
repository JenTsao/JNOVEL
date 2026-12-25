pub mod app_update;
pub mod archive;
pub mod cache;
pub mod config;
pub mod config_perms;
pub mod encoding;
pub mod error;
pub mod http;
pub mod input;
pub mod json_extract;
pub mod logging;
pub mod models;
pub mod pipeline;
pub mod scheduler;
pub mod security;
pub mod traits;
pub mod updates;

pub use app_update::{
    DEFAULT_UPDATE_REPO_NAME, DEFAULT_UPDATE_REPO_OWNER, ReleaseInfo, UpdateCheckReport,
    check_github_release_update, check_release_update_url, dismiss_release_tag,
    dismissed_release_tag, is_newer_version, parse_semver,
};
pub use archive::{
    Aes128CbcDecryptor, ArchiveLimits, extract_and_decrypt_zip, resolve_chapter_payload,
};
pub use cache::{
    BookCacheStore, CachedBookSnapshot, JournalWriter, apply_range, list_cached_books,
    load_history, now_ms, record_history, update_title_tracking_previous,
};
pub use config::{
    ExportConfig, JnovelConfig, NetworkConfig, QimaoSourceConfig, SchedulerConfig, SourcesConfig,
    TomatoSourceConfig, load_config_with_recovery, save_config_atomic,
};
pub use config_perms::{ensure_regular_file, restrict_file_permissions};
pub use encoding::{decode_html_bytes, encode_text_bytes};
pub use error::SourceError;
pub use http::{HttpClient, HttpClientConfig, HttpClientPool, TextResponse};
pub use input::{is_allowed_short_link_host, parse_smart_input};
pub use json_extract::{
    JsonMap, collect_maps, pick_cover, pick_i64, pick_string, pick_tags, pick_u64,
    value_to_string_lossy,
};
pub use logging::RollingFileLogger;
pub use models::{
    ArchiveFetchResult, BatchChapterReq, BookDetail, BookMetaRecord, BookRef, ChapterJournalEntry,
    ChapterPayload, ChapterRef, ChapterStatus, DownloadMode, DownloadRange, EngineConfig,
    EngineEvent, HistoryEntry, LibraryBookSummary, ParsedInput, SearchHit, SearchOptions,
    SourceCapabilities, SourceInfo, TaskSnapshot, TaskState,
};
pub use pipeline::{PipelineConfig, PipelineReport, run_per_chapter_pipeline};
pub use scheduler::{EventThrottle, PauseController, TaskManager};
pub use security::{
    is_private_or_reserved_ip, redact_sensitive, sanitize_zip_entry_path, validate_outbound_url,
};
pub use traits::{CrawlHints, NovelSource, PassthroughDecryptor, PayloadDecryptor, RequestCtx};
pub use updates::{UPDATE_CACHE_TTL_MS, UpdateCheckRow, scan_updates_cached};

pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn source_info(source: &dyn NovelSource) -> SourceInfo {
    SourceInfo {
        id: source.id().to_string(),
        name: source.name().to_string(),
        kind: source.kind().to_string(),
        enabled: source.enabled(),
        configured: source.configured(),
        capabilities: source.capabilities(),
        note: source.note().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_disables_private_network() {
        let cfg = EngineConfig::default();
        assert!(!cfg.allow_private_network);
        assert!(cfg.max_concurrent_tasks >= 1);
    }

    #[test]
    fn passthrough_decryptor_preserves_bytes() {
        let d = PassthroughDecryptor;
        let payload = b"hello-jnovel";
        let out = d.decrypt(payload).expect("passthrough should succeed");
        assert_eq!(out, payload);
    }
}
