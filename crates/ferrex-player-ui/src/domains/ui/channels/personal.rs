//! Personal-channel feature reducer. Shared roots consume its bounded effects.
//! The server commits turns; this leaf edits definitions and presents snapshots.
#[path = "personal_commands.rs"]
pub mod commands;
#[path = "personal_model.rs"]
pub mod model;
pub use commands::Io;
#[path = "personal_runtime.rs"]
pub mod runtime;
pub use visual::{
    Context as PresentationContext, duration, order_label, progress_label,
    turn_label,
};
#[path = "personal/activity.rs"]
pub mod activity;
#[path = "personal/builder.rs"]
pub mod builder;
#[path = "personal/directory.rs"]
mod directory;
#[path = "personal_watch.rs"]
mod watch;
pub(crate) use directory::{
    clock as guide_clock, cover as guide_cover, programme_link,
};
pub(crate) use guide::can_archive;
#[path = "personal/entry.rs"]
pub mod entry;
#[path = "personal/episodes.rs"]
pub mod episodes;
#[path = "personal/guide.rs"]
pub mod guide;
#[path = "personal_home.rs"]
pub mod home;
#[cfg(test)]
#[path = "personal_m2_tests.rs"]
mod m2_tests;
#[path = "personal/playback.rs"]
pub mod playback;
#[path = "personal/programme.rs"]
pub mod programme;
#[path = "personal/selection.rs"]
pub mod selection;
#[path = "source_picker.rs"]
mod source_picker;
#[path = "sources.rs"]
mod sources;
#[path = "personal_standard.rs"]
pub mod standard;
#[cfg(test)]
#[path = "personal_standard_tests.rs"]
mod standard_tests;
#[path = "turn_board.rs"]
mod turn_board;
pub(crate) use turn_board::{board_navigation, visible_forecast};
#[path = "personal_view.rs"]
mod visual;
pub use visual::{activity_label, activity_subtitle, selection_label};

use ferrex_model::{MediaID, SeriesID};
use ferrex_player_api::channels::{PersonalChannelError, PersonalResult};
use iced::{Element, Subscription};
use model::*;
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum ReadRequest {
    Directory,
    Build(Box<ferrex_core::api::types::channels::builder::ChannelBuildRequest>),
    Session(Uuid),
    Forecast {
        channel_id: Uuid,
        limit: u16,
        source_titles: HashMap<Uuid, String>,
    },
    Preview(Draft),
    SelectionPreview {
        draft: Draft,
        edits: Vec<ferrex_player_api::channels::IndependentSelectionEditV1>,
        review: bool,
    },
    Selections {
        channel_id: Uuid,
        cursor: Option<String>,
    },
    Activity {
        channel_id: Uuid,
        cursor: Option<String>,
    },
    Picker {
        tab: PickerTab,
        query: String,
        cursor: Option<String>,
    },
    Watch(MediaID),
    Following,
}
#[derive(Debug, Clone)]
pub enum ReadResponse {
    Built(
        Box<ferrex_core::api::types::channels::builder::ChannelBuildResponse>,
    ),
    Directory {
        limits: Option<Limits>,
        channels: Vec<ChannelRow>,
    },
    DirectoryStandard {
        builder: bool,
        collection_lineups: bool,
        item_navigation: bool,
        facts: guide::GuideFacts,
        limits: Option<Limits>,
        channels: Vec<ChannelRow>,
        standard: Option<
            ferrex_player_api::channels::StandardDesktopChannelsCapabilityV1,
        >,
        following_channel: Option<Uuid>,
    },
    Board(Board),
    Forecast {
        channel_id: Uuid,
        forecast: ForecastView,
    },
    Preview(Preview),
    SelectionPreview {
        preview: Preview,
        selections: Option<
            Vec<ferrex_player_api::channels::QualifiedIndependentSelectionV1>,
        >,
        review: bool,
    },
    SelectionUnavailable(DraftId),
    Selections(Option<ferrex_player_api::channels::IndependentSelectionsV1>),
    Activity(Option<ferrex_player_api::channels::ChannelActivityPageV1>),
    Picker {
        items: Vec<PickerItem>,
        next_cursor: Option<String>,
        append: bool,
    },
    Watch(Vec<GlobalItem>),
    WatchContext {
        limits: Option<Limits>,
        items: Vec<GlobalItem>,
    },
    Following {
        limits: Option<Limits>,
        members: Vec<FollowMembership>,
    },
}
#[derive(Debug, Clone)]
pub enum ManualAction {
    Watched,
    Unwatched,
    Undo { action_id: Uuid },
}
#[derive(Debug, Clone)]
pub enum WritePayload {
    Save {
        draft: Draft,
        preview: Preview,
    },
    Manual {
        media_id: MediaID,
        canonical_key: String,
        expected_revision: u64,
        action: ManualAction,
    },
    Follow {
        series_id: SeriesID,
        expected_channel_revision: Option<u64>,
    },
}
#[derive(Debug, Clone)]
pub enum WriteResponse {
    Saved {
        board: Board,
    },
    Manual {
        media_id: MediaID,
        action_id: Uuid,
        items: Vec<GlobalItem>,
        undoable: bool,
    },
    Followed {
        series_id: SeriesID,
        canonical_series_key: ferrex_model::channels::CanonicalSeriesKey,
        channel_id: Uuid,
        source_id: Uuid,
        definition_revision: u64,
    },
    /// A matching committed receipt settles the write but cannot restore its
    /// old definition/session/directive after authority has advanced.
    CommittedAdvanced,
}
#[derive(Debug, Clone, Copy)]
pub enum PlaybackIntent {
    Play(Uuid),
    Resume(Uuid),
    PlayIfIdle(Uuid, bool),
    TakeOver(Uuid),
    NextTurn(Uuid),
    Exit(Uuid),
    Retry(Uuid),
}
#[derive(Debug, Clone)]
pub enum Effect {
    Read {
        key: ReadKey,
        request: ReadRequest,
    },
    Write {
        authority: Authority,
        command_id: Uuid,
        payload: WritePayload,
    },
    /// Owner captures final observation before reset and submits the immutable
    /// personal command. NextTurn never goes through finite Checkpoint→Advance.
    Playback {
        authority: Authority,
        intent_id: Uuid,
        intent: PlaybackIntent,
    },
    Archive {
        authority: Authority,
        operation: Uuid,
        change: guide::Archive,
    },
    Lineup(guide::LineupStart),
    BuildCollection,
    BuildLineup(builder::Lineup),
    Details(MediaID),
    OpenFinite(Uuid),
    /// Root opens Channels first, then feeds Open while visible. No playback.
    OpenPersonal(Uuid),
    Focus(FocusKey),
    Restore(ReturnToken),
    InvalidateGlobal(Vec<MediaID>),
}
#[derive(Debug, Clone)]
pub enum Message {
    Noop,
    OpenDesktopEditor,
    OpenBroadcast(crate::domains::ui::channels::broadcast::Page),
    EditField(entry::Target),
    Enter(Uuid, crate::domains::ui::channels::keypad::Key),
    SaveReviewed {
        scene: Uuid,
        draft: DraftId,
        generation: Uuid,
        preview: Uuid,
    },
    DiscardConfirmed {
        scene: Uuid,
        draft: DraftId,
        generation: Uuid,
    },
    Guide(guide::Action),
    Builder(builder::Action),
    Programme(programme::Action),
    Bind(Authority),
    Visible(bool),
    Load,
    New,
    NewPreset(ferrex_player_api::channels::ChannelPresetV1),
    Selection(selection::Message),
    Episodes(episodes::Change),
    AskDiscard(bool),
    Activity(activity::Message),
    Open(Uuid),
    Edit(Uuid),
    EditSource {
        channel_id: Uuid,
        source_id: Uuid,
    },
    Back,
    AddSource,
    OpenSource(Uuid),
    OpenTurnSettings,
    SettingsDone,
    SettingsCancel,
    CancelEditing,
    PickerDone,
    NameChanged(String),
    SetProgress(Uuid, Progress),
    SetStart(Uuid, StartAt),
    SetProcessing(Uuid, Processing),
    SetCaughtUp(Uuid, CaughtUp),
    SetOrder(SourceOrder),
    SetTurnKind(TurnKind),
    EpisodeInput(String),
    MinuteInput(String),
    MoveSource(Uuid, bool),
    RemoveSource(Uuid),
    PickerTab(PickerTab),
    PickerQuery(String),
    PickerSearch,
    PickerMore,
    Choose(PickerItem),
    ChooseFollowing(standard::SeriesChoice),
    Refresh,
    ForecastDue {
        authority: Authority,
        scene: Uuid,
    },
    ReadCompleted {
        key: ReadKey,
        result: PersonalResult<ReadResponse>,
    },
    Save,
    PreviewMyChanges,
    UseSavedSettings,
    RetryWrite(Uuid),
    WriteCompleted {
        authority: Authority,
        command_id: Uuid,
        result: PersonalResult<WriteResponse>,
    },
    Play(Uuid),
    PlayAlone(Uuid),
    Resume(Uuid),
    PlayIfIdle(Uuid, bool),
    TakeOver(Uuid),
    NextTurn(Uuid),
    Exit(Uuid),
    RetryCurrent(Uuid),
    RetryPlayback,
    RuntimeSnapshot {
        authority: Authority,
        board: Board,
    },
    ShowMoreForecast,
    PlaybackCompleted {
        authority: Authority,
        intent_id: Uuid,
        result: PersonalResult<Board>,
    },
    Watch(MediaID),
    /// The detail owner supplies its authorized Movie/Episode on entry and
    /// clears it on exit. This never navigates or starts playback.
    WatchContext(Option<MediaID>),
    RefreshWatch(MediaID),
    Mark(MediaID, bool),
    Undo(MediaID),
    Follow(SeriesID),
    FollowContext(Option<FollowContext>),
    RefreshFollowing,
    OpenFollowing(SeriesID),
    BoardScrolled(f32),
    SourcesScrolled(f32),
    PickerScrolled(f32),
}

#[derive(Debug, Default)]
pub struct PersonalState {
    pub authority: Option<Authority>,
    pub scene: Uuid,
    pub visible: bool,
    pub presentation: Presentation,
    pub limits: Option<Limits>,
    /// Only an exact v1 response for this authority enables item controls.
    pub item_navigation: bool,
    pub collection_lineups: bool,
    pub builder_available: bool,
    pub builder: builder::Builder,
    pub capability_checked: bool,
    pub standard: Option<
        ferrex_player_api::channels::StandardDesktopChannelsCapabilityV1,
    >,
    pub following_channel: Option<Uuid>,
    pub preset_seed: Option<ferrex_player_api::channels::PresetDescriptorV1>,
    pub preset_follow: Option<(DraftId, Uuid, SeriesID)>,
    pub selection: selection::State,
    pub episodes: Option<episodes::Editor>,
    entry: Option<entry::Entry>,
    last_entry: Option<entry::Target>,
    pub discard: Option<(DraftId, Uuid)>,
    pub activity: activity::State,
    pub channels: Vec<ChannelRow>,
    pub guide: guide::Guide,
    pub section: programme::Section,
    pub boards: HashMap<Uuid, Board>,
    pub draft: Option<Draft>,
    pub preview: Option<Preview>,
    pub definition_review: Option<DefinitionReview>,
    pub series_picker: PickerPage,
    pub collections_picker: PickerPage,
    pub reads: ReadGate,
    pub writes: HashMap<Uuid, WriteAttempt<WritePayload>>,
    pub playback_pending: Option<(Uuid, PlaybackIntent)>,
    pub playback_error: Option<PersonalChannelError>,
    /// The target of the request which actually returned the refusal.
    /// Another board must never inherit its takeover button.
    playback_error_for: Option<Uuid>,
    pub playback_was_uncertain: bool,
    pub global: GlobalCache,
    pub manual_receipts: HashMap<MediaID, Uuid>,
    pub watch_context: Option<MediaID>,
    pub watch_error: Option<String>,
    pub following: FollowingCache,
    pub follow_context: Option<FollowContext>,
    pub error: Option<String>,
    pub forecast_error: Option<String>,
    pub forecast_groups: usize,
    parents: Vec<GuardedReturn>,
    settings_snapshot: Option<Draft>,
}

