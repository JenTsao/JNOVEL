use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

use jnovel_core::SourceError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CookieSpec {
    Raw(String),
    Map(HashMap<String, String>),
}

impl Default for CookieSpec {
    fn default() -> Self {
        Self::Map(HashMap::new())
    }
}

impl CookieSpec {
    pub fn to_header_value(&self) -> Option<String> {
        match self {
            Self::Raw(s) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            Self::Map(map) => {
                if map.is_empty() {
                    return None;
                }
                let joined = map
                    .iter()
                    .filter(|(k, _)| !k.trim().is_empty())
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("; ");
                if joined.is_empty() {
                    None
                } else {
                    Some(joined)
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchRule {
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_get")]
    pub method: String,
    #[serde(default)]
    pub data: String,
    #[serde(default)]
    pub cookies: CookieSpec,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub book_name: String,
    #[serde(default)]
    pub book_url: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub latest_chapter: String,
    #[serde(default)]
    pub last_update_time: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub word_count: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub next_page: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookRule {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub book_name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub intro: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub latest_chapter: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TocRule {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub list: String,
    #[serde(default)]
    pub item: String,
    #[serde(default)]
    pub is_desc: bool,
    #[serde(default)]
    pub next_page: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterRule {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default = "default_true")]
    pub paragraph_tag_closed: bool,
    #[serde(default = "default_br")]
    pub paragraph_tag: String,
    #[serde(default)]
    pub filter_text: String,
    #[serde(default)]
    pub filter_tags: String,
    #[serde(default)]
    pub next_page: String,
    #[serde(default)]
    pub next_page_in_js: String,
    #[serde(default)]
    pub next_chapter_link: String,
    #[serde(default)]
    pub rate_limit_markers: Vec<String>,
}

impl Default for ChapterRule {
    fn default() -> Self {
        Self {
            title: String::new(),
            content: String::new(),
            paragraph_tag_closed: true,
            paragraph_tag: default_br(),
            filter_text: String::new(),
            filter_tags: String::new(),
            next_page: String::new(),
            next_page_in_js: String::new(),
            next_chapter_link: String::new(),
            rate_limit_markers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrawlRule {
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_min_interval_ms")]
    pub min_interval_ms: u64,
    #[serde(default = "default_max_interval_ms")]
    pub max_interval_ms: u64,
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    #[serde(default = "default_retry_min_ms")]
    pub retry_min_interval_ms: u64,
    #[serde(default = "default_retry_max_ms")]
    pub retry_max_interval_ms: u64,
}

impl Default for CrawlRule {
    fn default() -> Self {
        Self {
            concurrency: default_concurrency(),
            timeout_ms: default_timeout_ms(),
            min_interval_ms: default_min_interval_ms(),
            max_interval_ms: default_max_interval_ms(),
            max_attempts: default_max_attempts(),
            retry_min_interval_ms: default_retry_min_ms(),
            retry_max_interval_ms: default_retry_max_ms(),
        }
    }
}

/// Jnovel generic book source rule schema v1.
/// All timing fields are strictly in milliseconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleDefinition {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_auto")]
    pub encoding: String,
    #[serde(default)]
    pub need_proxy: bool,
    #[serde(default)]
    pub ignore_ssl: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub search: SearchRule,
    #[serde(default)]
    pub book: BookRule,
    #[serde(default)]
    pub toc: TocRule,
    #[serde(default)]
    pub chapter: ChapterRule,
    #[serde(default)]
    pub crawl: CrawlRule,
}

impl RuleDefinition {
    pub fn normalized_language(&self) -> String {
        self.language.trim().replace('_', "-").to_ascii_lowercase()
    }

    pub fn explicit_encoding(&self) -> Option<&str> {
        let e = self.encoding.trim();
        if e.is_empty() || e.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(e)
        }
    }

    pub fn filter_tag_list(&self) -> Vec<String> {
        self.chapter
            .filter_tags
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect()
    }
}

pub fn validate_rule(rule: &RuleDefinition) -> Vec<String> {
    let mut errors = Vec::new();
    if rule.id.trim().is_empty() {
        errors.push("id must not be empty".to_string());
    } else if !rule
        .id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        errors.push("id may only contain ASCII letters, digits, '-', '_', '.'".to_string());
    }
    if rule.name.trim().is_empty() {
        errors.push("name must not be empty".to_string());
    }
    match Url::parse(&rule.url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => {}
        _ => errors.push("url must be a valid http:// or https:// URL".to_string()),
    }
    if !rule.search.disabled && !rule.search.url.trim().is_empty() {
        let m = rule.search.method.trim().to_ascii_lowercase();
        if m != "get" && m != "post" {
            errors.push("search.method must be 'get' or 'post'".to_string());
        }
        if rule.search.result.trim().is_empty() {
            errors.push("search.result selector is required when search is enabled".to_string());
        }
        if rule.search.book_name.trim().is_empty() {
            errors.push("search.book_name selector is required when search is enabled".to_string());
        }
    }
    if rule.toc.item.trim().is_empty() {
        errors.push("toc.item selector is required".to_string());
    }
    if rule.chapter.content.trim().is_empty() {
        errors.push("chapter.content selector is required".to_string());
    }
    if rule.crawl.concurrency == 0 || rule.crawl.concurrency > 64 {
        errors.push("crawl.concurrency must be within 1..=64".to_string());
    }
    if rule.crawl.max_interval_ms < rule.crawl.min_interval_ms {
        errors.push("crawl.max_interval_ms must be >= crawl.min_interval_ms".to_string());
    }
    if !rule.chapter.filter_text.trim().is_empty()
        && regex::Regex::new(&rule.chapter.filter_text).is_err()
    {
        errors.push("chapter.filter_text is not a valid regular expression".to_string());
    }
    if !rule.book.url.trim().is_empty() && regex::Regex::new(&rule.book.url).is_err() {
        errors.push("book.url is not a valid regular expression".to_string());
    }
    errors
}

/// Parses either a single `RuleDefinition` object or a JSON array of rules.
pub fn parse_rules_json(raw: &str) -> Result<Vec<RuleDefinition>, SourceError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<RuleDefinition>>(trimmed)
            .map_err(|e| SourceError::Config(format!("invalid rule array JSON: {e}")))
    } else {
        serde_json::from_str::<RuleDefinition>(trimmed)
            .map(|r| vec![r])
            .map_err(|e| SourceError::Config(format!("invalid rule JSON: {e}")))
    }
}

/// Loads rules from multiple files or directories (recursively finding `*.json`).
/// Returns `(loaded_rules, warnings)`.
pub fn load_rules_from_paths(
    paths: &[String],
    disabled_ids: &[String],
) -> (Vec<RuleDefinition>, Vec<String>) {
    let disabled: HashSet<&str> = disabled_ids.iter().map(String::as_str).collect();
    let mut rules = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut warnings = Vec::new();

    for p in paths {
        let path = Path::new(p);
        if !path.exists() {
            continue;
        }
        let mut files = Vec::new();
        collect_json_files(path, &mut files);
        files.sort();
        for file in files {
            let Ok(content) = fs::read_to_string(&file) else {
                warnings.push(format!("failed to read rule file {}", file.display()));
                continue;
            };
            match parse_rules_json(&content) {
                Ok(parsed) => {
                    for mut rule in parsed {
                        if rule.id == "example-site" && !rule.enabled {
                            // Keep template skipped from active source conflicts while still loadable via validator.
                            continue;
                        }
                        if disabled.contains(rule.id.as_str()) {
                            rule.enabled = false;
                        }
                        let errs = validate_rule(&rule);
                        if !errs.is_empty() {
                            warnings.push(format!(
                                "invalid rule '{}' in {}: {}",
                                rule.id,
                                file.display(),
                                errs.join("; ")
                            ));
                            continue;
                        }
                        if seen_ids.insert(rule.id.clone()) {
                            rules.push(rule);
                        } else {
                            warnings.push(format!(
                                "duplicate rule id '{}' skipped in {}",
                                rule.id,
                                file.display()
                            ));
                        }
                    }
                }
                Err(e) => warnings.push(format!("{}: {e}", file.display())),
            }
        }
    }

    (rules, warnings)
}

fn collect_json_files(path: &Path, out: &mut Vec<std::path::PathBuf>) {
    if path.is_file() {
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            out.push(path.to_path_buf());
        }
        return;
    }
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            collect_json_files(&entry.path(), out);
        }
    }
}

fn default_get() -> String {
    "get".to_string()
}
fn default_true() -> bool {
    true
}
fn default_br() -> String {
    "<br>+".to_string()
}
fn default_concurrency() -> usize {
    4
}
fn default_timeout_ms() -> u64 {
    15_000
}
fn default_min_interval_ms() -> u64 {
    300
}
fn default_max_interval_ms() -> u64 {
    800
}
fn default_max_attempts() -> u32 {
    3
}
fn default_retry_min_ms() -> u64 {
    1_500
}
fn default_retry_max_ms() -> u64 {
    4_000
}
fn default_lang() -> String {
    "zh-CN".to_string()
}
fn default_auto() -> String {
    "auto".to_string()
}
