//! Home: the capabilities that choose its read
//! (`GET /api/v1/native-capabilities`) and the read itself
//! (`GET /api/v1/home`, ferrex-server `handlers/home.rs`).
//!
//! The rules are Android's (`HomeTransport.kt`, `HomeController.kt`,
//! `HomeModels.kt`, `HomeChannelSources.kt`), so the two clients agree until
//! Android switches to this crate:
//! - [`HomeCapabilities::decode`] picks the read: the source-aware read
//!   (`sources_version=2`) only when the server's row sources are version 1
//!   with the one channels descriptor this client knows, and channel resume
//!   cards only on a source-aware read whose server offers version 1.
//! - [`Home::decode`] takes the read it answers and checks the answer against
//!   it: schema 1 for the legacy read and 2 for the source-aware one, each
//!   row's items within the read's limit.
//! - Unknown keys are ignored, as Android's `ignoreUnknownKeys`. Unknown
//!   values of the row, catalog, watch and playback enums fail the read, as
//!   Android's enums do. An unknown row source kind reads as
//!   [`HomeRowSource::Unsupported`], an unknown suggestions version as
//!   [`HomeSuggestions::Unsupported`], and an unknown or malformed Channels
//!   configuration as [`HomeChannelsConfig::Unsupported`], all by the server
//!   types' own Deserialize. The one rule this module adds before the server's
//!   type reads the JSON is Android's channels-descriptor rule
//!   ([`strict_channels_capability`]).
use crate::{
    WINDOW_MAX,
    response::{self, ResponseError},
};
use ferrex_api_types::{
    api::{
        routes::v1,
        types::{
            discovery::{
                DiscoveryItem, DiscoveryMediaType, DiscoveryPlaybackHint,
                DiscoveryWatchState, discovery_media_stable_id,
            },
            home as wire,
            native_capabilities::NativeCapabilities,
        },
    },
    types::MediaID,
};
use serde_json::Value;
use std::collections::HashSet;
use uuid::Uuid;

/// The most bytes a capabilities or Home response may have, as Android reads
/// them.
pub const HOME_MAX_BYTES: usize = 2 * 1024 * 1024;

/// The items a row asks for, as Android asks.
pub const HOME_ITEM_LIMIT: u32 = 20;

/// The server's own bound on `limit` (handlers/home.rs), and so on a row.
const HOME_ITEM_LIMIT_MAX: u32 = 40;

/// Rows a layout may have (ferrex-core `domain/home.rs` MAX_HOME_ROWS), plus
/// the Channels row on a source-aware read.
const HOME_ROWS_MAX: usize = 33;

/// The Channels row's key (ferrex-core `domain/home.rs` CHANNELS_ROW).
const CHANNELS_ROW: &str = "channels";

/// The bound Android puts on `catalog_revision`.
const CATALOG_REVISION_MAX_BYTES: usize = 256;

/// The largest collection window a row source may name, as Android checks.
const COLLECTION_WINDOW_MAX: u16 = 40;

/// The Home read to send: its path and what it asked for. [`Home::decode`]
/// checks the answer against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeRead {
    /// Path and query to GET, relative to the server's origin.
    pub path: String,
    /// 1 for the legacy read, 2 for the source-aware read.
    pub sources_version: u32,
    /// Some(1) when the read asks for separate channel resume cards.
    pub channel_resume_version: Option<u32>,
    /// The most items a row of the answer may carry.
    pub item_limit: u32,
}

impl HomeRead {
    fn new(sources_version: u32, channel_resume_version: Option<u32>) -> Self {
        let mut path = format!(
            "{}?include_hidden=true&limit={HOME_ITEM_LIMIT}",
            v1::home::ROOT
        );
        if sources_version == 2 {
            path.push_str("&sources_version=2");
        }
        if let Some(version) = channel_resume_version {
            path.push_str(&format!("&channel_resume_version={version}"));
        }
        Self {
            path,
            sources_version,
            channel_resume_version,
            item_limit: HOME_ITEM_LIMIT,
        }
    }
}

/// What the server's capabilities say about Home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeCapabilities {
    /// Canonical lowercase UUID. The caller checks it is the session's
    /// server before reading Home.
    pub server_id: String,
    /// The read to send, or None when this server's Home service is not one
    /// this client reads (capabilities schema or Home version other than 1).
    pub read: Option<HomeRead>,
}

impl HomeCapabilities {
    /// Decode a response of `GET /api/v1/native-capabilities` from its HTTP
    /// status, its `Retry-After` header as received (or None), and its body.
    ///
    /// Only `schema_version`, `server_id` and `home` are read. Another
    /// service's entry (artwork, history, discovery progress) cannot fail
    /// Home, as Android reads only these three.
    pub fn decode(
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let mut data =
            response::decode_json(status, retry_after, body, HOME_MAX_BYTES)?
                .ok_or(ResponseError::Malformed)?;
        if let Value::Object(map) = &mut data {
            map.retain(|key, _| {
                matches!(key.as_str(), "schema_version" | "server_id" | "home")
            });
        }
        if let Some(row_sources) = data.pointer_mut("/home/row_sources") {
            strict_channels_capability(row_sources);
        }
        let capabilities: NativeCapabilities = serde_json::from_value(data)
            .map_err(|_| ResponseError::Malformed)?;
        let read = capabilities
            .home
            .filter(|home| {
                capabilities.schema_version == 1 && home.version == 1
            })
            .map(|home| {
                let source_aware = home.row_sources.as_ref().is_some_and(
                    wire::HomeRowSourceSupport::supports_sources_v2,
                );
                let channel_resume = home
                    .channel_resume_version
                    .filter(|version| source_aware && *version == 1);
                HomeRead::new(if source_aware { 2 } else { 1 }, channel_resume)
            });
        Ok(Self {
            server_id: capabilities.server_id.to_string(),
            read,
        })
    }
}

/// Android keeps a row sources' `channels` descriptor only when it reads as
/// exactly `HomeChannelsCapabilityV1`, with no unknown key
/// (`HomeRowSourcesSerializer`). Anything else is dropped, so Home stays
/// readable and a source-aware read is never chosen for it. The server's
/// type alone would ignore an unknown key there.
fn strict_channels_capability(row_sources: &mut Value) {
    const KEYS: [&str; 4] = [
        "version",
        "read_version",
        "layout_version",
        "summary_window_limit",
    ];
    if let Value::Object(map) = row_sources {
        let exact = map.get("channels").and_then(Value::as_object).is_some_and(
            |channels| {
                channels.len() == KEYS.len()
                    && KEYS.iter().all(|key| channels.contains_key(*key))
            },
        );
        if !exact {
            map.remove("channels");
        }
    }
}

/// Whether the server's catalog has rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeCatalogStatus {
    /// No catalog rows are configured.
    Unconfigured,
    /// The catalog has rows.
    Ready,
}

/// What a row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeRowType {
    /// The account's continue-watching row.
    ContinueWatching,
    /// A catalog or attached collection row.
    Collection,
    /// The Channels row, only on a source-aware read.
    Channels,
}

/// A row's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeRowStatus {
    /// It has items.
    Ready,
    /// It has none.
    Empty,
    /// The account hid it.
    Hidden,
    /// The server could not evaluate it; see `unavailable_reason`.
    Unavailable,
}

/// The kind of media an item or playback target is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeMediaKind {
    /// A movie.
    Movie,
    /// A series.
    Series,
    /// A season.
    Season,
    /// An episode.
    Episode,
}

/// An item's watch state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeWatchStatus {
    /// Not started (or the next episode of a started series).
    Unwatched,
    /// Started.
    InProgress,
    /// Watched.
    Completed,
}

