//! How a browser signs in.
//!
//! An app keeps the tokens of its sign-in. A browser gets them as cookies
//! that no script can read, so that its pictures and downloads are allowed as
//! well and a mistake in a page cannot give them away.

use serde::{Deserialize, Serialize};

/// Signs in with a [`Login`]. The answer is a [`Person`].
pub const LOGIN: &str = "/api/v1/auth/browser/login";
/// Goes on with a sign-in that has run out. The answer is a [`Person`].
pub const GO_ON: &str = "/api/v1/auth/browser/refresh";
/// Tells the [`Person`] who is signed in. Deleting it signs them out.
pub const SESSION: &str = "/api/v1/auth/browser/session";

/// The header of every request that our own pages make.
///
/// Cookies are sent to all programs on the same machine, and along with
/// everything that the pages of those programs ask of us. They cannot add
/// this header, so nothing is changed without it.
pub const OURS: &str = "x-ferrex-console";

/// A name and a password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// The name of the account.
    pub username: String,
    /// Its password.
    pub password: String,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// Who is signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// What they are called.
    pub name: String,
    /// Whether they may look after the server, at least in part.
    pub looks_after: bool,
}
