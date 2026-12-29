//! Shared error type for Apple Music API / Wrapper / iTunes clients.

use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("unexpected status {status}: {message}")]
    Status { status: u16, message: String },
    #[error("api error: {0}")]
    Response(String),
    #[error("invalid response: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

impl ApiError {
    pub fn response(message: impl Into<String>, content: Option<&Value>) -> Self {
        match content {
            Some(c) => ApiError::Response(format!("{}: {}", message.into(), c)),
            None => ApiError::Response(message.into()),
        }
    }
}
