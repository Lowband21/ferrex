//! `GET /api/v1/native-capabilities` (the Home part) and `GET /api/v1/home`,
//! legacy and source-aware. The samples are built like the server's handlers
//! build them (handlers/native_capabilities.rs, handlers/home.rs).
use super::{STATUS, id, media_ids, unit_enum};
use crate::{
    home::{Home, HomeCapabilities, HomeChannelList, HomeRead},
    response::ResponseError,
    wire_contract::{Enum, Fixture, Root, Tagging},
};
use ferrex_api_types::{
    api::types::{
        artwork::{
            ARTWORK_SOURCE_METADATA_VERSION, ARTWORK_VERSION, ArtworkCrop,
            ArtworkImageCategory, ArtworkImageSource, ArtworkOrigin,
            ArtworkVariant,
        },
        channels::HomeChannelKindV1,
        collections::CollectionId,
        discovery::{
            DiscoveryItem, DiscoveryMediaType, DiscoveryPlaybackAction,
            DiscoveryPlaybackHint, DiscoveryRatingSummary, DiscoveryWatchState,
            DiscoveryWatchSummary, discovery_media_stable_id,
        },
        home::{
            HomeAuthority, HomeCatalogStatus, HomeChannelSlot,
            HomeChannelsCapabilityV1, HomeChannelsConfigStateV1,
            HomeChannelsConfigV1, HomeResponse, HomeRow, HomeRowKind,
            HomeRowSource, HomeRowSourceSupport, HomeRowState,
            HomeSuggestionEnrollment, HomeSuggestions, HomeTaste,
        },
        native_capabilities::{
            ArtworkServiceCapabilities, HistoryCapability,
            HomeServiceCapabilities, NativeCapabilities,
        },
    },
    types::{
        EpisodeID, MediaID, MovieID, SeasonID, SeriesID,
        chrono::{DateTime, Utc},
    },
};
use uuid::Uuid;

pub(crate) const SERVER: Uuid =
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_005e);
const POLICY: i64 = 7;
const CORPUS: i64 = 11;

/// The reads the capabilities fixtures choose.
pub(crate) fn source_aware_read() -> HomeRead {
    HomeRead {
        path: "/api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1"
            .into(),
        sources_version: 2,
        channel_resume_version: Some(1),
        item_limit: 20,
    }
}

pub(crate) fn legacy_read() -> HomeRead {
    HomeRead {
        path: "/api/v1/home?include_hidden=true&limit=20".into(),
        sources_version: 1,
        channel_resume_version: None,
        item_limit: 20,
    }
}