/// Same-app editor presentation only. Runtime, drafts, settings snapshots and
/// operation identities remain owned by the current PersonalState.
#[derive(Debug, Clone)]
pub struct EditorPresentationReturn {
    pub caller: GuardedReturn,
    parents: Vec<GuardedReturn>,
}

impl PersonalState {
    pub fn focus_scene(&self) -> FocusScene {
        self.presentation
            .route
            .focus_scene(self.presentation.picker_tab)
    }
    pub fn presentation_return(&self) -> Option<GuardedReturn> {
        Some(GuardedReturn {
            authority: self.authority.clone()?,
            scene: self.scene,
            token: ReturnToken {
                presentation: self.presentation.clone(),
            },
        })
    }
    /// The foundation restores presentation against CURRENT runtime state.
    pub fn restore_presentation(&mut self, saved: &GuardedReturn) -> bool {
        if self.authority.as_ref() != Some(&saved.authority) {
            return false;
        }
        self.entry = None;
        self.last_entry = None;
        self.guide.finding = None;
        self.guide.follow_choice = None;
        if self.presentation.route == Route::Builder {
            builder::suspend(self);
        }
        self.presentation = saved.token.presentation.clone();
        if matches!(self.presentation.route, Route::Directory)
            && let Some(FocusKey::Channel(id)) = self.presentation.focus
            && !self
                .channels
                .iter()
                .any(|row| row.id == id && !row.archived)
        {
            self.presentation.focus = Some(
                self.channels
                    .iter()
                    .find(|row| !row.archived)
                    .map(|row| FocusKey::Channel(row.id))
                    .unwrap_or(FocusKey::NewChannel),
            );
        }
        self.scene = Uuid::new_v4();
        self.reads.leave_scene();
        true
    }
    pub fn editor_presentation_return(
        &self,
    ) -> Option<EditorPresentationReturn> {
        Some(EditorPresentationReturn {
            caller: self.presentation_return()?,
            parents: self.parents.clone(),
        })
    }
    pub fn restore_editor_presentation(
        &mut self,
        saved: &EditorPresentationReturn,
    ) -> bool {
        // Switching to Desktop from the TV form keeps the same draft.
        // Save and Discard consume that form and its parent. Preserve the
        // resulting board or directory and its remaining Back history.
        if let Route::Sources(id) = saved.caller.token.presentation.route
            && self.draft.as_ref().is_none_or(|draft| draft.id != id)
        {
            return false;
        }
        if !self.restore_presentation(&saved.caller) {
            return false;
        }
        self.parents.clone_from(&saved.parents);
        true
    }
    /// The finite child leaves obsolete personal editor history behind, while
    /// retaining current draft/settings/pending/runtime intention in place.
    pub fn return_finite_directory(
        &mut self,
        expected: &Authority,
        selected: Option<Uuid>,
    ) -> bool {
        if self.authority.as_ref() != Some(expected) {
            return false;
        }
        let Some(mut caller) = self.presentation_return() else {
            return false;
        };
        caller.token.presentation.route = Route::Directory;
        caller.token.presentation.selected_source = None;
        caller.token.presentation.selected_item = None;
        caller.token.presentation.focus = Some(
            selected
                .filter(|id| {
                    self.channels
                        .iter()
                        .any(|row| row.id == *id && !row.archived)
                })
                .or_else(|| {
                    self.channels
                        .iter()
                        .find(|row| !row.archived)
                        .map(|row| row.id)
                })
                .map(FocusKey::Channel)
                .unwrap_or(FocusKey::NewChannel),
        );
        if !self.restore_presentation(&caller) {
            return false;
        }
        self.parents.clear();
        true
    }
    pub fn save_enabled(&self) -> bool {
        self.save_blocked_reason().is_none()
    }
    pub fn save_blocked_reason(&self) -> Option<&'static str> {
        if self.episodes.is_some() {
            return Some("Finish choosing episodes before saving.");
        }
        let Some(draft) = &self.draft else {
            return Some("Open a channel draft before saving.");
        };
        let Some(limits) = &self.limits else {
            return Some("Channel creation is unavailable on this server.");
        };
        if let Err(issue) = draft.validate(limits) {
            return Some(issue.message());
        }
        if self.writes.values().any(|a| {
            a.unresolved()
                && matches!(&a.payload,
                WritePayload::Save { draft: saved, .. } if saved.id == draft.id)
        }) {
            return Some("Resolve the pending save before saving again.");
        }
        if self
            .definition_review
            .as_ref()
            .is_some_and(|review| review.draft_id == draft.id)
        {
            return Some(
                "Review the saved settings before saving your changes.",
            );
        }
        if self.reads.in_flight(&ReadTarget::Preview(draft.id)) {
            return Some("Wait for the preview before saving.");
        }
        if self.forecast_error.is_some() {
            return Some("Refresh the preview before saving.");
        }
        let Some(preview) = &self.preview else {
            return Some("Load a preview before saving.");
        };
        if let Some(reason) = selection::save_blocked(self, draft, preview) {
            return Some(reason);
        }
        if preview.can_save(draft, now_ms()) {
            return None;
        }
        Some(
            if preview.draft_id != draft.id
                || preview.generation != draft.generation
            {
                "Update the preview for these settings before saving."
            } else if preview
                .initialization
                .values()
                .any(|hint| *hint == InitializationHint::RequiresChoice)
            {
                "Choose a starting point for each independent source before saving."
            } else {
                "Refresh the preview before saving."
            },
        )
    }
    pub fn current_board(&self) -> Option<&Board> {
        match self.presentation.route {
            Route::Board(id) => self.boards.get(&id),
            _ => None,
        }
    }
    pub fn picker_page(&self) -> &PickerPage {
        match self.presentation.picker_tab {
            PickerTab::Series => &self.series_picker,
            PickerTab::Collections => &self.collections_picker,
        }
    }
    fn picker_page_mut(&mut self) -> &mut PickerPage {
        match self.presentation.picker_tab {
            PickerTab::Series => &mut self.series_picker,
            PickerTab::Collections => &mut self.collections_picker,
        }
    }
    pub fn pending_follow(
        &self,
        series: SeriesID,
    ) -> Option<&WriteAttempt<WritePayload>> {
        self.writes.values().find(|attempt| {
            attempt.unresolved() && self.follow_attempt_matches(attempt, series)
        })
    }
    pub fn follow_attempt_matches(
        &self,
        attempt: &WriteAttempt<WritePayload>,
        series: SeriesID,
    ) -> bool {
        let WritePayload::Follow {
            series_id: other, ..
        } = &attempt.payload
        else {
            return false;
        };
        *other == series
            || self.following.canonical_for(series).is_some_and(|key| {
                self.following.canonical_for(*other) == Some(key)
            })
    }
    pub fn manual_attempt_matches(
        &self,
        attempt: &WriteAttempt<WritePayload>,
        media: MediaID,
    ) -> bool {
        let WritePayload::Manual {
            media_id,
            canonical_key,
            ..
        } = &attempt.payload
        else {
            return false;
        };
        *media_id == media
            || self
                .global
                .get(&media)
                .is_some_and(|item| item.canonical_key == *canonical_key)
    }
    pub fn pending_manual(
        &self,
        media: MediaID,
    ) -> Option<&WriteAttempt<WritePayload>> {
        self.writes.values().find(|attempt| {
            attempt.unresolved() && self.manual_attempt_matches(attempt, media)
        })
    }
    /// Undo targets the exact acknowledged action's original media copy. A
    /// different authorized copy can expose that same canonical action.
    pub fn manual_receipt(&self, media: MediaID) -> Option<(MediaID, Uuid)> {
        let key = &self.global.get(&media)?.canonical_key;
        self.manual_receipts.iter().find_map(|(other, action)| {
            self.global
                .get(other)
                .filter(|item| item.canonical_key == *key)
                .map(|_| (*other, *action))
        })
    }
    /// A known stale-revision rejection needs a fresh record before a new
    /// action can reuse this target. The failed payload is never rewritten.
    pub fn manual_needs_refresh(&self, media: MediaID) -> bool {
        let Some(item) = self.global.get(&media) else {
            return false;
        };
        self.writes.values().any(|attempt| {
            attempt.phase == WritePhase::Rejected
                && self.manual_attempt_matches(attempt, media)
                && matches!(&attempt.payload, WritePayload::Manual { expected_revision, .. }
                    if *expected_revision == item.revision)
                && matches!(&attempt.failure,
                    Some(PersonalChannelError { code: ferrex_player_api::channels::PersonalChannelCode::OtherServer(code), .. })
                    if code == "watch_revision_changed")
        })
    }
    fn refresh_watch(&mut self, media: MediaID) -> Vec<Effect> {
        self.request(ReadTarget::Watch(media), ReadRequest::Watch(media))
    }
    pub fn unresolved_save(&self, draft: DraftId) -> bool {
        self.writes.values().any(|attempt| attempt.unresolved()
            && matches!(&attempt.payload, WritePayload::Save { draft: saved, .. } if saved.id == draft))
    }
    fn begin_definition_review(&mut self, draft_id: DraftId) -> Vec<Effect> {
        let Some(draft) =
            self.draft.as_ref().filter(|draft| draft.id == draft_id)
        else {
            return Vec::new();
        };
        self.preview = None;
        let Some((channel_id, base_revision)) = draft.editing else {
            return self.preview();
        };
        self.definition_review = Some(DefinitionReview {
            draft_id,
            channel_id,
            base_revision,
            latest: None,
        });
        self.request(
            ReadTarget::Session(channel_id),
            ReadRequest::Session(channel_id),
        )
    }
    fn discard_rejected_saves(&mut self, draft_id: DraftId) {
        self.writes.retain(|_, attempt| {
            !(attempt.phase == WritePhase::Rejected
                && matches!(&attempt.payload, WritePayload::Save { draft, .. } if draft.id == draft_id))
        });
    }
    fn navigate(
        &mut self,
        route: Route,
        focus: FocusKey,
        push: bool,
    ) -> Vec<Effect> {
        if push {
            if let Some(saved) = self.presentation_return() {
                self.parents.push(saved);
            }
        }
        self.entry = None;
        self.last_entry = None;
        self.guide.finding = None;
        self.guide.follow_choice = None;
        self.episodes = None;
        self.discard = None;
        if self.presentation.route == Route::Builder {
            builder::suspend(self);
        }
        self.presentation.route = route;
        self.presentation.focus = Some(focus.clone());
        self.scene = Uuid::new_v4();
        self.reads.leave_scene();
        self.error = None;
        vec![Effect::Focus(focus)]
    }
    fn generation(&self, target: &ReadTarget) -> Uuid {
        match target {
            ReadTarget::Preview(id) => self
                .draft
                .as_ref()
                .filter(|d| d.id == *id)
                .map_or(Uuid::nil(), |d| d.generation),
            ReadTarget::Picker(_, PickerTab::Series) => {
                self.series_picker.generation
            }
            ReadTarget::Picker(_, PickerTab::Collections) => {
                self.collections_picker.generation
            }
            ReadTarget::Following => self.following.generation,
            ReadTarget::Directory => self.guide.generation,
            _ => Uuid::nil(),
        }
    }
    fn request(
        &mut self,
        target: ReadTarget,
        request: ReadRequest,
    ) -> Vec<Effect> {
        if !self.visible
            && !(target == ReadTarget::Following
                && self.follow_context.is_some())
            && !matches!(target, ReadTarget::Watch(id) if self.watch_context == Some(id))
        {
            return Vec::new();
        }
        let Some(auth) = self.authority.as_ref() else {
            return Vec::new();
        };
        let generation = self.generation(&target);
        self.reads
            .request(auth, self.scene, target, generation)
            .map(|key| vec![Effect::Read { key, request }])
            .unwrap_or_default()
    }
    fn preview(&mut self) -> Vec<Effect> {
        if let Some(review) = &self.definition_review {
            if self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.id == review.draft_id)
            {
                return if review.latest.is_none() {
                    self.request(
                        ReadTarget::Session(review.channel_id),
                        ReadRequest::Session(review.channel_id),
                    )
                } else {
                    Vec::new()
                };
            }
        }
        let (Some(draft), Some(limits)) = (&self.draft, &self.limits) else {
            return Vec::new();
        };
        if draft.validate(limits).is_err() {
            return Vec::new();
        }
        let draft = draft.clone();
        self.selection.bind_draft(draft.id);
        let edits = self.selection.edits(draft.id);
        let review = self
            .selection
            .working
            .as_ref()
            .is_some_and(|working| working.review_requested);
        let request = if selection::enabled(self) {
            ReadRequest::SelectionPreview {
                draft: draft.clone(),
                edits: if review { vec![] } else { edits },
                review,
            }
        } else if !edits.is_empty() {
            self.forecast_error = Some(
                "Episode selection isn’t available on this server.".into(),
            );
            return Vec::new();
        } else {
            ReadRequest::Preview(draft.clone())
        };
        self.request(ReadTarget::Preview(draft.id), request)
    }
    fn picker(&mut self, append: bool) -> Vec<Effect> {
        let Some(draft) = &self.draft else {
            return Vec::new();
        };
        let tab = self.presentation.picker_tab;
        let query = match tab {
            PickerTab::Series => &self.presentation.series_query,
            PickerTab::Collections => &self.presentation.collections_query,
        }
        .clone();
        let cursor =
            append.then(|| self.picker_page().cursor.clone()).flatten();
        self.request(
            ReadTarget::Picker(draft.id, tab),
            ReadRequest::Picker { tab, query, cursor },
        )
    }
    fn refresh(&mut self) -> Vec<Effect> {
        if !self.visible {
            if let Some(media) = self.watch_context {
                return self.refresh_watch(media);
            }
        }
        // A restored/direct board can be visible without ever visiting the
        // directory in this authority/scene. Its playback gate needs the same
        // scoped capability read as directory entry before enabling actions.
        let mut effects = if self.limits.is_none()
            && !matches!(self.presentation.route, Route::Directory)
        {
            self.request(ReadTarget::Directory, ReadRequest::Directory)
        } else {
            Vec::new()
        };
        effects.extend(match self.presentation.route {
            Route::Board(id) => self.request(
                ReadTarget::Forecast(id),
                ReadRequest::Forecast {
                    channel_id: id,
                    limit: self
                        .limits
                        .as_ref()
                        .map_or(50, |l| l.max_forecast_items),
                    source_titles: self
                        .boards
                        .get(&id)
                        .map(|b| {
                            b.sources
                                .iter()
                                .map(|s| (s.id, s.title.clone()))
                                .collect()
                        })
                        .unwrap_or_default(),
                },
            ),
            Route::Sources(_)
            | Route::SourceSettings(_, _)
            | Route::TurnSettings(_) => self.preview(),
            Route::Picker(_) => {
                let mut tasks = self.picker(false);
                if standard::following_picker(self) {
                    tasks.extend(self.refresh_following());
                }
                tasks
            }
            Route::WatchRecord(id) => {
                self.request(ReadTarget::Watch(id), ReadRequest::Watch(id))
            }
            Route::Builder => builder::resume(self),
            Route::Directory => {
                self.request(ReadTarget::Directory, ReadRequest::Directory)
            }
        });
        effects
    }
    fn refresh_following(&mut self) -> Vec<Effect> {
        if self.follow_context.is_none()
            && self.preset_follow.is_none()
            && !standard::following_entry(self)
        {
            return Vec::new();
        }
        let effects =
            self.request(ReadTarget::Following, ReadRequest::Following);
        // A foreground event or invalidation can queue a second check while
        // the first is running. Only the last result can call for a retry.
        if self.reads.in_flight(&ReadTarget::Following) {
            self.following.error = None;
        }
        effects
    }
    fn write(&mut self, payload: WritePayload) -> Vec<Effect> {
        if self.writes.values().filter(|a| a.unresolved()).count() >= 64 {
            self.error = Some(
                "Resolve an earlier action before starting another.".into(),
            );
            return Vec::new();
        }
        if self.writes.len() >= 128 {
            self.writes.retain(|_, a| a.phase != WritePhase::Committed);
        }

        let Some(auth) = &self.authority else {
            return Vec::new();
        };
        let id = Uuid::new_v4();
        self.writes
            .insert(id, WriteAttempt::new(auth.clone(), id, payload.clone()));
        vec![Effect::Write {
            authority: auth.clone(),
            command_id: id,
            payload,
        }]
    }
    pub fn takeover_offered(&self, channel: Uuid) -> bool {
        self.playback_pending.is_none()
            && self.playback_error_for == Some(channel)
            && self
                .playback_error_for(channel)
                .is_some_and(PersonalChannelError::owned_by_another_device)
    }

    pub fn playback_error_for(
        &self,
        channel: Uuid,
    ) -> Option<&PersonalChannelError> {
        self.playback_error.as_ref().filter(|error| {
            self.playback_pending.is_some()
                || (self.playback_error_for.is_none_or(|id| id == channel)
                    && !(self.guide.shared(channel)
                        && error.owned_by_another_device()))
        })
    }

    fn playback(&mut self, intent: PlaybackIntent) -> Vec<Effect> {
        if self.limits.is_none() || self.playback_pending.is_some() {
            return Vec::new();
        }
        let Some(auth) = &self.authority else {
            return Vec::new();
        };
        let id = Uuid::new_v4();
        self.playback_pending = Some((id, intent));
        self.playback_was_uncertain = false;
        self.playback_error = None;
        self.playback_error_for = None;
        vec![Effect::Playback {
            authority: auth.clone(),
            intent_id: id,
            intent,
        }]
    }
}

