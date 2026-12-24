//! A personal list, another user's private row and a normal member page.
//! Recovery uses the separately issued edit observation, never these rows.
use super::{STATUS, id, media_ids, references::grant, unit_enum};
use crate::{
    ResponseError,
    collections::read::{
        CollectionDirectory, CollectionItems, decode_collection_detail,
    },
    wire_contract::{Fixture, Root},
};
use ferrex_api_types::{
    api::types::{ApiResponse, collections::*},
    types::{
        EpisodeID, LibraryId, MediaID, MovieID, SeasonID, SeriesID,
        chrono::DateTime,
    },
};

pub(super) fn directory_root() -> Root {
    Root {
        name: "collections",
        what: "GET /api/v1/collections, ListCollectionsResponse",
        fixtures: || vec![Fixture::success("personal", directory())],
        decode: |status, retry_after, body| {
            Ok(format!(
                "{:#?}\n",
                CollectionDirectory::new(grant()).unwrap().decode(
                    status,
                    retry_after,
                    body
                )?
            ))
        },
        enums: || {
            vec![
                (
                    "$.data.collections[].kind",
                    unit_enum!(
                        CollectionKind,
                        Manual,
                        DynamicRule,
                        TmdbList,
                        TmdbCollection,
                        System
                    ),
                ),
                (
                    "$.data.collections[].source",
                    unit_enum!(
                        CollectionSource,
                        Manual,
                        DynamicRule,
                        Tmdb,
                        System,
                        Imported
                    ),
                ),
                (
                    "$.data.collections[].owner.owner_type",
                    unit_enum!(
                        CollectionOwnerType,
                        User,
                        Device,
                        External,
                        System
                    ),
                ),
                (
                    "$.data.collections[].scope",
                    unit_enum!(CollectionScope, User, Global, Library, Shared),
                ),
                (
                    "$.data.collections[].visibility",
                    unit_enum!(
                        CollectionVisibility,
                        Private,
                        Shared,
                        Public,
                        System
                    ),
                ),
                (
                    "$.data.collections[].presentation",
                    unit_enum!(
                        CollectionPresentationMode,
                        Shelf,
                        Grid,
                        List,
                        Playlist,
                        Hero,
                        Hidden
                    ),
                ),
                (
                    "$.data.collections[].duplicate_policy",
                    unit_enum!(
                        CollectionDuplicatePolicy,
                        KeepAll,
                        DeduplicateMedia,
                        DeduplicateLogical,
                        RejectDuplicates
                    ),
                ),
            ]
        },
        refused: &[],
        checked: &[STATUS],
        opaque: &[
            (
                "$.data.collections[].media_scope",
                "The optional library fence is verified separately.",
            ),
            (
                "$.data.collections[].artwork",
                "Only the optional poster ID crosses the bridge.",
            ),
            ("$.data.collections[].theme", "Decoration is unused."),
            (
                "$.data.collections[].provenance",
                "Import metadata is unused.",
            ),
            (
                "$.data.collections[].materialization",
                "Background generation state is unused.",
            ),
        ],
        sets: &[],
        maps: &[],
    }
}

pub(super) fn members_root() -> Root {
    Root {
        name: "collection_items",
        what: "GET /api/v1/collections/{collection_id}/items, ListCollectionItemsResponse",
        fixtures: || vec![Fixture::success("normal", members())],
        decode: |status, retry_after, body| {
            Ok(format!(
                "{:#?}\n",
                items().decode(status, retry_after, body)?
            ))
        },
        enums: || {
            vec![
                ("$.data.items[].media_id", media_ids()),
                (
                    "$.data.items[].media_type",
                    unit_enum!(
                        CollectionMediaKind,
                        Movie,
                        Series,
                        Season,
                        Episode
                    ),
                ),
                (
                    "$.data.items[].availability.status",
                    unit_enum!(
                        CollectionMemberAvailabilityStatus,
                        Available,
                        Pending,
                        Missing,
                        Unavailable,
                        Tombstoned,
                        Archived
                    ),
                ),
            ]
        },
        refused: &[],
        checked: &[
            STATUS,
            (
                "$.data.items[].item_key",
                "must identify exactly the member media kind and UUID",
            ),
        ],
        opaque: &[(
            "$.data.materialization",
            "Background generation state is unused.",
        )],
        sets: &[],
        maps: &[],
    }
}

