//! Owner-only authoring. Each editable base is a complete, hash-checked
//! snapshot under negotiated capabilities. Opaque member keys are never
//! parsed into media IDs or reconstructed from a normal collection listing.
use super::{read::CollectionHeader, write::CollectionWrite};
use crate::{
    ResponseError, WINDOW_MAX,
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest,
        FeatureRequestError as Error, id, json, present,
    },
    references::{ContentId, ContentKind, ContentRoute},
    response,
};
use ferrex_api_types::{
    api::{
        routes::v1::collections as routes,
        types::{
            collection_authoring::{
                BROWSE_MEMBER_LIMIT, COLLECTION_AUTHORING_VERSION as VERSION,
                COLLECTION_EDIT_LIMIT, CollectionAuthoringAuthority,
                CollectionAuthoringCapabilities,
                CollectionAuthoringDefinition as Definition, CollectionEdit,
                CollectionEditKey, CollectionEditVersion,
                CollectionEditableAvailability as Availability,
                CollectionEditableSnapshot, LiveOrderIntent,
                SaveCollectionEditsRequest,
            },
            collections::CollectionMemberKey,
        },
    },
    canonical::canonical_hash,
    query::types::{MediaTypeFilter, SortBy},
};
use serde_json::Value;
use std::collections::HashSet;

const SMALL: usize = 64 * 1024;
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// Read this server's authoring support before offering mutations.
pub fn collection_authoring_capabilities() -> FeatureRequest {
    FeatureRequest::new(
        FeatureMethod::Get,
        routes::AUTHORING_CAPABILITIES,
        SMALL,
    )
}

/// Supported actions. No implicit upgrades from older protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectionActions {
    /// Create and update a collection from admitted library controls.
    pub browse: bool,
    /// Edit a manual collection.
    pub manual: bool,
    /// Edit a live collection with conditional survivor rankings.
    pub live: bool,
    /// Explicit resolution of an unresolved durable command.
    pub terminal_resolution: bool,
}

/// Scope fixed when the capability answer was received.
#[derive(Debug, Clone)]
pub struct CollectionAuthoring {
    pub(crate) grant: FeatureGrant,
    pub(crate) caps: CollectionAuthoringCapabilities,
}

impl CollectionAuthoring {
    /// Unknown optional sort or media type names offer no support for those
    /// values. They must not erase support for the options this client knows.
    pub fn decode(
        grant: FeatureGrant,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        grant.validate().map_err(|_| ResponseError::Malformed)?;
        let mut value =
            response::decode_json(status, retry_after, body, SMALL)?
                .ok_or(ResponseError::Malformed)?;
        retain_known::<MediaTypeFilter>(&mut value, "supported_media_types")?;
        retain_known::<SortBy>(&mut value, "supported_sorts")?;
        let caps: CollectionAuthoringCapabilities =
            serde_json::from_value(value)
                .map_err(|_| ResponseError::Malformed)?;
        if caps.schema_version != VERSION {
            return Err(ResponseError::Malformed);
        }
        Ok(Self { grant, caps })
    }

    /// Flags only. A concrete command is checked again against all limits.
    pub fn actions(&self) -> CollectionActions {
        let manual = self.caps.atomic_edit_v1 && self.caps.max_batch_edits > 0;
        CollectionActions {
            browse: self.caps.browse_query_v1
                && self.caps.max_query_members > 0,
            manual,
            live: manual
                && self.caps.live_order_v1
                && self.caps.live_order_intent_v1,
            terminal_resolution: self.caps.terminal_operation_resolution_v1,
        }
    }

    pub(crate) fn authority(
        &self,
    ) -> Result<CollectionAuthoringAuthority, Error> {
        Ok(CollectionAuthoringAuthority {
            server_id: id(&self.grant.server_id)?,
            policy_revision: self.grant.policy_revision,
            corpus_revision: self.grant.corpus_revision,
        })
    }

