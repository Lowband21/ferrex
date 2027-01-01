//! Systems of other people that titles can play from, as administrators see
//! them.
//!
//! A console can be older or newer than its server. So whatever came later is
//! left out where it is missing, on both sides.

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
/// What it brings and what people watch from it, as an [`Overview`]. `?ahead=`
/// says how many minutes the clock of the reader is ahead of UTC.
pub const OVERVIEW: &str = "/api/v1/admin/origins/{id}/overview";
/// Every [`Section`] of a catalogue.
pub const SECTIONS: &str = "/api/v1/admin/origins/{id}/sections";
/// Every [`Language`] of a catalogue, the most frequent first.
pub const LANGUAGES: &str = "/api/v1/admin/origins/{id}/languages";
/// A page of the catalogue: every [`Offer`] that [`Asked`] is about. PUT with
/// [`Many`] decides about several of them, and the answer is [`Decided`].
pub const OFFERS: &str = "/api/v1/admin/origins/{id}/offers";
/// How many titles [`Asked`] is about, as [`Numbers`], whatever its `only`.
pub const NUMBERS: &str = "/api/v1/admin/origins/{id}/offers/numbers";
/// Everything about one title, as [`About`]. PUT with a [`Decision`] about it.
pub const OFFER: &str = "/api/v1/admin/origins/{id}/offers/{offer}";
/// The poster of one title, if its source has one that TMDB does not.
pub const COVER: &str = "/api/v1/admin/origins/{id}/offers/{offer}/cover";
/// What helps to say which title one is, as a [`Comparison`]. With
/// `?again=true` the server asks its source once more.
pub const COMPARE: &str = "/api/v1/admin/origins/{id}/offers/{offer}/compare";
/// What `?for=` some words it could be, as [`crate::review::Candidate`]s.
pub const TITLES: &str = "/api/v1/admin/origins/{id}/offers/{offer}/titles";
/// Every [`Offer`] of every source that waits for somebody to say which title
/// it is. `?origin=` keeps to one source, and `?after=` goes on after a title.
pub const UNCLEAR: &str = "/api/v1/admin/origins/unclear";
/// Every [`Rule`]. PUT replaces all of them.
pub const RULES: &str = "/api/v1/admin/origins/{id}/rules";
/// A POST with every [`Rule`] says what they would do, and saves nothing. The
/// answer is a [`Preview`].
pub const PREVIEW: &str = "/api/v1/admin/origins/{id}/rules/preview";
/// The same for the titles themselves: a page of every [`Offer`] in a
/// [`Part`], by a question of `?part=`, `?series=` and `?after=`.
pub const PREVIEW_TITLES: &str =
    "/api/v1/admin/origins/{id}/rules/preview/titles";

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
    /// How many rules say what comes in.
    #[serde(default)]
    pub rules: u32,
    /// When it is looked through again by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_look: Option<String>,
    /// Who watches from it now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub now: Vec<Watching>,
}

/// Somebody who watches from a source at this moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watching {
    pub user: Uuid,
    pub name: String,
    /// The film, or the series.
    pub title: String,
    /// Which episode, such as `S01E03`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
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
    #[serde(default)]
    pub series_taken: i64,
    /// Films and series that wait for somebody to say which titles they are.
    #[serde(default)]
    pub films_unclear: i64,
    #[serde(default)]
    pub series_unclear: i64,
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
    /// How many titles have come into a library since it began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub came_in: Option<i64>,
    /// How many titles there are, as far as anybody knows beforehand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<i64>,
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
    /// How many titles somebody has counted when they tried it. So the first
    /// look can say how much of it is left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub titles: Option<i64>,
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
    /// How much there is, if that did not take too long to count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub films: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<i64>,
}

/// What a source brings, and what people watch from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    /// What has come into a library from it, the newest first.
    #[serde(default)]
    pub newest: Vec<Title>,
    /// How many titles of it have come today.
    #[serde(default)]
    pub came_today: i64,
    #[serde(default)]
    pub watched: Watched,
    #[serde(default)]
    pub people: Vec<Person>,
    /// Some of the titles that need a decision.
    #[serde(default)]
    pub unclear: Vec<Offer>,
    /// What nobody can play now. Only here while nothing comes from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<Waits>,
    /// Where all of its films stand at this moment, and all of its series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub films: Option<Numbers>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<Numbers>,
}

/// A film or a series of a library.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Title {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    #[serde(default)]
    pub series: bool,
    pub title: String,
    /// What its source calls it, where that is another name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    /// Where its poster is, below the server's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
}

/// What people watched from a source lately.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watched {
    /// How many times on each day, the last of which is today.
    pub days: Vec<i64>,
    /// How many people.
    pub people: i64,
    /// What they watched most comes first.
    pub titles: Vec<Often>,
}

/// A title, and how many times somebody watched it. For a series, that is how
/// many of its episodes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Often {
    #[serde(flatten)]
    pub title: Title,
    pub times: i64,
}

/// Somebody with an account on this server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: Uuid,
    pub name: String,
    /// They may watch from the source.
    pub may: bool,
    /// When they last did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at: Option<String>,
    /// They do at this moment.
    #[serde(default)]
    pub now: bool,
}