fn summary() -> CollectionSummary {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    CollectionSummary {
        identity: CollectionIdentity::for_id(CollectionId(id(0xb1))),
        title: "Weekend".into(),
        description: Some("Something short".into()),
        kind: CollectionKind::Manual,
        source: CollectionSource::Manual,
        owner: CollectionOwner {
            owner_type: CollectionOwnerType::User,
            user_id: Some(id(0xacc)),
            ..Default::default()
        },
        scope: CollectionScope::User,
        visibility: CollectionVisibility::Private,
        presentation: CollectionPresentationMode::Grid,
        media_scope: CollectionMediaScope::All,
        duplicate_policy: CollectionDuplicatePolicy::DeduplicateMedia,
        artwork: CollectionArtwork {
            poster_iid: Some(id(0xe1)),
            ..Default::default()
        },
        theme: Default::default(),
        provenance: Default::default(),
        version: CollectionVersion {
            revision: 19,
            ..Default::default()
        },
        timestamps: CollectionTimestamps {
            created_at: now,
            updated_at: now,
            archived_at: None,
        },
        item_count: 4,
        materialization: Default::default(),
    }
}
fn page(total: u64) -> CollectionPageInfo {
    CollectionPageInfo {
        limit: 250,
        total,
        next_cursor: None,
    }
}
pub(super) fn directory() -> ListCollectionsResponse {
    let mut other = summary();
    other.identity = CollectionIdentity::for_id(CollectionId(id(0xb2)));
    other.title = "Private to another user".into();
    other.owner.user_id = Some(id(0xa0));
    ListCollectionsResponse {
        collections: vec![summary(), other],
        page: page(2),
    }
}
fn members() -> ListCollectionItemsResponse {
    let mut rows = vec![
        CollectionMember::new(MediaID::Movie(MovieID(id(0x101))), "Arrival", 0),
        CollectionMember::new(
            MediaID::Series(SeriesID(id(0x201))),
            "Winter",
            1,
        ),
        CollectionMember::new(
            MediaID::Season(SeasonID(id(0x301))),
            "Season 1",
            2,
        ),
        CollectionMember::new(
            MediaID::Episode(EpisodeID(id(0x401))),
            "Unavailable snapshot",
            3,
        ),
    ];
    rows[0].subtitle = Some("2016".into());
    rows[3].availability.status =
        CollectionMemberAvailabilityStatus::Unavailable;
    ListCollectionItemsResponse {
        collection_id: CollectionId(id(0xb1)),
        items: rows,
        page: page(4),
        materialization: Default::default(),
        version: summary().version,
    }
}
fn items() -> CollectionItems {
    CollectionItems::new(&id(0xb1).to_string(), 19).unwrap()
}
fn bytes(v: impl serde::Serialize) -> Vec<u8> {
    serde_json::to_vec(&ApiResponse::success(v)).unwrap()
}

#[test]
fn sharing_keeps_audience_distinct_from_collection_ownership() {
    for (visibility, label) in [
        (CollectionVisibility::Private, "private"),
        (CollectionVisibility::Shared, "shared"),
        (CollectionVisibility::Public, "public"),
    ] {
        let mut response = directory();
        for row in &mut response.collections {
            row.visibility = visibility;
        }
        response.collections[1].owner.user_id = None;
        let rows = CollectionDirectory::new(grant())
            .unwrap()
            .decode(200, None, &bytes(response))
            .unwrap()
            .collections;
        assert!(rows[0].owned);
        assert_eq!(rows[0].visibility.as_deref(), Some(label));
        if visibility == CollectionVisibility::Private {
            assert_eq!(rows.len(), 1);
        } else {
            assert_eq!(rows.len(), 2);
            assert!(!rows[1].owned);
            assert_eq!(rows[1].visibility.as_deref(), Some(label));
        }
    }
}

#[test]
fn only_matching_normal_details_under_the_current_library_grant_are_navigable()
{
    let detail = |s| {
        let answer = GetCollectionDetailResponse {
            collection: CollectionDetail {
                summary: s,
                rule: None,
                items_preview: vec![],
                shelf_placements: vec![],
            },
        };
        decode_collection_detail(
            &grant(),
            &id(0xb1).to_string(),
            200,
            None,
            &bytes(answer),
        )
    };
    let header = detail(summary()).unwrap().unwrap();
    assert!(header.owned && header.personal && header.manual);
    let mut stale = summary();
    stale.identity = CollectionIdentity::for_id(CollectionId(id(0xb2)));
    assert!(detail(stale).is_err());
    let mut archived = summary();
    archived.timestamps.archived_at = Some(archived.timestamps.updated_at);
    assert_eq!(detail(archived).unwrap(), None);
    let mut revoked = summary();
    revoked.media_scope = CollectionMediaScope::Library {
        library_id: LibraryId(id(0xf0)),
        media_types: vec![],
    };
    assert_eq!(detail(revoked).unwrap(), None);
    let mut reader = CollectionDirectory::new(grant()).unwrap();
    assert_eq!(
        reader
            .decode(200, None, &bytes(directory()))
            .unwrap()
            .collections,
        [header]
    );
    assert!(reader.request().is_err());
}

