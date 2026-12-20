use async_trait::async_trait;

use crate::error::SourceError;
use crate::models::{
    ArchiveFetchResult, BatchChapterReq, BookDetail, BookRef, ChapterPayload, ChapterRef,
    SearchHit, SearchOptions, SourceCapabilities,
};

#[derive(Debug, Clone, Default)]
pub struct RequestCtx {
    pub timeout_ms: u64,
    pub proxy_url: Option<String>,
    pub allow_private_network: bool,
}

/// Unified novel source abstraction supporting both per-chapter fetching
/// (Tomato / rule-based websites) and bulk cache-ZIP pipelines.
#[async_trait]
pub trait NovelSource: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn kind(&self) -> &str;
    fn enabled(&self) -> bool;
    fn configured(&self) -> bool;
    fn note(&self) -> &str {
        ""
    }
    fn capabilities(&self) -> SourceCapabilities;
    fn matches_url(&self, url: &str) -> bool;

    async fn search(
        &self,
        query: &str,
        opts: &SearchOptions,
        ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError>;

    async fn fetch_book_detail(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError>;

    async fn fetch_toc(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError>;

    async fn fetch_chapters_batch(
        &self,
        _req: &BatchChapterReq,
        _ctx: &RequestCtx,
    ) -> Result<Vec<ChapterPayload>, SourceError> {
        Err(SourceError::Unsupported {
            source_id: self.id().to_string(),
            operation: "fetch_chapters_batch".to_string(),
        })
    }

    async fn fetch_archive_stream(
        &self,
        _book_ref: &BookRef,
        _ctx: &RequestCtx,
    ) -> Result<ArchiveFetchResult, SourceError> {
        Err(SourceError::Unsupported {
            source_id: self.id().to_string(),
            operation: "fetch_archive_stream".to_string(),
        })
    }
}

/// Pluggable decryptor for bulk archive cache pipelines.
pub trait PayloadDecryptor: Send + Sync {
    fn decrypt(&self, input: &[u8]) -> Result<Vec<u8>, SourceError>;
}

/// Default no-op decryptor for plaintext archives.
pub struct PassthroughDecryptor;

impl PayloadDecryptor for PassthroughDecryptor {
    fn decrypt(&self, input: &[u8]) -> Result<Vec<u8>, SourceError> {
        Ok(input.to_vec())
    }
}
