//! Interactive discovery over playable works. A read is stateless. Every
//! next step can be replayed or taken back without a saved viewer profile.
//! An interest is written only by the separate, explicit interests operation.

pub use super::media_references::MediaReferenceAuthority as ConnectionAuthority;
use ferrex_model::MediaID;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionNode {
    Work(MediaID),
    Person(i64),
    Collection(Uuid),
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionView {
    #[default]
    Explore,
    Credits,
    Choose,
    Trace,
    Filters,
    FirstRole,
    SecondRole,
    TraceFirstRole,
    TraceSecondRole,
    Following,
    /// An explicit request for a person's full biography.
    Profile,
}

/// Roles are exact credit jobs. "Cast" includes episode guest appearances.
/// The bounds affect proposed titles, never the endpoints of a credit path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConnectionFilters {
    pub max_minutes: Option<u16>,
    pub hide_watched: bool,
    pub outside_genres: bool,
    pub other_directors: bool,
    /// Set for this exploration only. Skips candidates with this evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub without: Option<String>,
    pub other_franchises: bool,
    pub first_role: Option<String>,
    pub second_role: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionRequest {
    pub source: ConnectionNode,
    /// Optional assertion against the authenticated server grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<ConnectionAuthority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<ConnectionNode>,
    #[serde(default)]
    pub view: ConnectionView,
    #[serde(default)]
    pub filters: ConnectionFilters,
    /// The server resolves this key under current access on every read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omit: Vec<ConnectionNode>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default)]
    pub page: u16,
}

impl ConnectionRequest {
    pub fn new(source: ConnectionNode) -> Self {
        Self {
            source,
            expected: None,
            other: None,
            view: ConnectionView::Explore,
            filters: ConnectionFilters::default(),
            topic: None,
            omit: vec![],
            text: String::new(),
            page: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterestUpdate {
    /// Reject a delayed action after the viewer or their access has changed.
    pub expected: ConnectionAuthority,
    pub topic: String,
    pub follow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionAction {
    pub label: String,
    pub request: ConnectionRequest,
}

/// A native client opens the regular detail page using this identity. No file
/// paths, stream URLs, credentials or provider-only destinations travel here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionLink {
    pub media_id: MediaID,
    pub library_id: Uuid,
    pub series_id: Option<Uuid>,
    pub season_id: Option<Uuid>,
    pub poster_iid: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionKind {
    Credits,
    Similarity,
    Shared,
    Path,
    Choice,
    Interest,
}

/// A role and person, or a category and its value. These are display
/// strings. Identities and credit membership are resolved by the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionFact {
    pub label: String,
    pub value: String,
}

/// Facts with exactly the same scope. A comparison can have one block
/// per starting title, or a single block for all three titles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionEvidence {
    pub scope: String,
    pub facts: Vec<ConnectionFact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionCard {
    pub title: String,
    pub subtitle: String,
    /// Flat fallback for players without structured evidence. Only draw
    /// these lines if both the group and the card lack structured facts.
    pub reasons: Vec<String>,
    /// Facts specific to this result, beyond the group heading.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<ConnectionEvidence>,
    pub open: Option<ConnectionLink>,
    pub actions: Vec<ConnectionAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionGroup {
    pub kind: ConnectionKind,
    pub title: String,
    pub detail: String,
    /// Applies to every displayed result. First comes the selected
    /// connection, then any additional overlap on this page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<ConnectionEvidence>,
    pub items: Vec<ConnectionCard>,
    pub actions: Vec<ConnectionAction>,
    /// Proposed change for a dedicated follow/unfollow control, never
    /// executed as part of following an ordinary navigation action.
    pub interest: Option<InterestUpdate>,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct CreditCoverage {
    pub movies: usize,
    pub movies_with_credits: usize,
    pub episodes: usize,
    pub episodes_with_credits: usize,
    pub episodes_with_guests: usize,
    pub series: usize,
    pub series_with_credits: usize,
}

/// A person already present in the caller's playable catalog. The display
/// dates and age refer to the same point in time. A missing date is unknown.
/// A preview carries the request to expand it. A full profile omits it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: i64,
    pub title_count: usize,
    pub department: Option<String>,
    pub birthplace: Option<String>,
    pub born: Option<String>,
    pub died: Option<String>,
    /// Completed years on the date of death, or today for a living person.
    pub age: Option<u32>,
    pub biography: Option<String>,
    pub about: Option<ConnectionRequest>,
}

/// A playable library title for the optional phone row. The reason is a
/// read rooted at the original work. A provider-only match has no action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedTitle {
    pub open: ConnectionLink,
    pub title: String,
    pub subtitle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ConnectionAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionResponse {
    /// Only supplied for title Details when the caller requests the row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedTitle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ConnectionProfile>,
    pub title: String,
    pub detail: String,
    pub actions: Vec<ConnectionAction>,
    pub groups: Vec<ConnectionGroup>,
    pub search_hint: Option<String>,
    pub notice: Option<String>,
    pub coverage: CreditCoverage,
    pub authority: ConnectionAuthority,
}
