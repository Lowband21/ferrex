//! The complete edit snapshot includes a restricted entry whose opaque
//! position must survive an unrelated addition, removal or rename.
use super::{
    STATUS, collections::directory, id, media_ids, references::grant, unit_enum,
};
use crate::{
    collections::{
        authoring::*,
        read::{CollectionDirectory, CollectionHeader},
    },
    references::{ContentId, ContentKind, ContentRoute},
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::{
        ApiResponse,
        collection_authoring::*,
        collections::{CollectionDuplicatePolicy, CollectionId},
        live_collections::{LiveCollectionPolicyState, LiveCollectionVersion},
    },
    canonical::canonical_hash,
    query::types::{MediaTypeFilter, SortBy},
    types::{MediaID, MovieID},
};

pub(super) fn capabilities_root() -> Root {
    Root {
        name: "collection_authoring",
        what: "GET /api/v1/collections/authoring-capabilities, CollectionAuthoringCapabilities",
        fixtures: || vec![Fixture::success("v1", capabilities())],
        decode: |status, retry_after, body| {
            Ok(format!(
                "{:#?}\n",
                CollectionAuthoring::decode(
                    grant(),
                    status,
                    retry_after,
                    body
                )?
                .actions()
            ))
        },
        enums: || {
            vec![
                (
                    "$.data.supported_media_types[]",
                    unit_enum!(MediaTypeFilter, Movie, Series, Season, Episode),
                ),
                ("$.data.supported_sorts[]", super::catalog_index::sorts()),
            ]
        },
        refused: &[],
        checked: &[STATUS],
        opaque: &[],
        maps: &[],
        sets: &[],
    }
}

pub(super) fn root() -> Root {
    Root {
        name: "collection_edits",
        what: "GET /api/v1/collections/{collection_id}/authoring-members, CollectionEditableSnapshot",
        fixtures: || vec![Fixture::success("restricted", snapshot())],
        decode: |status, retry_after, body| {
            let base =
                authoring().snapshot(&header(), status, retry_after, body)?;
            Ok(format!(
                "{:?}\n{}\n{:#?}\n",
                base.kind(),
                base.title(),
                base.window(0, 256)
            ))
        },
        enums: || {
            vec![
                (
                    "$.data.state.duplicate_policy",
                    unit_enum!(
                        CollectionDuplicatePolicy,
                        KeepAll,
                        DeduplicateMedia,
                        DeduplicateLogical,
                        RejectDuplicates
                    ),
                ),
                ("$.data.items[].media_id", media_ids()),
                (
                    "$.data.items[].availability",
                    unit_enum!(
                        CollectionEditableAvailability,
                        Available,
                        Unavailable,
                        Restricted
                    ),
                ),
            ]
        },
        refused: &[],
        checked: &[
            STATUS,
            (
                "$.data.items[].item_key",
                "key participates in ordered membership proof",
            ),
            (
                "$.data.observation.ordered_membership_hash",
                "hash of all ordered key-position pairs",
            ),
        ],
        opaque: &[(
            "$.data.state.definition",
            "Separate tests exercise manual, live, restricted and incompatible edit modes.",
        )],
        maps: &[],
        sets: &[],
    }
}

