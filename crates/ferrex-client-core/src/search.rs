//! Group-counted global search. Each request retains the authority, tab and
//! cursor it was made for. No cache, credentials or transport live here.
pub mod discovery;
mod presentation;

use ferrex_api_types::{
    api::{
        routes::v1,
        types::{
            discovery::discovery_media_stable_id,
            search::{
                GLOBAL_SEARCH_MAX_PAGE_SIZE, GlobalSearchCard,
                GlobalSearchGroupType, GlobalSearchMatch,
                GlobalSearchMatchTier, GlobalSearchRequest,
                GlobalSearchResponse,
            },
        },
    },
    query::types::SearchField,
};
use std::collections::HashSet;

use crate::{
    ResponseError,
    catalog_index::CatalogMediaKind,
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest, FeatureRequestError, id,
        present,
    },
    references::{ContentKind, ContentRoute},
    response,
};
use presentation::Terms;
pub use presentation::{SearchHighlight, SearchSection};

const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Host-selected scope. The tab selects parent groups. A series search still
/// includes episodes that independently matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    /// Search text as entered. Only outer whitespace is ignored.
    pub text: String,
    /// Parent result kind.
    pub tab: CatalogMediaKind,
    /// Optional narrower scope within the current grant.
    pub libraries: Vec<String>,
    /// Number of groups, 1 to 100 inclusive.
    pub page_size: u32,
    /// Cursor from the previous answer to this query.
    pub cursor: Option<String>,
}

/// A navigable result. Never needs an index lookup to recover its identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchCard {
    /// Validated item and parent route.
    pub route: ContentRoute,
    /// Display title, including the episode prefix for a child.
    pub title: String,
    /// Server evidence and episode count.
    pub subtitle: String,
    /// Authorized artwork key. Hosts choose the image route.
    pub poster_id: Option<String>,
    /// Ranges for non-fuzzy title matches only.
    pub highlights: Vec<SearchHighlight>,
}

/// A movie or series, followed by up to eight independent episode matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchGroup {
    /// Stable identity for the parent.
    pub id: String,
    /// Strongest evidence from this group.
    pub section: SearchSection,
    /// Parent, even if only an episode matched.
    pub parent: SearchCard,
    /// Matched episodes in server order.
    pub episodes: Vec<SearchCard>,
    /// May be larger than the displayed subset.
    pub matching_episodes: u32,
}

/// A page in server order. The total and cursor both count groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPage {
    /// Trimmed query.
    pub query: String,
    /// Returned parents and their children.
    pub groups: Vec<SearchGroup>,
    /// Server's total before paging.
    pub total_groups: u32,
    /// Opaque continuation.
    pub next_cursor: Option<String>,
}

/// A search with a fixed authority and input. The host can discard a stale
/// handle without mutating any other search.
pub struct SearchRequest {
    grant: FeatureGrant,
    wire: GlobalSearchRequest,
}

impl std::fmt::Debug for SearchRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchRequest").finish_non_exhaustive()
    }
}