pub(super) fn roots() -> Vec<Root> {
    vec![
        Root {
            name: "home_capabilities",
            what: "GET /api/v1/native-capabilities, ApiResponse<NativeCapabilities> (HomeCapabilities::decode)",
            fixtures: capability_fixtures,
            decode: |status, retry_after, body| {
                Ok(format!(
                    "{:#?}\n",
                    HomeCapabilities::decode(status, retry_after, body)?
                ))
            },
            enums: Vec::new,
            refused: &[],
            checked: &[STATUS],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
        Root {
            name: "home_sources",
            what: "GET /api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1, ApiResponse<HomeResponse> (Home::decode)",
            fixtures: source_aware_fixtures,
            decode: |status, retry_after, body| {
                project(&Home::decode(
                    &source_aware_read(),
                    status,
                    retry_after,
                    body,
                )?)
            },
            enums: || {
                let mut enums = home_enums();
                enums.push((
                    "$.data.channels_config_v1",
                    channels_config_states(),
                ));
                enums.extend([
                    ("$.data.channel_slots[].kind", unit_enum!(HomeChannelKindV1, Finite, Personal)),
                    ("$.data.channel_slots[].poster.origin", unit_enum!(ArtworkOrigin, Automatic, Selected, Uploaded)),
                    ("$.data.channel_slots[].backdrop.origin", unit_enum!(ArtworkOrigin, Automatic, Selected, Uploaded)),
                    ("$.data.channel_slots[].poster.image_source", image_sources()),
                    ("$.data.channel_slots[].backdrop.image_source", image_sources()),
                    ("$.data.channel_slots[].poster.image_source<catalog>.category", image_categories()),
                    ("$.data.channel_slots[].backdrop.image_source<catalog>.category", image_categories()),
                ]);
                enums
            },
            refused: &[],
            checked: &[STATUS, ROW_KEY, ITEM_ID],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
        Root {
            name: "home_legacy",
            what: "GET /api/v1/home?include_hidden=true&limit=20, ApiResponse<HomeResponse> (Home::decode)",
            fixtures: legacy_fixtures,
            decode: |status, retry_after, body| {
                project(&Home::decode(
                    &legacy_read(),
                    status,
                    retry_after,
                    body,
                )?)
            },
            enums: home_enums,
            refused: &[
                ("$.data.rows[].kind", "channels"),
                ("$.data.rows[].source", "channels"),
            ],
            checked: &[STATUS, ROW_KEY, ITEM_ID],
            opaque: &[],
            sets: &[],
            maps: &[],
        },
    ]
}

const ROW_KEY: (&str, &str) = (
    "$.data.rows[].row_key",
    "a collection source's row is collection_<its simple UUID>; the Channels row is channels",
);
const ITEM_ID: (&str, &str) = (
    "$.data.rows[].items[].id",
    "kind:uuid of the item's media_id",
);

/// Summary, every row window and every channel list, as a host reads them.
fn project(home: &Home) -> Result<String, ResponseError> {
    let mut out = format!("{:#?}\n", home.summary());
    let mut offset = 0;
    loop {
        let window = home.rows(offset, u32::MAX);
        offset += window.rows.len() as u32;
        out.push_str(&format!("{window:#?}\n"));
        if !window.has_more {
            break;
        }
    }
    for list in [
        HomeChannelList::Row,
        HomeChannelList::Saved,
        HomeChannelList::Resume,
    ] {
        out.push_str(&format!(
            "{list:?}: {:#?}\n",
            home.channel_ids(list, 0, u32::MAX)
        ));
    }
    let placements = home.channel_placements(0, u32::MAX);
    if !placements.is_empty() {
        out.push_str(&format!("Channel placements: {placements:#?}\n"));
    }
    Ok(out)
}

fn image_categories() -> Enum {
    unit_enum!(ArtworkImageCategory, Poster, Backdrop, Thumbnail, Profile)
}

fn image_sources() -> Enum {
    use ArtworkImageSource as Source;
    let all = [
        Source::Catalog {
            category: ArtworkImageCategory::Poster,
        },
        Source::AttachedBlob,
    ];
    for source in &all {
        match source {
            Source::Catalog { .. } | Source::AttachedBlob => {}
        }
    }
    Enum::new("ArtworkImageSource", Tagging::Internal("kind"), all)
}

fn home_enums() -> Vec<(&'static str, Enum)> {
    vec![
        ("$.data.catalog_status", catalog_statuses()),
        ("$.data.rows[].kind", row_kinds()),
        ("$.data.rows[].state", row_states()),
        ("$.data.rows[].source", row_sources()),
        ("$.data.rows[].items[].media_id", media_ids()),
        ("$.data.rows[].items[].media_type", media_types()),
        ("$.data.rows[].items[].watch.state", watch_states()),
        (
            "$.data.rows[].items[].playback.target_media_type",
            media_types(),
        ),
        ("$.data.rows[].items[].playback.hint", playback_hints()),
        ("$.data.suggestions.enrollment", enrollments()),
    ]
}

// Each registry lists every variant; its match fails to compile when the
// server's enum gains one.

fn catalog_statuses() -> Enum {
    let all = [HomeCatalogStatus::Unconfigured, HomeCatalogStatus::Ready];
    for v in &all {
        match v {
            HomeCatalogStatus::Unconfigured | HomeCatalogStatus::Ready => {}
        }
    }
    Enum::new("HomeCatalogStatus", Tagging::Unit, all)
}

fn row_kinds() -> Enum {
    let all = [
        HomeRowKind::ContinueWatching,
        HomeRowKind::Collection,
        HomeRowKind::Channels,
    ];
    for v in &all {
        match v {
            HomeRowKind::ContinueWatching
            | HomeRowKind::Collection
            | HomeRowKind::Channels => {}
        }
    }
    Enum::new("HomeRowKind", Tagging::Unit, all)
}

fn row_states() -> Enum {
    use HomeRowState as S;
    let all = [S::Ready, S::Empty, S::Hidden, S::Unavailable];
    for v in &all {
        match v {
            S::Ready | S::Empty | S::Hidden | S::Unavailable => {}
        }
    }
    Enum::new("HomeRowState", Tagging::Unit, all)
}

fn row_sources() -> Enum {
    let all = [
        HomeRowSource::Operational,
        HomeRowSource::Channels {
            version: 1,
            channel_ids: vec![id(0xc1)],
        },
        HomeRowSource::Catalog {
            definition_revision: "lab-v1:catalog".into(),
        },
        HomeRowSource::Collection {
            catalog: Vec::new(),
            collection_id: CollectionId(id(0xc0)),
            definition_revision: 3,
            rule_hash: None,
            window_limit: None,
            membership_fingerprint: None,
            evaluated_at: at(0),
        },
        HomeRowSource::Unsupported,
    ];
    for v in &all {
        match v {
            HomeRowSource::Operational
            | HomeRowSource::Channels { .. }
            | HomeRowSource::Catalog { .. }
            | HomeRowSource::Collection { .. }
            | HomeRowSource::Unsupported => {}
        }
    }
    Enum::new("HomeRowSource", Tagging::Internal("kind"), all)
}

fn media_types() -> Enum {
    use DiscoveryMediaType as T;
    let all = [T::Movie, T::Series, T::Season, T::Episode];
    for v in &all {
        match v {
            T::Movie | T::Series | T::Season | T::Episode => {}
        }
    }
    Enum::new("DiscoveryMediaType", Tagging::Unit, all)
}

fn watch_states() -> Enum {
    use DiscoveryWatchState as W;
    let all = [W::Unwatched, W::InProgress, W::Completed];
    for v in &all {
        match v {
            W::Unwatched | W::InProgress | W::Completed => {}
        }
    }
    Enum::new("DiscoveryWatchState", Tagging::Unit, all)
}

fn playback_hints() -> Enum {
    use DiscoveryPlaybackHint as H;
    let all = [H::Play, H::Resume, H::NextEpisode];
    for v in &all {
        match v {
            H::Play | H::Resume | H::NextEpisode => {}
        }
    }
    Enum::new("DiscoveryPlaybackHint", Tagging::Unit, all)
}

fn enrollments() -> Enum {
    use HomeSuggestionEnrollment as E;
    let all = [E::Pending, E::Skipped, E::Configured];
    for v in &all {
        match v {
            E::Pending | E::Skipped | E::Configured => {}
        }
    }
    Enum::new("HomeSuggestionEnrollment", Tagging::Unit, all)
}

fn channels_config_states() -> Enum {
    use HomeChannelsConfigStateV1 as C;
    let all = [
        C::NotConfigured,
        C::Configured {
            config: HomeChannelsConfigV1 {
                version: 1,
                channel_ids: vec![id(0xc1)],
            },
        },
        C::Unsupported,
    ];
    for v in &all {
        match v {
            C::NotConfigured | C::Configured { .. } | C::Unsupported => {}
        }
    }
    Enum::new("HomeChannelsConfigStateV1", Tagging::Internal("state"), all)
}

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_796_500_000 + seconds, 0).expect("a fixed time")
}

