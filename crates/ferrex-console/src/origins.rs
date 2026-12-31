//! Systems of other people that titles can play from, as administrators see
//! them.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Every [`Origin`]. A POST with a [`WantedOrigin`] connects one more, once
/// its sign-in works.
pub const ORIGINS: &str = "/api/v1/admin/origins";
/// A POST finds out whether a [`WantedOrigin`] works, and saves nothing. The
/// answer is an [`Account`].
pub const TRY: &str = "/api/v1/admin/origins/try";
/// One of them. PUT changes it to a [`WantedOrigin`], of which only the name
/// and the streams count for a friend's server. DELETE disconnects it.
pub const ORIGIN: &str = "/api/v1/admin/origins/{id}";
/// PUT with a [`Switch`].
pub const SWITCH: &str = "/api/v1/admin/origins/{id}/enabled";
/// PUT with an [`Audience`].
pub const AUDIENCE: &str = "/api/v1/admin/origins/{id}/audience";
/// A POST looks through the catalogue now, and DELETE stops that.
pub const REFRESH: &str = "/api/v1/admin/origins/{id}/refresh";
/// Every [`Section`] of a catalogue.
pub const SECTIONS: &str = "/api/v1/admin/origins/{id}/sections";
/// A page of the catalogue: every [`Offer`] that [`Asked`] is about.
pub const OFFERS: &str = "/api/v1/admin/origins/{id}/offers";
/// PUT with a [`Decision`] about one title.
pub const OFFER: &str = "/api/v1/admin/origins/{id}/offers/{offer}";
/// What `?for=` some words it could be, as [`crate::review::Candidate`]s.
pub const TITLES: &str = "/api/v1/admin/origins/{id}/offers/{offer}/titles";
/// Every [`Rule`]. PUT replaces all of them.
pub const RULES: &str = "/api/v1/admin/origins/{id}/rules";
/// A POST with every [`Rule`] says what they would do, and saves nothing. The
/// answer is a [`Preview`].
pub const PREVIEW: &str = "/api/v1/admin/origins/{id}/rules/preview";

/// A friend's server or a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub id: Uuid,
    pub kind: Kind,
    pub name: String,
    /// Where it is, without the login.
    pub address: String,
    pub enabled: bool,
    /// Whether live television comes from it as well.
    #[serde(default)]
    pub live: bool,
    /// Streams at once, as the origin says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_streams: Option<u32>,
    /// Streams at once, as an administrator says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_limit: Option<u32>,
    #[serde(default)]
    pub streams_in_use: u32,
    /// The only accounts that may watch from it. Absent for everybody.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewers: Option<Vec<Uuid>>,
    /// When the login ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_ends: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
    pub titles: Titles,
    /// The look through its catalogue that goes on or was the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<Refresh>,
    /// Digits that the owner of a friend's server sees as well, until they
    /// have agreed. Compare them if somebody could stand in between.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// What kind of system it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Another Ferrex server.
    Peer,
    /// A provider that speaks the protocol of Xtream Codes.
    Xtream,
    /// A kind that this console does not know yet.
    #[serde(other)]
    Unknown,
}

/// Why an origin did not do what was asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trouble {
    /// A stable word for it, such as `source-offline`.
    pub code: String,
    /// A sentence for people.
    pub why: String,
    pub since: String,
}

/// How much there is, and how much of it is in the library.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Titles {
    pub films: i64,
    pub series: i64,
    pub films_taken: i64,
    pub episodes_taken: i64,
}

/// A look through a catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refresh {
    pub began_at: String,
    /// Absent while it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    /// Why it did not get to the end. Absent if it did, or if somebody
    /// stopped it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// It got to the end.
    #[serde(default)]
    pub is_complete: bool,
    pub listed: i32,
    pub added: i32,
    pub withdrawn: i32,
    /// Titles that the origin no longer listed and that stay for now, because
    /// so many at once are more often a fault.
    #[serde(default)]
    pub held_back: i32,
    #[serde(default)]
    pub unreadable: i32,
}

/// What somebody enters to connect an origin.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WantedOrigin {
    pub kind: Kind,
    pub name: String,
    /// A web address, or the whole link that a provider hands out.
    pub address: String,
    #[serde(default)]
    pub user: String,
    /// Empty to keep the one that is there.
    #[serde(default)]
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_limit: Option<u32>,
}

/// Nobody logs a password by accident.
impl std::fmt::Debug for WantedOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WantedOrigin")
            .field("kind", &self.kind)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// What a login may do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_streams: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_ends: Option<String>,
}

/// Lets titles play from an origin, or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    pub enabled: bool,
}

/// Who may watch from an origin. Who sees its titles depends on their library.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Audience {
    /// These accounts only, or everybody if it is absent.
    #[serde(default)]
    pub viewers: Option<Vec<Uuid>>,
}

/// A part of a catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    pub key: String,
    /// Holds series instead of films.
    pub series: bool,
    pub name: String,
    pub titles: i64,
}

/// Which offers somebody wants to see.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    #[serde(default)]
    pub series: bool,
    /// A part of the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Only>,
    /// The last one of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Uuid>,
}

/// Offers in a certain state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Only {
    /// In the library.
    Taken,
    /// Waiting for somebody to say who it is.
    Doubtful,
    /// Decided one by one.
    Decided,
}

/// A title in a catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub id: Uuid,
    /// As the origin writes it.
    pub name: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub adult: bool,
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb_id: Option<i64>,
    /// Somebody has to say who it is.
    #[serde(default)]
    pub is_doubtful: bool,
    /// What an administrator decided about it alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take: Option<bool>,
    /// It is in the library.
    #[serde(default)]
    pub is_taken: bool,
}

/// What an administrator decides about one title.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Decision {
    /// Whether it belongs in the library. Absent leaves that to the rules
    /// again.
    #[serde(default)]
    pub take: Option<bool>,
    /// Which title it is, by its number at TMDB. Absent leaves that as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmdb: Option<u64>,
}

/// Takes a part of a catalogue by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// Takes series instead of films.
    pub series: bool,
    /// Where titles go that this server does not have yet.
    pub library: Uuid,
    /// Absent stands for every section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sections: Option<Vec<String>>,
    /// Absent stands for every language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub languages: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height: Option<i32>,
    #[serde(default)]
    pub adult: bool,
    /// Takes titles as well whose picture or language the origin does not
    /// tell.
    #[serde(default)]
    pub unsure: bool,
}

/// What rules would do.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Preview {
    pub taken: i64,
    /// Of these, titles that this server has already. They get another source
    /// and no second entry.
    pub here: i64,
    /// Of these, titles that somebody has to look at first.
    pub doubtful: i64,
    /// Titles that are left out only because the origin does not tell their
    /// picture or language.
    pub untold: i64,
}