pub fn update(state: &mut PersonalState, message: Message) -> Vec<Effect> {
    match message {
        Message::Noop
        | Message::OpenDesktopEditor
        | Message::OpenBroadcast(_) => Vec::new(),
        Message::Programme(action) => programme::update(state, action),
        Message::Guide(action) => guide::update(state, action),
        Message::Builder(action) => builder::update(state, action),
        Message::EditField(target) => entry::begin(state, target),
        Message::Enter(id, key) => entry::press(state, id, key),
        Message::Episodes(change) => episodes::update(state, change),
        Message::Selection(message) => selection::update(state, message),
        Message::Activity(message) => activity::update(state, message),
        Message::Bind(authority) => {
            if state.authority.as_ref() != Some(&authority) {
                *state = PersonalState {
                    authority: Some(authority),
                    scene: Uuid::new_v4(),
                    ..Default::default()
                };
            }
            Vec::new()
        }
        Message::Visible(visible) => {
            if state.visible == visible {
                return Vec::new();
            }
            state.episodes = None;
            state.discard = None;
            state.guide.finding = None;
            state.guide.follow_choice = None;
            state.guide.confirm = None;
            state.entry = None;
            state.last_entry = None;
            if !visible {
                builder::suspend(state);
            }
            state.visible = visible;
            state.scene = Uuid::new_v4();
            state.reads.leave_scene();
            if visible { state.refresh() } else { Vec::new() }
        }
        Message::Load => {
            state.request(ReadTarget::Directory, ReadRequest::Directory)
        }
        Message::New => {
            if guide::draft_in_use(state) {
                return vec![];
            }
            let Some(limits) = &state.limits else {
                return Vec::new();
            };
            let mut draft = Draft::new();
            if !limits.source_orders.contains(&draft.source_order) {
                let Some(order) = limits.source_orders.first() else {
                    return Vec::new();
                };
                draft.source_order = *order;
            }
            let id = draft.id;
            state.draft = Some(draft);
            state.preview = None;
            state.definition_review = None;
            state.preset_seed = None;
            state.preset_follow = None;
            state.navigate(Route::Sources(id), FocusKey::Name(id), true)
        }
        Message::NewPreset(preset) => standard::begin(state, preset),
        Message::Open(id) => {
            state.section = programme::Section::Programme;
            state.guide.confirm = None;
            if state
                .channels
                .iter()
                .any(|row| row.id == id && row.archived)
            {
                return vec![];
            }
            if state.channels.iter().any(|c| c.id == id && !c.personal) {
                return vec![Effect::OpenFinite(id)];
            }
            if matches!(state.presentation.route, Route::Directory)
                && state
                    .channels
                    .iter()
                    .any(|row| row.id == id && row.personal && !row.archived)
            {
                // Native directional focus is not the model's return token.
                // Capture the actual opener before navigate pushes Directory.
                state.presentation.focus = Some(FocusKey::Channel(id));
            }
            let mut effects =
                state.navigate(Route::Board(id), FocusKey::Play(id), true);
            if state.limits.is_none() {
                effects.extend(
                    state
                        .request(ReadTarget::Directory, ReadRequest::Directory),
                );
            }
            effects.extend(
                state
                    .request(ReadTarget::Session(id), ReadRequest::Session(id)),
            );
            effects
        }
        Message::Edit(id) => {
            if !state.guide.can_edit(id) {
                return vec![];
            }
            if state
                .draft
                .as_ref()
                .is_some_and(|d| d.editing.map(|e| e.0) != Some(id))
                && guide::draft_in_use(state)
            {
                return vec![];
            }
            let Some(board) = state.boards.get(&id) else {
                return Vec::new();
            };
            // Reopening a dirty editor retains its stable draft identity.
            if state
                .draft
                .as_ref()
                .is_none_or(|d| d.editing.map(|v| v.0) != Some(id))
            {
                state.draft = Some(board.edit());
                state.preview = None;
                state.definition_review = None;
                state.preset_seed = None;
                state.preset_follow = None;
            }
            let draft_id = state.draft.as_ref().expect("draft").id;
            state.presentation.focus = Some(FocusKey::Sources(id));
            let mut effects = state.navigate(
                Route::Sources(draft_id),
                FocusKey::AddSource(draft_id),
                true,
            );
            effects.extend(state.preview());
            effects
        }
        Message::EditSource {
            channel_id,
            source_id,
        } => {
            if !state
                .boards
                .get(&channel_id)
                .is_some_and(|b| b.sources.iter().any(|s| s.id == source_id))
            {
                return Vec::new();
            }
            let mut effects = update(state, Message::Edit(channel_id));
            if state.draft.as_ref().and_then(|d| d.editing).map(|e| e.0)
                != Some(channel_id)
            {
                return effects;
            }
            effects.retain(|e| !matches!(e, Effect::Focus(_)));
            if let Some(parent) = state.parents.last_mut() {
                parent.token.presentation.focus =
                    Some(FocusKey::BoardSource(channel_id, source_id));
                parent.token.presentation.selected_source = Some(source_id);
            }
            effects.extend(update(state, Message::OpenSource(source_id)));
            effects
        }
        Message::SettingsDone => {
            state.settings_snapshot = None;
            update(state, Message::Back)
        }
        Message::SettingsCancel | Message::PickerDone => {
            update(state, Message::Back)
        }
        Message::AskDiscard(show) => {
            state.discard = state
                .draft
                .as_ref()
                .filter(|d| show && !state.unresolved_save(d.id))
                .map(|d| (d.id, d.generation));
            vec![]
        }
        Message::CancelEditing => {
            if let Some(draft) = &state.draft
                && state.unresolved_save(draft.id)
            {
                return vec![];
            }
            state.episodes = None;
            state.discard = None;
            if let Some(draft) = &state.draft {
                state.selection.discard(draft.id);
            }
            state.draft = None;
            state.preview = None;
            state.definition_review = None;
            state.preset_seed = None;
            state.preset_follow = None;
            state.settings_snapshot = None;
            update(state, Message::Back)
        }
        Message::Back if state.keypad().is_some() => {
            state.entry = None;
            vec![]
        }
        Message::Back if state.guide.finding.take().is_some() => vec![],
        Message::Back if state.guide.follow_choice.take().is_some() => vec![],
        Message::Back if state.guide.confirm.take().is_some() => vec![],
        Message::Back if state.episodes.is_some() => {
            state.episodes = None;
            vec![]
        }
        Message::Back if state.discard.take().is_some() => vec![],
        Message::Back => {
            if matches!(
                state.presentation.route,
                Route::SourceSettings(_, _) | Route::TurnSettings(_)
            ) {
                if let Some(mut original) = state.settings_snapshot.take() {
                    original.changed();
                    state.draft = Some(original);
                }
            }
            while let Some(saved) = state.parents.pop() {
                if state.restore_presentation(&saved) {
                    let mut effects = vec![Effect::Restore(saved.token)];
                    effects.extend(state.refresh());
                    return effects;
                }
            }
            state.navigate(Route::Directory, FocusKey::NewChannel, false)
        }
        Message::AddSource => {
            let Some(draft) = &state.draft else {
                return Vec::new();
            };
            let id = draft.id;
            state.presentation.focus = Some(FocusKey::AddSource(id));
            let mut effects = state.navigate(
                Route::Picker(id),
                FocusKey::PickerTab(state.presentation.picker_tab),
                true,
            );
            effects.extend(state.picker(false));
            effects
        }
        Message::OpenSource(source) => {
            let Some(draft) = &state.draft else {
                return Vec::new();
            };
            if !draft.sources.iter().any(|s| s.id == source) {
                return Vec::new();
            }
            state.settings_snapshot = Some(draft.clone());
            state.presentation.focus = Some(FocusKey::SourceSettings(source));
            state.navigate(
                Route::SourceSettings(draft.id, source),
                FocusKey::SourceProgress(
                    source,
                    draft
                        .sources
                        .iter()
                        .find(|s| s.id == source)
                        .expect("source")
                        .progress,
                ),
                true,
            )
        }
        Message::OpenTurnSettings => {
            let Some(draft) = &state.draft else {
                return Vec::new();
            };
            state.settings_snapshot = Some(draft.clone());
            state.presentation.focus = Some(FocusKey::TurnSettings);
            state.navigate(
                Route::TurnSettings(draft.id),
                FocusKey::Order(draft.source_order),
                true,
            )
        }
        Message::NameChanged(value) => edit_draft(state, |d| d.title = value),
        Message::SetProgress(id, progress) => edit_draft(state, |d| {
            if let Some(s) = d.source_mut(id) {
                s.progress = progress;
                if progress == Progress::Ordinary {
                    s.start = None;
                    s.caught_up = CaughtUp::Wait;
                }
            }
        }),
        Message::SetStart(id, start) => edit_draft(state, |d| {
            if let Some(s) = d
                .source_mut(id)
                .filter(|s| s.progress == Progress::Independent)
            {
                s.start = Some(start);
            }
        }),
        Message::SetProcessing(id, processing) => edit_draft(state, |d| {
            if let Some(s) = d.source_mut(id) {
                s.processing = processing;
            }
        }),
        Message::SetCaughtUp(id, caught_up) => edit_draft(state, |d| {
            if let Some(s) = d.source_mut(id) {
                if s.progress == Progress::Independent
                    || caught_up == CaughtUp::Wait
                {
                    s.caught_up = caught_up;
                }
            }
        }),
        Message::SetOrder(order) => {
            edit_draft(state, |d| d.source_order = order)
        }
        Message::SetTurnKind(kind) => edit_draft(state, |d| d.turn_kind = kind),
        Message::EpisodeInput(value) => {
            edit_draft(state, |d| d.episode_input = value)
        }
        Message::MinuteInput(value) => edit_draft(state, |d| {
            d.minute_input = value;
            d.imported_time = None;
        }),
        Message::MoveSource(id, later) => {
            if let Some(draft) = &mut state.draft {
                draft.move_source(id, later);
            }
            state.presentation.focus = Some(FocusKey::Source(id));
            state.preview()
        }
        Message::RemoveSource(id) => {
            let Some(draft) = &mut state.draft else {
                return Vec::new();
            };
            let index =
                draft.sources.iter().position(|s| s.id == id).unwrap_or(0);
            if !draft.remove_source(id) {
                return Vec::new();
            }
            let focus = draft
                .sources
                .get(index.min(draft.sources.len().saturating_sub(1)))
                .map_or(FocusKey::AddSource(draft.id), |s| {
                    FocusKey::Source(s.id)
                });
            state.presentation.focus = Some(focus.clone());
            let mut effects = vec![Effect::Focus(focus)];
            effects.extend(state.preview());
            effects
        }
        Message::PickerTab(tab) => {
            if tab == PickerTab::Collections && standard::following_entry(state)
            {
                return Vec::new();
            }
            state.presentation.picker_tab = tab;
            state.scene = Uuid::new_v4();
            state.reads.leave_scene();
            let mut effects = vec![Effect::Focus(FocusKey::PickerTab(tab))];
            effects.extend(state.picker(false));
            if standard::following_entry(state) && !state.following.loaded {
                effects.extend(
                    state
                        .request(ReadTarget::Following, ReadRequest::Following),
                );
            }
            effects
        }
        Message::PickerQuery(value) => {
            match state.presentation.picker_tab {
                PickerTab::Series => state.presentation.series_query = value,
                PickerTab::Collections => {
                    state.presentation.collections_query = value
                }
            }
            *state.picker_page_mut() = PickerPage::default();
            state.picker(false)
        }
        Message::PickerSearch => state.picker(false),
        Message::PickerMore => state.picker(true),
        Message::ChooseFollowing(shown) => {
            if state.guide.finding.is_some()
                || state.guide.follow_choice.is_some()
            {
                return vec![];
            }
            let Some(item) = shown.row(state).cloned() else {
                return vec![];
            };
            standard::choose_following(state, item)
        }
        Message::Choose(item) => {
            // Delayed Add source from an ordinary draft is never consent to Follow.
            if standard::following_entry(state) {
                return Vec::new();
            }
            if !standard::seed_supported(state) {
                return Vec::new();
            }
            let Some(draft) = &mut state.draft else {
                return Vec::new();
            };
            let Some(id) = draft.add_source(item.target.clone(), item.title)
            else {
                return Vec::new();
            };
            if let (Some(limits), Some(source)) =
                (&state.limits, draft.source_mut(id))
            {
                if !limits.processing.contains(&source.processing) {
                    if let Some(processing) = limits.processing.first() {
                        source.processing = *processing;
                    }
                }
            }
            if let (Some(seed), Some(source)) =
                (&state.preset_seed, draft.source_mut(id))
            {
                source.progress = Progress::Independent;
                source.start = None;
                source.caught_up = match seed.source_defaults.caught_up {
                    ferrex_core::api::types::channels::CaughtUpBehavior::Repeat => CaughtUp::Repeat,
                    _ => CaughtUp::Wait,
                };
            }
            state.presentation.focus =
                Some(FocusKey::PickerTarget(item.target));
            Vec::new()
        }
        Message::Refresh => {
            if let Some(review) = state.definition_review.as_ref().filter(|review| {
                matches!(state.presentation.route,
                    Route::Sources(id) | Route::SourceSettings(id, _) | Route::TurnSettings(id)
                    if id == review.draft_id)
            }) {
                return state.request(
                    ReadTarget::Session(review.channel_id),
                    ReadRequest::Session(review.channel_id),
                );
            }
            let mut effects = state.refresh();
            if let Route::Board(id) = state.presentation.route {
                effects.extend(state.request(
                    ReadTarget::Session(id),
                    ReadRequest::Session(id),
                ));
            }
            effects
        }
        Message::ForecastDue { authority, scene } => {
            // The in-progress episode form belongs to a qualified preview.
            // Replacing it underneath the user would throw away typed ranges.
            if state.episodes.is_some()
                || state.authority.as_ref() != Some(&authority)
                || state.scene != scene
                || !state.visible
            {
                return Vec::new();
            }
            state.refresh()
        }
        Message::ReadCompleted { key, result } => {
            read_completed(state, key, result)
        }
        Message::SaveReviewed {
            scene,
            draft,
            generation,
            preview,
        } => {
            if state.visible
                && state.scene == scene
                && state.presentation.route == Route::Sources(draft)
                && state.draft.as_ref().is_some_and(|d| {
                    d.id == draft && d.generation == generation
                })
                && state.preview.as_ref().is_some_and(|p| {
                    p.id == preview && p.generation == generation
                })
                && state.discard.is_none()
                && state.episodes.is_none()
                && state.keypad().is_none()
            {
                update(state, Message::Save)
            } else {
                vec![]
            }
        }
        Message::DiscardConfirmed {
            scene,
            draft,
            generation,
        } => {
            if state.visible
                && state.scene == scene
                && state.presentation.route == Route::Sources(draft)
                && state.draft.as_ref().is_some_and(|d| {
                    d.id == draft && d.generation == generation
                })
                && state.discard == Some((draft, generation))
                && state.keypad().is_none()
            {
                update(state, Message::CancelEditing)
            } else {
                vec![]
            }
        }
        Message::Save => {
            if let Some(reason) = state.save_blocked_reason() {
                state.error = Some(reason.into());
                return Vec::new();
            }
            let payload = WritePayload::Save {
                draft: state.draft.clone().expect("validated draft"),
                preview: state.preview.clone().expect("validated preview"),
            };
            let effects = state.write(payload.clone());
            if let [Effect::Write { command_id, .. }] = effects.as_slice() {
                selection::capture_save(state, *command_id, &payload);
            }
            effects
        }
        Message::PreviewMyChanges | Message::UseSavedSettings => {
            let use_saved = matches!(message, Message::UseSavedSettings);
            let Some(review) = state.definition_review.clone() else {
                return Vec::new();
            };
            let Some(latest) = review.latest else {
                return Vec::new();
            };
            if !matches!(state.presentation.route, Route::Sources(id) if id == review.draft_id)
                || !state
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.id == review.draft_id)
                || state.unresolved_save(review.draft_id)
            {
                return Vec::new();
            }
            if state.boards.get(&review.channel_id).is_some_and(|board| {
                board.definition_revision > latest.definition_revision
            }) {
                return state.begin_definition_review(review.draft_id);
            }
            if use_saved {
                state.selection.discard(review.draft_id);
                let mut saved = latest.edit();
                saved.id = review.draft_id;
                state.draft = Some(saved);
                state.presentation.selected_source = None;
                state.preset_seed = None;
            } else if let Some(draft) = &mut state.draft {
                draft.editing =
                    Some((review.channel_id, latest.definition_revision));
                draft.changed();
            }
            state.definition_review = None;
            state.settings_snapshot = None;
            state.preview = None;
            state.forecast_error = None;
            state.error = None;
            state.discard_rejected_saves(review.draft_id);
            state.preview()
        }
        Message::RetryWrite(id) => {
            let Some(attempt) = state.writes.get_mut(&id) else {
                return Vec::new();
            };
            if state.authority.as_ref() != Some(&attempt.authority)
                || attempt.phase == WritePhase::Committed
                || attempt.phase == WritePhase::Pending
            {
                return Vec::new();
            }
            if !attempt.unresolved()
                && !state.limits.as_ref().is_some_and(|limits| {
                    match &attempt.payload {
                        WritePayload::Save { .. } => true,
                        WritePayload::Follow { .. } => limits.follow,
                        WritePayload::Manual {
                            action: ManualAction::Undo { .. },
                            ..
                        } => limits.manual_watch && limits.undo,
                        WritePayload::Manual { .. } => limits.manual_watch,
                    }
                })
            {
                return Vec::new();
            }
            attempt.retry();
            vec![Effect::Write {
                authority: attempt.authority.clone(),
                command_id: id,
                payload: attempt.payload.clone(),
            }]
        }
        Message::WriteCompleted {
            authority,
            command_id,
            result,
        } => write_completed(state, authority, command_id, result),
        Message::PlayAlone(_) => Vec::new(), // Consumed by the admission adapter.
        Message::Play(id) => state.playback(PlaybackIntent::Play(id)),
        Message::Resume(id) => state.playback(PlaybackIntent::Resume(id)),
        Message::PlayIfIdle(id, resume) => {
            state.playback(PlaybackIntent::PlayIfIdle(id, resume))
        }
        Message::TakeOver(id) if state.takeover_offered(id) => {
            state.playback(PlaybackIntent::TakeOver(id))
        }
        Message::TakeOver(_) => Vec::new(),
        Message::NextTurn(id) => state.playback(PlaybackIntent::NextTurn(id)),
        Message::Exit(id) => state.playback(PlaybackIntent::Exit(id)),
        Message::RetryCurrent(id) => state.playback(PlaybackIntent::Retry(id)),
        Message::RetryPlayback => {
            let (Some(authority), Some((intent_id, intent))) =
                (&state.authority, state.playback_pending)
            else {
                return Vec::new();
            };
            state.playback_error = None;
            vec![Effect::Playback {
                authority: authority.clone(),
                intent_id,
                intent,
            }]
        }
        Message::RuntimeSnapshot { authority, board } => {
            if state.authority.as_ref() != Some(&authority) {
                return Vec::new();
            }
            install_board(state, board);
            state.refresh()
        }
        Message::ShowMoreForecast => {
            state.forecast_groups = state.forecast_groups.max(3) + 3;
            Vec::new()
        }

        Message::PlaybackCompleted {
            authority,
            intent_id,
            result,
        } => {
            if state.authority.as_ref() != Some(&authority)
                || state.playback_pending.as_ref().map(|p| p.0)
                    != Some(intent_id)
            {
                return Vec::new();
            }
            match result {
                Ok(board) => {
                    state.playback_pending = None;
                    state.playback_was_uncertain = false;
                    install_board(state, board);
                    state.refresh()
                }
                Err(error) => {
                    state.playback_error_for = state.playback_pending.map(
                        |(_, intent)| match intent {
                            PlaybackIntent::Play(id)
                            | PlaybackIntent::Resume(id)
                            | PlaybackIntent::PlayIfIdle(id, _)
                            | PlaybackIntent::TakeOver(id)
                            | PlaybackIntent::NextTurn(id)
                            | PlaybackIntent::Exit(id)
                            | PlaybackIntent::Retry(id) => id,
                        },
                    );
                    state.playback_was_uncertain |= error.delivery == ferrex_player_api::channels::PersonalDelivery::Uncertain;
                    if !state.playback_was_uncertain && matches!(error.delivery,
                        ferrex_player_api::channels::PersonalDelivery::NotDispatched | ferrex_player_api::channels::PersonalDelivery::Rejected) {
                        state.playback_pending = None;
                    }
                    state.playback_error = Some(error);
                    Vec::new()
                }
            }
        }
        Message::Watch(id) => {
            if !matches!(id, MediaID::Movie(_) | MediaID::Episode(_)) {
                return Vec::new();
            }
            state.watch_error = None;
            state.presentation.focus = Some(FocusKey::Watch(id));
            let mut effects = state.navigate(
                Route::WatchRecord(id),
                FocusKey::Watch(id),
                true,
            );
            effects.extend(
                state.request(ReadTarget::Watch(id), ReadRequest::Watch(id)),
            );
            effects
        }
        Message::WatchContext(context) => {
            let context = context.filter(|id| {
                matches!(id, MediaID::Movie(_) | MediaID::Episode(_))
            });
            if state.watch_context == context {
                return Vec::new();
            }
            if let Some(old) = state.watch_context {
                state.reads.leave_target(&ReadTarget::Watch(old));
            }
            state.watch_context = context;
            state.watch_error = None;
            context.map_or_else(Vec::new, |media| state.refresh_watch(media))
        }
        Message::RefreshWatch(id) => {
            if state.watch_context == Some(id)
                || matches!(state.presentation.route, Route::WatchRecord(media) if media == id)
            {
                state.refresh_watch(id)
            } else {
                Vec::new()
            }
        }
        Message::Mark(id, watched) => {
            if !state
                .limits
                .as_ref()
                .is_some_and(|limits| limits.manual_watch)
                || !matches!(id, MediaID::Movie(_) | MediaID::Episode(_))
                || state.pending_manual(id).is_some()
                || state.manual_needs_refresh(id)
            {
                return Vec::new();
            }
            let Some(item) = state.global.get(&id) else {
                return Vec::new();
            };
            state.write(WritePayload::Manual {
                media_id: id,
                canonical_key: item.canonical_key.clone(),
                expected_revision: item.revision,
                action: if watched {
                    ManualAction::Watched
                } else {
                    ManualAction::Unwatched
                },
            })
        }
        Message::Undo(id) => {
            if !state
                .limits
                .as_ref()
                .is_some_and(|limits| limits.manual_watch && limits.undo)
                || state.pending_manual(id).is_some()
                || state.manual_needs_refresh(id)
            {
                return Vec::new();
            }

            let (Some((original_media, action_id)), Some(item)) =
                (state.manual_receipt(id), state.global.get(&id))
            else {
                return Vec::new();
            };
            state.write(WritePayload::Manual {
                media_id: original_media,
                canonical_key: item.canonical_key.clone(),
                expected_revision: item.revision,
                action: ManualAction::Undo { action_id },
            })
        }
        Message::Follow(id) => {
            if !state.following.loaded {
                return state
                    .request(ReadTarget::Following, ReadRequest::Following);
            }
            if state.following.get(id).is_some()
                || !state.limits.as_ref().is_some_and(|l| l.follow)
                || state.pending_follow(id).is_some()
            {
                return Vec::new();
            }
            state.write(WritePayload::Follow {
                series_id: id,
                expected_channel_revision: None,
            })
        }
        Message::FollowContext(context) => {
            if let Some(context) = &context {
                if let Some(key) = context.canonical_series_key {
                    state.following.bind_alias(context.series_id, key);
                }
            }
            state.follow_context = context;
            if state.follow_context.is_none()
                && state.preset_follow.is_none()
                && !standard::following_entry(state)
            {
                state.reads.leave_target(&ReadTarget::Following);
                Vec::new()
            } else {
                state.refresh_following()
            }
        }
        Message::RefreshFollowing => state.refresh_following(),
        Message::OpenFollowing(series) => state
            .following
            .get(series)
            .map(|member| vec![Effect::OpenPersonal(member.channel_id)])
            .unwrap_or_default(),
        Message::BoardScrolled(offset) => {
            state.presentation.board_scroll = offset;
            Vec::new()
        }
        Message::SourcesScrolled(offset) => {
            state.presentation.sources_scroll = offset;
            Vec::new()
        }
        Message::PickerScrolled(offset) => {
            match state.presentation.picker_tab {
                PickerTab::Series => state.presentation.series_scroll = offset,
                PickerTab::Collections => {
                    state.presentation.collections_scroll = offset
                }
            }
            Vec::new()
        }
    }
}