/// The server's row-source support (ferrex-core `domain::home::source_support`).
pub(crate) fn source_support(source_aware: bool) -> HomeRowSourceSupport {
    HomeRowSourceSupport {
        version: 1,
        max_rows: if source_aware { 34 } else { 33 },
        max_attached_collections: 16,
        channels: Some(HomeChannelsCapabilityV1 {
            version: 1,
            read_version: 2,
            layout_version: 2,
            summary_window_limit: 20,
        }),
    }
}

/// The capabilities handler's answer.
pub(crate) fn capabilities() -> NativeCapabilities {
    NativeCapabilities {
        artwork: Some(ArtworkServiceCapabilities {
            version: ARTWORK_VERSION,
            source_metadata_version: Some(ARTWORK_SOURCE_METADATA_VERSION),
        }),
        schema_version: 1,
        server_id: SERVER,
        home: Some(HomeServiceCapabilities {
            version: 1,
            channel_resume_version: Some(1),
            row_sources: Some(source_support(true)),
        }),
        history: Some(HistoryCapability {
            version: 1,
            import_version: 1,
        }),
        discovery_progress: None,
    }
}

fn capability_fixtures() -> Vec<Fixture> {
    let older = NativeCapabilities {
        artwork: None,
        schema_version: 1,
        server_id: SERVER,
        home: Some(HomeServiceCapabilities {
            version: 1,
            channel_resume_version: None,
            row_sources: None,
        }),
        history: None,
        discovery_progress: None,
    };
    let newer_sources = NativeCapabilities {
        home: Some(HomeServiceCapabilities {
            version: 1,
            channel_resume_version: Some(2),
            row_sources: Some(HomeRowSourceSupport {
                version: 2,
                max_rows: 0,
                max_attached_collections: 0,
                channels: None,
            }),
        }),
        ..capabilities()
    };
    let no_home = NativeCapabilities {
        home: None,
        ..capabilities()
    };
    vec![
        Fixture::success("source_aware", capabilities()),
        Fixture::success("legacy_home", older),
        Fixture::success("newer_row_sources", newer_sources),
        Fixture::success("no_home", no_home),
    ]
}