/// Titles that play from one source and from nowhere else.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waits {
    pub films: i64,
    pub series: i64,
    /// Some of them, the best known first.
    pub titles: Vec<Title>,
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
    /// How many of them are in a library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<i64>,
    /// How many of them wait for somebody to say which title they are.
    #[serde(default)]
    pub unclear: i64,
    /// How many of them are on their way into a library.
    #[serde(default)]
    pub soon: i64,
}

/// A language of a catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Language {
    /// Two small letters.
    pub code: String,
    /// Counts series instead of films.
    pub series: bool,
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
    /// Those alone that this keeps out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<Why>,
    /// The newest first, and not by title.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub newest: bool,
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

/// How many titles somebody can see, in each state.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct Numbers {
    pub all: i64,
    /// In a library.
    pub taken: i64,
    /// Waiting for somebody to say which title it is.
    pub unclear: i64,
    /// Decided one by one.
    pub decided: i64,
    /// On the way into a library.
    #[serde(default)]
    pub soon: i64,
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
    /// The source that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Uuid>,
    /// Whether it is a series.
    #[serde(default)]
    pub series: bool,
    /// Where its poster is, below the server's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
    /// The first rule that takes it, by its place among them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<usize>,
    /// Why nobody can be sure which title it is, once somebody has looked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doubt: Option<Doubt>,
}

/// Where a title stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Standing {
    /// In a library.
    In {
        library: Uuid,
        /// This server has a file of its own for it.
        #[serde(default)]
        beside_own: bool,
    },
    /// On its way into one.
    Soon,
    /// Wanted, and somebody has to say which title it is.
    Unclear,
    /// An administrator has left it out.
    LeftOut,
    /// Nobody wants it.
    Out { why: Why },
    /// From a newer server.
    #[serde(other)]
    Unknown,
}

/// What keeps a title out. It is what the rule says that takes it almost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// There is no rule for its kind.
    NoRule,
    /// No rule is about a section that it is in.
    Section,
    /// It is for adults only.
    Adult,
    /// It is in another language.
    Language,
    /// Its picture is too small.
    Small,
    /// Its source does not tell its language.
    NoLanguage,
    /// Its source does not tell its picture.
    NoPicture,
    /// From a newer server.
    #[serde(other)]
    Unknown,
}

/// Why nobody can be sure which title something is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Doubt {
    pub why: Unsure,
    /// So many titles have its very name.
    #[serde(default)]
    pub namesakes: usize,
    /// How long it is, in minutes, as its source says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// How long the title of its name is, if that is not its length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<u32>,
    /// The only title of its length among those that it could be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likely: Option<Likely>,
}

/// What makes a title unclear.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Unsure {
    /// Several titles have its name.
    Several,
    /// No title has its name.
    #[default]
    Nothing,
    /// Titles go on where its name ends.
    CutShort,
    /// Titles have its name, and none has its length.
    Length,
    /// From a newer server.
    #[serde(other)]
    Unknown,
}

/// A title that something probably is. Only people decide that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Likely {
    pub tmdb: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
}

/// Everything about one title of a catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub offer: Offer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// Who made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// What happens in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<String>,
    /// Where a wide picture of it is, below the server's address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<String>,
    /// What the library has of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<Here>,
}

/// What a library has of a title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Here {
    pub library: Uuid,
    /// Comes first what plays unless somebody picks something else.
    pub plays: Vec<Plays>,
}

/// Something that plays a title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plays {
    /// What the source is called that has it. Absent for this server itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(default)]
    pub hdr: bool,
    #[serde(default)]
    pub languages: Vec<String>,
    /// How many episodes of a series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episodes: Option<i64>,
}

/// What helps somebody to say which title one of a catalogue is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub offer: Offer,
    /// What its source is called.
    pub from: String,
    /// What the sections are called that it is in.
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<String>,
    /// The number that its source gives, such as `TMDB 14784`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
    /// What it could be, the likeliest first.
    #[serde(default)]
    pub candidates: Vec<crate::review::Candidate>,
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

/// What an administrator decides about several titles at once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Many {
    /// These titles. Together with `all`, it is about every title but these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<Uuid>,
    /// Everything that somebody has searched for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<Asked>,
    /// As in a [`Decision`].
    #[serde(default)]
    pub take: Option<bool>,
}

/// How many titles that was about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decided {
    pub titles: i64,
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    /// What becomes of the films. This and the rest is absent on an older
    /// server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub films: Option<Side>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<Side>,
    /// How many titles each rule brings. One that several take counts for the
    /// first of them.
    #[serde(default)]
    pub rules: Vec<i64>,
}

/// What rules do with films or with series.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    /// They come into a library.
    pub comes: i64,
    /// They leave it.
    pub leaves: i64,
    /// They are there, and stay.
    pub stays: i64,
    /// They are wanted, and somebody has to say which titles they are.
    pub unclear: i64,
    /// What an administrator has picked, whatever the rules say.
    pub picked: i64,
    /// What an administrator has left out.
    pub left_out: i64,
    /// What keeps the others out, with how many. The most frequent is first.
    pub out: Vec<(Why, i64)>,
}

/// What becomes of titles, as a question about them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Comes,
    Leaves,
    Stays,
    Unclear,
}

/// Which titles somebody wants to see of what rules would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedPart {
    pub part: Part,
    #[serde(default)]
    pub series: bool,
    /// The last one of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Uuid>,
}