pub(super) fn capabilities() -> CollectionAuthoringCapabilities {
    CollectionAuthoringCapabilities {
        schema_version: 1,
        browse_query_v1: true,
        atomic_edit_v1: true,
        live_order_v1: true,
        live_order_intent_v1: true,
        terminal_operation_resolution_v1: false,
        supported_media_types: vec![
            MediaTypeFilter::Movie,
            MediaTypeFilter::Series,
            MediaTypeFilter::Episode,
        ],
        supported_sorts: vec![SortBy::Title, SortBy::ReleaseDate],
        supported_search_modes: vec!["exact_fields_v1".into()],
        max_query_members: 100_000,
        max_batch_edits: 512,
    }
}
pub(super) fn bytes(value: impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(value)).unwrap()
}
pub(super) fn authoring() -> CollectionAuthoring {
    CollectionAuthoring::decode(grant(), 200, None, &bytes(capabilities()))
        .unwrap()
}
pub(super) fn header() -> CollectionHeader {
    CollectionDirectory::new(grant())
        .unwrap()
        .decode(200, None, &bytes(directory()))
        .unwrap()
        .collections
        .remove(0)
}
pub(super) fn snapshot() -> CollectionEditableSnapshot {
    let authority = CollectionAuthoringAuthority {
        server_id: id(0x5e),
        policy_revision: 7,
        corpus_revision: 11,
    };
    let state = CollectionAuthoringState {
        schema_version: 1,
        collection_id: CollectionId(id(0xb1)),
        definition_revision: 19,
        title: "Weekend".into(),
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        definition: CollectionAuthoringDefinition::Manual,
        authority: authority.clone(),
    };
    let items = vec![
        CollectionEditableMember {
            item_key: "key-1".into(),
            position: 0,
            media_id: Some(MediaID::Movie(MovieID(id(0x101)))),
            title: Some("Arrival".into()),
            availability: CollectionEditableAvailability::Available,
        },
        CollectionEditableMember {
            item_key: "opaque".into(),
            position: 1,
            media_id: None,
            title: None,
            availability: CollectionEditableAvailability::Restricted,
        },
    ];
    let ordered_membership_hash = canonical_hash(
        &items
            .iter()
            .map(|r| (&r.item_key, r.position))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let observation = CollectionEditObservation {
        definition_revision: 19,
        authority,
        live_version: None,
        ordered_membership_hash,
        member_count: 2,
    };
    CollectionEditableSnapshot {
        schema_version: 1,
        state,
        observation,
        items,
        complete: true,
    }
}
fn edit() -> CollectionChanges {
    CollectionChanges {
        title: Some("  New name  ".into()),
        removed: vec!["key-1".into()],
        added: vec![CollectionAddition {
            key: "new".into(),
            route: ContentRoute {
                item: ContentId {
                    kind: ContentKind::Series,
                    media_id: id(0x201).to_string(),
                },
                library_id: id(0xa2).to_string(),
                series_id: None,
                season_id: None,
            },
        }],
        moves: vec![CollectionMove {
            key: "new".into(),
            before: Some("opaque".into()),
        }],
    }
}
#[test]
fn hidden_entries_and_the_complete_order_survive_edits() {
    let mut scoped = header();
    scoped.add_kinds = vec![ContentKind::Movie];
    let movies = authoring()
        .snapshot(&scoped, 200, None, &bytes(snapshot()))
        .unwrap();
    assert!(
        movies
            .prepare(&grant(), &id(1).to_string(), edit())
            .is_err()
    );
    scoped.add_kinds.push(ContentKind::Series);
    scoped.library_id = Some(id(0xa1).to_string());
    let other = authoring()
        .snapshot(&scoped, 200, None, &bytes(snapshot()))
        .unwrap();
    assert!(other.prepare(&grant(), &id(1).to_string(), edit()).is_err());
    let base = authoring()
        .snapshot(&header(), 200, None, &bytes(snapshot()))
        .unwrap();
    let command = base
        .prepare(&grant(), &id(0x777).to_string(), edit())
        .unwrap();
    let wire: SaveCollectionEditsRequest =
        serde_json::from_slice(&command.body).unwrap();
    assert_eq!(wire.title.as_deref(), Some("New name"));
    assert_eq!(wire.expected_observation, snapshot().observation);
    assert_eq!(
        wire.order,
        Some(vec![
            CollectionEditKey::Added {
                client_key: "new".into()
            },
            CollectionEditKey::Existing {
                item_key: "opaque".into()
            }
        ])
    );
    assert!(wire.live_order_intent.is_none());
    let hash =
        canonical_hash(&("collection_edits_v1", CollectionId(id(0xb1)), &wire))
            .unwrap();
    assert_eq!(command.plan(&grant().server_id).unwrap().payload_hash, hash);
    let mut stale = grant();
    stale.corpus_revision += 1;
    assert!(base.prepare(&stale, &id(1).to_string(), edit()).is_err());
    for alter in [
        (|e: &mut CollectionChanges| e.removed.push("bad".into()))
            as fn(&mut CollectionChanges),
        |e| e.removed.push("key-1".into()),
        |e| e.moves[0].before = Some("key-1".into()),
        |e| e.added[0].key = "opaque".into(),
        |e| e.added[0].route.library_id = id(8).to_string(),
        |e| e.added.push(e.added[0].clone()),
        |e| e.title = Some("あ".repeat(171)),
    ] {
        let mut change = edit();
        alter(&mut change);
        assert!(base.prepare(&grant(), &id(1).to_string(), change).is_err());
    }
}
#[test]
fn live_order_preserves_server_admission_and_needs_negotiated_intent() {
    let mut live = snapshot();
    let version = LiveCollectionVersion {
        policy: 1,
        membership: 2,
        overlay: 3,
    };
    live.observation.live_version = Some(version);
    live.state.definition = CollectionAuthoringDefinition::Live {
        version,
        policy: LiveCollectionPolicyState::ReconfigurationRequired,
        pinned: vec![],
        excluded: vec![],
        order: vec![],
    };
    let mut h = header();
    h.manual = false;
    let base = authoring()
        .snapshot(&h, 200, None, &bytes(live.clone()))
        .unwrap();
    let command = base.prepare(&grant(), &id(2).to_string(), edit()).unwrap();
    let wire: SaveCollectionEditsRequest =
        serde_json::from_slice(&command.body).unwrap();
    assert!(wire.order.is_none());
    let Some(LiveOrderIntent::SurvivorsThenAppendV1 { keys }) =
        wire.live_order_intent
    else {
        panic!("live order missing")
    };
    assert_eq!(keys.len(), 2);
    let mut old = capabilities();
    old.live_order_intent_v1 = false;
    let old =
        CollectionAuthoring::decode(grant(), 200, None, &bytes(old)).unwrap();
    let unsupported =
        old.snapshot(&h, 200, None, &bytes(live.clone())).unwrap();
    assert!(
        unsupported
            .prepare(&grant(), &id(2).to_string(), edit())
            .is_err()
    );
    live.state.definition =
        CollectionAuthoringDefinition::LiveRestricted { version };
    let restricted = authoring().snapshot(&h, 200, None, &bytes(live)).unwrap();
    assert_eq!(restricted.kind(), CollectionEditKind::ReadOnly);
}
#[test]
fn partial_or_inconsistent_observations_cannot_become_a_base() {
    let edits: &[fn(&mut CollectionEditableSnapshot)] = &[
        |s| s.complete = false,
        |s| s.items.truncate(1),
        |s| s.items[0].position = 2,
        |s| s.items[1].title = Some("withheld".into()),
        |s| s.items[1].media_id = s.items[0].media_id,
        |s| s.observation.ordered_membership_hash.clear(),
        |s| s.observation.authority.policy_revision += 1,
        |s| s.state.collection_id = CollectionId(id(0xb2)),
        |s| s.state.definition_revision += 1,
    ];
    for alter in edits {
        let mut s = snapshot();
        alter(&mut s);
        assert!(
            authoring()
                .snapshot(&header(), 200, None, &bytes(s))
                .is_err()
        );
    }
    let mut h = header();
    h.owned = false;
    assert!(authoring().members(&h).is_err());
}
