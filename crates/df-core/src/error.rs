//! Structured error shared by the CLI and the HTTP API.
//!
//! Internals still mostly use `Result<_, String>`; boundaries (CLI exit, HTTP reply) convert to
//! [`DfError`] so every client sees the same `{kind, path?, message}` shape.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorKind {
    /// Malformed request: bad JSON, unknown flag, bad option value.
    BadRequest,
    /// Well-formed project that fails validation; `path` names the field.
    Invalid,
    NotFound,
    /// Request refused by the local-origin guard (foreign Host or Origin header).
    Forbidden,
    /// An external engine (Geant4, ngspice, FreeCAD, …) or a pipeline stage failed.
    Engine,
    Cancelled,
    /// The network is unreachable or timed out; local work continues.
    Offline,
    /// A remote service refused because of too many requests; retry later.
    RateLimited,
    /// A bug or unexpected server state.
    Internal,
    /// Untyped failure carried over from a `String` error.
    Failed,
}

impl ErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BadRequest => "bad-request",
            Self::Invalid => "invalid",
            Self::NotFound => "not-found",
            Self::Forbidden => "forbidden",
            Self::Engine => "engine",
            Self::Cancelled => "cancelled",
            Self::Offline => "offline",
            Self::RateLimited => "rate-limited",
            Self::Internal => "internal",
            Self::Failed => "failed",
        }
    }

    pub fn http_status(self) -> u16 {
        match self {
            Self::BadRequest => 400,
            Self::NotFound => 404,
            Self::Forbidden => 403,
            Self::Cancelled => 409,
            Self::Invalid => 422,
            Self::Engine | Self::Failed => 422,
            Self::Offline => 503,
            Self::RateLimited => 429,
            Self::Internal => 500,
        }
    }

    /// Best-effort kind for legacy code paths that only pick an HTTP status.
    pub fn from_http_status(code: u16) -> Self {
        match code {
            400 | 405 => Self::BadRequest,
            403 => Self::Forbidden,
            404 => Self::NotFound,
            409 => Self::Cancelled,
            422 => Self::Invalid,
            429 => Self::RateLimited,
            503 => Self::Offline,
            500..=599 => Self::Internal,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DfError {
    pub kind: ErrorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

impl DfError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            path: None,
            message: message.into(),
        }
    }

    /// A validation problem at a project field path such as `geometry[1].shape.z_mm`.
    pub fn invalid(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Invalid,
            path: Some(path.into()),
            message: message.into(),
        }
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }
}

impl fmt::Display for DfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Some(p) => write!(f, "{p}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for DfError {}

impl From<String> for DfError {
    fn from(message: String) -> Self {
        Self::new(ErrorKind::Failed, message)
    }
}

impl From<&str> for DfError {
    fn from(message: &str) -> Self {
        Self::new(ErrorKind::Failed, message)
    }
}

/// Joins errors into one line (`path: message; …`) for legacy string consumers.
pub fn join_errors(errors: &[DfError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// The one error body used everywhere:
/// `{"ok": false, "kind": <first error's kind>, "error": <joined>, "issues": [DfError…]}`.
/// `error` stays a plain string so older clients keep working.
pub fn error_body(errors: &[DfError]) -> Value {
    let kind = errors.first().map_or(ErrorKind::Internal, |e| e.kind);
    json!({
        "ok": false,
        "kind": kind,
        "error": join_errors(errors),
        "issues": errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_shape_and_display() {
        let errs = [
            DfError::invalid("source.events", "must be > 0"),
            DfError::new(ErrorKind::NotFound, "no such example"),
        ];
        let b = error_body(&errs);
        assert_eq!(b["ok"], false);
        assert_eq!(b["kind"], "invalid");
        assert_eq!(b["error"], "source.events: must be > 0; no such example");
        assert_eq!(b["issues"][0]["path"], "source.events");
        assert!(b["issues"][1].get("path").is_none());
        assert_eq!(b["issues"][1]["kind"], "not-found");
        let back: DfError = serde_json::from_value(b["issues"][0].clone()).unwrap();
        assert_eq!(back, errs[0]);
    }

    #[test]
    fn kind_strings_match_serde_and_http_round_trips() {
        for k in [
            ErrorKind::BadRequest,
            ErrorKind::Invalid,
            ErrorKind::NotFound,
            ErrorKind::Forbidden,
            ErrorKind::Cancelled,
            ErrorKind::Offline,
            ErrorKind::RateLimited,
            ErrorKind::Internal,
        ] {
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
            assert_eq!(ErrorKind::from_http_status(k.http_status()), k);
        }
        assert_eq!(DfError::from("boom".to_string()).kind, ErrorKind::Failed);
    }
}
