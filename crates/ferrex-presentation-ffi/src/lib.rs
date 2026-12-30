//! Foreign-language bindings for `ferrex-presentation`.
//!
//! The cdylib carries both crates' scaffolding: `uniffi-bindgen` in library
//! mode reads it from the unstripped host build and emits one Kotlin (or
//! Swift) file per crate. Nothing async crosses the boundary; hosts run
//! effects themselves and feed results back through `step`.

// Linking the core crate keeps its exported scaffolding symbols in the cdylib.
pub use ferrex_presentation;
mod catalog;
// Keep remote-core scaffolding available to every native presentation binding.
pub use ferrex_remote_core;

use ferrex_presentation::access_lease::{
    self, AccessSnapshot, AccessVerdict, LeaseReply, RequestReceipt,
    SessionCheck,
};
use ferrex_presentation::collection_save::{
    CollectionSave, CollectionSaveEffect, CollectionSaveEvent,
    CollectionSaveView, MAX_PAGE, PERSIST_SLOT,
};
use ferrex_presentation::connection_lifecycle::{
    self, ConnectionEffect, ConnectionEvent, ConnectionLifecycle,
    ConnectionView,
};
use ferrex_presentation::couch_detail::{
    self, CouchDetail, CouchEffect, CouchEvent, CouchSpan, CouchView,
};
use ferrex_presentation::detail_page::{
    self, DetailEffect, DetailFacts, DetailPage, DetailPageEvent,
    DetailPageView,
};
use ferrex_presentation::navigation::{
    self, BackAction, BackContext, BackSource, FormFactor, FrameId,
    NavDestination, NavEffect, NavEvent, NavView, Navigation,
};
use ferrex_presentation::play_intent::{
    self, EpisodeRow, EpisodeScan, EpisodeWatch, LaunchGate, MediaKey,
    PlayIntent, PlayIntentEffect, PlayIntentEvent, PlayIntentView,
    ProgressFact, ProgressRow, Readiness, ResumePolicy, StartChoice,
    StartRequest,
};
use ferrex_presentation::shell_envelope::{self, ShellEnvelope};
use ferrex_presentation::watch_bar::{
    BarControl, BarPlace, BarRoom, BarScope, BarSlot, BarWidths, WatchBar,
};
use ferrex_presentation::{Controller, CopyText, Now};
use std::sync::Mutex;

/// Choose audio and subtitle defaults from the current host's track and route facts.
#[uniffi::export]
pub fn select_playback_tracks(
    input: ferrex_presentation::track_selection::TrackSelectionInput,
) -> ferrex_presentation::track_selection::TrackSelectionDecision {
    ferrex_presentation::track_selection::select_tracks(input)
}

/// Which native engine plays a library file, from the facts the device has:
/// see `playback_engine::choose_playback_engine`.
#[uniffi::export]
pub fn choose_playback_engine(
    facts: ferrex_presentation::playback_engine::EngineFacts,
) -> ferrex_presentation::playback_engine::EngineDecision {
    ferrex_presentation::playback_engine::choose_playback_engine(&facts)
}

/// Resolve native audio dispositions and an explicit track label with the shared policy.
#[uniffi::export]
pub fn resolve_playback_audio_role(
    reported: ferrex_presentation::track_selection::AudioTrackRole,
    title: Option<String>,
) -> ferrex_presentation::track_selection::AudioTrackRole {
    ferrex_presentation::track_selection::resolve_audio_track_role(
        reported,
        title.as_deref(),
    )
}

/// Merge native role evidence with facts from the server's original file.
#[uniffi::export]
pub fn source_audio_role(
    native: ferrex_presentation::track_selection::AudioTrackRole,
    title: Option<String>,
    commentary: bool,
    visual_impaired: bool,
    matches_default: bool,
) -> ferrex_presentation::track_selection::AudioTrackRole {
    ferrex_presentation::track_selection::source_audio_role(
        native,
        title.as_deref(),
        commentary,
        visual_impaired,
        matches_default,
    )
}

/// A bounded, occurrence-keyed queue window for all native player surfaces.
#[uniffi::export]
pub fn queue_window(
    facts: ferrex_presentation::queue::QueueFacts,
    offset: u32,
    items: Vec<ferrex_presentation::queue::QueueItem>,
) -> ferrex_presentation::queue::Queue {
    ferrex_presentation::queue::queue_window(facts, offset, &items)
}