/// How to label an item's playback action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomePlayHint {
    /// Play from the start.
    Play,
    /// Resume where the account stopped.
    Resume,
    /// Play the series' next episode.
    NextEpisode,
}

/// The account's suggestion enrollment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeEnrollment {
    /// First-time choices are still to be made.
    Pending,
    /// The account skipped them.
    Skipped,
    /// The account saved its choices.
    Configured,
}

/// The server's suggestions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeSuggestions {
    /// A version this client does not read; it may not send a suggestion
    /// action.
    Unsupported {
        /// The version the server sent.
        version: u32,
    },
    /// Version 1.
    V1 {
        /// The account's enrollment.
        enrollment: HomeEnrollment,
        /// Row keys the server recommends for first-time choices.
        recommended_row_keys: Vec<String>,
    },
}

/// The server's row-source support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeRowSources {
    /// The support's version; only 1 is read.
    pub version: u32,
    /// Rows a layout may have; 0 for a version other than 1.
    pub max_rows: u32,
    /// Collections a layout may attach; 0 for a version other than 1.
    pub max_attached_collections: u32,
    /// Version 1 with the channels descriptor this client reads (version 1,
    /// read and layout version 2, summary window 20).
    pub channels_supported: bool,
}

/// The saved Channels configuration, on a source-aware read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeChannelsConfig {
    /// No Channels row is saved.
    NotConfigured,
    /// A saved selection; read it as [`HomeChannelList::Saved`].
    Configured {
        /// Channels saved, including currently unavailable ones.
        channel_count: u32,
    },
    /// An unknown or malformed configuration: Home stays readable, and the
    /// selection must not be edited.
    Unsupported,
}

/// Where a row's items come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeRowSource {
    /// Server-maintained (continue watching).
    Operational,
    /// The Channels row; read its channels as [`HomeChannelList::Row`].
    /// Never a playback permit.
    Channels {
        /// The source's version (1).
        version: u32,
        /// Currently authorized channels, in the saved order.
        channel_count: u32,
    },
    /// A catalog row.
    Catalog {
        /// The catalog definition's revision.
        definition_revision: String,
    },
    /// An attached collection.
    Collection {
        /// Canonical lowercase UUID.
        collection_id: String,
        /// The collection definition's revision.
        definition_revision: u64,
        /// The hash of the collection's rule, when it has one.
        rule_hash: Option<String>,
        /// The most members the row shows.
        window_limit: Option<u16>,
        /// The fingerprint of the evaluated membership.
        membership_fingerprint: Option<String>,
        /// Milliseconds since the Unix epoch.
        evaluated_at_ms: i64,
    },
    /// A kind this client does not read.
    Unsupported,
}

/// An item's watch state for shelf display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HomeItemWatch {
    /// The coarse state.
    pub status: HomeWatchStatus,
    /// 0 to 1.
    pub progress: Option<f32>,
    /// Seconds watched.
    pub position_seconds: Option<f32>,
    /// The item's length in seconds.
    pub duration_seconds: Option<f32>,
    /// When the account last watched it.
    pub last_watched_epoch_seconds: Option<i64>,
}

/// An item's playback action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeItemPlayback {
    /// Canonical lowercase UUID of the movie or episode to play.
    pub target_media_id: String,
    /// What the target is.
    pub target_media_kind: HomeMediaKind,
    /// How to label the action.
    pub hint: HomePlayHint,
}

/// One item of a row: display data only, with no library ID.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeItem {
    /// `kind:uuid`, stable across reads.
    pub id: String,
    /// Canonical lowercase UUID.
    pub media_id: String,
    /// What `media_id` names.
    pub media_kind: HomeMediaKind,
    /// Display title.
    pub title: String,
    /// Display subtitle, such as an episode label.
    pub subtitle: Option<String>,
    /// Canonical lowercase UUID of the poster image.
    pub poster_iid: Option<String>,
    /// Canonical lowercase UUID of the backdrop image.
    pub backdrop_iid: Option<String>,
    /// Release or air date as the metadata provider gave it.
    pub release_date: Option<String>,
    /// The year of `release_date`.
    pub release_year: Option<u16>,
    /// Runtime in minutes.
    pub runtime_minutes: Option<u32>,
    /// Audience rating.
    pub audience_rating: Option<f32>,
    /// Critic rating.
    pub critic_rating: Option<f32>,
    /// The account's watch state, when known.
    pub watch: Option<HomeItemWatch>,
    /// What to play, for an item that can start playback.
    pub playback: Option<HomeItemPlayback>,
    /// Why the item is in the row.
    pub reason: Option<String>,
}

/// A catalog card in the same order as ordinary video cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeCatalogSlot {
    /// Zero-based carousel position, with repeats.
    pub position: u16,
    /// Title and cover are qualified to a single authorized library.
    pub title: crate::catalog::CatalogTitle,
}

/// One row, with its items.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeRow {
    /// Ordered album, recording and mixed-video inserts.
    pub catalog: Vec<HomeCatalogSlot>,
    /// The row's stable key.
    pub row_key: String,
    /// What the row is.
    pub row_type: HomeRowType,
    /// Display title.
    pub title: String,
    /// Why the row is on Home.
    pub reason: Option<String>,
    /// Canonical lowercase UUID.
    pub collection_id: Option<String>,
    /// The row definition's revision.
    pub definition_revision: Option<String>,
    /// Position in the layout, 0 first.
    pub position: u32,
    /// The account pinned it.
    pub pinned: bool,
    /// The account hid it.
    pub hidden: bool,
    /// The row's state.
    pub status: HomeRowStatus,
    /// Milliseconds since the Unix epoch.
    pub evaluated_at_ms: Option<i64>,
    /// The row may be copied into a collection.
    pub can_copy: bool,
    /// The server's reason token for an unavailable row.
    pub unavailable_reason: Option<String>,
    /// Where the items come from, when the server says.
    pub source: Option<HomeRowSource>,
    /// At most the read's item limit.
    pub items: Vec<HomeItem>,
}

/// Everything about Home except its rows and channel lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeSummary {
    /// 1 or 2, as the read asked.
    pub schema_version: u32,
    /// Canonical lowercase UUID.
    pub server_id: String,
    /// The account's content-access policy revision.
    pub policy_revision: i64,
    /// The revision of the media the account may read.
    pub corpus_revision: i64,
    /// Whether the catalog has rows.
    pub catalog_status: HomeCatalogStatus,
    /// The catalog revision a layout change must name.
    pub catalog_revision: String,
    /// The layout revision a layout change must name.
    pub layout_revision: i64,
    /// The server can rank by taste.
    pub taste_supported: bool,
    /// The account enabled taste ranking.
    pub taste_enabled: bool,
    /// The server's suggestions, when it sent them.
    pub suggestions: Option<HomeSuggestions>,
    /// The server's row-source support, when it sent it.
    pub row_sources: Option<HomeRowSources>,
    /// The saved Channels configuration, on a source-aware read.
    pub channels_config: Option<HomeChannelsConfig>,
    /// The saved Channels selection may be edited: a source-aware read whose
    /// configuration agrees with its Channels row (Android's
    /// `channelsManagement`).
    pub channels_manageable: bool,
    /// Rows in Home.
    pub row_count: u32,
    /// Items in all rows.
    pub item_count: u32,
    /// Recent channels to resume, read as [`HomeChannelList::Resume`].
    pub resume_channel_count: u32,
}

/// Successive rows, whole, with at most [`WINDOW_MAX`] items in all.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeRowWindow {
    /// Position of the first row: the offset asked for, or `total` when that
    /// was past the end.
    pub offset: u32,
    /// Rows in Home.
    pub total: u32,
    /// The rows, in layout order.
    pub rows: Vec<HomeRow>,
    /// Rows remain after this window.
    pub has_more: bool,
}

