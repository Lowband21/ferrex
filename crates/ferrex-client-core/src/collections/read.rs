//! Authorized, normal-mode collection pages. A browse read never proves
//! absence for an edit. The authoring service supplies a separate snapshot.
use crate::{
    ResponseError,
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest, FeatureRequestError, id,
        present,
    },
    references::{ContentId, ContentKind},
    response,
};
use ferrex_api_types::api::{
    routes::v1::collections as routes,
    types::collections::{
        COLLECTION_CONTRACT_VERSION, CollectionId, CollectionKind,
        CollectionMediaKind, CollectionMediaScope,
        CollectionMemberAvailabilityStatus, CollectionMemberKey,
        CollectionOwnerType, CollectionPageInfo, CollectionScope,
        CollectionSource, CollectionSummary, CollectionVisibility,
        GetCollectionDetailResponse, ListCollectionItemsResponse,
        ListCollectionsResponse, MAX_COLLECTION_PAGE_LIMIT,
    },
};
use std::collections::HashSet;

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_PAGES: usize = 100;
const LIMIT: u16 = MAX_COLLECTION_PAGE_LIMIT;

/// Information safe to display for a normal, non-archived collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionHeader {
    /// Canonical collection UUID.
    pub id: String,
    /// Current title.
    pub title: String,
    /// Description when the server supplied one.
    pub description: Option<String>,
    /// Server revision required by member reads.
    pub revision: u64,
    /// Owner matches the signed-in user.
    pub owned: bool,
    /// A manual collection from a manual source.
    pub manual: bool,
    /// Scoped privately to this user.
    pub personal: bool,
    /// Audience for a user-authored collection, absent for system and
    /// provider-managed rows. A visible user collection can supply a channel
    /// even when the owner's ID is redacted.
    pub visibility: Option<String>,
    /// Optional library restriction.
    pub library_id: Option<String>,
    /// Kinds eligible for an addition. Explicit-item lists are never
    /// exported or treated as unrestricted.
    pub add_kinds: Vec<ContentKind>,
    /// Image variant ID. Never a third-party path.
    pub poster_id: Option<String>,
}

fn header(
    grant: &FeatureGrant,
    value: CollectionSummary,
) -> Result<Option<CollectionHeader>, ResponseError> {
    let id = value.identity.id;
    if value.version.contract_version != COLLECTION_CONTRACT_VERSION
        || id.0.is_nil()
        || !present(&value.title, 4096)
    {
        return Err(ResponseError::Malformed);
    }
    let owned = value.owner.owner_type == CollectionOwnerType::User
        && value
            .owner
            .user_id
            .is_some_and(|user| user.to_string() == grant.account_id);
    let private = value.visibility == CollectionVisibility::Private;
    let mut add_kinds = Vec::new();
    for (media, kind) in [
        (CollectionMediaKind::Movie, ContentKind::Movie),
        (CollectionMediaKind::Series, ContentKind::Series),
        (CollectionMediaKind::Season, ContentKind::Season),
        (CollectionMediaKind::Episode, ContentKind::Episode),
    ] {
        if match &value.media_scope {
            CollectionMediaScope::All => true,
            CollectionMediaScope::Types { media_types } => {
                media_types.contains(&media)
            }
            CollectionMediaScope::Library { media_types, .. } => {
                media_types.is_empty() || media_types.contains(&media)
            }
            CollectionMediaScope::ExplicitItems { .. } => false,
        } {
            add_kinds.push(kind);
        }
    }
    let library_id = match value.media_scope {
        CollectionMediaScope::Library { library_id, .. } => {
            Some(library_id.0.to_string())
        }
        _ => None,
    };
    // Normal personal browsing does not infer admin visibility. Suppress
    // private rows returned by an elevated server and withdrawn libraries.
    if (value.scope == CollectionScope::Library && library_id.is_none())
        || value.timestamps.archived_at.is_some()
        || (private && !owned)
        || library_id
            .as_ref()
            .is_some_and(|library| !grant.permitted_libraries.contains(library))
    {
        return Ok(None);
    }
    let visibility = if value.owner.owner_type == CollectionOwnerType::User
        && value.kind != CollectionKind::System
    {
        match value.visibility {
            CollectionVisibility::Private => Some("private".into()),
            CollectionVisibility::Shared => Some("shared".into()),
            CollectionVisibility::Public => Some("public".into()),
            CollectionVisibility::System => None,
        }
    } else {
        None
    };
    Ok(Some(CollectionHeader {
        visibility,
        id: id.0.to_string(),
        title: value.title,
        description: value.description,
        revision: value.version.revision,
        owned,
        personal: owned && private && value.scope == CollectionScope::User,
        manual: value.kind == CollectionKind::Manual
            && value.source == CollectionSource::Manual,
        library_id,
        add_kinds,
        poster_id: value
            .artwork
            .poster_iid
            .filter(|k| !k.is_nil())
            .map(|k| k.to_string()),
    }))
}

