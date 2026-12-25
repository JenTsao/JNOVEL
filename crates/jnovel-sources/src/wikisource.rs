use std::collections::HashSet;

use async_trait::async_trait;
use jnovel_core::{
    BatchChapterReq, BookDetail, BookRef, ChapterPayload, ChapterRef, CrawlHints, HttpClient,
    HttpClientConfig, HttpClientPool, NovelSource, RequestCtx, SearchHit, SearchOptions,
    SourceCapabilities, SourceError,
};
use reqwest::Method;
use serde_json::Value;

const WIKISOURCE_API_UA: &str = "Jnovel/0.1.0 (https://github.com/JenTsao/JNOVEL)";
const MAX_TOC_PAGES: usize = 500;

/// Built-in zero-config source backed by Chinese Wikisource's public MediaWiki API.
/// Provides legal, public-domain classics with full search, TOC, and chapter download
/// out of the box (no API keys, no anti-bot bypass, Apache-2.0 compatible).
pub struct WikisourceSource {
    enabled: bool,
    base_url: String,
    global_proxy: Option<String>,
    allow_private_network: bool,
    http_pool: HttpClientPool,
}

impl WikisourceSource {
    pub fn new(enabled: bool, global_proxy: Option<String>, allow_private_network: bool) -> Self {
        Self::with_base_url(
            enabled,
            "https://zh.wikisource.org".to_string(),
            global_proxy,
            allow_private_network,
        )
    }

    pub fn with_base_url(
        enabled: bool,
        base_url: String,
        global_proxy: Option<String>,
        allow_private_network: bool,
    ) -> Self {
        Self {
            enabled,
            base_url: base_url.trim_end_matches('/').to_string(),
            global_proxy,
            allow_private_network,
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
            max_retries: 2,
            retry_min_interval_ms: 400,
            retry_max_interval_ms: 2_000,
            proxy_url: ctx.proxy_url.clone().or_else(|| self.global_proxy.clone()),
            ignore_ssl: false,
            allow_private_network: self.allow_private_network || ctx.allow_private_network,
        })
    }

    fn api_headers() -> Vec<(String, String)> {
        vec![
            ("User-Agent".to_string(), WIKISOURCE_API_UA.to_string()),
            ("Accept".to_string(), "application/json".to_string()),
        ]
    }

    fn encode(s: &str) -> String {
        url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
    }

    fn wiki_url(&self, title: &str) -> String {
        format!("{}/wiki/{}", self.base_url, Self::encode(title))
    }

    fn is_noise_title(title: &str) -> bool {
        title.contains('/')
            || title.contains("(消歧義)")
            || title.contains("(消歧义)")
            || title.contains("判决书")
            || title.contains("裁定书")
            || title.contains("通知")
    }

    fn plain_text_to_xhtml(text: &str) -> String {
        let mut out = String::new();
        for para in text.lines() {
            let t = para.trim();
            if t.is_empty() {
                continue;
            }
            out.push_str("<p>");
            for ch in t.chars() {
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '"' => out.push_str("&quot;"),
                    _ => out.push(ch),
                }
            }
            out.push_str("</p>\n");
        }
        out
    }

    fn strip_html_snippet(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut in_tag = false;
        for ch in s.chars() {
            match ch {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => out.push(ch),
                _ => {}
            }
        }
        out.trim().to_string()
    }
}

#[async_trait]
impl NovelSource for WikisourceSource {
    fn id(&self) -> &str {
        "wikisource"
    }

    fn name(&self) -> &str {
        "维基文库（公版名著 · 开箱可下）"
    }

    fn kind(&self) -> &str {
        "wikisource"
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn configured(&self) -> bool {
        true
    }

    fn note(&self) -> &str {
        "免配置公版书源：支持搜索、目录与完整 EPUB/TXT 导出（如西游记、三国演义、红楼梦、水浒传）"
    }

    fn crawl_hints(&self) -> Option<CrawlHints> {
        Some(CrawlHints {
            concurrency: 2,
            batch_size: 1,
            min_interval_ms: 250,
            max_interval_ms: 500,
            deferred_retries: 1,
            deferred_retry_delay_ms: 1_500,
            ..CrawlHints::default()
        })
    }

    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities {
            search: true,
            book_detail: true,
            per_chapter: true,
            bulk_archive: false,
            covers: false,
            needs_proxy: false,
            supports_resume: true,
        }
    }

    fn matches_url(&self, url: &str) -> bool {
        url.contains("zh.wikisource.org/wiki/")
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
        let limit = opts.limit.clamp(1, 20);
        let url = format!(
            "{}/w/api.php?action=query&list=search&srnamespace=0&srlimit={limit}&format=json&srsearch={}",
            self.base_url,
            Self::encode(trimmed)
        );
        let headers = Self::api_headers();
        let resp = client
            .fetch_text(Method::GET, &url, None, &headers, None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(format!("invalid wikisource JSON: {e}")))?;

        let Some(arr) = val.pointer("/query/search").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };

