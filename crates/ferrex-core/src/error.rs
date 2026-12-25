//! Core error types shared by domain, query, and infrastructure code.
//!
//! Errors in this module wrap model, database, validation, and runtime failures
//! that can be converted into transport-specific responses by outer crates.

use ferrex_model::error::ModelError;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum MediaError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("HTTP client error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("HTTP request failed with status {status} ({url})")]
    HttpStatus {
        status: reqwest::StatusCode,
        url: String,
    },

    #[cfg(feature = "ffmpeg")]
    #[error("FFmpeg error: {0}")]
    Ffmpeg(#[from] ffmpeg_next::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    #[cfg(feature = "database")]
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    /// All bounded transaction attempts were confirmed rolled back.
    #[error("{0}")]
    RetryableTransaction(&'static str),

    #[error("Invalid media file: {0}")]
    InvalidMedia(String),

    #[error("Media not found: {0}")]
    NotFound(String),

    #[error("Operation cancelled: {0}")]
    Cancelled(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    /// Stored discovery data cannot satisfy the current executable contract.
    #[error("Stored discovery cannot be resumed: {0}")]
    DiscoveryRetired(String),

    /// Safe typed discovery failure; provider bodies never enter Display.
    #[error("{0}")]
    DiscoveryFailed(crate::api::types::semantic_discovery::DiscoveryFailure),

    #[error("Concurrency limit exceeded: {0}")]
    ConcurrencyLimit(String),

    /// Only the administrator of the database server can change it. The
    /// sentence says how.
    #[error("{0}")]
    UnfitDatabase(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

pub type Result<T> = std::result::Result<T, MediaError>;

impl From<ModelError> for MediaError {
    fn from(err: ModelError) -> Self {
        MediaError::InvalidMedia(err.to_string())
    }
}
