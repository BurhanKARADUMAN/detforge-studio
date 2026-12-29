//! Error type of the part engine; maps onto HTTP status codes in the server layer.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartsError {
    /// Malformed request or unsafe identifier (400).
    BadRequest(String),
    /// Part, library or file not found at the source (404).
    NotFound(String),
    /// Network unreachable / timed out; the local library keeps working (503).
    Offline(String),
    /// The remote service refused because of too many requests (429).
    RateLimited(String),
    /// Response or request larger than the configured limit (413).
    TooLarge(String),
    /// Host or redirect target outside the fixed allow-list, or non-https (403).
    Blocked(String),
    /// Remote answered with an unexpected status or unparsable data (502).
    Upstream(String),
    /// Consistency check failed and the user did not accept the mismatch (409).
    Conflict(String),
    /// Local file system failure (500).
    Io(String),
}

impl PartsError {
    pub fn status(&self) -> u16 {
        match self {
            Self::BadRequest(_) => 400,
            Self::Blocked(_) => 403,
            Self::NotFound(_) => 404,
            Self::Conflict(_) => 409,
            Self::TooLarge(_) => 413,
            Self::RateLimited(_) => 429,
            Self::Io(_) => 500,
            Self::Upstream(_) => 502,
            Self::Offline(_) => 503,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::BadRequest(m)
            | Self::NotFound(m)
            | Self::Offline(m)
            | Self::RateLimited(m)
            | Self::TooLarge(m)
            | Self::Blocked(m)
            | Self::Upstream(m)
            | Self::Conflict(m)
            | Self::Io(m) => m,
        }
    }
}

impl fmt::Display for PartsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for PartsError {}

pub type Result<T> = std::result::Result<T, PartsError>;