fn edit_draft(
    state: &mut PersonalState,
    edit: impl FnOnce(&mut Draft),
) -> Vec<Effect> {
    if let Some(draft) = &mut state.draft {
        edit(draft);
        draft.changed();
    }
    state.error = None;
    state.preview()
}
fn definition_changed(error: &PersonalChannelError) -> bool {
    use ferrex_player_api::channels::PersonalChannelCode;
    error.code == PersonalChannelCode::PreviewStale
        || matches!(&error.code, PersonalChannelCode::OtherServer(code) if code == "channel_definition_changed")
}
fn read_completed(
    state: &mut PersonalState,
    key: ReadKey,
    result: PersonalResult<ReadResponse>,
) -> Vec<Effect> {
    if state.selection.page.pending.as_ref() == Some(&key) {
        return selection::read_completed(state, key, result);
    }
    if state.activity.pending.as_ref() == Some(&key) {
        return activity::read_completed(state, key, result);
    }
    let Some(auth) = state.authority.as_ref() else {
        return Vec::new();
    };
    let generation = state.generation(&key.target);
    let ReadCompletion::Finished { apply, follow_up } =
        state.reads.complete(&key, auth, state.scene, generation)
    else {
        return Vec::new();
    };
    let mut effects = Vec::new();
    if apply && matches!(key.target, ReadTarget::Build | ReadTarget::FindSource)
    {
        return builder::completed(state, key.target, result);
    }
    if apply {
        match result {
            Ok(ReadResponse::Directory { limits, channels })
                if key.target == ReadTarget::Directory =>
            {
                state.limits = limits;
                state.channels = channels;
                state.capability_checked = true;
                state.item_navigation = false;
                state.collection_lineups = false;
                state.builder_available = false;
                state.standard = None;
                state.guide.facts.clear();
                state.guide.confirm = None;
                state.following_channel = None;
                state.error = None;
            }
            Ok(ReadResponse::DirectoryStandard {
                builder,
                item_navigation,
                collection_lineups,
                facts,
                limits,
                channels,
                standard,
                following_channel,
            }) if key.target == ReadTarget::Directory => {
                state.limits = limits;
                state.channels = channels;
                state.standard = standard;
                state.item_navigation = item_navigation;
                state.collection_lineups = collection_lineups;
                state.builder_available = builder;
                state.guide.facts = facts;
                state.guide.confirm = None;
                state.selection.missing_route = false;
                state.following_channel = following_channel;
                state.capability_checked = true;
                state.error = None;
            }
            Ok(ReadResponse::Board(board))
                if key.target == ReadTarget::Session(board.channel_id) =>
            {
                let mut saved = board.clone();
                install_board(state, board);
                if let Some(newer) =
                    state.boards.get(&saved.channel_id).filter(|board| {
                        board.definition_revision > saved.definition_revision
                    })
                {
                    saved = newer.clone();
                }
                if state.definition_review.as_ref().is_some_and(|review| {
                    review.channel_id == saved.channel_id
                        && state
                            .draft
                            .as_ref()
                            .is_some_and(|draft| draft.id == review.draft_id)
                }) {
                    let review = state
                        .definition_review
                        .as_mut()
                        .expect("matching review");
                    if saved.definition_revision < review.base_revision {
                        state.error = Some("Couldn’t confirm the saved settings. Reload before continuing.".into());
                    } else if saved.definition_revision == review.base_revision
                    {
                        let draft_id = review.draft_id;
                        state.definition_review = None;
                        state.error = None;
                        state.forecast_error = None;
                        state.discard_rejected_saves(draft_id);
                        effects.extend(state.preview());
                    } else {
                        review.latest = Some(saved);
                        state.error = None;
                        state.forecast_error = None;
                    }
                }
            }
            Ok(ReadResponse::Forecast {
                channel_id,
                forecast,
            }) if key.target == ReadTarget::Forecast(channel_id) => {
                let mut reload_definition = false;
                if let Some(board) = state.boards.get_mut(&channel_id) {
                    reload_definition = forecast.definition_revision
                        > board.definition_revision;
                    if forecast.definition_revision >= board.definition_revision
                        && forecast.can_replace(&board.future)
                    {
                        board.future = forecast;
                        state.forecast_error = None;
                    }
                }
                if reload_definition {
                    effects.extend(state.request(
                        ReadTarget::Session(channel_id),
                        ReadRequest::Session(channel_id),
                    ));
                }
            }
            Ok(ReadResponse::SelectionPreview {
                preview,
                selections,
                review,
            }) if key.target == ReadTarget::Preview(preview.draft_id) => {
                if selection::install_preview(
                    state, &key, &preview, selections, review,
                ) {
                    if !review {
                        state.preview = Some(preview);
                    }
                    state.forecast_error = None;
                } else {
                    state.forecast_error = Some(
                        "Couldn’t confirm the episode selection preview."
                            .into(),
                    );
                }
            }
            Ok(ReadResponse::SelectionUnavailable(id))
                if key.target == ReadTarget::Preview(id) =>
            {
                state.selection.missing_route = true;
                state.forecast_error = Some(
                    "Episode selection isn’t available on this server.".into(),
                );
            }
            Ok(ReadResponse::Preview(preview))
                if key.target == ReadTarget::Preview(preview.draft_id)
                    && preview.generation == generation =>
            {
                if state.definition_review.is_none() {
                    state.preview = Some(preview);
                    state.forecast_error = None;
                }
            }
            Ok(ReadResponse::Picker {
                items,
                next_cursor,
                append,
            }) if matches!(key.target, ReadTarget::Picker(_, _)) => {
                for item in &items {
                    if let (SourceTarget::Series(id), Some(canonical)) =
                        (&item.target, item.series_key)
                    {
                        state.following.bind_alias(*id, canonical);
                    }
                }
                let page = state.picker_page_mut();
                if !append {
                    page.items.clear();
                }
                for item in items {
                    if !page.items.iter().any(|old| old.target == item.target) {
                        page.items.push(item);
                    }
                }
                page.cursor = next_cursor;
                page.loaded = true;
                page.error = None;
            }
            Ok(ReadResponse::Watch(items))
                if matches!(key.target, ReadTarget::Watch(_)) =>
            {
                for item in items {
                    state.global.observe(item);
                }
                state.watch_error = None;
            }
            Ok(ReadResponse::WatchContext { limits, items })
                if matches!(key.target, ReadTarget::Watch(_)) =>
            {
                state.limits = limits;
                state.capability_checked = true;
                for item in items {
                    state.global.observe(item);
                }
                state.watch_error = None;
            }
            Ok(ReadResponse::Following { limits, members })
                if key.target == ReadTarget::Following =>
            {
                state.limits = limits;
                state.capability_checked = true;
                if state.following.replace(members) {
                    effects.extend(standard::settle_following(state));
                } else {
                    state.following.invalidate();
                    state.following.error =
                        Some("Couldn’t confirm followed series.".into());
                }
            }
            Ok(_) => {
                state.error = Some(
                    "Couldn’t confirm the requested channel response.".into(),
                );
            }
            Err(error) => match key.target {
                ReadTarget::Preview(id) if definition_changed(&error) => {
                    state.forecast_error = Some(error.to_string());
                    effects.extend(state.begin_definition_review(id));
                }
                ReadTarget::Forecast(_) | ReadTarget::Preview(_) => {
                    state.forecast_error = Some(error.to_string())
                }
                ReadTarget::Picker(_, _) => {
                    state.picker_page_mut().error = Some(error.to_string())
                }
                ReadTarget::Following => {
                    state.following.invalidate();
                    state.following.error = Some(error.to_string())
                }
                ReadTarget::Watch(_) => {
                    state.watch_error = Some(error.to_string())
                }
                _ => state.error = Some(error.to_string()),
            },
        }
    }
    if follow_up {
        effects.extend(match key.target {
            ReadTarget::Following => state.refresh_following(),
            ReadTarget::Watch(media) => state.refresh_watch(media),
            ReadTarget::Session(id) => {
                state.request(ReadTarget::Session(id), ReadRequest::Session(id))
            }
            _ => state.refresh(),
        });
    }
    effects
}
/// Preview freshness uses elapsed time on this device, independent of server clock skew.
pub(crate) fn forecast_deadline(milliseconds: u64) -> std::time::Instant {
    let now = std::time::Instant::now();
    now.checked_add(std::time::Duration::from_millis(milliseconds))
        .unwrap_or(now)
}