/// Initial page containing the current occurrence.
#[uniffi::export]
pub fn queue_window_offset(current_index: u32) -> u32 {
    ferrex_presentation::queue::queue_window_offset(current_index)
}

#[uniffi::export]
pub fn queue_for_role(
    queue: ferrex_presentation::queue::Queue,
    follower: bool,
) -> ferrex_presentation::queue::Queue {
    ferrex_presentation::queue::queue_for_role(queue, follower)
}

/// One play-intent step, as the host receives it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlayIntentStep {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Present only when the view changed.
    pub view: Option<PlayIntentView>,
    /// Work for the host.
    pub effects: Vec<PlayIntentEffect>,
    /// Deliver a tick at this monotonic time; always absent for play intent.
    pub wake_at_us: Option<u64>,
}

/// A play-intent controller owned by one host surface. Hosts call `step` on
/// their main thread; the lock only makes the handle safe to share.
#[derive(Debug, Default, uniffi::Object)]
pub struct PlayIntentHandle(Mutex<PlayIntent>);

#[uniffi::export]
impl PlayIntentHandle {
    /// A controller with nothing pending.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one event at host time `now`.
    pub fn step(&self, event: PlayIntentEvent, now: Now) -> PlayIntentStep {
        let step = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .step(event, now);
        PlayIntentStep {
            revision: step.revision,
            view: step.view,
            effects: step.effects,
            wake_at_us: step.wake_at_us,
        }
    }
}

/// Judge one content-access verification response (D6): the v2 lease, or a
/// lease-less response by the wall clock. The host reads `now` after decoding
/// the body and evaluates `session.current` with it.
#[uniffi::export]
pub fn validate_access_verification(
    snapshot: AccessSnapshot,
    lease: LeaseReply,
    receipt: RequestReceipt,
    session: SessionCheck,
    now: Now,
) -> AccessVerdict {
    access_lease::validate_verification(
        &snapshot, &lease, &receipt, &session, now,
    )
}

/// One connection-lifecycle step, as the host receives it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ConnectionLifecycleStep {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Present only when the view changed.
    pub view: Option<ConnectionView>,
    /// Work for the host, in order (the authority signals included).
    pub effects: Vec<ConnectionEffect>,
    /// Deliver `Tick` at this suspend-inclusive time; re-arm the one timer
    /// to the newest step's value, and cancel it when absent.
    pub wake_at_us: Option<u64>,
}

/// The connection lifecycle owned by one host process (D6). Hosts call
/// `step` on their main thread; the lock only makes the handle safe to share.
#[derive(Debug, Default, uniffi::Object)]
pub struct ConnectionLifecycleHandle(Mutex<ConnectionLifecycle>);

#[uniffi::export]
impl ConnectionLifecycleHandle {
    /// A controller waiting for `Start`.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Fence native read results before applying their side effects.
    pub fn awaits_read(&self, op: u64) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .awaits_read(ferrex_presentation::OpId(op))
    }

    /// Apply one event at host time `now`.
    pub fn step(
        &self,
        event: ConnectionEvent,
        now: Now,
    ) -> ConnectionLifecycleStep {
        let step = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .step(event, now);
        ConnectionLifecycleStep {
            revision: step.revision,
            view: step.view,
            effects: step.effects,
            wake_at_us: step.wake_at_us,
        }
    }
}

/// The slot the connection lifecycle persists its v2 lease requirement in
/// (I5).
#[uniffi::export]
pub fn connection_lifecycle_slot() -> String {
    connection_lifecycle::PERSIST_SLOT.to_owned()
}

/// One collection-save step, as the host receives it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CollectionSaveStep {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Present only when the view changed.
    pub view: Option<CollectionSaveView>,
    /// Work for the host.
    pub effects: Vec<CollectionSaveEffect>,
    /// Deliver a tick at this monotonic time; always absent for collection save.
    pub wake_at_us: Option<u64>,
}

/// A collection-save controller owned by one host. Hosts call `step` on their
/// main thread; the lock only makes the handle safe to share.
#[derive(Debug, uniffi::Object)]
pub struct CollectionSaveHandle(Mutex<CollectionSave>);

#[uniffi::export]
impl CollectionSaveHandle {
    /// A controller that pages destinations `page_size` at a time.
    #[uniffi::constructor]
    pub fn new(page_size: u32) -> Self {
        Self(Mutex::new(CollectionSave::new(page_size.min(MAX_PAGE))))
    }