        let mut hits = Vec::new();
        for (idx, item) in arr.iter().enumerate() {
            let Some(title) = item.get("title").and_then(Value::as_str) else {
                continue;
            };
            if Self::is_noise_title(title) {
                continue;
            }
            // Preserve Wikisource's own server ranking so Simplified queries matching
            // Traditional titles (e.g. "西游记" -> "西遊記") survive noise filtering.
            let server_score = (0.90 - (idx as f32) * 0.08).max(0.25);
            hits.push(SearchHit {
                source_id: self.id().to_string(),
                book_id: title.to_string(),
                title: title.to_string(),
                author: "公版文献 / 维基文库".to_string(),
                category: Some("公版书".to_string()),
                latest_chapter: item
                    .get("snippet")
                    .and_then(Value::as_str)
                    .map(Self::strip_html_snippet)
                    .filter(|s| !s.is_empty()),
                status: Some("公版完结".to_string()),
                word_count: item
                    .get("wordcount")
                    .and_then(Value::as_u64)
                    .map(|n| n.to_string()),
                cover_url: None,
                url: Some(self.wiki_url(title)),
                score: server_score,
            });
        }
        Ok(hits)
    }

    async fn fetch_book_detail(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError> {
        let client = self.build_client(ctx)?;
        let title = book_ref.book_id.trim();
        let url = format!(
            "{}/w/api.php?action=query&prop=extracts&exintro=1&explaintext=1&redirects=1&format=json&titles={}",
            self.base_url,
            Self::encode(title)
        );
        let headers = Self::api_headers();
        let resp = client
            .fetch_text(Method::GET, &url, None, &headers, None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(format!("invalid wikisource detail: {e}")))?;

        let mut page_title = title.to_string();
        let mut intro = String::new();
        if let Some(pages) = val.pointer("/query/pages").and_then(Value::as_object)
            && let Some((_, page)) = pages.iter().next()
        {
            if let Some(t) = page.get("title").and_then(Value::as_str) {
                page_title = t.to_string();
            }
            if let Some(ext) = page.get("extract").and_then(Value::as_str) {
                intro = ext.chars().take(600).collect();
            }
        }

        Ok(BookDetail {
            source_id: self.id().to_string(),
            book_id: page_title.clone(),
            title: page_title,
            author: "公版文献 / 维基文库".to_string(),
            intro,
            category: Some("公版书".to_string()),
            status: Some("公版完结".to_string()),
            latest_chapter: None,
            cover_url: None,
            word_count: None,
        })
    }

    async fn fetch_toc(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError> {
        let client = self.build_client(ctx)?;
        let root_title = book_ref.book_id.trim();
        let prefix = format!("{root_title}/");
        let headers = Self::api_headers();

        let mut titles = Vec::new();
        let mut seen = HashSet::new();
        let mut psoffset: Option<u64> = None;

        while titles.len() < MAX_TOC_PAGES {
            let mut url = format!(
                "{}/w/api.php?action=query&list=prefixsearch&psnamespace=0&pslimit=100&format=json&pssearch={}",
                self.base_url,
                Self::encode(&prefix)
            );
            if let Some(off) = psoffset {
                url.push_str(&format!("&psoffset={off}"));
            }
            let resp = client
                .fetch_text(Method::GET, &url, None, &headers, None, None, &[], None)
                .await?;
            let val: Value = serde_json::from_str(&resp.body)
                .map_err(|e| SourceError::Serialization(format!("invalid wikisource toc: {e}")))?;

            let Some(arr) = val.pointer("/query/prefixsearch").and_then(Value::as_array) else {
                break;
            };
            if arr.is_empty() {
                break;
            }
            for item in arr {
                let Some(t) = item.get("title").and_then(Value::as_str) else {
                    continue;
                };
                if seen.insert(t.to_string()) {
                    titles.push(t.to_string());
                }
            }
            psoffset = val.pointer("/continue/psoffset").and_then(Value::as_u64);
            if psoffset.is_none() {
                break;
            }
        }

        if titles.is_empty() {
            return Ok(vec![ChapterRef {
                id: root_title.to_string(),
                index: 0,
                title: root_title.to_string(),
                volume: None,
                url: Some(self.wiki_url(root_title)),
            }]);
        }

        titles.sort();
        Ok(titles
            .into_iter()
            .enumerate()
            .map(|(idx, full_title)| {
                let display = full_title
                    .strip_prefix(&prefix)
                    .unwrap_or(&full_title)
                    .to_string();
                ChapterRef {
                    id: full_title.clone(),
                    index: idx,
                    title: display,
                    volume: None,
                    url: Some(self.wiki_url(&full_title)),
                }
            })
            .collect())
    }

    async fn fetch_chapters_batch(
        &self,
        req: &BatchChapterReq,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterPayload>, SourceError> {
        let client = self.build_client(ctx)?;
        let headers = Self::api_headers();
        let mut payloads = Vec::with_capacity(req.chapters.len());

        for ch in &req.chapters {
            let url = format!(
                "{}/w/api.php?action=query&prop=extracts&explaintext=1&redirects=1&format=json&titles={}",
                self.base_url,
                Self::encode(&ch.id)
            );
            let resp = client
                .fetch_text(Method::GET, &url, None, &headers, None, None, &[], None)
                .await?;
            let val: Value = serde_json::from_str(&resp.body).map_err(|e| {
                SourceError::Serialization(format!("invalid wikisource chapter: {e}"))
            })?;
            let extract = val
                .pointer("/query/pages")
                .and_then(Value::as_object)
                .and_then(|pages| pages.values().next())
                .and_then(|p| p.get("extract"))
                .and_then(Value::as_str)
                .unwrap_or_default();

            let xhtml = Self::plain_text_to_xhtml(extract);
            if xhtml.trim().is_empty() {
                return Err(SourceError::Network(format!(
                    "wikisource chapter '{}' returned empty content",
                    ch.title
                )));
            }
            payloads.push(ChapterPayload {
                id: ch.id.clone(),
                title: ch.title.clone(),
                content_xhtml: xhtml,
            });
        }

        Ok(payloads)
    }
}
