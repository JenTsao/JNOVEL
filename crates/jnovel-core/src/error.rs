use thiserror::Error;

#[derive(Debug, Error)]
pub enum SourceError {
    #[error("source is not configured: {source_id} ({reason})")]
    NotConfigured { source_id: String, reason: String },

    #[error("unsupported operation on source {source_id}: {operation}")]
    Unsupported { source_id: String, operation: String },

    #[error("not yet implemented: {0}")]
    NotImplemented(&'static str),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("network error: {0}")]
    Network(String),

    #[error("internal error: {0}")]
    Internal(String),
}
