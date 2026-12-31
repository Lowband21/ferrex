//! What can go wrong with an origin.

use std::{error::Error, time::Duration};
use tracing::debug;

/// Why an origin did not do what was asked.
///
/// No variant carries text of the origin or an address. The addresses of some
/// providers hold the login, and what they answer can repeat it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SourceError {
    /// Nothing answers at the address, or not in time.
    #[error("the source does not answer")]
    Unreachable,
    /// The origin does not accept the login.
    #[error("the source does not accept this sign-in")]
    SignIn,
    /// The login was right, and has expired or been blocked since.
    #[error("access to the source has ended")]
    Ended,
    /// The other side has not decided yet whether to let us in.
    #[error("the source has not agreed yet")]
    Waiting,
    /// Every stream that the login allows is in use.
    #[error("every stream that this source allows is in use")]
    Busy,
    /// The origin asks for fewer requests.
    #[error("the source asks for fewer requests")]
    SlowDown(Option<Duration>),
    /// The origin no longer has the title.
    #[error("the source no longer has this title")]
    Gone,
    /// The same viewer needs the stream for something newer.
    #[error("the stream has gone to something newer")]
    Replaced,
    /// The origin sends a title only from its beginning.
    #[error("the source cannot start in the middle")]
    CannotSeek,
    /// Something answers, but not as this kind of origin does.
    #[error("the answer is not one of this kind of source")]
    Unexpected,
    /// It leads somewhere this server does not go.
    #[error("the source points to an address that is not allowed")]
    Forbidden,
}

impl SourceError {
    /// Whether the same request can work a little later, with nothing changed
    /// by an administrator.
    pub fn passes(&self) -> bool {
        matches!(
            self,
            Self::Unreachable | Self::Waiting | Self::Busy | Self::SlowDown(_)
        )
    }

    /// A stable word for storage, for apps and for the log.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable => "source-offline",
            Self::SignIn => "source-sign-in",
            Self::Ended => "source-ended",
            Self::Waiting => "source-waiting",
            Self::Busy => "source-busy",
            Self::SlowDown(_) => "source-slow-down",
            Self::Gone => "source-gone",
            Self::Replaced => "source-replaced",
            Self::CannotSeek => "source-cannot-seek",
            Self::Unexpected => "source-unexpected",
            Self::Forbidden => "source-forbidden",
        }
    }
}

/// Drops everything but the kind of failure. The text of such an error names
/// the whole address.
impl From<reqwest::Error> for SourceError {
    fn from(error: reqwest::Error) -> Self {
        let error = error.without_url();
        if !error.is_redirect() {
            // Whatever is behind it knows no address: `connection refused`.
            let mut why = error.to_string();
            let mut cause = error.source();
            while let Some(error) = cause {
                why = format!("{why}: {error}");
                cause = error.source();
            }
            debug!(why, "a request to a source failed");
        }
        if error.is_redirect() {
            Self::Forbidden
        } else if error.is_builder() {
            Self::Unexpected
        } else {
            // Also one that calls itself an error of decoding. That is what a
            // connection comes to that breaks in the middle of an answer.
            Self::Unreachable
        }
    }
}