/// A full item, as the catalog and collection rows project one. A full
/// literal, so a field added to DiscoveryItem fails to compile here.
fn item(media_id: MediaID, title: &str) -> DiscoveryItem {
    DiscoveryItem {
        id: discovery_media_stable_id(&media_id),
        media_id,
        media_type: DiscoveryMediaType::from(&media_id),
        title: title.into(),
        subtitle: None,
        poster_iid: Some(id(0x9000 + (media_id.as_uuid().as_u128() & 0xfff))),
        backdrop_iid: None,
        release_date: Some("2019-05-03".into()),
        release_year: Some(2019),
        runtime_minutes: Some(104),
        ratings: DiscoveryRatingSummary {
            audience: Some(7.5),
            critic: None,
        },
        watch: None,
        playback: None,
        reason: None,
    }
}

fn watch(state: DiscoveryWatchState, position: f32) -> DiscoveryWatchSummary {
    DiscoveryWatchSummary {
        state,
        progress: Some(position / 5400.0),
        position_seconds: Some(position),
        duration_seconds: Some(5400.0),
        last_watched_epoch_seconds: Some(1_796_400_000),
    }
}

fn playback(
    target: Uuid,
    kind: DiscoveryMediaType,
    hint: DiscoveryPlaybackHint,
) -> DiscoveryPlaybackAction {
    DiscoveryPlaybackAction {
        target_media_id: target,
        target_media_type: kind,
        hint,
    }
}

/// The continue-watching row: a movie to resume and a series' next episode.
fn continue_row(position: u32, items: bool) -> HomeRow {
    let mut movie = item(MediaID::Movie(MovieID(id(0x101))), "Arrival");
    movie.backdrop_iid = Some(id(0xb101));
    movie.watch = Some(watch(DiscoveryWatchState::InProgress, 1800.0));
    movie.playback = Some(playback(
        id(0x101),
        DiscoveryMediaType::Movie,
        DiscoveryPlaybackHint::Resume,
    ));
    let mut series = item(MediaID::Series(SeriesID(id(0x201))), "Severance");
    series.subtitle = Some("S2 E4".into());
    series.watch = Some(watch(DiscoveryWatchState::Unwatched, 0.0));
    series.playback = Some(playback(
        id(0x401),
        DiscoveryMediaType::Episode,
        DiscoveryPlaybackHint::NextEpisode,
    ));
    let items = if items { vec![movie, series] } else { vec![] };
    HomeRow {
        row_key: "continue_watching".into(),
        kind: HomeRowKind::ContinueWatching,
        title: "Continue watching".into(),
        reason: None,
        collection_id: None,
        definition_revision: None,
        position,
        pinned: true,
        hidden: false,
        state: if items.is_empty() {
            HomeRowState::Empty
        } else {
            HomeRowState::Ready
        },
        items,
        evaluated_at: Some(at(5)),
        can_copy: false,
        unavailable_reason: None,
        source: Some(HomeRowSource::Operational),
    }
}

