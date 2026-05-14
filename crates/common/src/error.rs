use thiserror::Error;

/// Top-level error type for the Distributed Log System.
/// Each crate can wrap domain-specific errors into this.
#[derive(Error, Debug)]
pub enum DlsError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("Parse error: {0}")]
    Parse(String),
}
