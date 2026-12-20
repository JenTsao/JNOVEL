pub mod error;
pub mod models;
pub mod traits;

pub use error::SourceError;
pub use models::{
    ArchiveFetchResult, BatchChapterReq, BookDetail, BookRef, ChapterPayload, ChapterRef,
    EngineConfig, EngineEvent, SearchHit, SearchOptions, SourceCapabilities, SourceInfo,
};
pub use traits::{NovelSource, PassthroughDecryptor, PayloadDecryptor, RequestCtx};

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