fn install_board(state: &mut PersonalState, mut board: Board) {
    if state.boards.get(&board.channel_id).is_none_or(|old| {
        board.definition_revision >= old.definition_revision
            && board.session_revision >= old.session_revision
    }) {
        if let Some(old) = state.boards.get_mut(&board.channel_id) {
            if !board.future.can_replace(&old.future) {
                board.future = std::mem::take(&mut old.future);
                if board.session_revision > old.session_revision
                    || board.definition_revision > old.definition_revision
                {
                    board.future.stale = true;
                }
            }
        }
        state.boards.insert(board.channel_id, board);
    }
}
fn install_definition(state: &mut PersonalState, board: Board) {
    if let Some(old) = state.boards.get_mut(&board.channel_id) {
        if board.definition_revision >= old.definition_revision {
            old.definition_revision = board.definition_revision;
            old.title = board.title;
            old.sources = board.sources;
            old.source_order = board.source_order;
            old.turn_size = board.turn_size;
            old.future.stale = true;
        }
    } else {
        state.boards.insert(board.channel_id, board);
    }
}
fn response_matches(payload: &WritePayload, response: &WriteResponse) -> bool {
    match (payload, response) {
        (WritePayload::Save { draft, .. }, WriteResponse::Saved { board }) => {
            !board.channel_id.is_nil()
                && draft.editing.is_none_or(|(id, revision)| {
                    id == board.channel_id
                        && revision.checked_add(1)
                            == Some(board.definition_revision)
                })
                && (draft.editing.is_some() || board.definition_revision == 1)
        }
        (
            WritePayload::Manual {
                media_id,
                canonical_key,
                action,
                ..
            },
            WriteResponse::Manual {
                media_id: received,
                action_id,
                items,
                undoable,
            },
        ) => {
            media_id == received
                && !action_id.is_nil()
                && items.iter().any(|i| {
                    i.media_id == *media_id && i.canonical_key == *canonical_key
                })
                && *undoable == !matches!(action, ManualAction::Undo { .. })
        }
        (
            WritePayload::Follow { series_id, .. },
            WriteResponse::Followed {
                series_id: received,
                canonical_series_key,
                channel_id,
                source_id,
                ..
            },
        ) => {
            series_id == received
                && canonical_series_key.is_valid()
                && !channel_id.is_nil()
                && !source_id.is_nil()
        }
        (_, WriteResponse::CommittedAdvanced) => true,
        _ => false,
    }
}
fn write_completed(
    state: &mut PersonalState,
    authority: Authority,
    id: Uuid,
    result: PersonalResult<WriteResponse>,
) -> Vec<Effect> {
    if state.authority.as_ref() != Some(&authority) {
        return Vec::new();
    }
    let Some(attempt) = state.writes.get_mut(&id) else {
        return Vec::new();
    };
    if attempt.authority != authority || attempt.phase == WritePhase::Committed
    {
        return Vec::new();
    }
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            let stale_draft = if definition_changed(&error) {
                match &attempt.payload {
                    WritePayload::Save { draft, .. } => Some(draft.id),
                    _ => None,
                }
            } else {
                None
            };
            attempt.failed(error);
            if attempt.phase == WritePhase::Rejected
                && matches!(attempt.payload, WritePayload::Follow { .. })
            {
                state.following.invalidate();
                return state
                    .request(ReadTarget::Following, ReadRequest::Following);
            }
            return stale_draft
                .map_or_else(Vec::new, |id| state.begin_definition_review(id));
        }
    };
    if !response_matches(&attempt.payload, &response) {
        attempt.failed(PersonalChannelError::protocol(
            ferrex_player_api::channels::PersonalDelivery::Uncertain,
        ));
        return Vec::new();
    }
    if !attempt.acknowledge(&authority, id) {
        return Vec::new();
    }
    let payload = attempt.payload.clone();
    match (payload, response) {
        (WritePayload::Save { draft, .. }, WriteResponse::Saved { board }) => {
            let channel_id = board.channel_id;
            selection::saved(state, id, channel_id);
            install_definition(state, board);
            state.following.invalidate();
            // A matching write settles off-scene without resurrecting its editor.
            if matches!(state.presentation.route, Route::Sources(id) if id == draft.id)
                && state.draft.as_ref().is_some_and(|d| {
                    d.id == draft.id && d.generation == draft.generation
                })
            {
                state.draft = None;
                state.preview = None;
                state.definition_review = None;
                state.preset_seed = None;
                state.preset_follow = None;
                state.section = programme::Section::Programme;
                // The editor consumed its Board caller by completing Save.
                // Keep deeper directory/player-origin return context intact.
                if state.parents.last().is_some_and(|parent| {
                    parent.authority == authority
                        && parent.token.presentation.route
                            == Route::Board(channel_id)
                }) {
                    state.parents.pop();
                }
                let mut effects = state.navigate(
                    Route::Board(channel_id),
                    FocusKey::Play(channel_id),
                    false,
                );
                effects.extend(state.request(
                    ReadTarget::Session(channel_id),
                    ReadRequest::Session(channel_id),
                ));
                effects.extend(state.refresh_following());
                effects
            } else {
                state.refresh_following()
            }
        }
        (
            WritePayload::Manual { .. },
            WriteResponse::Manual {
                media_id,
                action_id,
                items,
                undoable,
            },
        ) => {
            for item in items {
                state.global.observe(item);
            }
            let canonical_key = state
                .global
                .get(&media_id)
                .map(|item| item.canonical_key.clone());
            state.manual_receipts.retain(|old_media, _| {
                state.global.get(old_media).is_none_or(|item| {
                    Some(&item.canonical_key) != canonical_key.as_ref()
                })
            });
            if undoable {
                state.manual_receipts.insert(media_id, action_id);
            }
            let mut effects = vec![Effect::InvalidateGlobal(vec![media_id])];
            effects.extend(state.refresh());
            effects
        }
        (
            WritePayload::Follow { .. },
            WriteResponse::Followed {
                series_id,
                canonical_series_key,
                channel_id,
                source_id,
                definition_revision: _,
            },
        ) => {
            // This is a factual receipt, possibly replayed after removal. Bind
            // its authorized alias, then read current membership before showing
            // Following or completing a preset enrollment.
            let _ = (channel_id, source_id);
            state.following.bind_alias(series_id, canonical_series_key);
            state.following.invalidate();
            let mut effects =
                state.request(ReadTarget::Following, ReadRequest::Following);
            effects.extend(state.refresh());
            effects
        }
        (_, WriteResponse::CommittedAdvanced) => state.refresh(),
        _ => {
            state.error = Some("The acknowledged action returned a different result. Reload before continuing.".into());
            Vec::new()
        }
    }
}

