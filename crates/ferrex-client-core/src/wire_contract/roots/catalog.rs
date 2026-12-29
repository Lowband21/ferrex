//! Responses rendered from the server types. Both native hosts exercise
//! the same directory, continuation and audio-only plan as the desktop.
use super::{Enum, Root, STATUS, Tagging, id, references::grant, unit_enum};
use crate::{
    ResponseError,
    catalog::{
        CatalogCall, CatalogData, CatalogOptions, CatalogSession, CatalogTitle,
    },
    wire_contract::Fixture,
};
use ferrex_api_types::{
    api::types::{ApiResponse, catalog::*},
    domain::content_access::ContentAccessSnapshot,
};

fn reply<T>(value: T) -> CatalogReply<T> {
    CatalogReply {
        version: VERSION.into(),
        scope: Scope {
            server_id: id(0x5e),
            account_id: id(0xacc),
            policy_revision: 7,
            corpus_revision: 11,
        },
        value,
    }
}
fn directory() -> Directory {
    Directory {
        controls: None,
        withheld: Vec::new(),
        access: ContentAccessSnapshot {
            server_id: id(0x5e),
            account_id: id(0xacc),
            policy_revision: 7,
            corpus_revision: 11,
            permitted_library_ids: vec![
                LibraryId(id(0xa1)),
                LibraryId(id(0xa2)),
            ],
            verified_at: "2023-11-14T22:13:20Z".parse().unwrap(),
            expires_at: "2023-11-15T22:13:20Z".parse().unwrap(),
        },
        libraries: vec![
            CatalogLibrary {
                id: LibraryId(id(0xa1)),
                name: "Records".into(),
                family: LibraryFamily::Music,
                private: false,
                enabled: true,
            },
            CatalogLibrary {
                id: LibraryId(id(0xa2)),
                name: "Clips".into(),
                family: LibraryFamily::PersonalVideos,
                private: true,
                enabled: true,
            },
        ],
    }
}
fn session() -> CatalogSession {
    let body =
        serde_json::to_vec(&ApiResponse::success(reply(directory()))).unwrap();
    let CatalogData::Directory(session) = CatalogCall::directory(&grant())
        .unwrap()
        .decode(&grant(), 0, 200, None, &body)
        .unwrap()
        .data
    else {
        unreachable!()
    };
    session
}
fn song() -> Summary {
    Summary {
        target: ItemRef {
            library: LibraryId(id(0xa1)),
            item: ItemId(id(0x33)),
        },
        kind: ItemKind::Recording.code().into(),
        title: "First light".into(),
        revision: 3,
        available: true,
        byline: None,
        gap_from: None,
        cover_revision: Some(2),
    }
}
fn page() -> Page {
    let target = song().target;
    Page {
        library: target.library,
        revision: 19,
        entries: vec![song()],
        terms: Vec::new(),
        next: Some(Cursor {
            viewer_revision: None,
            filter: None,
            library: target.library,
            revision: 19,
            after: target.item,
        }),
    }
}
fn open() -> CatalogCall {
    session()
        .open(
            &CatalogTitle::from(song()),
            CatalogOptions {
                outputs: Outputs {
                    audio: true,
                    ..Outputs::default()
                },
                presentation: Presentation::Audio,
                ..CatalogOptions::default()
            },
        )
        .unwrap()
}
fn audio() -> OpenPlan {
    let target = song().target;
    let part = PartId(id(0x36));
    let edition = EditionId(id(0x34));
    OpenPlan {
        manifest: Manifest {
            target,
            kind: ItemKind::Recording,
            edition,
            rendition: RenditionId(id(0x35)),
            revision: 7,
            content: Content::Audio,
            parts: vec![Part {
                id: part,
                asset: AssetId(id(0x37)),
                asset_revision: 8,
                duration_ms: Some(180_000),
                extent: Extent::Whole,
            }],
        },
        presentation: Presentation::Audio,
        delivery: Delivery::CatalogResource,
        lease: Some(Lease {
            id: id(0x38),
            linked_listening: false,
            expires_at: "2023-11-15T02:13:20Z".parse().unwrap(),
        }),
        position: Some(SavedPosition {
            revision: 5,
            bookmark: Bookmark {
                target,
                edition,
                manifest_revision: 7,
                location: Locator::Time {
                    part,
                    offset_ms: 1_234,
                },
            },
        }),
    }
}

const VERSION_RULE: (&str, &str) =
    ("$.data.version", "catalog schema version 1");

