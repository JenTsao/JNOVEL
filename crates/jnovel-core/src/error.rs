use thiserror::Error;

#[derive(Debug, Error)]
pub enum SourceError {
    #[error("source is not configured: {source_id} ({reason})")]
    NotConfigured { source_id: String, reason: String },

    #[error("unsupported operation on source {source_id}: {operation}")]
    Unsupported {
        source_id: String,
        operation: String,
    },

    #[error("not yet implemented: {0}")]
    NotImplemented(&'static str),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("network error: {0}")]
    Network(String),

    #[error("rate limited: {0}")]
    RateLimited(String),

    #[error("security policy rejected operation: {0}")]
    SecurityViolation(String),

    #[error("archive error: {0}")]
    Archive(String),

    #[error("decrypt error: {0}")]
    Decrypt(String),

    #[error("config error: {0}")]
    Config(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serialization(String),

    #[error("task cancelled")]
    Cancelled,

    #[error("internal error: {0}")]
    Internal(String),
}