pub fn subscription(state: &PersonalState) -> Subscription<Message> {
    let (Some(authority), Some(limits)) = (&state.authority, &state.limits)
    else {
        return Subscription::none();
    };
    if !state.visible
        || state.episodes.is_some()
        || !matches!(
            state.presentation.route,
            Route::Board(_)
                | Route::Sources(_)
                | Route::SourceSettings(_, _)
                | Route::TurnSettings(_)
        )
    {
        return Subscription::none();
    }
    let authority = authority.clone();
    let scene = state.scene;
    iced::time::every(std::time::Duration::from_secs(
        limits.refresh_seconds.max(1),
    ))
    .with((authority, scene))
    .map(|((authority, scene), _)| Message::ForecastDue { authority, scene })
}
/// Standard desktop composition. The shared view owner selects this only in
/// desktop mode; another presentation reuses state/messages/effects directly.
pub fn view<'a>(
    state: &'a PersonalState,
    root: &'a crate::state::State,
) -> Element<'a, Message> {
    iced::widget::responsive(move |bounds| {
        let mut context = visual::Context::new(root);
        context.bounds = bounds;
        match state.presentation.route {
            Route::Directory | Route::Board(_) => {
                turn_board::view(state, context)
            }
            Route::Sources(_)
            | Route::SourceSettings(_, _)
            | Route::TurnSettings(_) => sources::view(state, context),
            Route::Picker(_) => source_picker::view(state, context),
            Route::Builder => builder::view(state, context),
            Route::WatchRecord(_) => sources::watch_record(state, context),
        }
    })
    .into()
}
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|v| i64::try_from(v.as_millis()).ok())
        .unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::channels::{PersonalChannelCode, PersonalDelivery};
    pub(super) fn ready() -> PersonalState {
        PersonalState {
            authority: Some(Authority {
                epoch: Uuid::new_v4(),
                account_id: Uuid::new_v4(),
                server: "http://127.0.0.1:9".into(),
                api_identity: 1,
            }),
            scene: Uuid::new_v4(),
            visible: true,
            limits: Some(Limits {
                max_sources: 50,
                max_turn_items: 50,
                max_forecast_items: 50,
                processing: vec![Processing::AfterTurn],
                source_orders: vec![SourceOrder::ShuffledRounds],
                turn_kinds: vec![TurnKind::OneItem],
                caught_up: vec![CaughtUp::Wait],
                refresh_seconds: 30,
                manual_watch: true,
                undo: true,
                follow: true,
            }),
            ..Default::default()
        }
    }
    pub(super) fn board(id: Uuid, revision: u64) -> Board {
        Board {
            channel_id: id,
            definition_revision: revision,
            session_revision: 0,
            title: "My channel".into(),
            sources: vec![DraftSource {
                id: Uuid::new_v4(),
                target: SourceTarget::Series(SeriesID(Uuid::new_v4())),
                title: "A series".into(),
                progress: Progress::Ordinary,
                start: None,
                processing: Processing::AfterTurn,
                caught_up: CaughtUp::Wait,
            }],
            source_order: SourceOrder::ShuffledRounds,
            turn_size: TurnSize::OneItem,
            status: PlaybackStatus::Ready,
            has_started: false,
            replaying: false,
            current: None,
            item_index: 0,
            future: ForecastView::default(),
        }
    }
    #[test]
    fn editor_parent_prefix_rejects_changed_authority_without_restoring_any_state()
     {
        let mut state = ready();
        let channel = Uuid::new_v4();
        state.boards.insert(channel, board(channel, 1));
        update(&mut state, Message::Open(channel));
        let saved = state.editor_presentation_return().unwrap();
        let limits = state.limits.clone();
        let mut authority = state.authority.clone().unwrap();
        authority.epoch = Uuid::new_v4();
        update(&mut state, Message::Bind(authority.clone()));
        state.limits = limits;
        update(&mut state, Message::New);
        update(
            &mut state,
            Message::NameChanged("Current account draft".into()),
        );
        update(&mut state, Message::AddSource);
        state.settings_snapshot = state.draft.clone();
        state.boards.insert(channel, board(channel, 9));
        let intent = Uuid::new_v4();
        state.playback_pending =
            Some((intent, PlaybackIntent::Resume(channel)));
        let command = Uuid::new_v4();
        let mut attempt = WriteAttempt::new(
            authority.clone(),
            command,
            WritePayload::Follow {
                series_id: SeriesID(Uuid::new_v4()),
                expected_channel_revision: None,
            },
        );
        attempt.failed(PersonalChannelError::protocol(
            PersonalDelivery::Uncertain,
        ));
        state.writes.insert(command, attempt);
        let parents = state.parents.iter().map(|p| p.scene).collect::<Vec<_>>();
        let presentation = state.presentation.clone();
        let scene = state.scene;
        let draft = state.draft.as_ref().unwrap();
        let current_draft = (draft.id, draft.generation, draft.title.clone());
        assert!(!state.restore_editor_presentation(&saved));
        assert_eq!(state.authority, Some(authority));
        assert_eq!(state.scene, scene);
        assert_eq!(state.presentation.route, presentation.route);
        assert_eq!(state.presentation.focus, presentation.focus);
        assert_eq!(
            state.parents.iter().map(|p| p.scene).collect::<Vec<_>>(),
            parents
        );
        let draft = state.draft.as_ref().unwrap();
        assert_eq!(
            (draft.id, draft.generation, draft.title.clone()),
            current_draft
        );
        let snapshot = state.settings_snapshot.as_ref().unwrap();
        assert_eq!(
            (snapshot.id, snapshot.generation, snapshot.title.clone()),
            current_draft
        );
        assert_eq!(state.boards[&channel].definition_revision, 9);
        assert_eq!(state.playback_pending.as_ref().map(|p| p.0), Some(intent));
        assert_eq!(state.writes[&command].phase, WritePhase::Uncertain);
    }
    #[test]
    fn uncertain_playback_retries_original_intent_after_rejected_retry() {
        let mut state = ready();
        let channel = Uuid::new_v4();
        let effects = update(&mut state, Message::Play(channel));
        let [
            Effect::Playback {
                authority,
                intent_id,
                ..
            },
        ] = effects.as_slice()
        else {
            panic!("play effect")
        };
        let authority = authority.clone();
        let intent_id = *intent_id;
        update(
            &mut state,
            Message::PlaybackCompleted {
                authority: authority.clone(),
                intent_id,
                result: Err(PersonalChannelError::protocol(
                    PersonalDelivery::Uncertain,
                )),
            },
        );
        let retry = update(&mut state, Message::RetryPlayback);
        assert!(
            matches!(retry.as_slice(), [Effect::Playback { intent_id: same, .. }] if *same == intent_id)
        );
        update(
            &mut state,
            Message::PlaybackCompleted {
                authority: authority.clone(),
                intent_id,
                result: Err(PersonalChannelError {
                    code: PersonalChannelCode::UpgradeRequired,
                    delivery: PersonalDelivery::Rejected,
                    status: Some(409),

                    message: None,
                }),
            },
        );
        assert_eq!(
            state.playback_pending.as_ref().map(|p| p.0),
            Some(intent_id)
        );
        let again = update(&mut state, Message::RetryPlayback);
        assert!(
            matches!(again.as_slice(), [Effect::Playback { intent_id: same, .. }] if *same == intent_id)
        );
        update(
            &mut state,
            Message::PlaybackCompleted {
                authority,
                intent_id,
                result: Ok(board(channel, 1)),
            },
        );
        assert!(state.playback_pending.is_none());
    }
    #[test]
    fn definite_pre_dispatch_playback_failure_allows_another_explicit_action() {
        let mut state = ready();
        let channel = Uuid::new_v4();
        update(&mut state, Message::Play(channel));
        let original = state.playback_pending.unwrap().0;
        let authority = state.authority.clone().unwrap();
        update(
            &mut state,
            Message::PlaybackCompleted {
                authority,
                intent_id: original,
                result: Err(PersonalChannelError::unsupported()),
            },
        );
        assert!(state.playback_pending.is_none());
        update(&mut state, Message::Play(channel));
        assert_ne!(state.playback_pending.unwrap().0, original);
    }
    #[test]
    fn successful_edit_consumes_only_its_board_parent_before_back() {
        let mut state = ready();
        let channel = Uuid::new_v4();
        let mut current = board(channel, 1);
        current.session_revision = 8;
        current.has_started = true;
        current.status = PlaybackStatus::Playing;
        state.boards.insert(channel, current);
        update(&mut state, Message::Open(channel));
        let effects = update(&mut state, Message::Edit(channel));
        let draft = state.draft.clone().unwrap();
        let key = effects
            .into_iter()
            .find_map(|effect| match effect {
                Effect::Read { key, .. }
                    if key.target == ReadTarget::Preview(draft.id) =>
                {
                    Some(key)
                }
                _ => None,
            })
            .expect("editor preview");
        let accepted = Preview {
            id: Uuid::new_v4(),
            expires_at: i64::MAX,
            content_hash: "accepted".into(),
            draft_id: draft.id,
            generation: draft.generation,
            initialization: HashMap::new(),
            forecast: ForecastView::default(),
        };
        update(
            &mut state,
            Message::ReadCompleted {
                key,
                result: Ok(ReadResponse::Preview(accepted)),
            },
        );
        let save = update(&mut state, Message::Save);
        let [
            Effect::Write {
                authority,
                command_id,
                ..
            },
        ] = save.as_slice()
        else {
            panic!("save effect")
        };
        let message = Message::WriteCompleted {
            authority: authority.clone(),
            command_id: *command_id,
            result: Ok(WriteResponse::Saved {
                board: board(channel, 2),
            }),
        };
        update(&mut state, message);
        assert_eq!(state.presentation.route, Route::Board(channel));
        let saved = &state.boards[&channel];
        assert_eq!(saved.definition_revision, 2);
        assert_eq!(saved.session_revision, 8);
        assert_eq!(saved.status, PlaybackStatus::Playing);
        assert!(saved.has_started);
        update(&mut state, Message::Back);
        assert_eq!(state.presentation.route, Route::Directory);
    }
    #[test]
    fn different_write_response_keeps_original_action_uncertain() {
        let mut state = ready();
        let authority = state.authority.clone().unwrap();
        let id = Uuid::new_v4();
        let series_id = SeriesID(Uuid::new_v4());
        state.writes.insert(
            id,
            WriteAttempt::new(
                authority.clone(),
                id,
                WritePayload::Follow {
                    series_id,
                    expected_channel_revision: None,
                },
            ),
        );
        update(
            &mut state,
            Message::WriteCompleted {
                authority,
                command_id: id,
                result: Ok(WriteResponse::Saved {
                    board: board(Uuid::new_v4(), 1),
                }),
            },
        );
        assert_eq!(state.writes[&id].phase, WritePhase::Uncertain);
        assert!(state.writes[&id].unresolved());
        assert!(state.boards.is_empty());
    }
    fn follow_context(series: SeriesID) -> FollowContext {
        FollowContext {
            series_id: series,
            canonical_series_key: Some(
                ferrex_model::channels::CanonicalSeriesKey {
                    provider: ferrex_model::channels::CanonicalProvider::Tmdb,
                    series_id: 42,
                },
            ),
        }
    }
    #[test]
    fn personal_follow_stale_membership_read_requires_a_current_projection_after_receipt()
     {
        let mut state = ready();
        state.visible = false;
        let series = SeriesID(Uuid::new_v4());
        let context = follow_context(series);
        let read =
            update(&mut state, Message::FollowContext(Some(context.clone())));
        let [Effect::Read { key, .. }] = read.as_slice() else {
            panic!("membership read");
        };
        let limits = state.limits.clone();
        update(
            &mut state,
            Message::ReadCompleted {
                key: key.clone(),
                result: Ok(ReadResponse::Following {
                    limits,
                    members: Vec::new(),
                }),
            },
        );
        let effects = update(&mut state, Message::RefreshFollowing);
        let [Effect::Read { key, .. }] = effects.as_slice() else {
            panic!("refresh membership");
        };
        let key = key.clone();
        update(&mut state, Message::Follow(series));
        let id = state.pending_follow(series).unwrap().command_id;
        let authority = state.authority.clone().unwrap();
        update(
            &mut state,
            Message::WriteCompleted {
                authority,
                command_id: id,
                result: Ok(WriteResponse::Followed {
                    series_id: series,
                    canonical_series_key: context.canonical_series_key.unwrap(),
                    channel_id: Uuid::new_v4(),
                    source_id: Uuid::new_v4(),
                    definition_revision: 1,
                }),
            },
        );
        let limits = state.limits.clone();
        let effects = update(
            &mut state,
            Message::ReadCompleted {
                key,
                result: Ok(ReadResponse::Following {
                    limits,
                    members: Vec::new(),
                }),
            },
        );
        assert!(state.following.get(series).is_none());
        assert!(!state.following.loaded);
        assert!(
            matches!(effects.as_slice(), [Effect::Read { key, .. }] if key.target == ReadTarget::Following)
        );
    }
    #[test]
    fn personal_follow_hidden_context_drops_late_read_and_stops_refresh() {
        let mut state = ready();
        state.visible = false;
        let series = SeriesID(Uuid::new_v4());
        let effects = update(
            &mut state,
            Message::FollowContext(Some(follow_context(series))),
        );
        let [Effect::Read { key, .. }] = effects.as_slice() else {
            panic!("membership read");
        };
        let key = key.clone();
        update(&mut state, Message::FollowContext(None));
        assert!(update(&mut state, Message::RefreshFollowing).is_empty());
        update(
            &mut state,
            Message::ReadCompleted {
                key,
                result: Err(PersonalChannelError::unsupported()),
            },
        );
        assert!(state.following.error.is_none());
        assert!(!state.following.loaded);
    }
    #[test]
    fn personal_follow_duplicate_copies_share_one_unresolved_action() {
        let mut state = ready();
        let first = SeriesID(Uuid::new_v4());
        let other = SeriesID(Uuid::new_v4());
        let canonical = follow_context(first).canonical_series_key.unwrap();
        state.following.bind_alias(first, canonical);
        state.following.bind_alias(other, canonical);
        assert!(state.following.replace(Vec::new()));
        assert_eq!(update(&mut state, Message::Follow(first)).len(), 1);
        assert!(update(&mut state, Message::Follow(other)).is_empty());
        assert_eq!(
            state.pending_follow(first).unwrap().command_id,
            state.pending_follow(other).unwrap().command_id
        );
    }
    fn refresh_board_state() -> (PersonalState, Uuid) {
        let mut state = ready();
        let id = Uuid::new_v4();
        let mut current = board(id, 1);
        current.session_revision = 5;
        current.future = ForecastView {
            definition_revision: 1,
            scheduler_revision: 1,
            watch_revision: 8,
            policy_revision: 1,
            corpus_revision: 1,
            evaluated_at: 100,
            revision: "opaque-newer-watch".into(),
            ..Default::default()
        };
        current.current = Some(TurnView {
            key: "fixed-turn".into(),
            source_id: current.sources[0].id,
            source_title: current.sources[0].title.clone(),
            progress: Progress::Independent,
            partial: false,
            items: vec![ItemView {
                media_id: MediaID::Movie(ferrex_model::MovieID(Uuid::new_v4())),
                title: "Current movie".into(),
                subtitle: None,
                duration_ms: Some(300_000),
                position_ms: 30_000,
                occurrence_id: Some(Uuid::new_v4()),
            }],
        });
        state.presentation.route = Route::Board(id);
        state.presentation.focus = Some(FocusKey::Play(id));
        state.boards.insert(id, current);
        (state, id)
    }
    fn foreground_forecast_key(state: &mut PersonalState) -> ReadKey {
        let authority = state.authority.clone().unwrap();
        let scene = state.scene;
        let effects = update(state, Message::ForecastDue { authority, scene });
        let [Effect::Read { key, .. }] = effects.as_slice() else {
            panic!("forecast read");
        };
        key.clone()
    }
    #[test]
    fn personal_refresh_session_keeps_newer_watch_forecast_and_accepts_confirmed_position()
     {
        let (mut state, id) = refresh_board_state();
        let mut incoming = state.boards[&id].clone();
        incoming.session_revision = 6;
        incoming.current.as_mut().unwrap().items[0].position_ms = 120_000;
        incoming.future.watch_revision = 7;
        incoming.future.scheduler_revision = 2;
        let authority = state.authority.clone().unwrap();
        update(
            &mut state,
            Message::RuntimeSnapshot {
                authority,
                board: incoming,
            },
        );
        let board = &state.boards[&id];
        assert_eq!(board.session_revision, 6);
        assert_eq!(
            board.current.as_ref().unwrap().items[0].position_ms,
            120_000
        );
        assert_eq!(board.future.watch_revision, 8);
        assert!(board.future.stale);
        assert_eq!(state.presentation.focus, Some(FocusKey::Play(id)));
    }
    #[test]
    fn personal_refresh_later_timestamp_does_not_override_older_global_watch_revision()
     {
        let (mut state, id) = refresh_board_state();
        let key = foreground_forecast_key(&mut state);
        let mut incoming = state.boards[&id].future.clone();
        incoming.watch_revision = 7;
        incoming.evaluated_at = 200;
        incoming.revision = "opaque-other-hash".into();
        update(
            &mut state,
            Message::ReadCompleted {
                key,
                result: Ok(ReadResponse::Forecast {
                    channel_id: id,
                    forecast: incoming,
                }),
            },
        );
        assert_eq!(state.boards[&id].future.revision, "opaque-newer-watch");
        assert_eq!(
            state.boards[&id].current.as_ref().unwrap().key,
            "fixed-turn"
        );
    }
    #[test]
    fn personal_refresh_new_definition_requests_session_and_coalesces_its_followup()
     {
        let (mut state, id) = refresh_board_state();
        let key = foreground_forecast_key(&mut state);
        let mut incoming = state.boards[&id].future.clone();
        incoming.definition_revision = 2;
        let effects = update(
            &mut state,
            Message::ReadCompleted {
                key,
                result: Ok(ReadResponse::Forecast {
                    channel_id: id,
                    forecast: incoming,
                }),
            },
        );
        let [
            Effect::Read {
                key,
                request: ReadRequest::Session(channel),
            },
        ] = effects.as_slice()
        else {
            panic!("definition read");
        };
        assert_eq!(*channel, id);
        let session_key = key.clone();
        assert_eq!(state.boards[&id].definition_revision, 1);
        assert_eq!(
            state.boards[&id].current.as_ref().unwrap().key,
            "fixed-turn"
        );
        update(&mut state, Message::Refresh);
        let mut authoritative = state.boards[&id].clone();
        authoritative.definition_revision = 2;
        let followup = update(
            &mut state,
            Message::ReadCompleted {
                key: session_key,
                result: Ok(ReadResponse::Board(authoritative)),
            },
        );
        assert!(
            matches!(followup.as_slice(), [Effect::Read { request: ReadRequest::Session(channel), .. }] if *channel == id)
        );
    }
}

