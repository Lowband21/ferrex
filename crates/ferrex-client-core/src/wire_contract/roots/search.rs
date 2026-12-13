//! Real grouping, navigation and title-range evidence, including a child
//! whose independent match outranks the series' fuzzy cast evidence.
use super::{
    STATUS, id, media_ids,
    references::{episode, grant},
};
use crate::{
    catalog_index::CatalogMediaKind,
    search::{SearchQuery, SearchRequest, SearchSection},
    wire_contract::{Enum, Fixture, Root, Tagging},
};
use ferrex_api_types::{
    api::types::{
        ApiResponse, discovery::discovery_media_stable_id, search::*,
    },
    query::types::SearchField,
    types::{LibraryId, Media, MediaID, Series, SeriesID, chrono::DateTime},
};

pub(super) fn root() -> Root {
    Root {
        name: "search",
        what: "POST /api/v1/search, GlobalSearchResponse",
        fixtures: || vec![Fixture::success("series_matches", answer())],
        decode: |status, retry_after, body| {
            Ok(format!(
                "{:#?}\n",
                search().decode(status, retry_after, body)?
            ))
        },
        enums: || {
            vec![
                ("$.data.group_type", group_types()),
                ("$.data.groups[].card.media_id", media_ids()),
                ("$.data.groups[].episodes[].card.media_id", media_ids()),
                ("$.data.groups[].primary_match.field", fields()),
                ("$.data.groups[].primary_match.tier", tiers()),
                ("$.data.groups[].episodes[].matched.field", fields()),
                ("$.data.groups[].episodes[].matched.tier", tiers()),
            ]
        },
        // This decoder fixture always represents a Series-tab request.
        refused: &[
            ("$.data.group_type", "movie"),
            ("$.data.groups[].card.media_id", "Movie"),
            ("$.data.groups[].card.media_id", "Season"),
            ("$.data.groups[].card.media_id", "Episode"),
            ("$.data.groups[].episodes[].card.media_id", "Movie"),
            ("$.data.groups[].episodes[].card.media_id", "Series"),
            ("$.data.groups[].episodes[].card.media_id", "Season"),
        ],
        checked: &[
            STATUS,
            ("$.data.groups[].id", "stable ID of the parent"),
            ("$.data.groups[].card.id", "typed identity of the parent"),
            (
                "$.data.groups[].episodes[].card.id",
                "typed identity of the episode",
            ),
            (
                "$.data.next_cursor",
                "hex-encoded cursor, at most 4096 bytes",
            ),
        ],
        opaque: &[
            (
                "$.data.groups[].card.media",
                "Full server Media. Separate tests enforce matching kind, key and library.",
            ),
            (
                "$.data.groups[].episodes[].card.media",
                "Full server Media. Separate tests enforce the parent relationship.",
            ),
        ],
        sets: &[],
        maps: &[],
    }
}

fn group_types() -> Enum {
    use GlobalSearchGroupType::*;
    let all = [Movie, Series];
    for item in &all {
        match item {
            Movie | Series => {}
        }
    }
    Enum::new("GlobalSearchGroupType", Tagging::Unit, all)
}

fn fields() -> Enum {
    use SearchField::*;
    let all = [Title, Overview, Cast, Crew, Genre, All];
    for item in &all {
        match item {
            Title | Overview | Cast | Crew | Genre | All => {}
        }
    }
    Enum::new("SearchField", Tagging::Unit, all)
}

fn tiers() -> Enum {
    use GlobalSearchMatchTier::*;
    let all = [Exact, Prefix, FullToken, StrongFuzzy];
    for item in &all {
        match item {
            Exact | Prefix | FullToken | StrongFuzzy => {}
        }
    }
    Enum::new("GlobalSearchMatchTier", Tagging::Unit, all)
}

fn query() -> SearchQuery {
    SearchQuery {
        text: "  the cafe no  ".into(),
        tab: CatalogMediaKind::Series,
        libraries: vec![id(0xa2).to_string()],
        page_size: 1,
        cursor: None,
    }
}

fn search() -> SearchRequest {
    SearchRequest::new(grant(), query()).unwrap()
}

pub(super) fn series() -> Media {
    let now = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    Media::Series(Box::new(Series {
        id: SeriesID(id(0x201)), library_id: LibraryId(id(0xa2)),
        tmdb_id: 400, title: "Winter".to_owned().into(),
        details: serde_json::from_value(serde_json::json!({
            "id":400, "name":"Winter", "first_air_date":"2021-12-01",
            "cast":[], "crew":[], "images":{"posters":[], "logos":[], "backdrops":[], "stills":[]},
            "external_ids": {}, "primary_poster_iid":id(0xc1)
        })).unwrap(),
        endpoint:"/series/1".to_owned().into(), discovered_at:now, created_at:now, theme_color:None,
    }))
}