    /// Read a complete edit base for one of this account's collections.
    pub fn members(
        &self,
        header: &CollectionHeader,
    ) -> Result<FeatureRequest, Error> {
        id(&header.id)?;
        if !header.owned
            || header
                .library_id
                .as_ref()
                .is_some_and(|l| !self.grant.permitted_libraries.contains(l))
            || !(self.actions().manual || self.actions().browse)
        {
            return Err(Error::Unsupported);
        }
        Ok(FeatureRequest::new(
            FeatureMethod::Get,
            routes::AUTHORING_MEMBERS.replace("{collection_id}", &header.id),
            MAX_BYTES,
        ))
    }

    /// Match revision, authority, hash and positions. In particular, a
    /// restricted entry must contain neither a media ID nor a title.
    pub fn snapshot(
        &self,
        header: &CollectionHeader,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CollectionEditBase, ResponseError> {
        self.members(header).map_err(|_| ResponseError::Forbidden)?;
        let snapshot: CollectionEditableSnapshot =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        let state = &snapshot.state;
        let observation = &snapshot.observation;
        if !snapshot.complete
            || state.schema_version != VERSION
            || snapshot.schema_version != VERSION
            || state.collection_id.0.to_string() != header.id
            || !present(&state.title, 512)
            || state.definition_revision != observation.definition_revision
            || observation.authority != state.authority
            || observation.member_count != snapshot.items.len()
            || snapshot.items.len() > BROWSE_MEMBER_LIMIT
        {
            return Err(ResponseError::Malformed);
        }
        if state.definition_revision != header.revision
            || state.authority
                != self.authority().map_err(|_| ResponseError::Malformed)?
        {
            return Err(ResponseError::Conflict { code: None });
        }
        let mut unique = HashSet::new();
        let mut ordered = Vec::with_capacity(snapshot.items.len());
        for (i, row) in snapshot.items.iter().enumerate() {
            if !present(row.item_key.as_str(), 256)
                || !unique.insert(&row.item_key)
                || row.position as usize != i
                || row.media_id.is_some_and(|m| m.as_uuid().is_nil())
                || (row.availability == Availability::Restricted
                    && (row.title.is_some() || row.media_id.is_some()))
                || (row.availability == Availability::Available
                    && row.media_id.is_none())
            {
                return Err(ResponseError::Malformed);
            }
            ordered.push((&row.item_key, row.position));
        }
        if canonical_hash(&ordered).map_err(|_| ResponseError::Malformed)?
            != observation.ordered_membership_hash
        {
            return Err(ResponseError::Malformed);
        }
        let editing = match &state.definition {
            Definition::Manual
                if header.manual
                    && observation.live_version.is_none()
                    && self.actions().manual =>
            {
                CollectionEditKind::Manual
            }
            Definition::Live { version, .. }
                if Some(*version) == observation.live_version
                    && self.actions().live
                    && version.policy >= 0
                    && version.membership >= 0
                    && version.overlay >= 0 =>
            {
                CollectionEditKind::Live
            }
            Definition::BrowseQuery { query, query_hash }
                if observation.live_version.is_none()
                    && header.personal
                    && self.actions().browse
                    && canonical_hash(query)
                        .is_ok_and(|hash| &hash == query_hash)
                    && query.filters.library_ids.iter().all(|l| {
                        self.grant.permitted_libraries.contains(&l.to_string())
                    }) =>
            {
                CollectionEditKind::Browse
            }
            _ => CollectionEditKind::ReadOnly,
        };
        Ok(CollectionEditBase {
            authoring: self.clone(),
            header: header.clone(),
            snapshot,
            editing,
        })
    }
}

fn retain_known<T: serde::de::DeserializeOwned>(
    value: &mut Value,
    key: &str,
) -> Result<(), ResponseError> {
    let entries = value
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or(ResponseError::Malformed)?;
    if entries.len() > WINDOW_MAX || !entries.iter().all(Value::is_string) {
        return Err(ResponseError::Malformed);
    }
    entries.retain(|v| serde_json::from_value::<T>(v.clone()).is_ok());
    Ok(())
}

/// The kinds of edit the current snapshot admits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionEditKind {
    /// Atomic manual edits with a complete resulting order.
    Manual,
    /// Live additions and removals with server-owned admission.
    Live,
    /// A saved query can be replaced only through a confirmed preview.
    Browse,
    /// Incompatible or restricted definition. Never allow a best-effort edit.
    ReadOnly,
}