/// A catalog row with a watched movie and a series.
fn catalog_row(position: u32) -> HomeRow {
    let mut movie = item(MediaID::Movie(MovieID(id(0x102))), "Paddington 2");
    movie.watch = Some(DiscoveryWatchSummary {
        state: DiscoveryWatchState::Completed,
        progress: Some(1.0),
        position_seconds: None,
        duration_seconds: None,
        last_watched_epoch_seconds: Some(1_796_300_000),
    });
    movie.playback = Some(playback(
        id(0x102),
        DiscoveryMediaType::Movie,
        DiscoveryPlaybackHint::Play,
    ));
    movie.reason = Some("Recently added".into());
    movie.ratings.critic = Some(9.1);
    let series = item(MediaID::Series(SeriesID(id(0x202))), "Andor");
    HomeRow {
        row_key: "recently_added".into(),
        kind: HomeRowKind::Collection,
        title: "Recently added".into(),
        reason: Some("New in your libraries".into()),
        collection_id: Some(CollectionId(id(0xca))),
        definition_revision: Some("lab-v1:recently-added".into()),
        position,
        pinned: false,
        hidden: false,
        state: HomeRowState::Ready,
        items: vec![movie, series],
        evaluated_at: Some(at(6)),
        can_copy: true,
        unavailable_reason: None,
        source: Some(HomeRowSource::Catalog {
            definition_revision: "lab-v1:recently-added".into(),
        }),
    }
}

/// An attached collection with a season and an episode.
fn collection_row(position: u32) -> HomeRow {
    let collection = CollectionId(id(0xc0));
    let season = item(MediaID::Season(SeasonID(id(0x301))), "Season 1");
    let mut episode =
        item(MediaID::Episode(EpisodeID(id(0x401))), "Hello, Ms. Cobel");
    episode.backdrop_iid = Some(id(0xb401));
    episode.playback = Some(playback(
        id(0x401),
        DiscoveryMediaType::Episode,
        DiscoveryPlaybackHint::Play,
    ));
    HomeRow {
        row_key: format!("collection_{}", collection.0.simple()),
        kind: HomeRowKind::Collection,
        title: "Office dramas".into(),
        reason: None,
        collection_id: Some(collection),
        definition_revision: Some("3".into()),
        position,
        pinned: false,
        hidden: false,
        state: HomeRowState::Ready,
        items: vec![season, episode],
        evaluated_at: Some(at(1)),
        can_copy: false,
        unavailable_reason: None,
        source: Some(HomeRowSource::Collection {
            catalog: Vec::new(),
            collection_id: collection,
            definition_revision: 3,
            rule_hash: Some("lab-v1:rule".into()),
            window_limit: Some(20),
            membership_fingerprint: Some("lab-v1:members".into()),
            evaluated_at: at(1),
        }),
    }
}

/// A catalog row the account hid, which the server does not evaluate.
fn hidden_row(position: u32) -> HomeRow {
    HomeRow {
        row_key: "unwatched_series".into(),
        kind: HomeRowKind::Collection,
        title: "Series to start".into(),
        reason: Some("You have not started these".into()),
        collection_id: None,
        definition_revision: None,
        position,
        pinned: false,
        hidden: true,
        state: HomeRowState::Hidden,
        items: vec![],
        evaluated_at: None,
        can_copy: true,
        unavailable_reason: None,
        source: None,
    }
}

/// A catalog row whose evaluation timed out.
fn unavailable_row(position: u32) -> HomeRow {
    HomeRow {
        row_key: "top_rated".into(),
        kind: HomeRowKind::Collection,
        title: "Top rated".into(),
        reason: Some("Rated highly by audiences".into()),
        collection_id: Some(CollectionId(id(0xcb))),
        definition_revision: Some("lab-v1:top-rated".into()),
        position,
        pinned: false,
        hidden: false,
        state: HomeRowState::Unavailable,
        items: vec![],
        evaluated_at: None,
        can_copy: true,
        unavailable_reason: Some("home_evaluation_timeout".into()),
        source: Some(HomeRowSource::Catalog {
            definition_revision: "lab-v1:top-rated".into(),
        }),
    }
}

/// The Channels row: two authorized channels of the three saved.
fn channels_row(position: u32) -> HomeRow {
    HomeRow {
        row_key: "channels".into(),
        kind: HomeRowKind::Channels,
        title: "Channels".into(),
        reason: None,
        collection_id: None,
        definition_revision: None,
        position,
        pinned: false,
        hidden: false,
        state: HomeRowState::Ready,
        items: vec![],
        evaluated_at: None,
        can_copy: false,
        unavailable_reason: None,
        source: Some(HomeRowSource::Channels {
            version: 1,
            channel_ids: vec![id(0xc1), id(0xc2)],
        }),
    }
}