// The server treats this continuation as an opaque, hex-encoded fingerprint.
fn valid_cursor(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 4096
        && raw.len().is_multiple_of(2)
        && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

impl SearchRequest {
    /// Build the server's default fuzzy title, cast and crew search. Never
    /// discard an invalid library filter and accidentally widen a request.
    pub fn new(
        grant: FeatureGrant,
        query: SearchQuery,
    ) -> Result<Self, FeatureRequestError> {
        grant.validate()?;
        let text = query.text.trim();
        if text.is_empty()
            || text.chars().count() > 256
            || !(1..=GLOBAL_SEARCH_MAX_PAGE_SIZE)
                .contains(&(query.page_size as usize))
            || query.libraries.len() > crate::WINDOW_MAX
            || query.cursor.as_deref().is_some_and(|c| !valid_cursor(c))
        {
            return Err(FeatureRequestError::Invalid);
        }
        let mut wire = GlobalSearchRequest::new(text);
        wire.group_type = Some(match query.tab {
            CatalogMediaKind::Movie => GlobalSearchGroupType::Movie,
            CatalogMediaKind::Series => GlobalSearchGroupType::Series,
        });
        wire.page_size = query.page_size as usize;
        wire.cursor = query.cursor;
        for library in query.libraries {
            let key = id(&library)?;
            if !grant.permitted_libraries.contains(&library) {
                return Err(FeatureRequestError::Stale);
            }
            if wire.filters.library_ids.contains(&key) {
                return Err(FeatureRequestError::Invalid);
            }
            wire.filters.library_ids.push(key);
        }
        Ok(Self { grant, wire })
    }

    /// Credential-free global search operation.
    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        FeatureRequest::new(FeatureMethod::Post, v1::media::SEARCH, MAX_BYTES)
            .with_body(&self.wire)
    }

    /// Require the correct tab, scope, stable IDs, parentage and a page that
    /// makes progress. A stale or incomplete response cannot publish a prefix.
    pub fn decode(
        &self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<SearchPage, ResponseError> {
        let mut data =
            response::decode_json(status, retry_after, body, MAX_BYTES)?
                .ok_or(ResponseError::Malformed)?;
        if let Some(groups) =
            data.get_mut("groups").and_then(|v| v.as_array_mut())
        {
            for group in groups {
                tolerate_match(group.get_mut("primary_match"));
                if let Some(children) =
                    group.get_mut("episodes").and_then(|v| v.as_array_mut())
                {
                    for child in children {
                        tolerate_match(child.get_mut("matched"));
                    }
                }
            }
        }
        let answer: GlobalSearchResponse = serde_json::from_value(data)
            .map_err(|_| ResponseError::Malformed)?;
        if answer.policy_revision != self.grant.policy_revision {
            return Err(ResponseError::Conflict { code: None });
        }
        let count = answer.groups.len();
        if answer.group_type != self.wire.group_type
            || count > self.wire.page_size
            || count > answer.total_groups
            || (self.wire.cursor.is_none()
                && count != self.wire.page_size.min(answer.total_groups))
            || (self.wire.cursor.is_none()
                && (answer.total_groups > count)
                    != answer.next_cursor.is_some())
            || answer.next_cursor.as_deref().is_some_and(|cursor| {
                !valid_cursor(cursor)
                    || self.wire.cursor.as_deref() == Some(cursor)
                    || count != self.wire.page_size
                    || count >= answer.total_groups
            })
        {
            return Err(ResponseError::Malformed);
        }
        let mut seen = HashSet::new();
        let mut groups = Vec::with_capacity(count);
        let terms = Terms::new(&self.wire.text);
        for group in answer.groups {
            if group.id != group.card.id
                || group.episodes.len() != group.total_matching_episodes.min(8)
                || (group.primary_match.is_none() && group.episodes.is_empty())
            {
                return Err(ResponseError::Malformed);
            }
            let section = group
                .primary_match
                .iter()
                .chain(group.episodes.iter().map(|e| &e.matched))
                .map(SearchSection::of)
                .min()
                .ok_or(ResponseError::Malformed)?;
            let parent = self.card(
                &terms,
                group.card,
                group.primary_match,
                false,
                group.total_matching_episodes,
            )?;
            let valid_parent =
                match (self.wire.group_type, parent.route.item.kind) {
                    (
                        Some(GlobalSearchGroupType::Movie),
                        ContentKind::Movie,
                    ) => group.episodes.is_empty(),
                    (
                        Some(GlobalSearchGroupType::Series),
                        ContentKind::Series,
                    ) => true,
                    _ => false,
                };
            if !seen.insert(parent.route.item.clone()) || !valid_parent {
                return Err(ResponseError::Malformed);
            }
            let mut episodes = Vec::with_capacity(group.episodes.len());
            for ep in group.episodes {
                let child =
                    self.card(&terms, ep.card, Some(ep.matched), true, 0)?;
                if child.route.item.kind != ContentKind::Episode
                    || child.route.library_id != parent.route.library_id
                    || child.route.series_id.as_ref()
                        != Some(&parent.route.item.media_id)
                    || !seen.insert(child.route.item.clone())
                {
                    return Err(ResponseError::Malformed);
                }
                episodes.push(child);
            }
            groups.push(SearchGroup {
                id: group.id,
                section,
                parent,
                episodes,
                matching_episodes: group
                    .total_matching_episodes
                    .try_into()
                    .map_err(|_| ResponseError::Malformed)?,
            });
        }
        Ok(SearchPage {
            query: self.wire.text.clone(),
            groups,
            next_cursor: answer.next_cursor,
            total_groups: answer
                .total_groups
                .try_into()
                .map_err(|_| ResponseError::Malformed)?,
        })
    }

    fn card(
        &self,
        terms: &Terms,
        card: GlobalSearchCard,
        evidence: Option<GlobalSearchMatch>,
        child: bool,
        count: usize,
    ) -> Result<SearchCard, ResponseError> {
        let route = checked_card(&self.grant, &card)?;
        let libraries = &self.wire.filters.library_ids;
        if !libraries.is_empty() && !libraries.contains(&card.library_id.0) {
            return Err(ResponseError::Malformed);
        }
        let title = if child {
            format!("↳ {}", card.title)
        } else {
            card.title
        };
        let highlights = if evidence.as_ref().is_some_and(|m| {
            m.field == SearchField::Title
                && m.tier != GlobalSearchMatchTier::StrongFuzzy
        }) {
            terms.highlights(&title)
        } else {
            Vec::new()
        };
        let label = evidence.map(|e| e.label).filter(|s| {
            !s.trim().is_empty()
                && s != "Title match"
                && !(s == "Matching episodes" && count > 0)
        });
        let matched = (count > 0).then(|| {
            format!(
                "{count} matching episode{}",
                if count == 1 { "" } else { "s" }
            )
        });
        let subtitle = [
            card.subtitle,
            card.year.map(|y| y.to_string()),
            label,
            matched,
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" • ");
        Ok(SearchCard {
            route,
            title,
            subtitle,
            poster_id: card.poster_iid.map(|v| v.to_string()),
            highlights,
        })
    }
}

// Android treats the field and tier as strings. Unknown fields belong to
// Other, and only the literal strong_fuzzy tier suppresses title highlights.
// Keep the request DTO and the server's deserializer strict.
fn tolerate_match(value: Option<&mut serde_json::Value>) {
    let Some(value) = value else { return };
    if let Some(field) = value.get_mut("field")
        && field.is_string()
        && serde_json::from_value::<SearchField>(field.clone()).is_err()
    {
        *field = serde_json::Value::from("all");
    }
    if let Some(tier) = value.get_mut("tier")
        && tier.is_string()
        && serde_json::from_value::<GlobalSearchMatchTier>(tier.clone())
            .is_err()
    {
        *tier = serde_json::Value::from("full_token");
    }
}

pub(crate) fn checked_card(
    grant: &FeatureGrant,
    card: &GlobalSearchCard,
) -> Result<ContentRoute, ResponseError> {
    if card.id != discovery_media_stable_id(&card.media_id)
        || !present(&card.title, 4096)
        || card.poster_iid.is_some_and(|id| id.is_nil())
    {
        return Err(ResponseError::Malformed);
    }
    ContentRoute::checked(grant, card.media_id, card.library_id, &card.media)
}
