use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use jnovel_core::{
    BatchChapterReq, BookDetail, BookRef, ChapterPayload, ChapterRef, CrawlHints, HttpClient,
    HttpClientConfig, HttpClientPool, NovelSource, RequestCtx, SearchHit, SearchOptions,
    SourceCapabilities, SourceError, collect_maps, pick_cover, pick_string, value_to_string_lossy,
};
use reqwest::Method;
use scraper::{Html, Selector};
use serde_json::Value;

/// Clean-room Tomato/Fanqie adapter:
/// - Book metadata & directory parsed from web HTML (`__NEXT_DATA__` / `__INITIAL_STATE__` / `ld+json` / CSS)
///   with configurable directory throttle (default 800ms).
/// - Chapter content fetched from user-configured `api_endpoints` pool with round-robin rotation
///   and dead-endpoint eviction on empty payload. Zero closed-source crate dependency.
pub struct TomatoSource {
    web_base_url: String,
    api_endpoints: Vec<String>,
    directory_interval_ms: u64,
    allow_private_network: bool,
    global_proxy: Option<String>,
    rr_index: AtomicUsize,
    dead_endpoints: Arc<Mutex<HashSet<String>>>,
    last_dir_call: Arc<tokio::sync::Mutex<Option<Instant>>>,
    http_pool: HttpClientPool,
}

impl TomatoSource {
    pub fn new(api_endpoints: Vec<String>) -> Self {
        Self::with_options(
            "https://fanqienovel.com".to_string(),
            api_endpoints,
            800,
            None,
            false,
        )
    }

    pub fn with_options(
        web_base_url: String,
        api_endpoints: Vec<String>,
        directory_interval_ms: u64,
        global_proxy: Option<String>,
        allow_private_network: bool,
    ) -> Self {
        let cleaned = api_endpoints
            .into_iter()
            .map(|e| e.trim().trim_end_matches('/').to_string())
            .filter(|e| !e.is_empty())
            .collect();
        Self {
            web_base_url: web_base_url.trim_end_matches('/').to_string(),
            api_endpoints: cleaned,
            directory_interval_ms,
            allow_private_network,
            global_proxy,
            rr_index: AtomicUsize::new(0),
            dead_endpoints: Arc::new(Mutex::new(HashSet::new())),
            last_dir_call: Arc::new(tokio::sync::Mutex::new(None)),
            http_pool: HttpClientPool::new(),
        }
    }

    fn build_client(&self, ctx: &RequestCtx) -> Result<HttpClient, SourceError> {
        self.http_pool.get_or_create(HttpClientConfig {
            timeout_ms: if ctx.timeout_ms > 0 {
                ctx.timeout_ms
            } else {
                15_000
            },
            max_retries: 3,
            retry_min_interval_ms: 400,
            retry_max_interval_ms: 2_500,
            proxy_url: ctx.proxy_url.clone().or_else(|| self.global_proxy.clone()),
            ignore_ssl: false,
            allow_private_network: self.allow_private_network || ctx.allow_private_network,
        })
    }

    async fn throttle_directory(&self) {
        if self.directory_interval_ms == 0 {
            return;
        }
        let mut guard = self.last_dir_call.lock().await;
        if let Some(prev) = *guard {
            let elapsed = prev.elapsed();
            let min_gap = Duration::from_millis(self.directory_interval_ms);
            if elapsed < min_gap {
                tokio::time::sleep(min_gap - elapsed).await;
            }
        }
        *guard = Some(Instant::now());
    }

    fn live_endpoints(&self) -> Vec<String> {
        let dead = self.dead_endpoints.lock().ok();
        let live: Vec<String> = self
            .api_endpoints
            .iter()
            .filter(|ep| dead.as_ref().is_none_or(|d| !d.contains(*ep)))
            .cloned()
            .collect();
        if live.is_empty() {
            // Allow retrying previously evicted endpoints if every endpoint failed.
            if let Ok(mut d) = self.dead_endpoints.lock() {
                d.clear();
            }
            self.api_endpoints.clone()
        } else {
            live
        }
    }

    fn mark_dead(&self, endpoint: &str) {
        if let Ok(mut dead) = self.dead_endpoints.lock() {
            dead.insert(endpoint.to_string());
        }
    }

    fn extract_embedded_json(html: &str) -> Vec<Value> {
        let doc = Html::parse_document(html);
        let mut found = Vec::new();
        for sel_str in [
            "script#__NEXT_DATA__",
            "script[type=\"application/ld+json\"]",
        ] {
            if let Ok(sel) = Selector::parse(sel_str) {
                for el in doc.select(&sel) {
                    let text = el.text().collect::<String>();
                    if let Ok(val) = serde_json::from_str::<Value>(text.trim()) {
                        found.push(val);
                    }
                }
            }
        }
        if let Some(start) = html.find("window.__INITIAL_STATE__")
            && let Some(eq_idx) = html[start..].find('=')
        {
            let tail = html[start + eq_idx + 1..].trim_start();
            if let Some(end_idx) = tail.find(";</script>").or_else(|| tail.find("</script>")) {
                let candidate = tail[..end_idx].trim().trim_end_matches(';');
                if let Ok(val) = serde_json::from_str::<Value>(candidate) {
                    found.push(val);
                }
            }
        }
        found
    }

