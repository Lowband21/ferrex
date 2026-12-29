//! The graph is assembled only from the current account's available works.
//! Its inverse indexes are shared by exact traversal and recommendation.
//! History, shelf membership and interests stay outside the shared graph.

mod catalog;
mod explore;
mod paths;
mod profile;
mod rank;
mod store;

use crate::{
    api::types::connections::{
        ConnectionAction as Action, ConnectionAuthority,
        ConnectionCard as Card, ConnectionEvidence as Evidence,
        ConnectionFact as Fact, ConnectionFilters as Filters,
        ConnectionGroup as Group, ConnectionKind as Kind,
        ConnectionLink as Link, ConnectionNode as Node,
        ConnectionProfile as Profile, ConnectionRequest as Request,
        ConnectionResponse as Response, ConnectionView as View, CreditCoverage,
        InterestUpdate, RelatedTitle,
    },
    error::{MediaError, Result},
};
use catalog::{Catalog, FacetKind, Source, Work, fold};
use ferrex_model::MediaID;
use std::collections::{BTreeSet, HashMap, HashSet};

pub use store::ConnectionRepository;

const PAGE: usize = 16;
const MAX_OMIT: usize = 8;
const MAX_TEXT: usize = 96;

fn unavailable() -> MediaError {
    MediaError::NotFound("This connection is unavailable".into())
}

fn invalid() -> MediaError {
    MediaError::InvalidMedia("Invalid connection options".into())
}

fn validate(r: &Request) -> Result<()> {
    if r.view == View::Profile {
        let mut explicit = Request::new(r.source);
        explicit.view = View::Profile;
        explicit.expected = r.expected.clone();
        if !matches!(r.source, Node::Person(id) if id > 0) || r != &explicit {
            return Err(invalid());
        }
    }
    if r.omit.len() > MAX_OMIT
        || r.text.chars().count() > MAX_TEXT
        || [&r.topic, &r.filters.without]
            .into_iter()
            .flatten()
            .any(|s| s.is_empty() || s.len() > 256 || s.contains('\0'))
        || r.filters
            .max_minutes
            .is_some_and(|n| !(1..=1440).contains(&n))
        || [&r.filters.first_role, &r.filters.second_role]
            .into_iter()
            .flatten()
            .any(|role| role.is_empty() || role.len() > 128)
        || r.other == Some(r.source)
        || matches!(r.other, Some(Node::Collection(_)))
        || matches!(r.source, Node::Collection(_)) && r.other.is_some()
        || matches!(
            r.view,
            View::Trace | View::TraceFirstRole | View::TraceSecondRole
        ) && r.other.is_none()
        || !r.text.is_empty() && !matches!(r.view, View::Credits | View::Choose)
        || r.filters.first_role.is_some()
            && !matches!(r.source, Node::Person(_))
        || r.filters.second_role.is_some()
            && !matches!(r.other, Some(Node::Person(_)))
    {
        return Err(invalid());
    }
    Ok(())
}

struct Viewer {
    /// The requested edition and its provider matches, already resolved to
    /// indices in the same authorized catalog. None outside title Details.
    related: Option<(MediaID, Vec<usize>)>,
    watched: HashSet<MediaID>,
    following: BTreeSet<String>,
    unavailable_interests: Vec<uuid::Uuid>,
    shelf: Option<(String, Vec<MediaID>)>,
    authority: ConnectionAuthority,
}

impl Viewer {
    fn new(authority: ConnectionAuthority) -> Self {
        Self {
            related: None,
            watched: HashSet::new(),
            following: BTreeSet::new(),
            shelf: None,
            authority,
            unavailable_interests: vec![],
        }
    }
}

#[cfg(test)]
impl Default for Viewer {
    fn default() -> Self {
        Self::new(ConnectionAuthority {
            account_id: uuid::Uuid::nil(),
            server_id: uuid::Uuid::nil(),
            policy_revision: 1,
            corpus_revision: 1,
        })
    }
}

struct Explore<'a> {
    catalog: &'a Catalog,
    viewer: &'a Viewer,
    request: &'a Request,
}

fn action(label: impl Into<String>, request: Request) -> Action {
    Action {
        label: label.into(),
        request,
    }
}

fn group(
    kind: Kind,
    title: impl Into<String>,
    detail: impl Into<String>,
) -> Group {
    Group {
        kind,
        title: title.into(),
        detail: detail.into(),
        shared: vec![],
        items: vec![],
        actions: vec![],
        interest: None,
    }
}

fn step(r: &Request, view: View) -> Request {
    Request {
        view,
        text: String::new(),
        page: 0,
        ..r.clone()
    }
}

#[cfg(test)]
mod tests;