pub(super) fn series_card() -> GlobalSearchCard {
    let media_id = MediaID::Series(SeriesID(id(0x201)));
    GlobalSearchCard {
        id: discovery_media_stable_id(&media_id),
        media_id,
        library_id: LibraryId(id(0xa2)),
        title: "Winter".into(),
        subtitle: Some("Series".into()),
        year: Some(2021),
        poster_iid: Some(id(0xc1)),
        poster_path: Some("/poster.jpg".into()),
        media: series(),
    }
}

fn answer() -> GlobalSearchResponse {
    let parent = series_card();
    let mut media = episode();
    let Media::Episode(ep) = &mut media else {
        unreachable!()
    };
    ep.details.name = "🎥 Café Noir".into();
    ep.details.primary_still_iid = Some(id(0xc2));
    let media_id = MediaID::Episode(ep.id);
    let card = GlobalSearchCard {
        id: discovery_media_stable_id(&media_id),
        media_id,
        library_id: ep.library_id,
        title: ep.details.name.clone(),
        subtitle: Some("S01E01".into()),
        year: Some(2021),
        poster_iid: ep.details.primary_still_iid,
        poster_path: Some("/still.jpg".into()),
        media,
    };
    GlobalSearchResponse {
        groups: vec![GlobalSearchGroup {
            id: parent.id.clone(),
            card: parent,
            primary_match: Some(GlobalSearchMatch {
                field: SearchField::Cast,
                tier: GlobalSearchMatchTier::StrongFuzzy,
                label: "Cast: Caro No".into(),
            }),
            episodes: vec![GlobalSearchEpisode {
                card,
                matched: GlobalSearchMatch {
                    field: SearchField::Title,
                    tier: GlobalSearchMatchTier::Prefix,
                    label: "Title match".into(),
                },
            }],
            total_matching_episodes: 1,
        }],
        total_groups: 2,
        next_cursor: Some("7b7d".into()),
        policy_revision: 7,
        group_type: Some(GlobalSearchGroupType::Series),
    }
}

#[test]
fn series_uses_group_scope_and_independent_episode_evidence() {
    let plan = search().request().unwrap();
    assert!(plan.read_only);
    assert_eq!(plan.path, "/api/v1/search");
    let sent: GlobalSearchRequest =
        serde_json::from_slice(&plan.body.unwrap()).unwrap();
    assert_eq!(sent.text, "the cafe no");
    assert_eq!(
        sent.fields,
        [SearchField::Title, SearchField::Cast, SearchField::Crew]
    );
    assert!(sent.fuzzy);
    assert_eq!(sent.filters.media_type, None);
    assert_eq!(sent.filters.library_ids, [id(0xa2)]);
    assert_eq!(sent.group_type, Some(GlobalSearchGroupType::Series));
    let decode = |a: GlobalSearchResponse| {
        search().decode(
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(a)).unwrap(),
        )
    };
    let page = decode(answer()).unwrap();
    let group = &page.groups[0];
    assert_eq!(group.section, SearchSection::Titles);
    assert!(group.parent.highlights.is_empty());
    assert_eq!(
        group.parent.subtitle,
        "Series • 2021 • Cast: Caro No • 1 matching episode"
    );
    assert_eq!(
        group.episodes[0]
            .highlights
            .iter()
            .map(|h| (h.start, h.end))
            .collect::<Vec<_>>(),
        [(5, 10), (11, 13)]
    );
    let mut episode_only = answer();
    episode_only.groups[0].primary_match = None;
    assert_eq!(
        decode(episode_only).unwrap().groups[0].parent.subtitle,
        "Series • 2021 • 1 matching episode"
    );
    let edits: &[fn(&mut GlobalSearchResponse)] = &[
        |a| a.group_type = None,
        |a| a.policy_revision += 1,
        |a| a.total_groups = 1,
        |a| a.next_cursor = None,
        |a| a.groups[0].total_matching_episodes = 2,
        |a| a.groups[0].card.media_id = MediaID::Series(SeriesID(id(2))),
        |a| a.groups[0].card.library_id = LibraryId(id(0xa1)),
        |a| {
            if let Media::Episode(ep) = &mut a.groups[0].episodes[0].card.media
            {
                ep.series_id = SeriesID(id(9));
            }
        },
        |a| a.groups[0].episodes[0].card.id.clear(),
    ];
    for edit in edits {
        let mut bad = answer();
        edit(&mut bad);
        assert!(decode(bad).is_err());
    }
}

#[test]
fn a_bad_filter_never_becomes_global_and_a_replayed_page_is_refused() {
    let make = |q| SearchRequest::new(grant(), q);
    assert!(
        make(SearchQuery {
            libraries: vec![id(3).to_string()],
            ..query()
        })
        .is_err()
    );
    assert!(
        make(SearchQuery {
            text: "あ".repeat(257),
            ..query()
        })
        .is_err()
    );
    assert!(
        make(SearchQuery {
            page_size: 101,
            ..query()
        })
        .is_err()
    );
    let next = make(SearchQuery {
        cursor: Some("7b7d".into()),
        ..query()
    })
    .unwrap();
    assert!(
        next.decode(
            200,
            None,
            &serde_json::to_vec(&ApiResponse::success(answer())).unwrap()
        )
        .is_err()
    );
}