    /// Apply one event at host time `now`.
    pub fn step(
        &self,
        event: CollectionSaveEvent,
        now: Now,
    ) -> CollectionSaveStep {
        let step = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .step(event, now);
        CollectionSaveStep {
            revision: step.revision,
            view: step.view,
            effects: step.effects,
            wake_at_us: step.wake_at_us,
        }
    }
}

/// The slot collection save persists its pending operations in (I5).
#[uniffi::export]
pub fn collection_save_slot() -> String {
    PERSIST_SLOT.to_owned()
}

/// The shared resume rule (D2, D9, D16): see `play_intent::start_choice`.
#[uniffi::export]
pub fn start_choice(fact: ProgressFact, policy: ResumePolicy) -> StartChoice {
    play_intent::start_choice(&fact, &policy)
}

/// Beginning/restart control uses the same starting bounds as watch progress.
#[uniffi::export]
pub fn playback_at_beginning(
    position_ms: u64,
    duration_ms: Option<u64>,
    policy: ResumePolicy,
) -> bool {
    play_intent::at_beginning(position_ms, duration_ms, &policy)
}

/// The server's default resume thresholds (D9), until a server response
/// carries them.
#[uniffi::export]
pub fn server_resume_policy() -> ResumePolicy {
    ResumePolicy::SERVER_DEFAULT
}

/// An episode's watch state under the shared rule (D7, D9).
#[uniffi::export]
pub fn episode_watch(fact: ProgressFact, policy: ResumePolicy) -> EpisodeWatch {
    play_intent::episode_watch(&fact, &policy)
}

/// Where playback starts for `start`, in milliseconds, or `None` when an
/// explicit position is refused: see `play_intent::start_position`.
#[uniffi::export]
pub fn start_position_ms(
    start: StartRequest,
    fact: ProgressFact,
    policy: ResumePolicy,
) -> Option<u64> {
    play_intent::start_position(start, &fact, &policy).ok()
}

/// The copy shown while a saved position is read (D5).
#[uniffi::export]
pub fn resolving_copy() -> CopyText {
    play_intent::resolving_copy()
}

/// The state-dependent progress label for one item (D5).
#[uniffi::export]
pub fn progress_label(
    fact: ProgressFact,
    policy: ResumePolicy,
) -> Option<CopyText> {
    play_intent::progress_label(&fact, &policy)
}

/// Host progress in seconds as a `ProgressRow` (round half up to milliseconds).
#[uniffi::export]
pub fn progress_row_from_seconds(
    position_seconds: f64,
    duration_seconds: f64,
    completed: bool,
    pending_mutation: bool,
) -> ProgressRow {
    ProgressRow::from_seconds(
        position_seconds,
        duration_seconds,
        completed,
        pending_mutation,
    )
}

/// Whether a launch may proceed, with Rust-owned copy when it may not.
#[uniffi::export]
pub fn launch_gate(readiness: Readiness) -> LaunchGate {
    play_intent::launch_gate(&readiness)
}

/// The most items one crossing carries (I3); hosts window longer collections.
#[uniffi::export]
pub fn window_max() -> u32 {
    ferrex_presentation::MAX_WINDOW as u32
}

/// One next-episode window folded into a scan, as the host receives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct EpisodeScanStep {
    /// The scan to pass with the next window.
    pub scan: EpisodeScan,
    /// The episode a series or season Play starts, by the rows read so far.
    pub next: Option<MediaKey>,
    /// No later row can change `next`; the host sends no more windows.
    pub settled: bool,
}

/// The next window of a series' or season's rows, in canonical order, folded
/// into `scan` (I3). At most `window_max()` rows are read per call; the
/// scan's `read` says how many rows have been read in all.
#[uniffi::export]
pub fn next_episode_window(
    scan: EpisodeScan,
    rows: Vec<EpisodeRow>,
) -> EpisodeScanStep {
    let scan = scan.fold(&rows);
    EpisodeScanStep {
        scan,
        next: scan.pick(),
        settled: scan.settled(),
    }
}

/// One detail-page step, as the host receives it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DetailPageStep {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Present only when the view changed.
    pub view: Option<DetailPageView>,
    /// Work for the host.
    pub effects: Vec<DetailEffect>,
    /// Deliver a tick at this monotonic time; always absent for the detail page.
    pub wake_at_us: Option<u64>,
}

/// A detail-page controller owned by one detail surface.
#[derive(Debug, Default, uniffi::Object)]
pub struct DetailPageHandle(Mutex<DetailPage>);

