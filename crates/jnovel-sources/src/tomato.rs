use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use jnovel_core::{
    BatchChapterReq, BookDetail, BookRef, ChapterPayload, ChapterRef, CrawlHints, HttpClient,
    HttpClientConfig, HttpClientPool, NovelSource, RequestCtx, SearchHit, SearchOptions,
    SourceCapabilities, SourceError, collect_maps, pick_cover, pick_string, value_to_string_lossy,
};
use reqwest::Method;
use scraper::{Html, Selector};
use serde_json::Value;

const MAX_SEARCH_HYDRATE: usize = 10;

/// Clean-room Tomato/Fanqie adapter:
/// - Search via Fanqie public web search API; hydrates PUA font-obfuscated titles/authors
///   from `/page/{book_id}` so search works out of the box with clean UTF-8 metadata.
/// - Book metadata & directory parsed from web HTML (`__NEXT_DATA__` / `__INITIAL_STATE__` / `ld+json` / CSS)
///   with configurable directory throttle (default 800ms).
/// - Chapter content fetched from user-configured `api_endpoints` pool with round-robin rotation
///   and dead-endpoint eviction on empty payload. Zero closed-source crate dependency.
pub struct TomatoSource {
    enabled: bool,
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
        Self::with_enabled(
            true,
            web_base_url,
            api_endpoints,
            directory_interval_ms,
            global_proxy,
            allow_private_network,
        )
    }

    pub fn with_enabled(
        enabled: bool,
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
            enabled,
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
        if let Some(start) = html.find("window.__INITIAL_STATE__")
            && let Some(eq_idx) = html[start..].find('=')
        {
            let tail = html[start + eq_idx + 1..].trim_start();
            if let Some(candidate) = extract_balanced_json_object(tail)
                && let Ok(val) = serde_json::from_str::<Value>(candidate)
            {
                found.push(val);
            }
        }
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
        "番茄小说（网页搜索/目录 + 接口池）"
    }

    fn kind(&self) -> &str {
        "tomato"
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn configured(&self) -> bool {
        true
    }

    fn note(&self) -> &str {
        if self.api_endpoints.is_empty() {
            "开箱即用：支持搜索 / 详情 / 目录预览（正文下载需在下方填写第三方 api_endpoints）"
        } else {
            "已配置第三方接口池（支持搜索、目录与坏章二分隔离下载）"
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
            search: true,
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
        query: &str,
        opts: &SearchOptions,
        ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let client = self.build_client(ctx)?;
        let page_count = opts.limit.clamp(1, 20);
        let page_index = opts.page.saturating_sub(1);
        let encoded: String = url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect();
        let url = format!(
            "{}/api/author/search/search_book/v0?filter=127,127,127,127&page_count={page_count}&page_index={page_index}&query_type=0&query_word={encoded}",
            self.web_base_url
        );
        let referer = format!("{}/", self.web_base_url);
        let headers = vec![
            (
                "Accept".to_string(),
                "application/json, text/plain, */*".to_string(),
            ),
            ("Referer".to_string(), referer),
        ];
        let resp = client
            .fetch_text(Method::GET, &url, None, &headers, None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(format!("invalid fanqie search JSON: {e}")))?;

        let Some(arr) = val
            .pointer("/data/search_book_data_list")
            .and_then(Value::as_array)
        else {
            return Ok(Vec::new());
        };

        let mut hits: Vec<SearchHit> = arr
            .iter()
            .take(page_count)
            .filter_map(|item| {
                let map = item.as_object()?;
                let book_id = pick_string(map, &["book_id", "bookId"])?;
                let title = pick_string(map, &["book_name", "bookName"]).unwrap_or_default();
                let author = pick_string(map, &["author", "author_name"]).unwrap_or_default();
                let status = map
                    .get("creation_status")
                    .and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    })
                    .map(|code| {
                        if code == 0 {
                            "已完结".to_string()
                        } else {
                            "连载中".to_string()
                        }
                    });
                let word_count = map.get("word_count").and_then(value_to_string_lossy);
                let book_url = format!("{}/page/{book_id}", self.web_base_url);
                Some(SearchHit {
                    source_id: self.id().to_string(),
                    book_id,
                    title,
                    author,
                    category: pick_string(map, &["category"]),
                    latest_chapter: pick_string(map, &["last_chapter_title"]),
                    status,
                    word_count,
                    cover_url: pick_cover(map),
                    url: Some(book_url),
                    score: 0.0,
                })
            })
            .collect();

        // Hydrate PUA font-obfuscated metadata from clean UTF-8 book detail pages (bounded).
        let hydrate_indices: Vec<usize> = hits
            .iter()
            .enumerate()
            .filter(|(_, h)| contains_pua(&h.title) || contains_pua(&h.author))
            .take(MAX_SEARCH_HYDRATE)
            .map(|(idx, _)| idx)
            .collect();

        if !hydrate_indices.is_empty() {
            let hydrated: Vec<(usize, Result<BookDetail, SourceError>)> =
                stream::iter(hydrate_indices.into_iter().map(|idx| {
                    let book_ref = BookRef {
                        source_id: self.id().to_string(),
                        book_id: hits[idx].book_id.clone(),
                        url: hits[idx].url.clone(),
                    };
                    async move { (idx, self.fetch_book_detail(&book_ref, ctx).await) }
                }))
                .buffer_unordered(4)
                .collect()
                .await;

            for (idx, res) in hydrated {
                if let Ok(detail) = res {
                    if !detail.title.is_empty()
                        && !contains_pua(&detail.title)
                        && !detail.title.starts_with("Book ")
                    {
                        hits[idx].title = detail.title;
                    }
                    if !detail.author.is_empty() && !contains_pua(&detail.author) {
                        hits[idx].author = detail.author;
                    }
                    if hits[idx].cover_url.is_none() {
                        hits[idx].cover_url = detail.cover_url;
                    }
                }
            }
        }

        // Drop entries whose titles remained unreadable PUA glyphs after hydration attempts.
        hits.retain(|h| !h.title.is_empty() && !contains_pua(&h.title));
        Ok(hits)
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
            .find_map(|m| pick_string(m, &["bookName", "book_name"]))
            .or_else(|| {
                embedded
                    .iter()
                    .find_map(|v| Self::find_str_by_keys(v, &["bookName", "book_name"]))
            })
            .or_else(|| select_text(&doc, "div.info-name h1, h1"))
            .or_else(|| {
                embedded
                    .iter()
                    .find_map(|v| Self::find_str_by_keys(v, &["headline"]))
                    .and_then(|s| s.split("完整版").next().map(|t| t.trim().to_string()))
                    .filter(|s| !s.is_empty())
            })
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
            .or_else(|| embedded.iter().find_map(extract_ld_json_author))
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
                reason: "番茄网页端支持直接搜索、详情与目录预览；正文下载请在“书源规则”页面填写第三方 api_endpoints"
                    .to_string(),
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

fn extract_balanced_json_object(input: &str) -> Option<&str> {
    let start = input.find('{')?;
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (offset, ch) in input[start..].char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(&input[start..=start + offset]);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_ld_json_author(val: &Value) -> Option<String> {
    let author = val.get("author")?;
    if let Some(arr) = author.as_array() {
        return arr.iter().find_map(|entry| {
            entry
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        });
    }
    author
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn contains_pua(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{E000}'..='\u{F8FF}'))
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
