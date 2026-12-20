use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCapabilities {
    pub search: bool,
    pub book_detail: bool,
    pub per_chapter: bool,
    pub bulk_archive: bool,
    pub covers: bool,
    pub needs_proxy: bool,
    pub supports_resume: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub configured: bool,
    pub capabilities: SourceCapabilities,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchOptions {
    pub limit: usize,
    pub page: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self { limit: 20, page: 1 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub source_id: String,
    pub book_id: String,
    pub title: String,
    pub author: String,
    pub category: Option<String>,
    pub latest_chapter: Option<String>,
    pub status: Option<String>,
    pub word_count: Option<String>,
    pub cover_url: Option<String>,
    pub url: Option<String>,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookRef {
    pub source_id: String,
    pub book_id: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookDetail {
    pub source_id: String,
    pub book_id: String,
    pub title: String,
    pub author: String,
    pub intro: String,
    pub category: Option<String>,
    pub status: Option<String>,
    pub latest_chapter: Option<String>,
    pub cover_url: Option<String>,
    pub word_count: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterRef {
    pub id: String,
    pub index: usize,
    pub title: String,
    pub volume: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchChapterReq {
    pub book: BookRef,
    pub chapters: Vec<ChapterRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterPayload {
    pub id: String,
    pub title: String,
    pub content_xhtml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveFetchResult {
    pub archive_path: String,
    pub byte_len: u64,
    pub encrypted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    #[serde(default = "default_data_dir")]
    pub data_dir: String,
    #[serde(default = "default_download_dir")]
    pub download_dir: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_max_concurrent_tasks")]
    pub max_concurrent_tasks: usize,
    #[serde(default = "default_progress_throttle_ms")]
    pub progress_throttle_ms: u64,
    #[serde(default)]
    pub proxy_url: String,
    #[serde(default)]
    pub allow_private_network: bool,
}

fn default_data_dir() -> String {
    "./data".to_string()
}

fn default_download_dir() -> String {
    "./downloads".to_string()
}

fn default_log_level() -> String {
    "info".to_string()
}

fn default_max_concurrent_tasks() -> usize {
    2
}

fn default_progress_throttle_ms() -> u64 {
    100
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            data_dir: default_data_dir(),
            download_dir: default_download_dir(),
            log_level: default_log_level(),
            max_concurrent_tasks: default_max_concurrent_tasks(),
            progress_throttle_ms: default_progress_throttle_ms(),
            proxy_url: String::new(),
            allow_private_network: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineEvent {
    TaskStarted {
        task_id: String,
        label: String,
        total_steps: u64,
    },
    TaskProgress {
        task_id: String,
        stage: String,
        current: u64,
        total: u64,
        percent: f32,
        message: String,
    },
    TaskCompleted {
        task_id: String,
        summary: String,
    },
    TaskCancelled {
        task_id: String,
        reason: String,
    },
    TaskFailed {
        task_id: String,
        error: String,
    },
    Log {
        level: String,
        target: String,
        message: String,
    },
}