/// The channel lists Home carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeChannelList {
    /// The Channels row's authorized channels.
    Row,
    /// The saved configuration's channels, including unavailable ones.
    Saved,
    /// Recent channels to resume.
    Resume,
}

/// At most [`WINDOW_MAX`] channel IDs of one list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeChannelWindow {
    /// Position of the first ID: the offset asked for, or `total` when that
    /// was past the end.
    pub offset: u32,
    /// IDs in the list.
    pub total: u32,
    /// Canonical lowercase UUIDs, in the server's order.
    pub channel_ids: Vec<String>,
    /// IDs remain after this window.
    pub has_more: bool,
}

/// The original catalog image size family, independent of its display slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeArtworkCategory {
    /// Portrait artwork.
    Poster,
    /// Wide artwork.
    Backdrop,
    /// Episode still.
    Thumbnail,
    /// Portrait of a person.
    Profile,
}

/// The image source and the crop chosen in the artwork editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeChannelArtwork {
    /// Already authorized image ID.
    pub iid: String,
    /// Catalog source size. Uploaded images use the requested display slot.
    pub category: Option<HomeArtworkCategory>,
    /// Left edge in ten-thousandths of the original width.
    pub x: u16,
    /// Top edge in ten-thousandths of the original height.
    pub y: u16,
    /// Crop width in ten-thousandths.
    pub width: u16,
    /// Crop height in ten-thousandths.
    pub height: u16,
}

pub(crate) fn channel_art(
    value: &ferrex_api_types::api::types::artwork::ArtworkVariant,
) -> Option<HomeChannelArtwork> {
    use ferrex_api_types::api::types::artwork::{
        ArtworkImageCategory as Category, ArtworkImageSource,
    };
    let category = match value.image_source? {
        ArtworkImageSource::AttachedBlob => None,
        ArtworkImageSource::Catalog { category } => Some(match category {
            Category::Poster => HomeArtworkCategory::Poster,
            Category::Backdrop => HomeArtworkCategory::Backdrop,
            Category::Thumbnail => HomeArtworkCategory::Thumbnail,
            Category::Profile => HomeArtworkCategory::Profile,
        }),
    };
    let crop = value.crop;
    Some(HomeChannelArtwork {
        iid: value.iid.to_string(),
        category,
        x: crop.x,
        y: crop.y,
        width: crop.width,
        height: crop.height,
    })
}

/// Presentation data for one visible channel. A client compares the session
/// with its separately authorized summary before showing the progress.
#[derive(Debug, Clone, PartialEq)]
pub struct HomeChannelPlacement {
    /// Canonical channel ID shared by the shelf and Resume.
    pub channel_id: String,
    /// Authorized card title while programme summaries load.
    pub title: String,
    /// Explicit channel poster, if available to this viewer.
    pub poster: Option<HomeChannelArtwork>,
    /// Explicit channel backdrop, if available to this viewer.
    pub backdrop: Option<HomeChannelArtwork>,
    /// Whether the slot represents a personal channel.
    pub personal: bool,
    /// Session that owns the programme position.
    pub session_id: String,
    /// Session revision at the time of this Home read.
    pub session_revision: u64,
    /// A saved cursor can be resumed even when duration is unknown.
    pub has_position: bool,
    /// Normalized progress when a programme has a known duration and position.
    pub progress: Option<f32>,
    /// Absolute mixed Resume position. Shelf-only channels have no index.
    pub continue_index: Option<u32>,
}

/// A decoded Home whose rows agree with the read and with each other.
///
/// [`Home::decode`] checks the response on its own, as Android's
/// `HomeController` does:
/// - the success envelope, at most [`HOME_MAX_BYTES`];
/// - `schema_version` is the read's (1 or 2), and a source-aware answer
///   carries the channels descriptor this client reads;
/// - `layout_revision` is not negative and `catalog_revision` is at most 256
///   bytes;
/// - the rows: at most 33 (34 with the Channels row, only on a source-aware
///   read), unique keys of 1 to 128 `[A-Za-z0-9_-]`, and positions exactly
///   0 to n-1;
/// - the Channels row is the one row of that kind, key or source, carries no
///   items, collection or copy, names unique non-nil channels, and is Ready
///   only with some;
/// - a collection row's key is `collection_<id>` of its source's collection,
///   which is also its `collection_id`, with a window of at most 40;
/// - each row has at most the read's item limit, and each item's `id` and
///   `media_type` agree with its `media_id`;
/// - at most 256 recommended row keys.
///
/// The caller checks against its session, from [`Home::summary`]:
/// `server_id` is the session's server, and `policy_revision` and
/// `corpus_revision` are the session's authority.
#[derive(Debug)]
pub struct Home {
    summary: HomeSummary,
    rows: Vec<HomeRow>,
    row_channels: Vec<Uuid>,
    saved_channels: Vec<Uuid>,
    resume_channels: Vec<Uuid>,
    slots: Vec<wire::HomeChannelSlot>,
}

