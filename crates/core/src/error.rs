//! One error type for everything the UI can be told about.
//!
//! `code` is a stable identifier the UI turns into a message for the user; `detail` is the
//! technical text (an rclone log line, an OS error) shown as secondary information.

use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AppError {
    pub code: String,
    pub detail: String,
}

impl AppError {
    pub fn new(code: &str, detail: impl Into<String>) -> Self {
        Self { code: code.to_string(), detail: detail.into() }
    }

    pub fn invalid(detail: impl Into<String>) -> Self {
        Self::new("invalid_input", detail)
    }

    pub fn io(context: &str, err: std::io::Error) -> Self {
        Self::new("io", format!("{context}: {err}"))
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for AppError {}

pub type Result<T> = std::result::Result<T, AppError>;