/// Metadata for a target without editor expansions or stale previews.
pub fn collection_detail(
    id_raw: &str,
) -> Result<FeatureRequest, FeatureRequestError> {
    id(id_raw)?;
    Ok(FeatureRequest::new(
        FeatureMethod::Get,
        routes::ITEM.replace("{collection_id}", id_raw),
        MAX_BYTES,
    ))
}

/// A matched but withdrawn collection has no navigable header. A missing
/// endpoint or failed request is a separate refusal, never proof of deletion.
pub fn decode_collection_detail(
    grant: &FeatureGrant,
    collection: &str,
    status: u16,
    retry_after: Option<&str>,
    body: &[u8],
) -> Result<Option<CollectionHeader>, ResponseError> {
    grant.validate().map_err(|_| ResponseError::Malformed)?;
    let answer: GetCollectionDetailResponse =
        response::decode(status, retry_after, body, MAX_BYTES)?;
    if answer.collection.summary.identity.id.0.to_string() != collection {
        return Err(ResponseError::Malformed);
    }
    header(grant, answer.collection.summary)
}

/// One normal-mode item. Metadata is suppressed for unavailable members.
/// A host also resolves available IDs under its current grant before display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionItem {
    /// Optional mixed video. Verify its library under the active grant before display.
    pub catalog: Option<crate::catalog::CatalogTarget>,
    /// Stable key, matched against the typed media ID.
    pub key: String,
    /// The member identity.
    pub item: ContentId,
    /// Title only when available.
    pub title: Option<String>,
    /// Details only when available.
    pub subtitle: Option<String>,
    /// Server ordering. Do not sort by the title.
    pub position: u32,
}

/// A validated directory page. Publish only once all pages have succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionDirectoryPage {
    /// Visible, non-archived rows in server order.
    pub collections: Vec<CollectionHeader>,
    /// More pages must be read before considering the directory complete.
    pub more: bool,
}

/// A validated member page, with the same revision throughout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionItemsPage {
    /// Normal members in server order.
    pub items: Vec<CollectionItem>,
    /// More pages to read before publication.
    pub more: bool,
}

#[derive(Debug, Default)]
struct Pages {
    next: Option<String>,
    cursors: HashSet<String>,
    keys: HashSet<String>,
    total: Option<u64>,
}

impl Pages {
    fn request(
        &self,
        mut request: FeatureRequest,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        if self.total.is_some() && self.next.is_none() {
            return Err(FeatureRequestError::Stale);
        }
        request = request.parameter("limit", LIMIT);
        if let Some(cursor) = &self.next {
            request = request.parameter("cursor", cursor);
        }
        Ok(request)
    }

    // The repository pages by offset, then the HTTP handler subtracts
    // only this page's filtered rows from its full count. Reconstruct the
    // repository total on each nonterminal page using its fixed page size.
    // On the last page the handler's count is exactly offset + rows sent.
    // No filtered count (including zero) can stand in for a missing page.
    fn directory_total(
        &self,
        page: &CollectionPageInfo,
        rows: u64,
    ) -> Result<u64, ResponseError> {
        let size = u64::from(LIMIT);
        let offset = self.cursors.len() as u64 * size;
        let end = offset + size;
        if let Some(next) = &page.next_cursor {
            let total = page
                .total
                .checked_add(size - rows)
                .ok_or(ResponseError::Malformed)?;
            if next != &end.to_string()
                || total <= end
                || self.total.is_some_and(|old| old != total)
            {
                return Err(ResponseError::Malformed);
            }
            Ok(total)
        } else {
            if page.total != offset + rows
                || self.total.is_some_and(|old| old < page.total || old > end)
            {
                return Err(ResponseError::Malformed);
            }
            Ok(self.total.unwrap_or(page.total))
        }
    }

    fn advance(
        &mut self,
        page: CollectionPageInfo,
        rows: Vec<String>,
        members: bool,
    ) -> Result<bool, ResponseError> {
        let count = rows.len() + self.keys.len();
        if (self.total.is_some() && self.next.is_none())
            || page.limit != LIMIT
            || rows.len() > usize::from(LIMIT)
            || page.next_cursor.as_ref().is_some_and(|c| {
                !present(c, 4096)
                    || self.cursors.contains(c)
                    || self.cursors.len() + 1 >= MAX_PAGES
            })
            || rows.iter().any(|k| self.keys.contains(k))
            || rows.iter().collect::<HashSet<_>>().len() != rows.len()
        {
            return Err(ResponseError::Malformed);
        }
        let total = if members {
            if self.total.is_some_and(|old| old != page.total)
                || count as u64 > page.total
                || (page.next_cursor.is_none() && count as u64 != page.total)
            {
                return Err(ResponseError::Malformed);
            }
            page.total
        } else {
            self.directory_total(&page, rows.len() as u64)?
        };
        self.keys.extend(rows);
        self.next = page.next_cursor;
        if let Some(cursor) = &self.next {
            self.cursors.insert(cursor.clone());
        }
        self.total = Some(total);
        Ok(self.next.is_some())
    }
}