    fn find_str_by_keys(val: &Value, keys: &[&str]) -> Option<String> {
        match val {
            Value::Object(map) => {
                for key in keys {
                    if let Some(Value::String(s)) = map.get(*key)
                        && !s.trim().is_empty()
                    {
                        return Some(s.trim().to_string());
                    }
                }
                for child in map.values() {
                    if let Some(hit) = Self::find_str_by_keys(child, keys) {
                        return Some(hit);
                    }
                }
                None
            }
            Value::Array(arr) => arr.iter().find_map(|c| Self::find_str_by_keys(c, keys)),
            _ => None,
        }
    }

    fn parse_toc_from_json(val: &Value) -> Vec<ChapterRef> {
        let mut out = Vec::new();
        if let Some(list) = val
            .pointer("/data/chapterListWithVolume")
            .and_then(Value::as_array)
        {
            for (vol_idx, vol_group) in list.iter().enumerate() {
                if let Some(items) = vol_group.as_array() {
                    for item in items {
                        if let Some(id) = item
                            .get("itemId")
                            .or_else(|| item.get("item_id"))
                            .and_then(|v| {
                                v.as_str()
                                    .map(ToString::to_string)
                                    .or_else(|| v.as_u64().map(|n| n.to_string()))
                            })
                        {
                            let title = item
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("未命名章节")
                                .to_string();
                            let volume = item
                                .get("volume_name")
                                .and_then(Value::as_str)
                                .map(ToString::to_string)
                                .or_else(|| {
                                    if list.len() > 1 {
                                        Some(format!("第{}卷", vol_idx + 1))
                                    } else {
                                        None
                                    }
                                });
                            out.push(ChapterRef {
                                id,
                                index: out.len(),
                                title,
                                volume,
                                url: None,
                            });
                        }
                    }
                }
            }
        }
        out
    }
}

#[async_trait]
impl NovelSource for TomatoSource {
    fn id(&self) -> &str {
        "tomato"
    }

    fn name(&self) -> &str {
        "番茄小说（网页目录 + 第三方接口池）"
    }

    fn kind(&self) -> &str {
        "tomato"
    }

    fn enabled(&self) -> bool {
        true
    }

    fn configured(&self) -> bool {
        !self.api_endpoints.is_empty()
    }

    fn note(&self) -> &str {
        if self.api_endpoints.is_empty() {
            "请在“书源管理”填写第三方 api_endpoints 以拉取正文"
        } else {
            "已配置第三方接口池（支持轮询与坏章二分隔离）"
        }
    }

