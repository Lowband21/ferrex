//! What this server shares with other servers, and invitations from them, as
//! administrators see them.

use crate::origins;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Every [`Share`]. A POST with a [`WantedShare`] makes one, and the answer is
/// an [`Invited`].
pub const SHARES: &str = "/api/v1/admin/shares";
/// One of them. PUT changes it to a [`WantedShare`], DELETE ends it for good.
pub const SHARE: &str = "/api/v1/admin/shares/{id}";
/// A POST lets the other server in that has asked.
pub const AGREE: &str = "/api/v1/admin/shares/{id}/agree";
/// PUT with a [`Pause`].
pub const PAUSE: &str = "/api/v1/admin/shares/{id}/paused";
/// What is in it, as [`Content`], and what was watched, as [`Play`]s. `?ahead=`
/// says how many minutes the clock of the reader is ahead of UTC.
pub const USE: &str = "/api/v1/admin/shares/{id}/use";
/// Every library that can be shared, as [`Choice`]s.
pub const CHOICES: &str = "/api/v1/admin/shares/choices";
/// A POST with a [`Plan`] says what the other side would see, and saves
/// nothing. The answer is [`Seen`]. `?series=` asks for series in place of
/// films, and `?from=` goes on after so many of them.
pub const PREVIEW: &str = "/api/v1/admin/shares/preview";
/// What has the words of `?for=` in its name and can be shared, as
/// [`Title`]s, the best match first.
pub const TITLES: &str = "/api/v1/admin/shares/titles";
/// Every [`Collection`] that can be shared.
pub const COLLECTIONS: &str = "/api/v1/admin/shares/collections";
/// DELETE lets somebody else watch in place of this viewer.
pub const VIEWER: &str = "/api/v1/admin/shares/{id}/viewers/{alias}";
/// A POST with an [`Accepted`] uses an invitation of another server. The
/// answer is an [`Asking`].
pub const ACCEPT: &str = "/api/v1/admin/origins/accept";

/// What another server may use here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub id: Uuid,
    /// What the owner calls it.
    pub name: String,
    /// What this server calls itself there.
    pub own_name: String,
    pub stage: Stage,
    /// What the other server calls itself. That proves nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_name: Option<String>,
    /// Both owners see the same digits if nobody stands between them. Compare
    /// them before you agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invitation_ends: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    /// The other side ended it.
    #[serde(default)]
    pub ended_by_them: bool,
    pub limits: Limits,
    #[serde(default)]
    pub streams_in_use: u32,
}

/// How far a share is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Nobody has used the invitation yet.
    Invited,
    /// Another server waits for an answer.
    Asked,
    Active,
    Paused,
    Ended,
    /// From a newer server.
    #[serde(other)]
    Unknown,
}

/// What the other side may do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// Streams at once.
    pub streams: u32,
    /// Different people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewers: Option<u32>,
    /// The largest picture. Files whose picture nobody knows are left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
    /// The last moment, as `2027-01-31T00:00:00Z`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<String>,
}

/// What is in a share.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    /// Whole libraries. Private ones cannot be shared.
    #[serde(default)]
    pub libraries: Vec<Uuid>,
    /// Collections, with whatever somebody puts into them later.
    #[serde(default)]
    pub collections: Vec<Uuid>,
    /// Films that are in it or not, whatever the two above say.
    #[serde(default)]
    pub films: Vec<(Uuid, bool)>,
    /// The same for series.
    #[serde(default)]
    pub series: Vec<(Uuid, bool)>,
}

/// A collection that somebody fills by hand and that others see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub id: Uuid,
    pub title: String,
    /// Films and series in it. Only those with a file of this server are
    /// shared.
    pub titles: i64,
    /// How many of those are in which library. Absent on an older server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub libraries: Vec<(Uuid, i64)>,
}

/// A library that can be shared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub library: Uuid,
    pub name: String,
    #[serde(default)]
    pub series: bool,
    /// Films or series that this server has a file of.
    pub titles: i64,
    /// Those that only play from another source. They stay here.
    #[serde(default)]
    pub others: i64,
    /// What the files take.
    #[serde(default)]
    pub bytes: i64,
}

/// A share that nobody has saved yet, as far as it decides what others see.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub content: Content,
    /// As in [`Limits`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
}

/// What the other side sees.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub films: i64,
    pub series: i64,
    /// A page of the films or of the series, the best known first.
    #[serde(default)]
    pub titles: Vec<origins::Title>,
}

/// A film or a series of this server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Title {
    pub id: Uuid,
    #[serde(default)]
    pub series: bool,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    pub library: Uuid,
    /// Where its poster is, below the server's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
}

/// What somebody wants to share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WantedShare {
    pub name: String,
    /// What this server calls itself there. Only a new share needs it.
    #[serde(default)]
    pub own_name: String,
    pub limits: Limits,
    pub content: Content,
}

/// A new share with its invitation. Nobody can see the link again.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invited {
    pub share: Share,
    /// Works once. Send it to the other owner privately.
    pub link: String,
}

impl std::fmt::Debug for Invited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invited")
            .field("share", &self.share)
            .finish_non_exhaustive()
    }
}

/// Stops a share for a while, or lets it go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub paused: bool,
}

/// What a share is used for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    pub content: Content,
    /// What its films and series are called.
    #[serde(default)]
    pub titles: Vec<Title>,
    /// The newest first.
    pub plays: Vec<Play>,
    /// How much is in it. This and the rest is absent on an older server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub films: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<i64>,
    /// What they watched in the last days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watched: Option<origins::Watched>,
    /// Everybody who takes a place, the last one first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub viewers: Vec<Viewer>,
    /// What plays at this moment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub now: Vec<Playing>,
}

/// Somebody at the other server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewer {
    /// The name that the other server made up.
    pub alias: String,
    pub last_at: String,
    /// How many times they watched something in the last days.
    #[serde(default)]
    pub plays: i64,
    /// They do at this moment.
    #[serde(default)]
    pub now: bool,
}

/// Something that somebody at the other server watches now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playing {
    pub alias: String,
    pub title: origins::Title,
    /// Which episode, such as `S01E03`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Bits in a second, as the file has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_rate: Option<u64>,
    /// Where a wide picture of it is, below the server's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<String>,
}

/// Something that was watched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Play {
    /// The name that the other server made up for the viewer.
    pub alias: String,
    pub title: String,
    pub began_at: String,
    pub last_at: String,
    pub bytes: i64,
}

/// Uses an invitation of another server.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accepted {
    /// The whole link.
    pub link: String,
    /// What to call the other server here. Empty for its own name.
    #[serde(default)]
    pub name: String,
    /// What this server calls itself to the other owner.
    pub own_name: String,
}

/// An invitation is as good as a key.
impl std::fmt::Debug for Accepted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Accepted")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The other owner has to agree now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asking {
    /// The source that titles come from once they do.
    pub origin: Uuid,
    /// The other owner sees the same digits. Empty if they agreed earlier and
    /// this has only renewed the connection.
    pub code: String,
}
