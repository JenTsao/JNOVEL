use std::collections::HashMap;
use std::path::Path;

use async_trait::async_trait;
use jnovel_core::{
    Aes128CbcDecryptor, ArchiveFetchResult, ArchiveLimits, BookDetail, BookRef, ChapterRef,
    HttpClient, HttpClientConfig, HttpClientPool, NovelSource, QimaoSourceConfig, RequestCtx,
    SearchHit, SearchOptions, SourceCapabilities, SourceError, extract_and_decrypt_zip, pick_cover,
    pick_string, pick_u64,
};
use reqwest::Method;
use serde_json::Value;

/// Clean-room bulk cache-ZIP source skeleton inspired by the 4-stage archive workflow.
/// Contains NO hardcoded private API keys, app IDs, or signing salts.
/// Users supply endpoints and optional AES-128-CBC key hex via config.
pub struct QimaoSkeletonSource {
    cfg: QimaoSourceConfig,
    global_proxy: Option<String>,
    allow_private_network: bool,
    http_pool: HttpClientPool,
}

impl QimaoSkeletonSource {
    pub fn new(api_base_url: &str, chapter_api_base_url: &str, decrypt_key_hex: &str) -> Self {
        Self::from_config(
            QimaoSourceConfig {
                enabled: !api_base_url.trim().is_empty()
                    && !chapter_api_base_url.trim().is_empty()
                    && !decrypt_key_hex.trim().is_empty(),
                api_base_url: api_base_url.to_string(),
                chapter_api_base_url: chapter_api_base_url.to_string(),
                decrypt_key_hex: decrypt_key_hex.to_string(),
                base64_encoded_payload: true,
            },
            None,
            false,
        )
    }

    pub fn from_config(
        cfg: QimaoSourceConfig,
        global_proxy: Option<String>,
        allow_private_network: bool,
    ) -> Self {
        Self {
            cfg,
            global_proxy,
            allow_private_network,
            http_pool: HttpClientPool::new(),
        }
    }

    fn ensure_configured(&self) -> Result<(), SourceError> {
        if !self.configured() {
            return Err(SourceError::NotConfigured {
                source_id: self.id().to_string(),
                reason:
                    "requires api_base_url, chapter_api_base_url, and decrypt_key_hex in config"
                        .to_string(),
            });
        }
        Ok(())
    }

    fn build_client(&self, ctx: &RequestCtx) -> Result<HttpClient, SourceError> {
        self.http_pool.get_or_create(HttpClientConfig {
            timeout_ms: if ctx.timeout_ms > 0 {
                ctx.timeout_ms
            } else {
                20_000
            },
            max_retries: 2,
            retry_min_interval_ms: 400,
            retry_max_interval_ms: 2_000,
            proxy_url: ctx.proxy_url.clone().or_else(|| self.global_proxy.clone()),
            ignore_ssl: false,
            allow_private_network: self.allow_private_network || ctx.allow_private_network,
        })
    }

    /// Downloads the configured cache ZIP bundle, validates against Zip-Slip/Zip-Bomb,
    /// decrypts each chapter file via the user-supplied AES-128-CBC key, and reports
    /// 4-stage weighted progress (`0..40` download, `40..50` extract, `50..70` decrypt).
    pub async fn download_and_decrypt_archive<F>(
        &self,
        book_ref: &BookRef,
        work_dir: &Path,
        ctx: &RequestCtx,
        mut on_progress: F,
    ) -> Result<HashMap<String, String>, SourceError>
    where
        F: FnMut(&str, u64, u64, f32),
    {
        self.ensure_configured()?;
        let client = self.build_client(ctx)?;
        let api_base = self.cfg.api_base_url.trim_end_matches('/');
        let meta_url = format!("{api_base}/api/v1/book/download?id={}", book_ref.book_id);
        let resp = client
            .fetch_text(Method::GET, &meta_url, None, &[], None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(format!("invalid download JSON: {e}")))?;
        let zip_url = val
            .pointer("/data/url")
            .or_else(|| val.get("url"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                SourceError::Network("download response missing archive url".to_string())
            })?;

        on_progress("download", 0, 1, 5.0);
        let zip_bytes = client.fetch_bytes(zip_url, 256 * 1024 * 1024, None).await?;
        on_progress("download", 1, 1, 40.0);

        let decryptor = Aes128CbcDecryptor::from_hex_key(
            &self.cfg.decrypt_key_hex,
            self.cfg.base64_encoded_payload,
        )?;
        let extract_dir = work_dir.join("archive_extract");
        extract_and_decrypt_zip(
            &zip_bytes,
            &extract_dir,
            &ArchiveLimits::default(),
            &decryptor,
            on_progress,
        )
    }
}

#[async_trait]
impl NovelSource for QimaoSkeletonSource {
    fn id(&self) -> &str {
        "qimao-skeleton"
    }

    fn name(&self) -> &str {
        "七猫缓存包适配器（骨架）"
    }

    fn kind(&self) -> &str {
        "bulk_archive"
    }

    fn enabled(&self) -> bool {
        self.cfg.enabled && self.configured()
    }

    fn configured(&self) -> bool {
        !self.cfg.api_base_url.trim().is_empty()
            && !self.cfg.chapter_api_base_url.trim().is_empty()
            && !self.cfg.decrypt_key_hex.trim().is_empty()
    }