impl Home {
    /// Decode the answer to `read` from its HTTP status, its `Retry-After`
    /// header as received (or None), and its body.
    ///
    /// The endpoint's refusals, by [`ResponseError`] and code:
    /// - `Conflict` `home_authority_changed`: the session's authority
    ///   changed while Home was read. Refresh it before reading again.
    /// - `Rejected` (422) `home_invalid_limit`,
    ///   `home_unsupported_sources_version` or
    ///   `home_unsupported_channel_resume_version`: this server does not read
    ///   the request. Read the capabilities again rather than retrying.
    /// - `Busy` (503) `home_source_timeout`: retry later.
    /// - `ServerFailure`: Home is unavailable; Android shows its error state
    ///   and waits for the user to reload.
    pub fn decode(
        read: &HomeRead,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<Self, ResponseError> {
        let mut data =
            response::decode_json(status, retry_after, body, HOME_MAX_BYTES)?
                .ok_or(ResponseError::Malformed)?;
        if let Some(row_sources) = data.pointer_mut("/row_sources") {
            strict_channels_capability(row_sources);
        }
        let home: wire::HomeResponse = serde_json::from_value(data)
            .map_err(|_| ResponseError::Malformed)?;
        Self::validated(read, home).ok_or(ResponseError::Malformed)
    }

    fn validated(read: &HomeRead, home: wire::HomeResponse) -> Option<Self> {
        let source_aware = read.sources_version == 2;
        let channels_supported = home.schema_version == 2
            && home
                .row_sources
                .as_ref()
                .is_some_and(wire::HomeRowSourceSupport::supports_sources_v2);
        if !matches!(read.sources_version, 1 | 2)
            || home.schema_version != read.sources_version
            || (source_aware && !channels_supported)
            || home.layout_revision < 0
            || home.catalog_revision.len() > CATALOG_REVISION_MAX_BYTES
        {
            return None;
        }
        let channels_row =
            home.rows.iter().any(|row| row.row_key == CHANNELS_ROW);
        if home.rows.len()
            > HOME_ROWS_MAX + usize::from(source_aware && channels_row)
            || (!source_aware && channels_row)
        {
            return None;
        }
        let mut keys = HashSet::with_capacity(home.rows.len());
        let mut positions: Vec<u32> = Vec::with_capacity(home.rows.len());
        for row in &home.rows {
            if !row_key(&row.row_key) || !keys.insert(row.row_key.as_str()) {
                return None;
            }
            positions.push(row.position);
        }
        positions.sort_unstable();
        if positions.iter().enumerate().any(|(i, p)| *p as usize != i) {
            return None;
        }
        let suggestions = match &home.suggestions {
            None => None,
            Some(suggestions) => Some(match suggestions.v1() {
                Some(v1) if v1.recommended_row_keys.len() > WINDOW_MAX => {
                    return None;
                }
                Some(v1) => HomeSuggestions::V1 {
                    enrollment: match v1.enrollment {
                        wire::HomeSuggestionEnrollment::Pending => {
                            HomeEnrollment::Pending
                        }
                        wire::HomeSuggestionEnrollment::Skipped => {
                            HomeEnrollment::Skipped
                        }
                        wire::HomeSuggestionEnrollment::Configured => {
                            HomeEnrollment::Configured
                        }
                    },
                    recommended_row_keys: v1.recommended_row_keys.clone(),
                },
                None => HomeSuggestions::Unsupported {
                    version: match suggestions {
                        wire::HomeSuggestions::V1(v1) => v1.version,
                        wire::HomeSuggestions::Unsupported { version } => {
                            *version
                        }
                    },
                },
            }),
        };

        let item_limit = read.item_limit.min(HOME_ITEM_LIMIT_MAX) as usize;
        if !home.valid_channel_slots(item_limit)
            || home.continue_channel_ids.len() > 10
            || !channel_ids_valid(&home.continue_channel_ids)
            || ((!source_aware || read.channel_resume_version != Some(1))
                && (!home.continue_channel_ids.is_empty()
                    || !home.channel_slots.is_empty()))
        {
            return None;
        }
        let mut row_channels = None;
        let mut rows = Vec::with_capacity(home.rows.len());
        for row in home.rows {
            rows.push(project_row(
                row,
                source_aware,
                item_limit,
                &mut row_channels,
            )?);
        }
        let row_channels = row_channels.unwrap_or_default();
        let (channels_config, saved_channels) = match home.channels_config_v1 {
            None => (None, Vec::new()),
            Some(wire::HomeChannelsConfigStateV1::NotConfigured) => {
                (Some(HomeChannelsConfig::NotConfigured), Vec::new())
            }
            Some(wire::HomeChannelsConfigStateV1::Configured { config }) => (
                Some(HomeChannelsConfig::Configured {
                    channel_count: config.channel_ids.len() as u32,
                }),
                config.channel_ids,
            ),
            Some(wire::HomeChannelsConfigStateV1::Unsupported) => {
                (Some(HomeChannelsConfig::Unsupported), Vec::new())
            }
        };
        // Android's `channelsManagement`: the saved selection is editable
        // only when it agrees with the row the server authorized from it.
        let has_row = rows.iter().any(|row| row.row_key == CHANNELS_ROW);
        let channels_manageable = channels_supported
            && match channels_config {
                Some(HomeChannelsConfig::NotConfigured) => !has_row,
                Some(HomeChannelsConfig::Configured { .. }) => {
                    has_row
                        && saved_channels
                            .iter()
                            .filter(|id| row_channels.contains(id))
                            .eq(row_channels.iter())
                }
                _ => false,
            };
        let item_count = rows.iter().map(|row| row.items.len()).sum::<usize>();
        let summary = HomeSummary {
            schema_version: home.schema_version,
            server_id: home.server_id.to_string(),
            policy_revision: home.authority.policy_revision,
            corpus_revision: home.authority.corpus_revision,
            catalog_status: match home.catalog_status {
                wire::HomeCatalogStatus::Unconfigured => {
                    HomeCatalogStatus::Unconfigured
                }
                wire::HomeCatalogStatus::Ready => HomeCatalogStatus::Ready,
            },
            catalog_revision: home.catalog_revision,
            layout_revision: home.layout_revision,
            taste_supported: home.taste.supported,
            taste_enabled: home.taste.enabled,
            suggestions,
            row_sources: home.row_sources.as_ref().map(|sources| {
                HomeRowSources {
                    version: sources.version,
                    max_rows: sources.max_rows,
                    max_attached_collections: sources.max_attached_collections,
                    channels_supported: sources.supports_sources_v2(),
                }
            }),
            channels_config,
            channels_manageable,
            // At most 34 rows of at most 40 items.
            row_count: rows.len() as u32,
            item_count: item_count as u32,
            resume_channel_count: home.continue_channel_ids.len() as u32,
        };
        Some(Self {
            summary,
            rows,
            row_channels,
            saved_channels,
            resume_channels: home.continue_channel_ids,
            slots: home.channel_slots,
        })
    }

    /// Everything about Home except its rows and channel lists.
    pub fn summary(&self) -> HomeSummary {
        self.summary.clone()
    }

    /// Up to `limit` whole rows from `offset`, stopping before a row that
    /// would take the window past [`WINDOW_MAX`] items. With `limit` at least
    /// 1, a window that is not past the end carries at least one row.
    pub fn rows(&self, offset: u32, limit: u32) -> HomeRowWindow {
        let total = self.rows.len();
        let start = (offset as usize).min(total);
        let mut end = start;
        let mut items = 0;
        while end < total && end - start < limit as usize {
            let row_items = self.rows[end].items.len();
            if end > start && items + row_items > WINDOW_MAX {
                break;
            }
            items += row_items;
            end += 1;
        }
        HomeRowWindow {
            offset: start as u32,
            total: total as u32,
            rows: self.rows[start..end].to_vec(),
            has_more: end < total,
        }
    }

    /// Read display slots in windows of at most 256. Older servers supply
    /// channel lists without placement information.
    pub fn channel_placements(
        &self,
        offset: u32,
        limit: u32,
    ) -> Vec<HomeChannelPlacement> {
        use ferrex_api_types::api::types::channels::HomeChannelKindV1;
        self.slots
            .iter()
            .skip(offset as usize)
            .take((limit as usize).min(WINDOW_MAX))
            .map(|slot| HomeChannelPlacement {
                channel_id: slot.channel_id.to_string(),
                title: slot.title.clone(),
                poster: slot.poster.as_ref().and_then(channel_art),
                backdrop: slot.backdrop.as_ref().and_then(channel_art),
                personal: slot.kind == HomeChannelKindV1::Personal,
                session_id: slot.session_id.to_string(),
                session_revision: slot.session_revision,
                has_position: slot.position_ms > 0,
                progress: slot.progress(),
                continue_index: slot.continue_index,
            })
            .collect()
    }

    /// At most `min(limit, WINDOW_MAX)` channel IDs of `list` from `offset`.
    pub fn channel_ids(
        &self,
        list: HomeChannelList,
        offset: u32,
        limit: u32,
    ) -> HomeChannelWindow {
        let ids = match list {
            HomeChannelList::Row => &self.row_channels,
            HomeChannelList::Saved => &self.saved_channels,
            HomeChannelList::Resume => &self.resume_channels,
        };
        let total = ids.len();
        let start = (offset as usize).min(total);
        let end = start + (limit as usize).min(WINDOW_MAX).min(total - start);
        HomeChannelWindow {
            offset: start as u32,
            total: total as u32,
            channel_ids: ids[start..end].iter().map(Uuid::to_string).collect(),
            has_more: end < total,
        }
    }
}

/// A row key Android accepts: 1 to 128 of `[A-Za-z0-9_-]`.
fn row_key(key: &str) -> bool {
    (1..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Unique, non-nil channel IDs.
fn channel_ids_valid(ids: &[Uuid]) -> bool {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.iter().all(|id| !id.is_nil() && seen.insert(*id))
}

fn project_row(
    row: wire::HomeRow,
    source_aware: bool,
    item_limit: usize,
    row_channels: &mut Option<Vec<Uuid>>,
) -> Option<HomeRow> {
    let channels_source =
        matches!(row.source, Some(wire::HomeRowSource::Channels { .. }));
    if row.kind == wire::HomeRowKind::Channels
        || row.row_key == CHANNELS_ROW
        || channels_source
    {
        let Some(wire::HomeRowSource::Channels {
            version,
            channel_ids,
        }) = &row.source
        else {
            return None;
        };
        if !source_aware
            || *version != 1
            || row.kind != wire::HomeRowKind::Channels
            || row.row_key != CHANNELS_ROW
            || !row.items.is_empty()
            || row.collection_id.is_some()
            || row.can_copy
            || !channel_ids_valid(channel_ids)
            || (row.state == wire::HomeRowState::Ready
                && channel_ids.is_empty())
        {
            return None;
        }
        *row_channels = Some(channel_ids.clone());
    }
    if let Some(wire::HomeRowSource::Collection {
        collection_id,
        window_limit,
        ..
    }) = &row.source
        && (row.row_key != format!("collection_{}", collection_id.0.simple())
            || row.collection_id != Some(*collection_id)
            || window_limit.is_some_and(|limit| limit > COLLECTION_WINDOW_MAX))
    {
        return None;
    }
    if !row.valid_catalog(item_limit) || row.items.len() > item_limit {
        return None;
    }
    if !source_aware && !row.catalog_entries().is_empty() {
        return None;
    }
    let catalog = row
        .catalog_entries()
        .iter()
        .map(|item| HomeCatalogSlot {
            position: item.position,
            title: item.summary.clone().into(),
        })
        .collect();
    let items = row
        .items
        .into_iter()
        .map(project_item)
        .collect::<Option<Vec<_>>>()?;
    Some(HomeRow {
        catalog,
        row_key: row.row_key,
        row_type: match row.kind {
            wire::HomeRowKind::ContinueWatching => {
                HomeRowType::ContinueWatching
            }
            wire::HomeRowKind::Collection => HomeRowType::Collection,
            wire::HomeRowKind::Channels => HomeRowType::Channels,
        },
        title: row.title,
        reason: row.reason,
        collection_id: row.collection_id.map(|id| id.0.to_string()),
        definition_revision: row.definition_revision,
        position: row.position,
        pinned: row.pinned,
        hidden: row.hidden,
        status: match row.state {
            wire::HomeRowState::Ready => HomeRowStatus::Ready,
            wire::HomeRowState::Empty => HomeRowStatus::Empty,
            wire::HomeRowState::Hidden => HomeRowStatus::Hidden,
            wire::HomeRowState::Unavailable => HomeRowStatus::Unavailable,
        },
        evaluated_at_ms: row.evaluated_at.map(|at| at.timestamp_millis()),
        can_copy: row.can_copy,
        unavailable_reason: row.unavailable_reason,
        source: row.source.map(|source| match source {
            wire::HomeRowSource::Operational => HomeRowSource::Operational,
            wire::HomeRowSource::Channels {
                version,
                channel_ids,
            } => HomeRowSource::Channels {
                version,
                channel_count: channel_ids.len() as u32,
            },
            wire::HomeRowSource::Catalog {
                definition_revision,
            } => HomeRowSource::Catalog {
                definition_revision,
            },
            wire::HomeRowSource::Collection {
                collection_id,
                definition_revision,
                rule_hash,
                window_limit,
                membership_fingerprint,
                evaluated_at,
                ..
            } => HomeRowSource::Collection {
                collection_id: collection_id.0.to_string(),
                definition_revision,
                rule_hash,
                window_limit,
                membership_fingerprint,
                evaluated_at_ms: evaluated_at.timestamp_millis(),
            },
            wire::HomeRowSource::Unsupported => HomeRowSource::Unsupported,
        }),
        items,
    })
}

fn media_kind(kind: DiscoveryMediaType) -> HomeMediaKind {
    match kind {
        DiscoveryMediaType::Movie => HomeMediaKind::Movie,
        DiscoveryMediaType::Series => HomeMediaKind::Series,
        DiscoveryMediaType::Season => HomeMediaKind::Season,
        DiscoveryMediaType::Episode => HomeMediaKind::Episode,
    }
}

fn project_item(item: DiscoveryItem) -> Option<HomeItem> {
    if item.id != discovery_media_stable_id(&item.media_id)
        || item.media_type != DiscoveryMediaType::from(&item.media_id)
    {
        return None;
    }
    let media_id = match item.media_id {
        MediaID::Movie(id) => id.0,
        MediaID::Series(id) => id.0,
        MediaID::Season(id) => id.0,
        MediaID::Episode(id) => id.0,
    };
    Some(HomeItem {
        id: item.id,
        media_id: media_id.to_string(),
        media_kind: media_kind(item.media_type),
        title: item.title,
        subtitle: item.subtitle,
        poster_iid: item.poster_iid.map(|id| id.to_string()),
        backdrop_iid: item.backdrop_iid.map(|id| id.to_string()),
        release_date: item.release_date,
        release_year: item.release_year,
        runtime_minutes: item.runtime_minutes,
        audience_rating: item.ratings.audience,
        critic_rating: item.ratings.critic,
        watch: item.watch.map(|watch| HomeItemWatch {
            status: match watch.state {
                DiscoveryWatchState::Unwatched => HomeWatchStatus::Unwatched,
                DiscoveryWatchState::InProgress => HomeWatchStatus::InProgress,
                DiscoveryWatchState::Completed => HomeWatchStatus::Completed,
            },
            progress: watch.progress,
            position_seconds: watch.position_seconds,
            duration_seconds: watch.duration_seconds,
            last_watched_epoch_seconds: watch.last_watched_epoch_seconds,
        }),
        playback: item.playback.map(|playback| HomeItemPlayback {
            target_media_id: playback.target_media_id.to_string(),
            target_media_kind: media_kind(playback.target_media_type),
            hint: match playback.hint {
                DiscoveryPlaybackHint::Play => HomePlayHint::Play,
                DiscoveryPlaybackHint::Resume => HomePlayHint::Resume,
                DiscoveryPlaybackHint::NextEpisode => HomePlayHint::NextEpisode,
            },
        }),
        reason: item.reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        server::app_error,
        wire_contract::roots::home::{
            capabilities, legacy, legacy_read, source_aware, source_aware_read,
            source_support,
        },
    };
    use ferrex_api_types::api::types::{
        ApiResponse, collections::CollectionId,
    };
    use serde::Serialize;
    use serde_json::json;

    fn body<T: Serialize>(data: &T) -> Vec<u8> {
        serde_json::to_vec(&ApiResponse::success(data)).unwrap()
    }

    fn edited<T: Serialize>(
        data: &T,
        edit: impl FnOnce(&mut Value),
    ) -> Vec<u8> {
        let mut value =
            serde_json::to_value(ApiResponse::success(data)).unwrap();
        edit(&mut value["data"]);
        serde_json::to_vec(&value).unwrap()
    }

    fn read_of(body: &[u8]) -> Option<HomeRead> {
        HomeCapabilities::decode(200, None, body).unwrap().read
    }

    fn decode(
        read: &HomeRead,
        home: &wire::HomeResponse,
    ) -> Result<Home, ResponseError> {
        Home::decode(read, 200, None, &body(home))
    }

    #[test]
    fn capabilities_choose_the_read_android_chooses() {
        let current = capabilities();
        let decoded =
            HomeCapabilities::decode(200, None, &body(&current)).unwrap();
        assert_eq!(decoded.server_id, "00000000-0000-4000-8000-00000000005e");
        assert_eq!(decoded.read, Some(source_aware_read()));
        let v2 = HomeRead::new(2, None);
        assert_eq!(
            v2.path,
            "/api/v1/home?include_hidden=true&limit=20&sources_version=2"
        );
        let v1 = Some(legacy_read());
        let home = |edit: fn(&mut Value)| {
            read_of(&edited(&current, |data| edit(&mut data["home"])))
        };
        // Channel resume cards only at version 1.
        assert_eq!(
            home(|h| h["channel_resume_version"] = 2.into()),
            Some(v2.clone())
        );
        assert_eq!(
            home(|h| h["channel_resume_version"] = Value::Null),
            Some(v2)
        );
        // The source-aware read needs version 1 row sources with the one
        // channels descriptor Android reads; otherwise the legacy read.
        assert_eq!(home(|h| h["row_sources"] = Value::Null), v1);
        assert_eq!(home(|h| h["row_sources"] = json!({"version": 2})), v1);
        assert_eq!(
            home(|h| h["row_sources"]["channels"]["summary_window_limit"] =
                30.into()),
            v1
        );
        assert_eq!(
            home(|h| h["row_sources"]["channels"]["read_version"] = 3.into()),
            v1
        );
        assert_eq!(
            home(|h| h["row_sources"]["channels"]["added_later"] = 1.into()),
            v1
        );
        assert_eq!(home(|h| h["row_sources"]["channels"] = Value::Null), v1);
        assert_eq!(home(|h| h["row_sources"]["channels"] = json!("v1")), v1);
        // A newer key elsewhere in the row sources changes nothing.
        assert_eq!(
            home(|h| h["row_sources"]["added_later"] = 1.into()),
            Some(source_aware_read())
        );
        // No Home this client reads.
        assert_eq!(home(|h| h["version"] = 2.into()), None);
        assert_eq!(
            read_of(&edited(&current, |d| d["home"] = Value::Null)),
            None
        );
        assert_eq!(
            read_of(&edited(&current, |d| d["schema_version"] = 2.into())),
            None
        );
        // Another service's entry cannot fail Home.
        for key in ["artwork", "history", "discovery_progress", "added_later"] {
            assert_eq!(
                read_of(&edited(&current, |d| d[key] = json!("not an object"))),
                Some(source_aware_read()),
                "{key}"
            );
        }
        // Home's own parts are the server's types.
        for edit in [
            (|d: &mut Value| d["server_id"] = "nope".into()) as fn(&mut Value),
            |d| d["home"]["version"] = "1".into(),
            |d| d["home"]["row_sources"]["version"] = Value::Null,
        ] {
            assert_eq!(
                HomeCapabilities::decode(200, None, &edited(&current, edit)),
                Err(ResponseError::Malformed)
            );
        }
    }

    #[test]
    fn the_source_aware_answer_projects() {
        let home = decode(&source_aware_read(), &source_aware()).unwrap();
        let summary = home.summary();
        assert_eq!(summary.schema_version, 2);
        assert_eq!((summary.policy_revision, summary.corpus_revision), (7, 11));
        assert_eq!(summary.row_count, 6);
        assert_eq!(summary.item_count, 6);
        assert_eq!(
            summary.channels_config,
            Some(HomeChannelsConfig::Configured { channel_count: 3 })
        );
        assert!(summary.channels_manageable);
        assert_eq!(summary.resume_channel_count, 1);
        assert_eq!(
            summary.suggestions,
            Some(HomeSuggestions::V1 {
                enrollment: HomeEnrollment::Pending,
                recommended_row_keys: vec![
                    "recently_added".into(),
                    "top_rated".into()
                ],
            })
        );
        let window = home.rows(0, u32::MAX);
        assert_eq!(
            (
                window.offset,
                window.total,
                window.rows.len(),
                window.has_more
            ),
            (0, 6, 6, false)
        );
        let channels = &window.rows[1];
        assert_eq!(channels.row_type, HomeRowType::Channels);
        assert_eq!(
            channels.source,
            Some(HomeRowSource::Channels {
                version: 1,
                channel_count: 2
            })
        );
        let resume = &window.rows[0].items[0];
        assert_eq!(resume.id, "movie:00000000-0000-4000-8000-000000000101");
        assert_eq!(resume.media_kind, HomeMediaKind::Movie);
        assert_eq!(resume.watch.unwrap().status, HomeWatchStatus::InProgress);
        assert_eq!(
            resume.playback,
            Some(HomeItemPlayback {
                target_media_id: "00000000-0000-4000-8000-000000000101".into(),
                target_media_kind: HomeMediaKind::Movie,
                hint: HomePlayHint::Resume,
            })
        );
        let ids = |list| home.channel_ids(list, 0, u32::MAX).channel_ids;
        assert_eq!(ids(HomeChannelList::Row).len(), 2);
        assert_eq!(ids(HomeChannelList::Saved).len(), 3);
        assert_eq!(
            ids(HomeChannelList::Resume),
            ["00000000-0000-4000-8000-0000000000c3"]
        );
        // A newer server's keys anywhere change nothing.
        let newer = edited(&source_aware(), |d| {
            d["added_later"] = 1.into();
            d["rows"][2]["added_later"] = 1.into();
            d["rows"][2]["items"][0]["added_later"] = json!({"x": 1});
            d["rows"][3]["source"]["added_later"] = 1.into();
            d["suggestions"]["added_later"] = 1.into();
        });
        let newer =
            Home::decode(&source_aware_read(), 200, None, &newer).unwrap();
        assert_eq!(newer.summary(), summary);
        assert_eq!(newer.rows(0, u32::MAX), window);
    }

    fn rows_of(rows: usize, items: usize) -> wire::HomeResponse {
        let template = legacy().rows[1].clone();
        let mut home = legacy();
        home.rows = (0..rows)
            .map(|n| {
                let mut row = template.clone();
                row.row_key = format!("row_{n}");
                row.position = n as u32;
                row.source = None;
                row.items =
                    (0..items).map(|_| template.items[0].clone()).collect();
                row
            })
            .collect();
        home
    }

    #[test]
    fn unknown_versions_read_as_unsupported() {
        // A suggestions version other than 1 is read without its payload,
        // and forbids sending a suggestion action (HomeSuggestionsSerializer).
        let body = edited(&source_aware(), |d| {
            d["suggestions"] =
                json!({"version": 2, "enrollment": "added_later"})
        });
        let home =
            Home::decode(&source_aware_read(), 200, None, &body).unwrap();
        assert_eq!(
            home.summary().suggestions,
            Some(HomeSuggestions::Unsupported { version: 2 })
        );
        // Row sources other than version 1 keep a legacy Home readable and
        // support nothing (HomeRowSourcesSerializer); a source-aware answer
        // needs version 1.
        let newer = edited(&legacy(), |d| {
            d["row_sources"] = json!({"version": 2, "channels": "added_later"})
        });
        let home = Home::decode(&legacy_read(), 200, None, &newer).unwrap();
        assert_eq!(
            home.summary().row_sources,
            Some(HomeRowSources {
                version: 2,
                max_rows: 0,
                max_attached_collections: 0,
                channels_supported: false,
            })
        );
        let newer = edited(&source_aware(), |d| {
            d["row_sources"] = json!({"version": 2})
        });
        assert_eq!(
            Home::decode(&source_aware_read(), 200, None, &newer).unwrap_err(),
            ResponseError::Malformed
        );
    }

    #[test]
    fn rows_cross_whole_with_at_most_256_items() {
        let home = decode(&legacy_read(), &rows_of(33, 20)).unwrap();
        assert_eq!(home.summary().item_count, 660);
        let shape = |offset, limit| {
            let window = home.rows(offset, limit);
            let items: usize =
                window.rows.iter().map(|row| row.items.len()).sum();
            assert!(items <= WINDOW_MAX);
            assert_eq!(window.total, 33);
            (window.offset, window.rows.len(), items, window.has_more)
        };
        assert_eq!(shape(0, u32::MAX), (0, 12, 240, true));
        assert_eq!(shape(12, u32::MAX), (12, 12, 240, true));
        assert_eq!(shape(24, u32::MAX), (24, 9, 180, false));
        assert_eq!(shape(0, 3), (0, 3, 60, true));
        assert_eq!(shape(0, 0), (0, 0, 0, true));
        assert_eq!(shape(32, 1), (32, 1, 20, false));
        assert_eq!(shape(33, 1), (33, 0, 0, false));
        assert_eq!(shape(u32::MAX, u32::MAX), (33, 0, 0, false));
        // Every row once, in order.
        let mut keys = Vec::new();
        let mut offset = 0;
        loop {
            let window = home.rows(offset, u32::MAX);
            offset += window.rows.len() as u32;
            keys.extend(window.rows.into_iter().map(|row| row.row_key));
            if !window.has_more {
                break;
            }
        }
        assert_eq!(
            keys,
            (0..33).map(|n| format!("row_{n}")).collect::<Vec<_>>()
        );
    }

    #[test]
    fn resume_placements_keep_media_ordinals_and_reject_incomplete_or_impossible_slots()
     {
        use ferrex_api_types::api::types::channels::HomeChannelKindV1;
        let mut response = source_aware();
        let read = source_aware_read();
        let old = decode(&read, &response).unwrap();
        assert!(old.channel_placements(0, 256).is_empty());
        let shelf = old.channel_ids(HomeChannelList::Row, 0, 256);
        let resume = response.continue_channel_ids[0];
        use ferrex_api_types::api::types::artwork::{
            ArtworkCrop, ArtworkImageSource, ArtworkOrigin, ArtworkVariant,
        };
        let slot = wire::HomeChannelSlot {
            channel_id: resume,
            title: "Morning mix".into(),
            poster: None,
            backdrop: Some(ArtworkVariant {
                iid: Uuid::from_u128(775),
                origin: ArtworkOrigin::Uploaded,
                crop: ArtworkCrop {
                    x: 500,
                    width: 9000,
                    ..Default::default()
                },
                image_source: Some(ArtworkImageSource::AttachedBlob),
            }),
            kind: HomeChannelKindV1::Personal,
            session_id: Uuid::from_u128(99),
            session_revision: 3,
            position_ms: 15_000,
            duration_ms: Some(60_000),
            continue_index: Some(1),
        };
        response.channel_slots.push(slot.clone());
        assert_eq!(
            decode(&read, &response).unwrap_err(),
            ResponseError::Malformed
        );
        for id in shelf.channel_ids {
            response.channel_slots.push(wire::HomeChannelSlot {
                channel_id: Uuid::parse_str(&id).unwrap(),
                continue_index: None,
                ..slot.clone()
            });
        }
        let home = decode(&read, &response).unwrap();
        let placements = home.channel_placements(0, 1);
        assert_eq!(placements.len(), 1);
        assert_eq!(placements[0].channel_id, resume.to_string());
        assert_eq!(placements[0].title, "Morning mix");
        let art = placements[0].backdrop.as_ref().unwrap();
        assert_eq!((art.x, art.width, art.category), (500, 9000, None));
        let selected = response.channel_slots[0].backdrop.as_mut().unwrap();
        selected.origin = ArtworkOrigin::Selected;
        selected.image_source = Some(ArtworkImageSource::Catalog {
            category: ferrex_api_types::api::types::artwork::ArtworkImageCategory::Poster,
        });
        let cropped =
            decode(&read, &response).unwrap().channel_placements(0, 1);
        let art = cropped[0].backdrop.as_ref().unwrap();
        assert_eq!(art.category, Some(HomeArtworkCategory::Poster));
        response.channel_slots[0]
            .backdrop
            .as_mut()
            .unwrap()
            .crop
            .width = 10_000;
        let no_art = decode(&read, &response).unwrap();
        assert!(no_art.channel_placements(0, 1)[0].backdrop.is_none());
        assert_eq!(no_art.rows(0, 1), old.rows(0, 1));
        response.channel_slots[0].backdrop = None;
        assert_eq!(placements[0].continue_index, Some(1));
        assert_eq!(placements[0].progress, Some(0.25));
        response.channel_slots[0].duration_ms = None;
        let amended = decode(&read, &response).unwrap();
        let unknown = amended.channel_placements(0, 1);
        assert!(unknown[0].has_position);
        assert_eq!(unknown[0].progress, None);
        assert_eq!(home.channel_placements(1, 256).len(), 2);
        assert_eq!(home.rows(0, 1), old.rows(0, 1));
        response.channel_slots[0].continue_index = Some(3);
        assert_eq!(
            decode(&read, &response).unwrap_err(),
            ResponseError::Malformed
        );
        response.channel_slots[0].continue_index = Some(1);
        response.channel_slots[1].channel_id = resume;
        assert_eq!(
            decode(&read, &response).unwrap_err(),
            ResponseError::Malformed
        );
    }

    #[test]
    fn channel_lists_cross_at_most_256_ids() {
        let saved: Vec<Uuid> =
            (1..=600).map(|n| Uuid::from_u128(0xc000 + n)).collect();
        let mut response = source_aware();
        response.channels_config_v1 =
            Some(wire::HomeChannelsConfigStateV1::Configured {
                config: wire::HomeChannelsConfigV1 {
                    version: 1,
                    channel_ids: saved.clone(),
                },
            });
        response.rows[1].source = Some(wire::HomeRowSource::Channels {
            version: 1,
            channel_ids: saved.iter().step_by(2).copied().collect(),
        });
        let home = decode(&source_aware_read(), &response).unwrap();
        assert!(home.summary().channels_manageable);
        let window = |list, offset, limit| {
            let w = home.channel_ids(list, offset, limit);
            (w.offset, w.total, w.channel_ids.len(), w.has_more)
        };
        assert_eq!(
            window(HomeChannelList::Saved, 0, u32::MAX),
            (0, 600, 256, true)
        );
        assert_eq!(
            window(HomeChannelList::Saved, 512, u32::MAX),
            (512, 600, 88, false)
        );
        assert_eq!(
            window(HomeChannelList::Row, 256, 300),
            (256, 300, 44, false)
        );
        assert_eq!(window(HomeChannelList::Resume, 5, 1), (1, 1, 0, false));
        assert_eq!(
            home.channel_ids(HomeChannelList::Saved, 599, 9).channel_ids,
            [saved[599].to_string()]
        );
    }

    #[test]
    fn the_channels_configuration_reads_as_android_reads_it() {
        let manageable = |edit: fn(&mut Value)| {
            let home = Home::decode(
                &source_aware_read(),
                200,
                None,
                &edited(&source_aware(), edit),
            )
            .unwrap();
            let summary = home.summary();
            (summary.channels_config, summary.channels_manageable)
        };
        let unsupported = (Some(HomeChannelsConfig::Unsupported), false);
        // Any deviation from the two shapes the server writes keeps Home
        // readable and forbids editing (HomeChannelsConfigStateV1).
        assert_eq!(
            manageable(|d| d["channels_config_v1"]["added_later"] = 1.into()),
            unsupported
        );
        assert_eq!(
            manageable(
                |d| d["channels_config_v1"]["config"]["added_later"] = 1.into()
            ),
            unsupported
        );
        assert_eq!(
            manageable(
                |d| d["channels_config_v1"]["config"]["version"] = 2.into()
            ),
            unsupported
        );
        assert_eq!(
            manageable(
                |d| d["channels_config_v1"]["state"] = "added_later".into()
            ),
            unsupported
        );
        assert_eq!(
            manageable(|d| d["channels_config_v1"] = json!({"state": 1})),
            unsupported
        );
        assert_eq!(
            manageable(|d| d["channels_config_v1"]["config"]["channel_ids"]
                [1] =
                "00000000-0000-0000-0000-000000000000".into()),
            unsupported
        );
        // A configuration that disagrees with the row is read, not editable.
        assert_eq!(
            manageable(|d| d["channels_config_v1"]["config"]["channel_ids"] =
                json!([
                    "00000000-0000-4000-8000-0000000000c2",
                    "00000000-0000-4000-8000-0000000000c1"
                ])),
            (
                Some(HomeChannelsConfig::Configured { channel_count: 2 }),
                false
            )
        );
        assert_eq!(
            manageable(|d| d["channels_config_v1"] =
                json!({"state": "not_configured"})),
            (Some(HomeChannelsConfig::NotConfigured), false)
        );
    }

    #[test]
    fn answers_that_disagree_with_the_read_or_themselves_are_malformed() {
        type Edit = fn(&mut wire::HomeResponse);
        let edits: &[(&str, Edit)] = &[
            ("schema 1 under the source-aware read", |h| {
                h.schema_version = 1
            }),
            ("no channels descriptor", |h| h.row_sources = None),
            ("unsupported channels descriptor", |h| {
                let mut sources = source_support(true);
                sources.channels.as_mut().unwrap().summary_window_limit = 30;
                h.row_sources = Some(sources);
            }),
            ("negative layout revision", |h| h.layout_revision = -1),
            ("long catalog revision", |h| {
                h.catalog_revision = "r".repeat(257)
            }),
            ("duplicate row key", |h| {
                h.rows[3].row_key = h.rows[2].row_key.clone()
            }),
            ("row key character", |h| {
                h.rows[4].row_key = "unwatched series".into()
            }),
            ("long row key", |h| h.rows[4].row_key = "k".repeat(129)),
            ("position gap", |h| h.rows[5].position = 6),
            ("35 rows", |h| {
                for n in h.rows.len()..35 {
                    let mut row = h.rows[4].clone();
                    row.row_key = format!("extra_{n}");
                    row.position = n as u32;
                    h.rows.push(row);
                }
            }),
            ("channels row with items", |h| {
                h.rows[1].items = h.rows[2].items.clone()
            }),
            ("channels row copyable", |h| h.rows[1].can_copy = true),
            ("channels row with a collection", |h| {
                h.rows[1].collection_id = Some(CollectionId(Uuid::max()))
            }),
            ("channels row of another kind", |h| {
                h.rows[1].kind = wire::HomeRowKind::Collection
            }),
            ("channels row without its source", |h| {
                h.rows[1].source = Some(wire::HomeRowSource::Operational)
            }),
            ("channels source on another row", |h| {
                h.rows[4].source = h.rows[1].source.clone()
            }),
            ("channels source version", |h| {
                h.rows[1].source = Some(wire::HomeRowSource::Channels {
                    version: 2,
                    channel_ids: vec![Uuid::max()],
                })
            }),
            ("duplicate channel", |h| {
                h.rows[1].source = Some(wire::HomeRowSource::Channels {
                    version: 1,
                    channel_ids: vec![Uuid::max(); 2],
                })
            }),
            ("nil channel", |h| {
                h.rows[1].source = Some(wire::HomeRowSource::Channels {
                    version: 1,
                    channel_ids: vec![Uuid::nil()],
                })
            }),
            ("ready channels row without channels", |h| {
                h.rows[1].source = Some(wire::HomeRowSource::Channels {
                    version: 1,
                    channel_ids: vec![],
                })
            }),
            ("collection row key", |h| {
                h.rows[3].row_key = "collection_other".into()
            }),
            ("collection row's collection", |h| {
                h.rows[3].collection_id = Some(CollectionId(Uuid::max()))
            }),
            ("collection window", |h| {
                if let Some(wire::HomeRowSource::Collection {
                    window_limit,
                    ..
                }) = &mut h.rows[3].source
                {
                    *window_limit = Some(41);
                }
            }),
            ("21 items", |h| {
                h.rows[2].items = vec![h.rows[2].items[0].clone(); 21]
            }),
            ("item id", |h| h.rows[2].items[0].id = "movie:other".into()),
            ("item kind", |h| {
                h.rows[2].items[0].media_type = DiscoveryMediaType::Series
            }),
            ("257 recommendations", |h| {
                h.suggestions = Some(wire::HomeSuggestions::new(
                    wire::HomeSuggestionEnrollment::Pending,
                    vec!["k".into(); 257],
                ))
            }),
        ];
        for (name, edit) in edits {
            let mut response = source_aware();
            edit(&mut response);
            assert_eq!(
                decode(&source_aware_read(), &response).unwrap_err(),
                ResponseError::Malformed,
                "{name}"
            );
        }
        // The legacy read: schema 1 and no Channels row.
        assert!(decode(&legacy_read(), &legacy()).is_ok());
        assert_eq!(
            decode(&legacy_read(), &source_aware()).unwrap_err(),
            ResponseError::Malformed
        );
        let mut channels = legacy();
        channels.rows.push(source_aware().rows[1].clone());
        channels.rows.last_mut().unwrap().position = 4;
        assert_eq!(
            decode(&legacy_read(), &channels).unwrap_err(),
            ResponseError::Malformed
        );
        // A row may carry at most what the read asked for.
        let mut small = source_aware_read();
        small.item_limit = 1;
        assert_eq!(
            decode(&small, &source_aware()).unwrap_err(),
            ResponseError::Malformed
        );
        // Unknown values of the row, catalog, watch and playback enums fail
        // the read, as Android's enums do; an unknown source kind does not.
        for (path, value) in [
            ("/catalog_status", "added_later"),
            ("/rows/2/kind", "added_later"),
            ("/rows/2/state", "added_later"),
            ("/rows/2/items/0/media_type", "added_later"),
            ("/rows/2/items/0/watch/state", "added_later"),
            ("/rows/2/items/0/playback/hint", "added_later"),
            ("/suggestions/enrollment", "added_later"),
        ] {
            let body = edited(&source_aware(), |d| {
                *d.pointer_mut(path).unwrap() = value.into()
            });
            assert_eq!(
                Home::decode(&source_aware_read(), 200, None, &body)
                    .unwrap_err(),
                ResponseError::Malformed,
                "{path}"
            );
        }
        let body = edited(&source_aware(), |d| {
            d["rows"][2]["source"]["kind"] = "added_later".into()
        });
        let home =
            Home::decode(&source_aware_read(), 200, None, &body).unwrap();
        assert_eq!(
            home.rows(2, 1).rows[0].source,
            Some(HomeRowSource::Unsupported)
        );
        let mut huge = body.clone();
        huge.resize(HOME_MAX_BYTES + 1, b' ');
        assert_eq!(
            Home::decode(&source_aware_read(), 200, None, &huge).unwrap_err(),
            ResponseError::TooLarge
        );
    }

    #[test]
    fn home_refusals_reach_the_caller_classified() {
        for (answer, expected) in [
            (
                app_error(409, "home_authority_changed"),
                ResponseError::Conflict {
                    code: Some("home_authority_changed".into()),
                },
            ),
            (
                app_error(422, "home_unsupported_sources_version"),
                ResponseError::Rejected {
                    status: 422,
                    code: Some("home_unsupported_sources_version".into()),
                },
            ),
            (
                app_error(503, "home_source_timeout"),
                ResponseError::Busy {
                    retry_after_seconds: None,
                },
            ),
            (
                app_error(500, "home_storage_unavailable"),
                ResponseError::ServerFailure { status: 500 },
            ),
        ] {
            let retry_after = answer.retry_after.as_deref();
            assert_eq!(
                Home::decode(
                    &source_aware_read(),
                    answer.status,
                    retry_after,
                    &answer.body
                )
                .unwrap_err(),
                expected
            );
            assert_eq!(
                HomeCapabilities::decode(
                    answer.status,
                    retry_after,
                    &answer.body
                )
                .unwrap_err(),
                expected
            );
        }
    }
}