fn response(
    schema_version: u32,
    catalog_status: HomeCatalogStatus,
    rows: Vec<HomeRow>,
    enrollment: HomeSuggestionEnrollment,
    channels: Option<HomeChannelsConfigStateV1>,
    continue_channel_ids: Vec<Uuid>,
) -> HomeResponse {
    HomeResponse {
        schema_version,
        server_id: SERVER,
        authority: HomeAuthority {
            policy_revision: POLICY,
            corpus_revision: CORPUS,
        },
        catalog_status,
        catalog_revision: "lab-v1:catalog-7".into(),
        layout_revision: 4,
        taste: HomeTaste {
            supported: false,
            enabled: false,
        },
        rows,
        suggestions: Some(HomeSuggestions::new(
            enrollment,
            vec!["recently_added".into(), "top_rated".into()],
        )),
        row_sources: Some(source_support(schema_version == 2)),
        channels_config_v1: channels,
        continue_channel_ids,
        channel_slots: vec![],
    }
}

/// The source-aware answer with every kind of row.
pub(crate) fn source_aware() -> HomeResponse {
    response(
        2,
        HomeCatalogStatus::Ready,
        vec![
            continue_row(0, true),
            channels_row(1),
            catalog_row(2),
            collection_row(3),
            hidden_row(4),
            unavailable_row(5),
        ],
        HomeSuggestionEnrollment::Pending,
        Some(HomeChannelsConfigStateV1::Configured {
            config: HomeChannelsConfigV1 {
                version: 1,
                channel_ids: vec![id(0xc1), id(0xc3), id(0xc2)],
            },
        }),
        vec![id(0xc3)],
    )
}

fn source_aware_fixtures() -> Vec<Fixture> {
    let mut every = source_aware();
    let art = |iid, category| ArtworkVariant {
        iid: id(iid),
        origin: ArtworkOrigin::Selected,
        crop: ArtworkCrop {
            x: 500,
            width: 9000,
            ..Default::default()
        },
        image_source: Some(ArtworkImageSource::Catalog { category }),
    };
    let resume = HomeChannelSlot {
        channel_id: id(0xc3),
        title: "Weekend films".into(),
        poster: Some(art(0xa3, ArtworkImageCategory::Poster)),
        backdrop: Some(art(0xb3, ArtworkImageCategory::Backdrop)),
        kind: HomeChannelKindV1::Finite,
        session_id: id(0xd3),
        session_revision: 7,
        position_ms: 30_000,
        duration_ms: Some(120_000),
        continue_index: Some(1),
    };
    let shelf = HomeChannelSlot {
        channel_id: id(0xc1),
        title: "Following".into(),
        poster: Some(ArtworkVariant {
            iid: id(0xa1),
            origin: ArtworkOrigin::Uploaded,
            crop: ArtworkCrop::default(),
            image_source: Some(ArtworkImageSource::AttachedBlob),
        }),
        backdrop: None,
        kind: HomeChannelKindV1::Personal,
        session_id: id(0xd1),
        session_revision: 1,
        position_ms: 0,
        duration_ms: None,
        continue_index: None,
    };
    let other = HomeChannelSlot {
        channel_id: id(0xc2),
        title: "Shorts".into(),
        session_id: id(0xd2),
        poster: None,
        ..shelf.clone()
    };
    every.channel_slots = vec![resume, shelf, other];
    let without_channels = response(
        2,
        HomeCatalogStatus::Ready,
        vec![continue_row(0, false), catalog_row(1)],
        HomeSuggestionEnrollment::Skipped,
        Some(HomeChannelsConfigStateV1::NotConfigured),
        vec![],
    );
    vec![
        Fixture::success("every_row", every),
        Fixture::success("no_channels_saved", without_channels),
    ]
}

/// The legacy answer.
pub(crate) fn legacy() -> HomeResponse {
    response(
        1,
        HomeCatalogStatus::Ready,
        vec![
            continue_row(0, true),
            catalog_row(1),
            collection_row(2),
            hidden_row(3),
        ],
        HomeSuggestionEnrollment::Configured,
        None,
        vec![],
    )
}

fn legacy_fixtures() -> Vec<Fixture> {
    let unconfigured = response(
        1,
        HomeCatalogStatus::Unconfigured,
        vec![continue_row(0, false)],
        HomeSuggestionEnrollment::Pending,
        None,
        vec![],
    );
    vec![
        Fixture::success("legacy", legacy()),
        Fixture::success("unconfigured_catalog", unconfigured),
    ]
}