#[uniffi::export]
impl DetailPageHandle {
    /// A page with nothing shown.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one event at host time `now`.
    pub fn step(&self, event: DetailPageEvent, now: Now) -> DetailPageStep {
        let step = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .step(event, now);
        DetailPageStep {
            revision: step.revision,
            view: step.view,
            effects: step.effects,
            wake_at_us: step.wake_at_us,
        }
    }
}

/// Where a page's watch controls go: one bar, placed alike on every host. One
/// call per change of controls.
#[uniffi::export]
pub fn watch_bar(
    controls: Vec<BarControl>,
    scope: BarScope,
    room: BarRoom,
) -> WatchBar {
    ferrex_presentation::watch_bar::watch_bar(&controls, scope, room)
}

/// The places of the bar's own row, `⋯` included when anything waits behind it.
#[uniffi::export]
pub fn watch_bar_row(bar: WatchBar) -> Vec<BarPlace> {
    bar.row()
}

/// The bar with whatever its row has no width for behind `⋯`.
#[uniffi::export]
pub fn watch_bar_fit(bar: WatchBar, widths: BarWidths) -> WatchBar {
    bar.fit(&widths)
}

/// Every control of the bar in order, for a panel that lists them all.
#[uniffi::export]
pub fn watch_bar_list(bar: WatchBar) -> Vec<BarSlot> {
    bar.list()
}

/// The accessible name of `⋯`.
#[uniffi::export]
pub fn watch_bar_more_label() -> CopyText {
    ferrex_presentation::watch_bar::more_label()
}

/// One step of the ten-foot detail page, as the host receives it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CouchStep {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Where focus is and what stays on screen, when that changed.
    pub view: Option<CouchView>,
    /// Work the host carries out.
    pub effects: Vec<CouchEffect>,
}

/// The rows and focus of one ten-foot detail visit.
#[derive(Debug, Default, uniffi::Object)]
pub struct CouchDetailHandle(Mutex<CouchDetail>);

#[uniffi::export]
impl CouchDetailHandle {
    /// A page with nothing shown.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one event at host time `now`.
    pub fn step(&self, event: CouchEvent, now: Now) -> CouchStep {
        let step = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .step(event, now);
        CouchStep {
            revision: step.revision,
            view: step.view,
            effects: step.effects,
        }
    }
}

/// What is left of something part way through, for a ten-foot page's status
/// line.
#[uniffi::export]
pub fn couch_time_left(position_ms: u64, duration_ms: u64) -> Option<CopyText> {
    couch_detail::time_left(position_ms, duration_ms)
}

/// Where a ten-foot page scrolls to show `rows` and the row that has `focus`.
#[uniffi::export]
pub fn couch_scroll_to(
    rows: CouchSpan,
    focus: CouchSpan,
    viewport: f64,
    margin: f64,
) -> f64 {
    couch_detail::scroll_to(rows, focus, viewport, margin)
}

/// The detail page for `facts` (D10-D13): one call per change of facts.
#[uniffi::export]
pub fn detail_page_view(facts: DetailFacts) -> DetailPageView {
    detail_page::project(&facts)
}

/// One navigation step, as the host receives it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NavStep {
    /// Bumps whenever the view changed.
    pub revision: u64,
    /// Present only when the view changed.
    pub view: Option<NavView>,
    /// Work for the host.
    pub effects: Vec<NavEffect>,
    /// Deliver a tick at this monotonic time; always absent for navigation.
    pub wake_at_us: Option<u64>,
}

/// A navigation controller owned by one shell.
#[derive(Debug, uniffi::Object)]
pub struct NavigationHandle(Mutex<Navigation>);

#[uniffi::export]
impl NavigationHandle {
    /// A controller at Home for `form`.
    #[uniffi::constructor]
    pub fn new(form: FormFactor) -> Self {
        Self(Mutex::new(Navigation::new(form)))
    }

    /// Apply one event at host time `now`.
    pub fn step(&self, event: NavEvent, now: Now) -> NavStep {
        let step = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .step(event, now);
        NavStep {
            revision: step.revision,
            view: step.view,
            effects: step.effects,
            wake_at_us: step.wake_at_us,
        }
    }
}

/// The slot navigation stores its restore envelope in (I5).
#[uniffi::export]
pub fn navigation_slot() -> String {
    navigation::PERSIST_SLOT.to_owned()
}

/// The frames stored navigation bytes hold, root first (I5); empty for bytes
/// that are malformed. Hosts keep per-frame state for these frames only.
#[uniffi::export]
pub fn navigation_stored_frames(bytes: Vec<u8>) -> Vec<FrameId> {
    navigation::stored_frames(&bytes)
}