/// One complete, bounded directory read under a single session.
#[derive(Debug)]
pub struct CollectionDirectory {
    grant: FeatureGrant,
    pages: Pages,
}

impl CollectionDirectory {
    /// Bind user and visibility before reading.
    pub fn new(grant: FeatureGrant) -> Result<Self, FeatureRequestError> {
        grant.validate()?;
        Ok(Self {
            grant,
            pages: Pages::default(),
        })
    }
    /// First or next authorized normal directory page.
    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.pages.request(FeatureRequest::new(
            FeatureMethod::Get,
            routes::COLLECTION,
            MAX_BYTES,
        ))
    }
    /// Accept one answer. Repeated identities and cursors invalidate the read.
    pub fn decode(
        &mut self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CollectionDirectoryPage, ResponseError> {
        let answer: ListCollectionsResponse =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        require_count(&answer.page, body)?;
        if answer.collections.len() > usize::from(LIMIT) {
            return Err(ResponseError::Malformed);
        }
        let keys = answer
            .collections
            .iter()
            .map(|c| c.identity.id.0.to_string())
            .collect();
        let collections = answer
            .collections
            .into_iter()
            .filter_map(|row| header(&self.grant, row).transpose())
            .collect::<Result<_, _>>()?;
        let more = self.pages.advance(answer.page, keys, false)?;
        Ok(CollectionDirectoryPage { collections, more })
    }
}

/// Membership of the exact revision that was opened.
#[derive(Debug)]
pub struct CollectionItems {
    collection: CollectionId,
    revision: u64,
    pages: Pages,
}

impl CollectionItems {
    /// A normal snapshot never doubles as an editor base.
    pub fn new(
        collection: &str,
        revision: u64,
    ) -> Result<Self, FeatureRequestError> {
        Ok(Self {
            collection: CollectionId(id(collection)?),
            revision,
            pages: Pages::default(),
        })
    }
    /// Only normal reads here. No user-controlled mode.
    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        let path = routes::ITEMS
            .replace("{collection_id}", &self.collection.0.to_string());
        self.pages.request(
            FeatureRequest::new(FeatureMethod::Get, path, MAX_BYTES)
                .parameter("mode", "normal"),
        )
    }
    /// Join each key to its typed identity and reject incomplete snapshots.
    pub fn decode(
        &mut self,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CollectionItemsPage, ResponseError> {
        let answer: ListCollectionItemsResponse =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        require_count(&answer.page, body)?;
        if answer.collection_id != self.collection
            || answer.version.contract_version != COLLECTION_CONTRACT_VERSION
            || answer.items.len() > usize::from(LIMIT)
        {
            return Err(ResponseError::Malformed);
        }
        if answer.version.revision != self.revision {
            return Err(ResponseError::Conflict { code: None });
        }
        let mut items = Vec::with_capacity(answer.items.len());
        for member in answer.items {
            if member.media_id.as_uuid().is_nil()
                || member.item_key
                    != CollectionMemberKey::for_media(&member.media_id)
                || member.media_type
                    != CollectionMediaKind::from(&member.media_id)
            {
                return Err(ResponseError::Malformed);
            }
            let available = member.availability.status
                == CollectionMemberAvailabilityStatus::Available;
            if member.catalog.is_some_and(|t| {
                !available || t.library.0.is_nil() || t.item.0.is_nil()
            }) {
                return Err(ResponseError::Malformed);
            }
            items.push(CollectionItem {
                catalog: member.catalog.map(Into::into),
                key: member.item_key.into_string(),
                item: member.media_id.into(),
                position: member.position,
                title: available.then_some(member.title),
                subtitle: if available { member.subtitle } else { None },
            });
        }
        let keys = items.iter().map(|m| m.key.clone()).collect();
        let more = self.pages.advance(answer.page, keys, true)?;
        Ok(CollectionItemsPage { items, more })
    }
}

// CollectionPageInfo defaults an absent total to zero. As on Android,
// demand an explicit count before treating an empty result as absence.
fn require_count(
    page: &CollectionPageInfo,
    body: &[u8],
) -> Result<(), ResponseError> {
    if page.total == 0 {
        let value: serde_json::Value = serde_json::from_slice(body)
            .map_err(|_| ResponseError::Malformed)?;
        if value["data"]["page"]["total"].as_u64() != Some(0) {
            return Err(ResponseError::Malformed);
        }
    }
    Ok(())
}