#[test]
fn directory_continues_through_filtered_pages_and_invalidates_duplicates() {
    let mut read = CollectionDirectory::new(grant()).unwrap();
    let first = ListCollectionsResponse {
        collections: vec![],
        page: CollectionPageInfo {
            next_cursor: Some("250".into()),
            ..page(2)
        },
    };
    assert!(read.decode(200, None, &bytes(first.clone())).unwrap().more);
    let next = read.request().unwrap();
    assert_eq!(next.query[1].value, "250");
    assert!(read.decode(200, None, &bytes(first)).is_err());
    let mut duplicate = directory();
    duplicate.collections[1] = summary();
    assert!(read.decode(200, None, &bytes(duplicate)).is_err());
    let mut incomplete = directory();
    incomplete.page.total = 22;
    assert!(read.decode(200, None, &bytes(incomplete)).is_err());
    let mut last = directory();
    last.page.total = 252;
    let page = read.decode(200, None, &bytes(last)).unwrap();
    assert!(!page.more);
    assert_eq!(page.collections.len(), 1);
    assert_eq!(page.collections[0].title, "Weekend");
}

#[test]
fn directory_accounts_for_each_pages_own_filter_without_losing_coverage() {
    let mut reader = CollectionDirectory::new(grant()).unwrap();
    let partial = br#"{"status":"success","data":{"collections":[],"page":{"limit":250}}}"#;
    assert!(reader.decode(200, None, partial).is_err());
    // 502 rows before the per-page HTTP visibility filter, 1 / 0 / 1 kept.
    let mut page = directory();
    page.collections.truncate(1);
    page.page.total = 253;
    page.page.next_cursor = Some("500".into());
    assert!(reader.decode(200, None, &bytes(page.clone())).is_err());
    page.page.next_cursor = Some("250".into());
    assert!(reader.decode(200, None, &bytes(page.clone())).unwrap().more);
    page.collections.clear();
    page.page.total = 250;
    assert!(reader.decode(200, None, &bytes(page.clone())).is_err());
    page.page.next_cursor = Some("500".into());
    page.page.total = 253;
    assert!(reader.decode(200, None, &bytes(page.clone())).is_err());
    page.page.total = u64::MAX;
    assert!(reader.decode(200, None, &bytes(page.clone())).is_err());
    page.page.total = 252;
    assert!(reader.decode(200, None, &bytes(page)).unwrap().more);
    let mut last = directory();
    last.collections.remove(0);
    last.page.total = 501;
    let result = reader.decode(200, None, &bytes(last)).unwrap();
    assert!(!result.more);
    assert!(result.collections.is_empty());
    assert!(reader.request().is_err());
}

#[test]
fn no_stale_or_incomplete_snapshot_can_prove_membership() {
    let mut read = items();
    assert_eq!(read.request().unwrap().query[0].value, "normal");
    let mut first = members();
    let remaining = first.items.split_off(2);
    first.page.next_cursor = Some("2".into());
    assert!(read.decode(200, None, &bytes(first.clone())).unwrap().more);
    assert!(read.decode(200, None, &bytes(first)).is_err());
    let mut second = members();
    second.items = remaining;
    second.version.revision += 1;
    assert_eq!(
        read.decode(200, None, &bytes(second.clone())),
        Err(ResponseError::Conflict { code: None })
    );
    second.version.revision = 19;
    second.page.total = 3;
    assert!(read.decode(200, None, &bytes(second.clone())).is_err());
    second.page.total = 4;
    let final_page = read.decode(200, None, &bytes(second)).unwrap();
    assert!(!final_page.more);
    assert_eq!(final_page.items[1].title, None);
    assert!(read.request().is_err());
    let mut wrong = members();
    wrong.items[0].item_key = CollectionMemberKey::new("garbage");
    assert!(items().decode(200, None, &bytes(wrong)).is_err());
}