/// The Back policy (D14): see `navigation::back_action`.
#[uniffi::export]
pub fn back_action(
    form: FormFactor,
    source: BackSource,
    context: BackContext,
    playback: bool,
    depth: u32,
    destination: NavDestination,
) -> BackAction {
    navigation::back_action(
        form,
        source,
        context,
        playback,
        depth as usize,
        destination,
    )
}

/// The phone shell envelope as stored bytes, bounded to 64 KiB (I5).
#[uniffi::export]
pub fn shell_envelope_encode(envelope: ShellEnvelope) -> Option<Vec<u8>> {
    shell_envelope::encode(&envelope)
}

/// Stored bytes back to a validated phone shell envelope (I5).
#[uniffi::export]
pub fn shell_envelope_decode(bytes: Vec<u8>) -> Option<ShellEnvelope> {
    shell_envelope::decode(&bytes)
}

/// The phone shell envelope within its bounds, without encoding it.
#[uniffi::export]
pub fn shell_envelope_bounded(envelope: ShellEnvelope) -> ShellEnvelope {
    shell_envelope::bounded(envelope)
}

uniffi::setup_scaffolding!();

/// Shared multi-select owner; hosts keep this at shell scope.
#[derive(Debug, Default, uniffi::Object)]
pub struct SelectionHandle(
    Mutex<ferrex_presentation::selection::MultiSelection>,
);
#[uniffi::export]
impl SelectionHandle {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_context(
        &self,
        context: String,
    ) -> ferrex_presentation::selection::SelectionView {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .set_context(context)
    }
    pub fn clear(&self) -> ferrex_presentation::selection::SelectionView {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).clear()
    }
    pub fn activate(
        &self,
        key: String,
        ordered: Vec<String>,
        toggle: bool,
        range: bool,
    ) -> ferrex_presentation::selection::SelectionView {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .activate(key, ordered, toggle, range)
    }
}
#[uniffi::export]
pub fn bulk_watch_confirmation(
    scope: ferrex_presentation::watch_actions::WatchScopeKind,
    watched: bool,
    resolved: u32,
    changed: u32,
) -> ferrex_presentation::watch_actions::WatchConfirmation {
    ferrex_presentation::watch_actions::confirmation(
        scope, watched, resolved, changed,
    )
}
#[uniffi::export]
pub fn bulk_watch_action_label(
    scope: ferrex_presentation::watch_actions::WatchScopeKind,
    watched: bool,
) -> String {
    ferrex_presentation::watch_actions::action_label(scope, watched)
}
#[uniffi::export]
pub fn bulk_watch_result_copy(
    watched: bool,
    changed: u32,
    unchanged: u32,
) -> String {
    ferrex_presentation::watch_actions::result_copy(watched, changed, unchanged)
}
#[uniffi::export]
pub fn watch_badge(
    watched: u32,
    total: u32,
    in_progress: u32,
) -> Option<String> {
    ferrex_presentation::watch_actions::watch_badge(watched, total, in_progress)
}

/// Typed selected-season context from the existing navigation envelope.
#[uniffi::export]
pub fn series_selection(
    frame: navigation::NavFrame,
) -> Option<navigation::SeriesSelection> {
    navigation::series_selection(&frame)
}
/// Regular seasons sort first; Specials sort last.
#[uniffi::export]
pub fn season_order(number: u32) -> u32 {
    detail_page::season_order(number)
}
/// Shared selector label.
#[uniffi::export]
pub fn season_label(number: u32) -> String {
    detail_page::season_label(number)
}
/// Shared episode action copy.
#[uniffi::export]
pub fn episode_play_label(
    resume: bool,
    season: u32,
    episode: u32,
    position_ms: Option<u64>,
) -> String {
    detail_page::episode_play_label(resume, season, episode, position_ms)
}
/// Canonical ordinary series key, or none for Specials / unavailable files.
#[uniffi::export]
pub fn series_episode_order_key(
    season_number: u32,
    episode_number: u32,
    playable: bool,
) -> Option<u64> {
    play_intent::series_episode_order_key(
        season_number,
        episode_number,
        playable,
    )
}

/// Shared episode parent controls; both use caller-fenced Parent navigation.
#[uniffi::export]
pub fn detail_parent_actions(
    facts: detail_page::DetailParents,
) -> Vec<detail_page::DetailParentAction> {
    detail_page::parent_actions(&facts)
}
