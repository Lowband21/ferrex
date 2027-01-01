//! One scoped request handle drives both native clients. Derive remote
//! records against the Rust projections so mismatches fail at build time.
use ferrex_client_core::{
    ResponseError,
    catalog::{
        CatalogCall, CatalogChanges, CatalogChoice, CatalogControls,
        CatalogCue, CatalogData, CatalogDetail as NativeCatalogDetail,
        CatalogDownload, CatalogFolder, CatalogImage, CatalogInvalidation,
        CatalogLineup, CatalogListAction, CatalogListEntry, CatalogLocation,
        CatalogLyricSelection, CatalogManaged, CatalogNotes,
        CatalogOfflineEvent, CatalogOptions, CatalogPart, CatalogPlacement,
        CatalogPlan, CatalogPlayback, CatalogPlaylist, CatalogPlaylistAccess,
        CatalogPlaylists, CatalogReceipt, CatalogRecipient, CatalogRelated,
        CatalogRepeat, CatalogResource, CatalogRule, CatalogSession,
        CatalogSlot, CatalogSource, CatalogSync, CatalogTarget, CatalogTheme,
        CatalogTimeline, CatalogTitle, CatalogVideoSelection, CatalogWindow,
        Credit, CueTrack, LyricLine, LyricTrack, LyricWord, Lyrics, Marker,
        MarkerKind, MusicRoom, OpenedCatalogItem, Outputs, Presentation,
        RoomAction, ScanReport, UploadInfo, ViewerFacts, catalog_version,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
    references::ContentId,
};
use std::sync::Arc;

#[uniffi::remote(Record)]
pub struct CatalogVideoSelection {
    pub item: String,
    pub file: String,
    pub episode: bool,
}

#[uniffi::remote(Record)]
pub struct MusicRoom {
    pub key: String,
    pub name: String,
    pub volume: bool,
}

#[uniffi::remote(Enum)]
pub enum RoomAction {
    Replace,
    Append,
    Pause,
    Resume,
    Next,
    Stop,
    Previous,
    BackTen,
    ForwardTen,
    Quieter,
    Louder,
    Transfer,
}

#[uniffi::remote(Record)]
pub struct CatalogRule {
    pub view: String,
    pub query: String,
    pub minimum_rating: u8,
    pub favorites_only: bool,
    pub unplayed_only: bool,
}
#[uniffi::remote(Record)]
pub struct CatalogPlaylist {
    pub library: String,
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub rule: Option<CatalogRule>,
    pub imported: bool,
    pub access: Option<CatalogPlaylistAccess>,
}
#[uniffi::remote(Record)]
pub struct CatalogPlaylistAccess {
    pub owner: bool,
    pub visibility: String,
    pub shared_progress: bool,
    pub record_listens: bool,
    pub smart: bool,
    pub station: String,
}
#[uniffi::remote(Record)]
pub struct CatalogListEntry {
    pub id: String,
    pub title: CatalogTitle,
}
#[uniffi::remote(Record)]
pub struct CatalogPlaylists {
    pub library: String,
    pub lists: Vec<CatalogPlaylist>,
    pub entries: Vec<CatalogListEntry>,
}
#[uniffi::remote(Enum)]
pub enum CatalogListAction {
    Index,
    Read {
        list: CatalogPlaylist,
    },
    Create {
        name: String,
        items: Vec<CatalogTarget>,
        rule: Option<CatalogRule>,
    },
    Rename {
        list: CatalogPlaylist,
        name: String,
    },
    Append {
        list: CatalogPlaylist,
        items: Vec<CatalogTarget>,
    },
    Move {
        list: CatalogPlaylist,
        entry: String,
        before: Option<String>,
    },
    Remove {
        list: CatalogPlaylist,
        entry: String,
    },
    Delete {
        list: CatalogPlaylist,
    },
    ReviseRule {
        list: CatalogPlaylist,
        name: String,
        rule: CatalogRule,
    },
}

#[uniffi::remote(Record)]
pub struct CatalogPlayback {
    pub part: String,
    pub video: bool,
    pub clip_start_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub resume_ms: Option<u64>,
    pub revision: i64,
    pub audio_kbps: Option<u16>,
}

#[uniffi::export]
#[allow(clippy::too_many_arguments)]
pub fn catalog_range(
    first: u64,
    last: u64,
    status: u16,
    version: String,
    content_range: String,
    media_type: String,
    count: u64,
) -> Result<u64, FeatureRequestError> {
    ferrex_client_core::catalog::catalog_range(
        first,
        last,
        status,
        &version,
        &content_range,
        &media_type,
        count,
    )
}

#[uniffi::remote(Record)]
pub struct CatalogDownload {
    pub permit: String,
    pub installation: String,
    pub server: String,
    pub account: String,
    pub policy_revision: i64,
    pub corpus_revision: i64,
    pub issued_ms: i64,
    pub expires_ms: i64,
    pub byte_len: u64,
    pub media_type: String,
    pub manifest_revision: i64,
    pub asset_revision: i64,
    pub edition: String,
    pub rendition: String,
    pub title: CatalogTitle,
    pub playback: CatalogPlayback,
    pub media: Option<CatalogNotes>,
    pub album: Option<String>,
}

#[uniffi::remote(Record)]
pub struct CatalogOfflineEvent {
    pub operation_id: String,
    pub installation: String,
    pub permit: String,
    pub target: CatalogTarget,
    pub observed_ms: i64,
    pub played_ms: u64,
    pub source_ms: u64,
    pub expected_revision: i64,
    pub write_position: bool,
    pub finished: bool,
}

#[uniffi::remote(Record)]
pub struct CatalogSync {
    pub operation_id: String,
    pub revision: Option<i64>,
}

#[uniffi::remote(Record)]
pub struct CatalogControls {
    pub anime_profiles: Vec<String>,
    pub create: bool,
    pub presets: Vec<String>,
    pub offline_days: u8,
    /// This login may request device copies of profile videos.
    pub profile_downloads: bool,
    /// A full login may save and reopen an ordered queue.
    pub resume_queue: bool,
    pub scan: bool,
    pub owned: Vec<String>,
}
#[uniffi::remote(Record)]
pub struct CatalogSource {
    pub name: String,
    pub selectable: bool,
}
#[uniffi::remote(Record)]
pub struct CatalogRecipient {
    pub account_id: String,
    pub username: String,
    pub revision: i64,
    pub shared: bool,
    pub eligible: bool,
}
#[uniffi::remote(Record)]
pub struct ScanReport {
    pub inspected: u64,
    pub published: u64,
    pub awaiting_review: u64,
    pub unchanged: u64,
    pub unavailable: u64,
    pub quarantined: u64,
    pub warnings: u64,
}
#[uniffi::remote(Enum)]
pub enum CatalogManaged {
    Folders {
        parent: String,
        entries: Vec<CatalogSource>,
    },
    Created {
        library: String,
    },
    Scanned {
        library: String,
        report: ScanReport,
    },
    People {
        library: String,
        entries: Vec<CatalogRecipient>,
    },
    Shared {
        library: String,
        account_id: String,
        shared: bool,
    },
}

#[uniffi::remote(Record)]
pub struct Credit {
    pub role: String,
    pub name: String,
}

#[uniffi::remote(Record)]
pub struct UploadInfo {
    pub site: String,
    pub external_id: String,
    pub channel_id: Option<String>,
    pub playlist_id: Option<String>,
    pub playlist_position: Option<i32>,
}

#[uniffi::remote(Record)]
pub struct Outputs {
    pub audio: bool,
    pub video: bool,
    pub visualization: bool,
    pub pages: bool,
    pub text: bool,
    pub image: bool,
}

#[uniffi::remote(Enum)]
pub enum Presentation {
    Automatic,
    Audio,
    Video,
    Visualize,
    Read,
    View,
}

#[uniffi::remote(Record)]
pub struct CatalogFolder {
    pub id: String,
    pub name: String,
    pub family: String,
    pub is_private: bool,
    pub enabled: bool,
}

#[uniffi::remote(Record)]
pub struct CatalogTarget {
    pub library: String,
    pub item: String,
}

#[uniffi::remote(Record)]
pub struct CatalogTitle {
    pub target: CatalogTarget,
    pub kind: String,
    pub title: String,
    pub revision: i64,
    pub available: bool,
    pub cover_path: Option<String>,
    /// Compact release or track context for lists.
    pub byline: Option<String>,
    /// Predecessor across a numbering gap. Stop before automatically jumping.
    pub gap_from: Option<String>,
}

// Preserve the existing portable record while the desktop reads richer metadata.
#[derive(Debug, uniffi::Record)]
pub struct CatalogShelf {
    pub key: String,
    pub label: String,
    pub titles: Vec<CatalogTitle>,
}

// Native hosts only request cursor pages. Preserve their record layout
// independently of desktop grid metadata, including nested child pages.
#[derive(Debug, uniffi::Record)]
pub struct CatalogPage {
    pub library: String,
    pub revision: i64,
    pub titles: Vec<CatalogTitle>,
    /// Search refinements for the selected metadata field.
    pub terms: Vec<String>,
}

impl From<ferrex_client_core::catalog::CatalogPage> for CatalogPage {
    fn from(page: ferrex_client_core::catalog::CatalogPage) -> Self {
        Self {
            library: page.library,
            revision: page.revision,
            titles: page.titles,
            terms: page.terms,
        }
    }
}

#[uniffi::remote(Record)]
pub struct CatalogInvalidation {
    pub target: CatalogTarget,
    pub revision: i64,
    pub removed: bool,
}

#[uniffi::remote(Record)]
pub struct CatalogChanges {
    pub library: String,
    pub head: i64,
    pub through: i64,
    pub reset: bool,
    pub entries: Vec<CatalogInvalidation>,
}

#[uniffi::remote(Record)]
pub struct CatalogPlacement {
    pub id: String,
    pub child: CatalogTarget,
    pub edition: Option<String>,
    pub position: u32,
}

#[derive(Debug, uniffi::Record)]
pub struct CatalogChildren {
    pub parent: CatalogTarget,
    pub scheme: String,
    pub revision: i64,
    pub entries: Vec<CatalogPlacement>,
    pub page: Option<CatalogPage>,
}

#[uniffi::remote(Record)]
pub struct CatalogChoice {
    pub edition: String,
    pub rendition: String,
    pub label: Option<String>,
    pub content: String,
    pub available: bool,
    pub playable: bool,
    pub whole_file: bool,
}

#[uniffi::remote(Record)]
pub struct CatalogImage {
    pub slot: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
}

#[uniffi::remote(Record)]
pub struct LyricWord {
    pub at_ms: u64,
    pub start: u32,
    pub end: u32,
}
#[uniffi::remote(Record)]
pub struct LyricLine {
    pub at_ms: Option<u64>,
    pub text: String,
    pub words: Vec<LyricWord>,
}
#[uniffi::remote(Record)]
pub struct LyricTrack {
    pub language: String,
    pub sheet: Lyrics,
}
#[uniffi::remote(Record)]
pub struct Lyrics {
    pub offset_ms: i32,
    pub lines: Vec<LyricLine>,
}
#[uniffi::remote(Enum)]
pub enum MarkerKind {
    Opening,
    Ending,
    Recap,
    Preview,
    PostCredits,
}
#[uniffi::remote(Record)]
pub struct Marker {
    pub kind: MarkerKind,
    pub start_ms: u64,
    pub end_ms: u64,
}
#[uniffi::remote(Record)]
pub struct CatalogRelated {
    pub item: String,
    pub title: String,
    pub video: bool,
    pub same_timeline: bool,
}
#[uniffi::remote(Record)]
pub struct ViewerFacts {
    pub revision: i64,
    pub favorite: bool,
    pub rating: u8,
    pub plays: u64,
    pub position_ms: Option<u64>,
    pub finished: bool,
    pub dialogue: Option<String>,
    pub watch_order: Option<String>,
    pub hide_episode_titles: bool,
    pub inherited_dialogue: Option<String>,
    pub lyric_offset_ms: i32,
}
#[uniffi::remote(Record)]
pub struct CueTrack {
    pub number: u16,
    pub title: String,
    pub performer: Option<String>,
    pub start_ms: u64,
}
#[uniffi::remote(Record)]
pub struct CatalogNotes {
    pub viewer: Option<ViewerFacts>,
    pub rooms: Vec<MusicRoom>,
    pub video: bool,
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub genres: Vec<String>,
    pub disc: Option<u16>,
    pub track: Option<u16>,
    pub quality: String,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub track_level: u16,
    pub album_level: u16,
    pub track_gain_mdb: Option<i32>,
    pub album_gain_mdb: Option<i32>,
    pub track_peak: Option<u32>,
    pub album_peak: Option<u32>,
    pub descriptors: Vec<String>,
    pub aliases: Vec<String>,
    pub synopsis: Option<String>,
    pub series: Option<String>,
    pub episode: Option<String>,
    pub absolute: Option<String>,
    pub season: Option<u16>,
    pub languages: Vec<String>,
    pub subtitles: Vec<String>,
    pub cue_tracks: Vec<CueTrack>,
    pub lyrics: Option<Lyrics>,
    pub lyric_language: Option<String>,
    pub lyric_tracks: Vec<LyricTrack>,
    pub markers: Vec<Marker>,
    pub related: Vec<CatalogRelated>,
    #[uniffi(default=None)]
    pub aac_frames: Option<u64>,
}

#[uniffi::remote(Record)]
pub struct CatalogTheme {
    pub role: String,
    pub song: CatalogTitle,
}

// Keep the portable record stable. The optional overview is a UI hint
// and never determines permission to open a playback or download request.
#[derive(Debug, uniffi::Record)]
pub struct CatalogDetail {
    pub themes: Vec<CatalogTheme>,
    pub collection_video: Option<String>,
    pub media: Option<CatalogNotes>,
    pub summary: CatalogTitle,
    pub orderings: Vec<String>,
    pub choices: Vec<CatalogChoice>,
    pub credits: Vec<Credit>,
    pub more_credits: bool,
    pub artwork: Vec<CatalogImage>,
    pub uploaded: Option<UploadInfo>,
    pub published_on: Option<String>,
    pub album: Option<String>,
}

impl From<NativeCatalogDetail> for CatalogDetail {
    fn from(detail: NativeCatalogDetail) -> Self {
        Self {
            themes: detail.themes,
            collection_video: detail.collection_video,
            media: detail.media,
            summary: detail.summary,
            orderings: detail.orderings,
            choices: detail.choices,
            credits: detail.credits,
            more_credits: detail.more_credits,
            artwork: detail.artwork,
            uploaded: detail.uploaded,
            published_on: detail.published_on,
            album: detail.album,
        }
    }
}
impl From<CatalogDetail> for NativeCatalogDetail {
    fn from(detail: CatalogDetail) -> Self {
        Self {
            overview: None,
            themes: detail.themes,
            collection_video: detail.collection_video,
            media: detail.media,
            summary: detail.summary,
            orderings: detail.orderings,
            choices: detail.choices,
            credits: detail.credits,
            more_credits: detail.more_credits,
            artwork: detail.artwork,
            uploaded: detail.uploaded,
            published_on: detail.published_on,
            album: detail.album,
        }
    }
}

#[uniffi::remote(Record)]
pub struct CatalogReceipt {
    pub operation_id: String,
    pub revision: i64,
}

#[uniffi::remote(Record)]
pub struct CatalogOptions {
    pub outputs: Outputs,
    pub presentation: Presentation,
    pub edition: Option<String>,
    pub rendition: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum CatalogLocation {
    Time {
        part: String,
        offset_ms: u64,
    },
    Page {
        part: String,
        page: u32,
        within_page_ppm: u32,
    },
    Text {
        part: String,
        fragment: Option<String>,
        progression_ppm: u32,
    },
}

#[uniffi::remote(Record)]
pub struct CatalogPlan {
    pub target: CatalogTarget,
    pub edition: String,
    pub rendition: String,
    pub manifest_revision: i64,
    pub content: String,
    pub presentation: Presentation,
    pub part_count: u32,
    pub film_ticket: bool,
    pub position_revision: i64,
    pub resume: Option<CatalogLocation>,
}

#[uniffi::remote(Record)]
pub struct CatalogPart {
    pub id: String,
    pub asset: String,
    pub asset_revision: i64,
    pub duration_ms: Option<u64>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub shared_ordinal: Option<u32>,
}

#[uniffi::remote(Record)]
pub struct CatalogResource {
    pub path: String,
    pub lease_header: String,
    pub lease_value: String,
    pub expires_ms: i64,
}

#[uniffi::remote(Record)]
pub struct CatalogTimeline {
    pub source_start_ms: u64,
    pub source_end_ms: Option<u64>,
    pub resume_source_ms: Option<u64>,
    pub shared_file: bool,
    pub audio: bool,
    pub video_surface: bool,
    pub visualize: bool,
}

#[derive(Debug, uniffi::Object)]
pub struct CatalogRequestHandle(CatalogCall);
#[derive(Debug, uniffi::Object)]
pub struct CatalogSessionHandle(CatalogSession);
#[derive(Debug, uniffi::Object)]
pub struct CatalogPlanHandle(OpenedCatalogItem);

#[derive(Debug, uniffi::Record)]
pub struct CatalogDispatch {
    pub version_header: String,
    pub version: String,
    pub request: FeatureRequest,
}
#[derive(Debug, uniffi::Enum)]
pub enum CatalogValue {
    Directory {
        session: Arc<CatalogSessionHandle>,
    },
    Managed {
        result: CatalogManaged,
    },
    Playlists {
        page: CatalogPlaylists,
    },
    DeviceQueue,
    Queue {
        lineup: Option<Arc<CatalogLineupHandle>>,
        position_ms: Option<u64>,
    },
    Shelves {
        rows: Vec<CatalogShelf>,
    },
    Page {
        page: CatalogPage,
    },
    Changes {
        changes: CatalogChanges,
    },
    Children {
        children: CatalogChildren,
    },
    Detail {
        detail: CatalogDetail,
    },
    Opened {
        plan: Arc<CatalogPlanHandle>,
    },
    Receipt {
        receipt: CatalogReceipt,
    },
    Download {
        copy: CatalogDownload,
    },
    Synced {
        receipt: CatalogSync,
    },
}
#[derive(Debug, uniffi::Record)]
pub struct CatalogResult {
    pub value: CatalogValue,
    pub next: Option<Arc<CatalogRequestHandle>>,
}

fn handle(call: CatalogCall) -> Arc<CatalogRequestHandle> {
    Arc::new(CatalogRequestHandle(call))
}
#[uniffi::export]
impl CatalogRequestHandle {
    #[uniffi::constructor]
    pub fn directory(
        grant: FeatureGrant,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        CatalogCall::directory(&grant).map(handle)
    }
    pub fn request(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogDispatch, FeatureRequestError> {
        let (version_header, version) = catalog_version();
        Ok(CatalogDispatch {
            version_header,
            version,
            request: self.0.request(&current)?,
        })
    }
    pub fn decode(
        &self,
        current: FeatureGrant,
        now_ms: i64,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<CatalogResult, ResponseError> {
        let answer = self.0.decode(
            &current,
            now_ms,
            status,
            retry_after.as_deref(),
            &body,
        )?;
        let value = match answer.data {
            CatalogData::Directory(session) => CatalogValue::Directory {
                session: Arc::new(CatalogSessionHandle(session)),
            },
            CatalogData::Shelves(rows) => CatalogValue::Shelves {
                rows: rows
                    .into_iter()
                    .map(|row| CatalogShelf {
                        key: row.key,
                        label: row.label,
                        titles: row.titles,
                    })
                    .collect(),
            },
            CatalogData::Playlists(page) => CatalogValue::Playlists { page },
            CatalogData::DeviceQueue => CatalogValue::DeviceQueue,
            CatalogData::Queue {
                lineup,
                position_ms,
            } => CatalogValue::Queue {
                lineup: lineup.map(|l| {
                    Arc::new(CatalogLineupHandle(std::sync::Mutex::new(l)))
                }),
                position_ms,
            },
            CatalogData::Managed(result) => CatalogValue::Managed { result },
            CatalogData::Page(page) => CatalogValue::Page { page: page.into() },
            CatalogData::Changes(changes) => CatalogValue::Changes { changes },
            CatalogData::Children(children) => CatalogValue::Children {
                children: CatalogChildren {
                    parent: children.parent,
                    scheme: children.scheme,
                    revision: children.revision,
                    entries: children.entries,
                    page: children.page.map(Into::into),
                },
            },
            CatalogData::Detail(detail) => CatalogValue::Detail {
                detail: detail.into(),
            },
            CatalogData::Opened(plan) => CatalogValue::Opened {
                plan: Arc::new(CatalogPlanHandle(plan)),
            },
            CatalogData::Download(copy) => {
                CatalogValue::Download { copy: *copy }
            }
            CatalogData::Sync(receipt) => CatalogValue::Synced { receipt },
            CatalogData::Receipt(receipt) => CatalogValue::Receipt { receipt },
        };
        Ok(CatalogResult {
            value,
            next: answer.next.map(handle),
        })
    }
}

#[uniffi::export]
impl CatalogSessionHandle {
    pub fn move_queue(
        &self,
        library: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.move_queue(&library).map(handle)
    }
    pub fn resume_queue(
        &self,
        library: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.resume_queue(&library).map(handle)
    }
    pub fn download(
        &self,
        current: FeatureGrant,
        plan: Arc<CatalogPlanHandle>,
        detail: CatalogDetail,
        installation: String,
        now_ms: i64,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .download(&current, &plan.0, &detail.into(), &installation, now_ms)
            .map(handle)
    }
    pub fn synchronize(
        &self,
        current: FeatureGrant,
        sample: CatalogOfflineEvent,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.synchronize(&current, &sample).map(handle)
    }
    pub fn reference(
        &self,
        current: FeatureGrant,
        title: CatalogTitle,
    ) -> Result<ContentId, FeatureRequestError> {
        self.0.reference(&current, &title)
    }
    pub fn for_download(
        &self,
        detail: CatalogDetail,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.for_download(&detail.into()).map(handle)
    }
    pub fn play_in_group(
        &self,
        detail: CatalogDetail,
        station: String,
        occurrence: String,
        rendition: String,
        file: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .play_in_group(
                &detail.into(),
                &station,
                &occurrence,
                &rendition,
                &file,
            )
            .map(handle)
    }
    pub fn play(
        &self,
        detail: CatalogDetail,
        rendition: Option<String>,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .play(&detail.into(), rendition.as_deref())
            .map(handle)
    }
    pub fn cover(
        &self,
        title: CatalogTitle,
        current: FeatureGrant,
    ) -> Result<String, FeatureRequestError> {
        self.0.cover(&title, &current)
    }
    pub fn controls(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogControls, FeatureRequestError> {
        self.0.controls(&current)
    }
    pub fn playlists(
        &self,
        library: String,
        action: CatalogListAction,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.playlists(&library, action).map(handle)
    }
    pub fn episode_titles(
        &self,
        target: CatalogTarget,
        viewer: ViewerFacts,
        hide: bool,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.episode_titles(&target, &viewer, hide).map(handle)
    }
    pub fn choose_order(
        &self,
        target: CatalogTarget,
        viewer: ViewerFacts,
        scheme: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.choose_order(&target, &viewer, scheme).map(handle)
    }

    pub fn room(
        &self,
        target: CatalogTarget,
        room: MusicRoom,
        action: RoomAction,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.room(&target, room, action).map(handle)
    }

    pub fn transfer_room(
        &self,
        target: CatalogTarget,
        source: MusicRoom,
        destination: MusicRoom,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .transfer_room(&target, source, destination)
            .map(handle)
    }

    pub fn edit_viewer(
        &self,
        target: CatalogTarget,
        revision: i64,
        favorite: bool,
        rating: u8,
        lyric_offset_ms: i32,
        dialogue: Option<String>,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .edit_viewer(
                &target,
                revision,
                favorite,
                rating,
                lyric_offset_ms,
                dialogue,
            )
            .map(handle)
    }
    pub fn sources(
        &self,
        family: String,
        parent: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.sources(&family, &parent).map(handle)
    }
    pub fn add(
        &self,
        family: String,
        name: String,
        roots: Vec<String>,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.add(&family, &name, roots).map(handle)
    }
    pub fn discover(
        &self,
        query: Option<String>,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.discover(query.as_deref()).map(handle)
    }

    pub fn browse(
        &self,
        library: String,
        view: String,
        query: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.browse(&library, &view, &query).map(handle)
    }
    pub fn folders(
        &self,
        parent: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.folders(&parent).map(handle)
    }
    pub fn create(
        &self,
        name: String,
        roots: Vec<String>,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.create(&name, roots).map(handle)
    }
    pub fn scan(
        &self,
        library: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.scan(&library).map(handle)
    }
    pub fn people(
        &self,
        library: String,
        username: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.people(&library, &username).map(handle)
    }
    pub fn share(
        &self,
        library: String,
        recipient: CatalogRecipient,
        shared: bool,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.share(&library, &recipient, shared).map(handle)
    }
    pub fn libraries(
        &self,
        current: FeatureGrant,
    ) -> Result<Vec<CatalogFolder>, FeatureRequestError> {
        self.0.libraries(&current)
    }
    pub fn page(
        &self,
        library: String,
        limit: u16,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.page(&library, limit).map(handle)
    }
    pub fn changes(
        &self,
        library: String,
        after: i64,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.changes(&library, after).map(handle)
    }
    pub fn children(
        &self,
        parent: CatalogTarget,
        scheme: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.children(&parent, scheme).map(handle)
    }
    pub fn selected_video(
        &self,
        item: String,
        file: String,
        episode: bool,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.selected_video(&item, &file, episode).map(handle)
    }
    pub fn collection_video(
        &self,
        kind: String,
        member: String,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.collection_video(&kind, &member).map(handle)
    }
    pub fn detail(
        &self,
        target: CatalogTarget,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.detail(&target).map(handle)
    }
    pub fn open(
        &self,
        summary: CatalogTitle,
        options: CatalogOptions,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0.open(&summary, options).map(handle)
    }
}

#[uniffi::export]
impl CatalogPlanHandle {
    pub fn playlist_group(&self) -> bool {
        self.0.playlist_group()
    }
    pub fn party_selection(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogVideoSelection, FeatureRequestError> {
        self.0.party_selection(&current)
    }
    pub fn video_selection(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogVideoSelection, FeatureRequestError> {
        self.0.video_selection(&current)
    }

    pub fn listening_at(
        &self,
        current: FeatureGrant,
        kbps: u16,
    ) -> Result<Arc<CatalogPlanHandle>, FeatureRequestError> {
        self.0
            .listening_at(&current, kbps)
            .map(|p| Arc::new(CatalogPlanHandle(p)))
    }

    pub fn playback(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogPlayback, FeatureRequestError> {
        self.0.playback(&current)
    }
    pub fn checkpoint(
        &self,
        current: FeatureGrant,
        operation_id: String,
        expected_revision: i64,
        source_ms: u64,
        finished: bool,
        played_ms: u64,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .checkpoint(
                &current,
                &operation_id,
                expected_revision,
                source_ms,
                finished,
                played_ms,
            )
            .map(handle)
    }
    pub fn save_time(
        &self,
        current: FeatureGrant,
        operation_id: String,
        expected_revision: i64,
        source_ms: u64,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .save_time(&current, &operation_id, expected_revision, source_ms)
            .map(handle)
    }
    pub fn summary(
        &self,
        current: FeatureGrant,
    ) -> Result<CatalogPlan, FeatureRequestError> {
        self.0.summary(&current)
    }
    pub fn parts(
        &self,
        current: FeatureGrant,
        start: u32,
        count: u32,
    ) -> Result<Vec<CatalogPart>, FeatureRequestError> {
        self.0.parts(&current, start, count)
    }
    pub fn resource(
        &self,
        current: FeatureGrant,
        part: String,
        now_ms: i64,
    ) -> Result<CatalogResource, FeatureRequestError> {
        self.0.resource(&current, &part, now_ms)
    }
    pub fn timeline(
        &self,
        current: FeatureGrant,
        part: String,
    ) -> Result<CatalogTimeline, FeatureRequestError> {
        self.0.timeline(&current, &part)
    }
    pub fn time_location(
        &self,
        current: FeatureGrant,
        part: String,
        source_ms: u64,
    ) -> Result<CatalogLocation, FeatureRequestError> {
        self.0.time_location(&current, &part, source_ms)
    }
    pub fn position(
        &self,
        operation_id: String,
        expected_revision: i64,
        location: CatalogLocation,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        self.0
            .position(&operation_id, expected_revision, location)
            .map(handle)
    }
}

#[uniffi::remote(Record)]
pub struct CatalogCue {
    pub track: Option<u32>,
    pub line: Option<u32>,
    pub prior: String,
    pub word: String,
    pub rest: String,
    pub skip: Option<Marker>,
}

/// Copy the sheet once per selected item, not on every clock tick.
#[derive(uniffi::Object)]
pub struct CatalogCues(
    CatalogNotes,
    u32,
    std::sync::Mutex<ferrex_client_core::catalog::ThemeSkips>,
);

#[uniffi::export]
impl CatalogCues {
    #[uniffi::constructor]
    pub fn new(notes: CatalogNotes, sheet: u32) -> Arc<Self> {
        Arc::new(Self(notes, sheet, Default::default()))
    }
    pub fn automatic_theme(
        &self,
        source_ms: u64,
        duration_ms: u64,
    ) -> Option<u64> {
        self.2.lock().ok()?.observe(&self.0, source_ms, duration_ms)
    }
    pub fn current(&self, source_ms: u64, adjustment_ms: i32) -> CatalogCue {
        self.0.cue_for(source_ms, adjustment_ms, self.1)
    }
    pub fn seek_to(&self, line: u32, adjustment_ms: i32) -> Option<u64> {
        self.0
            .lyric_sheet(self.1)?
            .seek_to(line as usize, adjustment_ms)
    }
}

#[uniffi::remote(Enum)]
pub enum CatalogRepeat {
    Off,
    All,
    One,
}
#[uniffi::remote(Record)]
pub struct CatalogSlot {
    pub number: u64,
    pub title: CatalogTitle,
}
#[uniffi::remote(Record)]
pub struct CatalogLyricSelection {
    pub language: Option<String>,
    pub adjustment_ms: i32,
    pub visible: bool,
}
#[uniffi::remote(Record)]
pub struct CatalogWindow {
    pub start: u32,
    pub rows: Vec<CatalogSlot>,
    pub total: u32,
    pub index: u32,
    pub current: Option<u64>,
    pub shuffled: bool,
    pub can_undo: bool,
    pub sleep_minutes: Option<u32>,
    pub skip_themes: bool,
    pub reading: Option<CatalogLyricSelection>,
    pub repeat: CatalogRepeat,
}

#[derive(uniffi::Object)]
pub struct CatalogLineupHandle(std::sync::Mutex<CatalogLineup>);

impl std::fmt::Debug for CatalogLineupHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogLineupHandle")
            .finish_non_exhaustive()
    }
}

impl CatalogLineupHandle {
    fn guard(&self) -> std::sync::MutexGuard<'_, CatalogLineup> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[uniffi::export]
impl CatalogLineupHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self(std::sync::Mutex::default()))
    }
    pub fn use_playlist(
        &self,
        list: CatalogPlaylist,
    ) -> Result<(), FeatureRequestError> {
        self.guard().from_playlist(&list)
    }
    pub fn play_from_queue(
        &self,
        session: Arc<CatalogSessionHandle>,
        detail: CatalogDetail,
    ) -> Result<Arc<CatalogRequestHandle>, FeatureRequestError> {
        session
            .0
            .play(&detail.into(), None)?
            .for_playlist(self.guard().publication())
            .map(handle)
    }
    pub fn claim_move(
        &self,
        current: FeatureGrant,
        plan: Arc<CatalogPlanHandle>,
    ) -> Result<Option<Arc<CatalogRequestHandle>>, FeatureRequestError> {
        self.guard()
            .claim_move(&current, &plan.0)
            .map(|v| v.map(handle))
    }
    pub fn device_station(
        &self,
        current: FeatureGrant,
        plan: Arc<CatalogPlanHandle>,
    ) -> Option<String> {
        self.guard().device_station(&current, &plan.0)
    }
    pub fn remember(
        &self,
        current: FeatureGrant,
        plan: Arc<CatalogPlanHandle>,
    ) -> Result<Option<Arc<CatalogRequestHandle>>, FeatureRequestError> {
        self.guard()
            .remember(&current, &plan.0)
            .map(|v| v.map(handle))
    }
    pub fn insert(&self, titles: Vec<CatalogTitle>, next: bool) -> bool {
        self.guard().insert(titles, next)
    }
    pub fn window(&self, start: u32, limit: u32) -> CatalogWindow {
        self.guard().window(start, limit)
    }
    pub fn switch_time(
        &self,
        plan: Arc<CatalogPlanHandle>,
        source: CatalogTarget,
        destination: CatalogRelated,
        clock: u64,
        reading: Option<CatalogLyricSelection>,
    ) -> u64 {
        self.guard()
            .switch_cut(&plan.0, &source, &destination, clock, reading)
    }
    pub fn upcoming(&self) -> Option<CatalogSlot> {
        self.guard().upcoming()
    }
    pub fn commit_upcoming(&self, current: u64, next: u64) -> bool {
        self.guard().commit_upcoming(current, next)
    }
    pub fn advance(
        &self,
        previous: bool,
        automatic: bool,
    ) -> Option<CatalogTarget> {
        self.guard().advance(previous, automatic)
    }
    pub fn choose(&self, number: u64) -> Option<CatalogTarget> {
        self.guard().choose(number)
    }
    pub fn remove(&self, number: u64) -> bool {
        self.guard().remove(number)
    }
    pub fn enqueue(&self, titles: Vec<CatalogTitle>, next: bool) -> bool {
        self.guard().enqueue(titles, next)
    }
    pub fn queue_page(&self) -> Option<CatalogWindow> {
        self.guard().queue_page()
    }
    pub fn browse_queue(&self, offset: Option<u32>) {
        self.guard().browse_queue(offset)
    }
    pub fn play_next(&self, number: u64) -> bool {
        self.guard().play_next(number)
    }
    pub fn set_skip_themes(&self, enabled: bool) {
        self.guard().set_skip_themes(enabled)
    }
    pub fn set_sleep(&self, minutes: Option<u32>) -> bool {
        self.guard().set_sleep(minutes)
    }
    pub fn take_sleep_pause(&self) -> bool {
        self.guard().take_sleep_pause()
    }
    pub fn undo(&self) -> bool {
        self.guard().undo()
    }
    pub fn move_before(&self, number: u64, target: u64) -> bool {
        self.guard().move_before(number, target)
    }
    pub fn shuffle(&self, seed: u64) {
        self.guard().shuffle(seed)
    }
    pub fn cycle(&self) -> CatalogRepeat {
        self.guard().cycle()
    }
}

#[test]
fn catalog_cursor_record_keeps_legacy_fields_and_continuation() {
    let library = "00000000-0000-4000-8000-0000000000a1".to_string();
    let grant = FeatureGrant {
        account_id: "00000000-0000-4000-8000-000000000acc".into(),
        server_id: "00000000-0000-4000-8000-00000000005e".into(),
        policy_revision: 7,
        corpus_revision: 11,
        permitted_libraries: vec![
            library.clone(),
            "00000000-0000-4000-8000-0000000000a2".into(),
        ],
    };
    let decode = |call: Arc<CatalogRequestHandle>, body: &[u8]| {
        call.decode(grant.clone(), 0, 200, None, body.to_vec())
            .unwrap()
    };
    let answer = decode(
        CatalogRequestHandle::directory(grant.clone()).unwrap(),
        include_bytes!(
            "../../../ferrex-client-core/fixtures/catalog_directory/permitted.json"
        ),
    );
    let CatalogValue::Directory { session } = answer.value else {
        panic!()
    };
    let answer = decode(
        session.page(library.clone(), 1).unwrap(),
        include_bytes!(
            "../../../ferrex-client-core/fixtures/catalog_page/music.json"
        ),
    );
    let CatalogValue::Page { page } = answer.value else {
        panic!()
    };
    assert_eq!(page.library, library);
    assert_eq!(page.revision, 19);
    assert!(page.terms.is_empty());
    assert_eq!(page.titles[0].title, "First light");
    assert!(answer.next.is_some());
}