/// A display row and its collection-local key. Restricted entries expose
/// only an opaque key and position. They still participate in the order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionEditRow {
    /// Opaque edit key.
    pub key: String,
    /// Server ordinal, zero based.
    pub position: u32,
    /// Visible item, if any.
    pub item: Option<ContentId>,
    /// Available title.
    pub title: Option<String>,
    /// Distinguish restricted entries from unavailable media.
    pub restricted: bool,
}

/// One staged addition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionAddition {
    /// A unique client key, stable through this submission.
    pub key: String,
    /// Resolved under this grant.
    pub route: ContentRoute,
}

/// A relative move in the surviving order, after additions and removals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionMove {
    /// Existing or added key.
    pub key: String,
    /// Destination key. None moves to the end.
    pub before: Option<String>,
}

/// User edits, never an on-screen sort or a filtered list of members.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionChanges {
    /// New name when changed.
    pub title: Option<String>,
    /// Existing edit keys to remove.
    pub removed: Vec<String>,
    /// New items, appended in order before moves.
    pub added: Vec<CollectionAddition>,
    /// Explicit reorder actions.
    pub moves: Vec<CollectionMove>,
}

/// Complete edit authority. Only the window and command-building API cross
/// UniFFI. Hosts cannot replace the observed revision, membership or hash.
pub struct CollectionEditBase {
    pub(crate) authoring: CollectionAuthoring,
    pub(crate) header: CollectionHeader,
    snapshot: CollectionEditableSnapshot,
    pub(crate) editing: CollectionEditKind,
}

impl std::fmt::Debug for CollectionEditBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CollectionEditBase")
            .field("editing", &self.editing)
            .finish_non_exhaustive()
    }
}

impl CollectionEditBase {
    /// What can be edited with this exact snapshot.
    pub fn kind(&self) -> CollectionEditKind {
        self.editing
    }
    /// Title of the observed definition.
    pub fn title(&self) -> String {
        self.snapshot.state.title.clone()
    }
    /// Complete size, including restricted rows.
    pub fn count(&self) -> u32 {
        self.snapshot.items.len() as u32
    }
    /// Return a bounded window. The full base stays in Rust.
    pub fn window(&self, offset: u32, limit: u32) -> Vec<CollectionEditRow> {
        self.snapshot
            .items
            .iter()
            .skip(offset as usize)
            .take((limit as usize).min(WINDOW_MAX))
            .map(|v| CollectionEditRow {
                key: v.item_key.to_string(),
                position: v.position,
                item: v.media_id.map(ContentId::from),
                title: if v.availability == Availability::Available {
                    v.title.clone()
                } else {
                    None
                },
                restricted: v.availability == Availability::Restricted,
            })
            .collect()
    }

