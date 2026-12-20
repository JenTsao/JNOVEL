use std::sync::Arc;

use async_trait::async_trait;
use jnovel_core::{
    BookDetail, BookRef, ChapterRef, NovelSource, RequestCtx, SearchHit, SearchOptions,
    SourceCapabilities, SourceError,
};

/// Placeholder scaffold for the generic JSON rule engine (M3: boa_engine sandbox + CSS/XPath).
pub struct RuleEngineSource;

#[async_trait]
impl NovelSource for RuleEngineSource {
    fn id(&self) -> &str {
        "rule-engine"
    }

    fn name(&self) -> &str {
        "通用 JSON 规则引擎"
    }

    fn kind(&self) -> &str {
        "rule_engine"
    }

    fn enabled(&self) -> bool {
        true
    }

    fn configured(&self) -> bool {
        false
    }

    fn note(&self) -> &str {
        "M3 阶段实现：Schema v1 + scraper CSS + boa_engine 纯 Rust JS 沙箱 + 聚合搜索"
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

    fn matches_url(&self, _url: &str) -> bool {
        false
    }

    async fn search(
        &self,
        _query: &str,
        _opts: &SearchOptions,
        _ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError> {
        Err(SourceError::NotImplemented("RuleEngine search (M3)"))
    }

    async fn fetch_book_detail(
        &self,
        _book_ref: &BookRef,
        _ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError> {
        Err(SourceError::NotImplemented("RuleEngine detail (M3)"))
    }

    async fn fetch_toc(
        &self,
        _book_ref: &BookRef,
        _ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError> {
        Err(SourceError::NotImplemented("RuleEngine toc (M3)"))
    }
}

/// Placeholder scaffold for the Tomato/Fanqie adapter (M3: web metadata + api_endpoints pool).
pub struct TomatoSource {
    api_endpoints: Vec<String>,
}

impl TomatoSource {
    pub fn new(api_endpoints: Vec<String>) -> Self {
        Self { api_endpoints }
    }
}

#[async_trait]
impl NovelSource for TomatoSource {
    fn id(&self) -> &str {
        "tomato"
    }

    fn name(&self) -> &str {
        "番茄小说（可配置第三方接口池）"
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
        "M3 阶段实现：网页目录元数据 + api_endpoints 轮询与二分重试（不依赖闭源库）"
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
        url.contains("fanqienovel.com/")
    }

    async fn search(
        &self,
        _query: &str,
        _opts: &SearchOptions,
        _ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError> {
        Err(SourceError::Unsupported {
            source_id: self.id().to_string(),
            operation: "search".to_string(),
        })
    }

    async fn fetch_book_detail(
        &self,
        _book_ref: &BookRef,
        _ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError> {
        Err(SourceError::NotImplemented("Tomato detail (M3)"))
    }

    async fn fetch_toc(
        &self,
        _book_ref: &BookRef,
        _ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError> {
        Err(SourceError::NotImplemented("Tomato toc (M3)"))
    }
}

/// Clean-room skeleton for the bulk cache-ZIP pipeline (Qimao-style adapter without hardcoded keys).
pub struct QimaoSkeletonSource {
    configured: bool,
}

impl QimaoSkeletonSource {
    pub fn new(api_base_url: &str, chapter_api_base_url: &str, decrypt_key_hex: &str) -> Self {
        let configured = !api_base_url.trim().is_empty()
            && !chapter_api_base_url.trim().is_empty()
            && !decrypt_key_hex.trim().is_empty();
        Self { configured }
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
        self.configured
    }

    fn configured(&self) -> bool {
        self.configured
    }

    fn note(&self) -> &str {
        "M3 阶段实现：整书缓存 ZIP 流水线（需用户自行注入端点与参数，无硬编码私有密钥）"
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
        self.configured && (url.contains("qimao.com/shuku/") || url.contains("wtzw.com/"))
    }

    async fn search(
        &self,
        _query: &str,
        _opts: &SearchOptions,
        _ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError> {
        if !self.configured {
            return Err(SourceError::NotConfigured {
                source_id: self.id().to_string(),
                reason: "missing api_base_url / chapter_api_base_url / decrypt_key_hex".to_string(),
            });
        }
        Err(SourceError::NotImplemented("QimaoSkeleton search (M3)"))
    }

    async fn fetch_book_detail(
        &self,
        _book_ref: &BookRef,
        _ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError> {
        if !self.configured {
            return Err(SourceError::NotConfigured {
                source_id: self.id().to_string(),
                reason: "missing user-provided endpoint and key configuration".to_string(),
            });
        }
        Err(SourceError::NotImplemented("QimaoSkeleton detail (M3)"))
    }

    async fn fetch_toc(
        &self,
        _book_ref: &BookRef,
        _ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError> {
        if !self.configured {
            return Err(SourceError::NotConfigured {
                source_id: self.id().to_string(),
                reason: "missing user-provided endpoint and key configuration".to_string(),
            });
        }
        Err(SourceError::NotImplemented("QimaoSkeleton toc (M3)"))
    }
}

pub fn default_sources() -> Vec<Arc<dyn NovelSource>> {
    vec![
        Arc::new(RuleEngineSource),
        Arc::new(TomatoSource::new(Vec::new())),
        Arc::new(QimaoSkeletonSource::new("", "", "")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_contains_three_scaffolds_with_no_hardcoded_keys() {
        let sources = default_sources();
        assert_eq!(sources.len(), 3);
        let qimao = sources.iter().find(|s| s.id() == "qimao-skeleton").unwrap();
        assert!(!qimao.configured());
        assert!(!qimao.enabled());
        assert!(qimao.capabilities().bulk_archive);
    }
}
