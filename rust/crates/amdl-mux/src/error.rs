//! Error type for the decrypt/mux engine.

/// Errors raised while parsing, decrypting or muxing media.
#[derive(Debug, thiserror::Error)]
pub enum MuxError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("decrypt failed: {0}")]
    Decrypt(String),
    #[error("mux failed: {0}")]
    Mux(String),
}

impl From<String> for MuxError {
    fn from(value: String) -> Self {
        MuxError::Invalid(value)
    }
}

/// Convenience alias mirroring the original `PyResult` signature.
pub type MuxResult<T> = Result<T, MuxError>;