    /// Prepare exact bytes for the host journal, without issuing the write.
    pub fn prepare(
        &self,
        grant: &FeatureGrant,
        operation: &str,
        changes: CollectionChanges,
    ) -> Result<CollectionWrite, Error> {
        if grant != &self.authoring.grant {
            return Err(Error::Stale);
        }
        let observation = &self.snapshot.observation;
        let revision = observation.definition_revision;
        let expected = match (self.editing, observation.live_version) {
            (CollectionEditKind::Manual, None) => {
                CollectionEditVersion::Manual {
                    definition_revision: revision,
                }
            }
            (CollectionEditKind::Live, Some(version)) => {
                CollectionEditVersion::Live {
                    definition_revision: revision,
                    version,
                }
            }
            _ => return Err(Error::Unsupported),
        };
        let mut removed = changes.removed;
        if [removed.len(), changes.added.len(), changes.moves.len()]
            .into_iter()
            .any(|n| n > WINDOW_MAX)
            || removed.len() + changes.added.len()
                > self
                    .authoring
                    .caps
                    .max_batch_edits
                    .min(COLLECTION_EDIT_LIMIT)
        {
            return Err(Error::Invalid);
        }
        removed.sort();
        let original = &self.snapshot.items;
        let existing: HashSet<_> =
            original.iter().map(|r| r.item_key.as_str()).collect();
        let removal_keys: HashSet<_> =
            removed.iter().map(String::as_str).collect();
        if removal_keys.len() != removed.len()
            || !removal_keys.is_subset(&existing)
        {
            return Err(Error::Invalid);
        }
        let survivors: Vec<_> = original
            .iter()
            .filter(|r| !removal_keys.contains(r.item_key.as_str()))
            .collect();
        let mut media: HashSet<_> =
            survivors.iter().filter_map(|r| r.media_id).collect();
        let mut keys: Vec<_> =
            survivors.iter().map(|r| r.item_key.to_string()).collect();
        let mut additions = HashSet::new();
        let mut edits: Vec<_> = removed
            .iter()
            .map(|key| CollectionEdit::Remove {
                item_key: CollectionMemberKey::from(key.as_str()),
            })
            .collect();
        for add in changes.added {
            let library = &add.route.library_id;
            let media_id = add.route.item.wire()?;
            let kind = match add.route.item.kind {
                ContentKind::Movie => MediaTypeFilter::Movie,
                ContentKind::Series => MediaTypeFilter::Series,
                ContentKind::Season => MediaTypeFilter::Season,
                ContentKind::Episode => MediaTypeFilter::Episode,
            };
            if !grant.permitted_libraries.contains(library)
                || self
                    .header
                    .library_id
                    .as_ref()
                    .is_some_and(|l| l != library)
                || !self.authoring.caps.supported_media_types.contains(&kind)
                || !self.header.add_kinds.contains(&add.route.item.kind)
            {
                return Err(Error::Stale);
            }
            if !present(&add.key, 128)
                || existing.contains(add.key.as_str())
                || !media.insert(media_id)
                || !additions.insert(add.key.clone())
            {
                return Err(Error::Invalid);
            }
            keys.push(add.key.clone());
            edits.push(CollectionEdit::Add {
                client_key: add.key,
                media_id,
                title_override: None,
            });
        }
        if keys.len() > BROWSE_MEMBER_LIMIT {
            return Err(Error::Invalid);
        }
        for change in changes.moves {
            let i = keys
                .iter()
                .position(|k| k == &change.key)
                .ok_or(Error::Invalid)?;
            let key = keys.remove(i);
            let dest = match change.before {
                Some(before) => keys
                    .iter()
                    .position(|k| k == &before)
                    .ok_or(Error::Invalid)?,
                None => keys.len(),
            };
            keys.insert(dest, key);
        }
        let title = changes
            .title
            .map(|t| title(&t))
            .transpose()?
            .filter(|t| t != &self.snapshot.state.title);
        if edits.is_empty()
            && title.is_none()
            && keys
                .iter()
                .map(String::as_str)
                .eq(original.iter().map(|v| v.item_key.as_str()))
        {
            return Err(Error::Invalid);
        }
        let order = keys
            .into_iter()
            .map(|key| {
                if additions.contains(&key) {
                    CollectionEditKey::Added { client_key: key }
                } else {
                    CollectionEditKey::Existing {
                        item_key: CollectionMemberKey::from(key),
                    }
                }
            })
            .collect();
        let (order, live_order_intent) = if self.editing
            == CollectionEditKind::Live
        {
            (
                None,
                Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys: order }),
            )
        } else {
            (Some(order), None)
        };
        let request = SaveCollectionEditsRequest {
            schema_version: VERSION,
            operation_id: id(operation)?,
            expected,
            expected_observation: observation.clone(),
            title,
            duplicate_policy: None,
            edits,
            order,
            live_order_intent,
        };
        command(
            "save_edits",
            operation,
            Some(self.header.id.clone()),
            json(&request)?,
            grant,
        )
    }
}

pub(super) fn title(value: &str) -> Result<String, Error> {
    if !present(value, 512) {
        return Err(Error::Invalid);
    }
    Ok(value.trim().to_owned())
}

pub(super) fn command(
    kind: &str,
    operation: &str,
    collection: Option<String>,
    body: Vec<u8>,
    grant: &FeatureGrant,
) -> Result<CollectionWrite, Error> {
    let result = CollectionWrite {
        kind: kind.to_owned(),
        operation: operation.to_owned(),
        collection,
        body,
    };
    result.plan(&grant.server_id)?;
    Ok(result)
}