/// Stable native action targets. Scene lifetime is fenced by the foundation;
/// neither preview/dirty generations nor mutable labels enter these IDs.
pub fn focus_id(key: &FocusKey) -> iced::widget::Id {
    let id = match key {
        FocusKey::NewChannel => "personal-new".into(),
        FocusKey::Builder => "channel-builder-input".into(),
        FocusKey::Channel(id) => format!("personal-channel:{id}"),
        FocusKey::Name(id) => format!("personal-name:{id:?}"),
        FocusKey::AddSource(_) => "personal-add-source".into(),
        FocusKey::Source(id) | FocusKey::SourceSettings(id) => {
            format!("personal-source-settings:{id}")
        }
        FocusKey::BoardSource(channel, source) => {
            format!("personal-board-source:{channel}:{source}")
        }
        FocusKey::SourceProgress(id, value) => {
            format!("personal-progress:{id}:{value:?}")
        }
        FocusKey::Sources(id) => format!("personal-sources-action:{id}"),
        FocusKey::Order(value) => format!("personal-order:{value:?}"),
        FocusKey::TurnSettings => "personal-turn-settings".into(),
        FocusKey::PickerTab(tab) => format!("personal-picker-tab:{tab:?}"),
        FocusKey::PickerTarget(target) => {
            format!("personal-picker-target:{target:?}")
        }
        FocusKey::Play(id) => format!("personal-play:{id}"),
        FocusKey::NextTurn(id) => format!("personal-next:{id}"),
        FocusKey::Watch(id) => format!("personal-watch:{id:?}"),
        FocusKey::StartingPoint(id) => {
            format!("personal-start:{id}:FromOrdinary")
        }
        FocusKey::Save => "personal-save".into(),
        FocusKey::Back => "personal-back".into(),
    };
    iced::widget::Id::from(id)
}
pub fn action_id(message: &Message) -> iced::widget::Id {
    match message {
        Message::New => focus_id(&FocusKey::NewChannel),
        Message::Builder(action) => action.id(),
        Message::OpenDesktopEditor => {
            iced::widget::Id::from("tenfoot-channel-editor")
        }
        Message::EditField(target) => target.id(),
        Message::Open(id) => focus_id(&FocusKey::Channel(*id)),
        Message::Edit(id) => focus_id(&FocusKey::Sources(*id)),
        Message::EditSource {
            channel_id,
            source_id,
        } => focus_id(&FocusKey::BoardSource(*channel_id, *source_id)),
        Message::AddSource => iced::widget::Id::from("personal-add-source"),
        Message::OpenSource(id) => focus_id(&FocusKey::SourceSettings(*id)),
        Message::OpenTurnSettings => focus_id(&FocusKey::TurnSettings),
        Message::SetProgress(id, value) => {
            focus_id(&FocusKey::SourceProgress(*id, *value))
        }
        Message::SetStart(id, value) => {
            iced::widget::Id::from(format!("personal-start:{id}:{value:?}"))
        }
        Message::SetOrder(value) => focus_id(&FocusKey::Order(*value)),
        Message::PickerTab(tab) => focus_id(&FocusKey::PickerTab(*tab)),
        Message::Guide(guide::Action::ReviewFollow(choice))
        | Message::ChooseFollowing(choice) => focus_id(
            &FocusKey::PickerTarget(SourceTarget::Series(choice.series)),
        ),
        Message::Choose(item) => {
            focus_id(&FocusKey::PickerTarget(item.target.clone()))
        }
        Message::Play(id) | Message::Resume(id) => {
            focus_id(&FocusKey::Play(*id))
        }
        Message::NextTurn(id) => focus_id(&FocusKey::NextTurn(*id)),
        Message::Watch(id) => focus_id(&FocusKey::Watch(*id)),
        Message::Save | Message::SaveReviewed { .. } => {
            focus_id(&FocusKey::Save)
        }
        Message::Back => focus_id(&FocusKey::Back),
        _ => iced::widget::Id::from(format!("personal-action:{message:?}")),
    }
}