    fn crawl_hints(&self) -> Option<CrawlHints> {
        Some(CrawlHints {
            concurrency: 2,
            batch_size: 20,
            min_interval_ms: 200,
            max_interval_ms: 500,
            deferred_retries: 2,
            deferred_retry_delay_ms: 2_000,
            ..CrawlHints::default()
        })
    }

    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities {
            search: false,
            book_detail: true,
            per_chapter: true,
            bulk_archive: false,
            covers: true,
            needs_proxy: false,
            supports_resume: true,
        }
    }

    fn matches_url(&self, url: &str) -> bool {
        url.contains("fanqienovel.com/") || url.contains("changdunovel.com/")
    }

    async fn search(
        &self,
        _query: &str,
        _opts: &SearchOptions,
        _ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError> {
        Err(SourceError::Unsupported {
            source_id: self.id().to_string(),
            operation: "search (requires external api not bundled in open-source build)"
                .to_string(),
        })
    }

    async fn fetch_book_detail(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError> {
        let client = self.build_client(ctx)?;
        let url = format!("{}/page/{}", self.web_base_url, book_ref.book_id);
        let resp = client
            .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
            .await?;

        let embedded = Self::extract_embedded_json(&resp.body);
        let doc = Html::parse_document(&resp.body);

        let title = embedded
            .iter()
            .flat_map(collect_maps)
            .find_map(|m| pick_string(m, &["bookName", "book_name", "name"]))
            .or_else(|| {
                embedded
                    .iter()
                    .find_map(|v| Self::find_str_by_keys(v, &["bookName", "book_name", "name"]))
            })
            .or_else(|| select_text(&doc, "div.info-name h1, h1"))
            .unwrap_or_else(|| format!("Book {}", book_ref.book_id));
        let author = embedded
            .iter()
            .flat_map(collect_maps)
            .find_map(|m| pick_string(m, &["authorName", "author", "author_name"]))
            .or_else(|| {
                embedded.iter().find_map(|v| {
                    Self::find_str_by_keys(v, &["authorName", "author", "author_name"])
                })
            })
            .or_else(|| select_text(&doc, "div.author-name span"))
            .unwrap_or_default();
        let intro = embedded
            .iter()
            .flat_map(collect_maps)
            .find_map(|m| pick_string(m, &["abstract", "description", "intro"]))
            .or_else(|| {
                embedded
                    .iter()
                    .find_map(|v| Self::find_str_by_keys(v, &["abstract", "description", "intro"]))
            })
            .or_else(|| select_text(&doc, "div.page-abstract-content p"))
            .unwrap_or_default();
        let cover_url = embedded
            .iter()
            .flat_map(collect_maps)
            .find_map(pick_cover)
            .or_else(|| {
                embedded.iter().find_map(|v| {
                    Self::find_str_by_keys(v, &["thumbUri", "thumbUrl", "image", "cover_url"])
                })
            });

        Ok(BookDetail {
            source_id: self.id().to_string(),
            book_id: book_ref.book_id.clone(),
            title,
            author,
            intro,
            category: None,
            status: None,
            latest_chapter: None,
            cover_url,
            word_count: None,
        })
    }

    async fn fetch_toc(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError> {
        self.throttle_directory().await;
        let client = self.build_client(ctx)?;
        let url = format!(
            "{}/api/reader/directory/detail?bookId={}",
            self.web_base_url, book_ref.book_id
        );
        let resp = match client
            .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
            .await
        {
            Ok(r) => r,
            Err(SourceError::Network(msg)) if msg.contains("HTTP 403") => {
                // Warm up cookies by visiting the book page once, then retry directory API.
                let page_url = format!("{}/page/{}", self.web_base_url, book_ref.book_id);
                let _ = client
                    .fetch_text(Method::GET, &page_url, None, &[], None, None, &[], None)
                    .await;
                self.throttle_directory().await;
                client
                    .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
                    .await?
            }
            Err(e) => return Err(e),
        };
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(format!("invalid directory JSON: {e}")))?;
        let chapters = Self::parse_toc_from_json(&val);
        if chapters.is_empty() {
            return Err(SourceError::Network(
                "directory response returned zero chapters".to_string(),
            ));
        }
        Ok(chapters)
    }

    async fn fetch_chapters_batch(
        &self,
        req: &BatchChapterReq,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterPayload>, SourceError> {
        if self.api_endpoints.is_empty() {
            return Err(SourceError::NotConfigured {
                source_id: self.id().to_string(),
                reason: "no api_endpoints configured".to_string(),
            });
        }
        let client = self.build_client(ctx)?;
        let item_ids = req
            .chapters
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>()
            .join(",");

        let endpoints = self.live_endpoints();
        let mut last_err = SourceError::Network("all api_endpoints failed".to_string());

        for attempt in 0..endpoints.len() {
            let idx = self.rr_index.fetch_add(1, Ordering::Relaxed) % endpoints.len();
            let base = &endpoints[idx];
            let url = format!(
                "{base}/reading/reader/batch_full/v?aid=1967&device_platform=android&item_ids={item_ids}"
            );
            match client
                .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
                .await
            {
                Ok(resp) => {
                    let Ok(json) = serde_json::from_str::<Value>(&resp.body) else {
                        self.mark_dead(base);
                        last_err =
                            SourceError::Network(format!("endpoint {base} returned non-JSON"));
                        continue;
                    };
                    let payloads = parse_batch_payloads(&json);
                    if payloads.is_empty() {
                        self.mark_dead(base);
                        last_err = SourceError::Network(format!(
                            "endpoint {base} returned empty payload (attempt {})",
                            attempt + 1
                        ));
                        continue;
                    }
                    return Ok(payloads);
                }
                Err(e) => {
                    self.mark_dead(base);
                    last_err = e;
                }
            }
        }

        Err(last_err)
    }
}

fn parse_batch_payloads(json: &Value) -> Vec<ChapterPayload> {
    let mut out = Vec::new();
    let Some(data) = json.get("data") else {
        return out;
    };
    if let Some(map) = data.as_object() {
        for (item_id, entry) in map {
            let content = entry
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if content.is_empty() {
                continue;
            }
            let title = entry
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            out.push(ChapterPayload {
                id: item_id.clone(),
                title,
                content_xhtml: content.to_string(),
            });
        }
    } else if let Some(arr) = data.as_array() {
        for entry in arr {
            let id = entry
                .get("item_id")
                .or_else(|| entry.get("itemId"))
                .and_then(value_to_string_lossy)
                .unwrap_or_default();
            let content = entry
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if id.is_empty() || content.is_empty() {
                continue;
            }
            let title = entry
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            out.push(ChapterPayload {
                id: id.to_string(),
                title,
                content_xhtml: content.to_string(),
            });
        }
    }
    out
}

fn select_text(doc: &Html, selector: &str) -> Option<String> {
    let sel = Selector::parse(selector).ok()?;
    let text = doc.select(&sel).next()?.text().collect::<String>();
    let t = text.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}
