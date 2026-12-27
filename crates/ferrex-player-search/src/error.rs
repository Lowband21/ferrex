//! Search-domain error types.
//!
//! Errors distinguish repository/cache failures from service/API failures so app
//! shells can present retry or fallback UI.

use thiserror::Error;

use ferrex_player_foundation::repository::RepositoryError;

#[derive(Error, Debug)]
pub enum SearchError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Player repo error resulting in failed search: {0}")]
    Repo(#[from] RepositoryError),
    #[error("Rkyv deserialization error resulting in failed search: {0}")]
    Rkyv(#[from] rkyv::rancor::Error),
    #[error("Player error resulting in failed search: {0}")]
    Internal(String),
    #[error("Server error resulting in failed search: {0}")]
    Server(String),
    #[error("No matches found: {0}")]
    NotFound(String),
    /// The server refuses a further page for good: what it searches has
    /// changed since the first one.
    #[error("The results have changed since the first page")]
    Outdated,
}