pub(super) fn roots() -> Vec<Root> {
    vec![
        Root {
            name: "catalog_directory",
            what: "GET /api/v1/catalog/libraries, CatalogReply<Directory>",
            fixtures: || {
                vec![Fixture::success("permitted", reply(directory()))]
            },
            decode: |s, r, b| {
                let CatalogData::Directory(value) =
                    CatalogCall::directory(&grant())
                        .unwrap()
                        .decode(&grant(), 0, s, r, b)?
                        .data
                else {
                    return Err(ResponseError::Malformed);
                };
                Ok(format!("{:#?}\n", value.libraries(&grant()).unwrap()))
            },
            enums: || {
                vec![(
                    "$.data.value.libraries[].family",
                    Enum::new(
                        "LibraryFamily",
                        Tagging::Unit,
                        LibraryFamily::ALL,
                    ),
                )]
            },
            refused: &[],
            checked: &[STATUS, VERSION_RULE],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
        Root {
            name: "catalog_page",
            what: "POST /api/v1/catalog/page, CatalogReply<Page>",
            fixtures: || vec![Fixture::success("music", reply(page()))],
            decode: |s, r, b| {
                let result = session()
                    .page(&id(0xa1).to_string(), 1)
                    .unwrap()
                    .decode(&grant(), 0, s, r, b)?;
                let CatalogData::Page(value) = result.data else {
                    return Err(ResponseError::Malformed);
                };
                Ok(format!("{value:#?}\nmore = {}\n", result.next.is_some()))
            },
            enums: Vec::new,
            refused: &[],
            checked: &[STATUS, VERSION_RULE],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
        Root {
            name: "catalog_open",
            what: "POST /api/v1/catalog/open, CatalogReply<OpenPlan>",
            fixtures: || vec![Fixture::success("audio", reply(audio()))],
            decode: |s, r, b| {
                let CatalogData::Opened(plan) =
                    open().decode(&grant(), 0, s, r, b)?.data
                else {
                    return Err(ResponseError::Malformed);
                };
                let summary = plan.summary(&grant()).unwrap();
                let parts = plan.parts(&grant(), 0, 1).unwrap();
                Ok(format!("{summary:#?}\n{parts:#?}\n"))
            },
            enums: || {
                vec![
                    (
                        "$.data.value.manifest.kind",
                        Enum::new("ItemKind", Tagging::Unit, ItemKind::ALL),
                    ),
                    (
                        "$.data.value.manifest.content",
                        Enum::new("Content", Tagging::Unit, Content::ALL),
                    ),
                    (
                        "$.data.value.delivery",
                        unit_enum!(Delivery, FilmTicket, CatalogResource),
                    ),
                    (
                        "$.data.value.presentation",
                        unit_enum!(
                            Presentation,
                            Automatic,
                            Audio,
                            Video,
                            Visualize,
                            Read,
                            View
                        ),
                    ),
                    ("$.data.value.manifest.parts[].extent", extents()),
                    ("$.data.value.position.bookmark.location", locations()),
                ]
            },
            // A reply to an audio request for this recording must preserve
            // that identity, even when the host supports more experiences.
            refused: &[
                ("$.data.value.manifest.kind", "film.movie"),
                ("$.data.value.manifest.kind", "tv.series"),
                ("$.data.value.manifest.kind", "tv.season"),
                ("$.data.value.manifest.kind", "tv.episode"),
                ("$.data.value.manifest.kind", "tv.franchise"),
                ("$.data.value.manifest.kind", "personal.video"),
                ("$.data.value.manifest.kind", "creator.channel"),
                ("$.data.value.manifest.kind", "creator.upload"),
                ("$.data.value.manifest.kind", "music.release"),
                ("$.data.value.manifest.kind", "music.artist"),
                ("$.data.value.manifest.kind", "music.genre"),
                ("$.data.value.manifest.kind", "music.folder"),
                ("$.data.value.manifest.kind", "audio.book"),
                ("$.data.value.manifest.kind", "podcast.show"),
                ("$.data.value.manifest.kind", "podcast.episode"),
                ("$.data.value.manifest.kind", "book.volume"),
                ("$.data.value.manifest.kind", "comic.volume"),
                ("$.data.value.manifest.kind", "photo.image"),
                ("$.data.value.manifest.content", "video"),
                ("$.data.value.manifest.content", "pages"),
                ("$.data.value.manifest.content", "text"),
                ("$.data.value.manifest.content", "image"),
                ("$.data.value.delivery", "film_ticket"),
                ("$.data.value.presentation", "automatic"),
                ("$.data.value.presentation", "video"),
                ("$.data.value.presentation", "visualize"),
                ("$.data.value.presentation", "read"),
                ("$.data.value.presentation", "view"),
            ],
            checked: &[STATUS, VERSION_RULE],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
    ]
}
fn extents() -> Enum {
    let all = [
        Extent::Whole,
        Extent::Segment {
            start_ms: 0,
            end_ms: 5000,
        },
        Extent::Shared { ordinal: 1 },
    ];
    for e in &all {
        match e {
            Extent::Whole | Extent::Segment { .. } | Extent::Shared { .. } => {}
        }
    }
    Enum::new("Extent", Tagging::Internal("kind"), all)
}
fn locations() -> Enum {
    let part = PartId(id(0x36));
    let all = [
        Locator::Time {
            part,
            offset_ms: 1_234,
        },
        Locator::Page {
            part,
            page: 2,
            within_page_ppm: 5_000,
        },
        Locator::Text {
            part,
            fragment: None,
            progression_ppm: 500_000,
        },
    ];
    for l in &all {
        match l {
            Locator::Time { .. }
            | Locator::Page { .. }
            | Locator::Text { .. } => {}
        }
    }
    Enum::new("Locator", Tagging::Internal("kind"), all)
}