    fn note(&self) -> &str {
        "整书缓存 ZIP 流水线（需用户自行填写端点与解密密钥，零硬编码私有协议）"
    }

    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities {
            search: true,
            book_detail: true,
            per_chapter: false,
            bulk_archive: true,
            covers: true,
            needs_proxy: false,
            supports_resume: false,
        }
    }

    fn matches_url(&self, url: &str) -> bool {
        self.enabled() && (url.contains("qimao.com/shuku/") || url.contains("wtzw.com/"))
    }

    async fn search(
        &self,
        query: &str,
        _opts: &SearchOptions,
        ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError> {
        self.ensure_configured()?;
        let client = self.build_client(ctx)?;
        let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        let url = format!(
            "{}/search/v1/words?wd={encoded}&page=1",
            self.cfg.api_base_url.trim_end_matches('/')
        );
        let resp = client
            .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        let mut hits = Vec::new();
        if let Some(arr) = val
            .pointer("/data/books")
            .or_else(|| val.get("books"))
            .and_then(Value::as_array)
        {
            for item in arr {
                let Some(map) = item.as_object() else {
                    continue;
                };
                let id = pick_string(map, &["id", "book_id"]).unwrap_or_default();
                let title = strip_highlight_tags(&pick_string(map, &["title"]).unwrap_or_default());
                if id.is_empty() || title.is_empty() {
                    continue;
                }
                hits.push(SearchHit {
                    source_id: self.id().to_string(),
                    book_id: id,
                    title,
                    author: strip_highlight_tags(
                        &pick_string(map, &["author"]).unwrap_or_default(),
                    ),
                    category: None,
                    latest_chapter: None,
                    status: None,
                    word_count: pick_string(map, &["words_num", "word_count"]),
                    cover_url: pick_cover(map),
                    url: None,
                    score: 0.0,
                });
            }
        }
        Ok(hits)
    }

    async fn fetch_book_detail(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError> {
        self.ensure_configured()?;
        let client = self.build_client(ctx)?;
        let url = format!(
            "{}/api/v4/book/detail?id={}",
            self.cfg.api_base_url.trim_end_matches('/'),
            book_ref.book_id
        );
        let resp = client
            .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        let data = val.get("data").unwrap_or(&val);
        Ok(BookDetail {
            source_id: self.id().to_string(),
            book_id: book_ref.book_id.clone(),
            title: data
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            author: data
                .get("author")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            intro: data
                .get("intro")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            category: None,
            status: None,
            latest_chapter: None,
            cover_url: data
                .get("image_link")
                .and_then(Value::as_str)
                .map(ToString::to_string),
            word_count: None,
        })
    }

    async fn fetch_toc(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError> {
        self.ensure_configured()?;
        let client = self.build_client(ctx)?;
        let url = format!(
            "{}/api/v1/chapter/chapter-list?id={}",
            self.cfg.chapter_api_base_url.trim_end_matches('/'),
            book_ref.book_id
        );
        let resp = client
            .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        let mut sortable: Vec<(u64, usize, ChapterRef)> = Vec::new();
        if let Some(arr) = val
            .pointer("/data/chapter_lists")
            .or_else(|| val.get("chapters"))
            .and_then(Value::as_array)
        {
            for (idx, item) in arr.iter().enumerate() {
                let Some(map) = item.as_object() else {
                    continue;
                };
                let id = pick_string(map, &["id", "chapter_id"]).unwrap_or_default();
                let title = pick_string(map, &["title"]).unwrap_or_default();
                if id.is_empty() || title.is_empty() {
                    continue;
                }
                let sort_order = pick_u64(map, &["chapter_sort", "sort"]).unwrap_or(idx as u64);
                sortable.push((
                    sort_order,
                    idx,
                    ChapterRef {
                        id,
                        index: idx,
                        title,
                        volume: None,
                        url: None,
                    },
                ));
            }
        }
        sortable.sort_by_key(|(sort_order, idx, _)| (*sort_order, *idx));
        let out: Vec<ChapterRef> = sortable
            .into_iter()
            .enumerate()
            .map(|(i, (_, _, mut ch))| {
                ch.index = i;
                ch
            })
            .collect();
        Ok(out)
    }

    async fn fetch_archive_stream(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<ArchiveFetchResult, SourceError> {
        self.ensure_configured()?;
        let client = self.build_client(ctx)?;
        let url = format!(
            "{}/api/v1/book/download?id={}",
            self.cfg.api_base_url.trim_end_matches('/'),
            book_ref.book_id
        );
        let resp = client
            .fetch_text(Method::GET, &url, None, &[], None, None, &[], None)
            .await?;
        let val: Value = serde_json::from_str(&resp.body)
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        let zip_url = val
            .pointer("/data/url")
            .or_else(|| val.get("url"))
            .and_then(Value::as_str)
            .ok_or_else(|| SourceError::Network("download response missing url".to_string()))?;
        let bytes = client.fetch_bytes(zip_url, 256 * 1024 * 1024, None).await?;
        let tmp_dir = std::env::temp_dir().join("jnovel_archives");
        std::fs::create_dir_all(&tmp_dir)?;
        let out_path = tmp_dir.join(format!("{}.zip", book_ref.book_id));
        std::fs::write(&out_path, &bytes)?;
        Ok(ArchiveFetchResult {
            archive_path: out_path.to_string_lossy().into_owned(),
            byte_len: bytes.len() as u64,
            encrypted: true,
        })
    }
}

fn strip_highlight_tags(s: &str) -> String {
    if !s.contains('<') {
        return s.trim().to_string();
    }
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]+>").unwrap());
    RE.replace_all(s, "").trim().to_string()
}