#[cfg(test)]
mod capability_recovery_tests {
    use super::*;

    #[test]
    fn channel_capability_recovery_admits_direct_board_play_only_after_current_read()
     {
        let mut state = super::tests::ready();
        let limits = state.limits.take();
        let id = Uuid::new_v4();
        state.boards.insert(id, super::tests::board(id, 1));
        let effects = update(&mut state, Message::Open(id));
        let capability_key = effects.iter().find_map(|effect| match effect {
            Effect::Read { key, request: ReadRequest::Directory } => Some(key.clone()),
            _ => None,
        }).expect("direct/restored board must recover its scoped playback capability");
        assert!(effects.iter().any(|effect| matches!(effect, Effect::Read { request: ReadRequest::Session(other), .. } if *other == id)));
        assert!(update(&mut state, Message::Play(id)).is_empty());
        assert!(state.playback_pending.is_none());
        state.presentation.board_scroll = 123.0;
        let effects = update(
            &mut state,
            Message::ReadCompleted {
                key: capability_key,
                result: Ok(ReadResponse::Directory {
                    limits,
                    channels: vec![],
                }),
            },
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Playback { .. }))
        );
        assert_eq!(state.presentation.route, Route::Board(id));
        assert_eq!(state.presentation.board_scroll, 123.0);
        let effects = update(&mut state, Message::Play(id));
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, Effect::Playback { .. }))
                .count(),
            1
        );
        let pending = state.playback_pending.map(|(id, _)| id);
        assert!(pending.is_some());
        assert!(update(&mut state, Message::Play(id)).is_empty());
        assert_eq!(state.playback_pending.map(|(id, _)| id), pending);
    }
}
