//! Ordinary desktop channel authoring. Opening, previewing and saving stay silent.
pub mod authoring;
pub mod broadcast;
mod feedback;
pub mod keypad;
pub mod lineup;
pub(crate) mod mark;
pub(crate) mod ordinary_transition;
pub(crate) mod personal_playback;
pub(crate) mod personal_root;
pub(crate) mod playback_bridge;
mod playback_metadata;
mod player_recovery;
mod presentation;
pub(crate) mod programme_art;
pub use player_recovery::Choice as PlayerRecovery;
pub(crate) use player_recovery::with_player_recovery;
pub(crate) mod remote_playback;
pub(crate) use presentation::{
    finite_review_tab_active, finite_tenfoot_preferred_focus,
    finite_tenfoot_view, review_tab,
};
mod text_probe;
pub(crate) mod tuning;
pub mod upcoming;
use super::{
    messages::UiMessage, tabs::CollectionPickerItem, types::ViewState,
};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    state::State,
};
use ferrex_core::api::types::{channels::*, collections::*};
use ferrex_model::{LibraryId, MediaID};
use ferrex_player_api::channels::{ChannelCommandPort, ChannelWriteError};
use ferrex_player_kit::over;
use iced::{
    Element, Length, Task,
    widget::{button, column, container, row, scrollable, text, text_input},
};
use upcoming::{UpcomingApply, UpcomingDraft};
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct ChannelsState {
    pub broadcast: broadcast::Live,
    pub(crate) programme_art: programme_art::Cache,
    pub(crate) collection_guide:
        crate::domains::ui::playback_ui::orders::ProgrammeGuide,
    #[cfg(test)]
    pub(crate) source_restore_test_port:
        Option<playback_bridge::personal::NativeRestoreTestPort>,
    pub epoch: Uuid,
    pub server_url: Option<String>,
    pub ordinary_selected: bool,
    pub reconcile_pending: bool,
    pub(crate) reconciliation_lease:
        Option<ordinary_transition::ReconciliationLease>,
    pub definitions: Vec<ChannelDefinition>,
    pub mode: ChannelModeResponse,
    pub commands: ChannelCommandPort,
    pub(crate) recovery_after_settlement: Option<bool>,
    pub(crate) recovery_end: Option<(Uuid, player_recovery::Target)>,
    /// Only the channel and exact request whose playback was refused.
    pub(crate) takeover_offer: Option<(Uuid, Uuid)>,
    pub(crate) command_failure:
        Option<ferrex_player_api::channels::PersonalChannelError>,
    /// Initial qualified Home caller, associated with this operation's request.
    pub(crate) home_playback: Option<(
        Option<Uuid>,
        super::playback_ui::origin::HomeChannelCaller,
        super::playback_ui::origin::PlaybackOrigin,
    )>,
    pub(crate) connected_eof:
        Option<crate::companion_receiver_root::normal::DeferredEof>,
    pub(crate) connected_capability:
        Option<(ferrex_player_api::channels::PersonalChannelApi, bool)>,
    pub(crate) connected_capability_loading: bool,
    pub(crate) connected_start: Option<(
        crate::domains::companion_receiver::runtime::StartedChannel,
        ferrex_player_playback::companion_receiver::NativeBinding,
        ferrex_player_playback::companion_receiver::NativeOwnerIdentity,
    )>,
    pub(crate) connected_finite:
        Option<crate::companion_receiver_root::normal::Boundary>,
    pub(crate) connected_finite_response: Option<ChannelCommandResponse>,
    pub(crate) connected_finite_prepared: Option<(
        ferrex_player_api::channels::PersonalChannelApi,
        ferrex_player_api::channels::PreparedPersonal<
            NegotiatedChannelCommandResponse,
        >,
    )>,

    pub(crate) terminal_binding: Option<playback_bridge::TerminalBinding>,
    pub queued_commands: std::collections::VecDeque<ChannelCommand>,
    pub device_id: Uuid,
    pub selected: Option<Uuid>,
    pub draft: Option<ChannelDraft>,
    pub preview: Option<ChannelPreview>,
    pub save_command_id: Option<Uuid>,
    pub save_attempt: Option<authoring::SaveAttempt>,
    pub authoring_scope: Option<authoring::Scope>,
    pub personal: authoring::personal::PersonalState,
    pub(crate) personal_io: Option<authoring::personal::Io>,
    pub(crate) personal_binding_error:
        Option<ferrex_player_api::channels::PersonalChannelError>,
    pub(crate) personal_runtime: Option<authoring::personal::runtime::Runtime>,
    pub(crate) personal_content:
        Option<crate::common::messages::ContentTaskAuthority>,
    pub(crate) personal_scope: Option<personal_root::Scope>,
    pub(crate) personal_parent: Option<(
        authoring::personal::model::Authority,
        Uuid,
        ferrex_presentation::navigation::FrameId,
    )>,
    /// A tagged finite definition continues through its existing authoring path.
    pub(crate) personal_finite: bool,
    pub(crate) personal_playback: personal_playback::Controller,
    pub(crate) remote_operation: Option<remote_playback::Operation>,
    pub(crate) retained_remote_operations:
        std::collections::HashMap<Uuid, remote_playback::Operation>,
    pub(crate) queued_remote_commands:
        std::collections::VecDeque<(Uuid, ChannelCommand)>,
    pub(crate) queue_reads: std::collections::HashSet<Uuid>,
    pub(crate) queue_ready: Option<remote_playback::QueueTarget>,
    pub(crate) device_names: std::collections::HashMap<Uuid, String>,
    pub preview_request: Option<Uuid>,
    pub refresh_request: Option<Uuid>,
    pub archive_request: Option<Uuid>,
    pub draft_generation: Uuid,
    pub unresolved_saves: Vec<authoring::SaveAttempt>,
    pub last_saved_definition: Option<ChannelDefinition>,
    pub(crate) lineup: lineup::Workspace,
    pub picker_query: String,
    pub picker_results: Vec<CollectionPickerItem>,
    pub upcoming: Option<UpcomingDraft>,
    pub upcoming_apply: Option<UpcomingApply>,
    /// Exact reload request and upcoming draft which the user opted to discard.
    pub(crate) upcoming_reload: Option<(Uuid, Uuid)>,
    pub busy: bool,
    pub error: Option<String>,
    pub runtime_notice: Option<String>,
    pub preview_notice: Option<String>,
    /// Native Review popup only; never a channel definition or write intent.
    pub(crate) finite_review_menu: Option<String>,
    /// Explicit synthetic-preset gate; the probe also requires its environment flag.
    pub text_probe_fixture: bool,
    pub upcoming_applied: bool,
    pub available: bool,
    pub collection_supported: bool,
}
impl ChannelsState {
    // A lost reply can hide a successful advance. Only a checkpoint can
    // safely settle before a new skip of the title still on screen.
    fn recovery_needs_retry(&self) -> bool {
        self.commands.pending.as_ref().is_some_and(|request| {
            !matches!(request.command, ChannelCommand::Checkpoint { .. })
        })
    }
    /// Select the fixed-lineup workspace without losing its editor or
    /// claiming playback. The guide owns the return context.
    pub fn open_lineup(&mut self) {
        self.personal_finite = true;
    }
}
#[derive(Debug, Clone, Copy, Default)]
pub struct GuideSupport {
    pub collections: bool,
    pub item_navigation: bool,
}

#[derive(Debug, Clone)]
pub struct ChannelDraft {
    pub editing: Option<(Uuid, u64)>,
    pub title: String,
    pub library_id: LibraryId,
    pub additional_library_ids: Vec<LibraryId>,
    pub manual: bool,
    pub items: Vec<(MediaID, String)>,
    /// Local picker evidence follows a title across reorders and filter edits.
    pub item_libraries: std::collections::HashMap<MediaID, LibraryId>,
    pub genre: String,
    pub max_runtime: String,
    pub filter_title: String,
    pub policy: ChannelPolicy,
    pub original_source: Option<ChannelSource>,
}
impl ChannelDraft {
    fn request(&self) -> Result<ChannelPreviewRequest, String> {
        if self.title.trim().is_empty() {
            return Err("Give your channel a name".into());
        }
        if self.title.trim().len() > authoring::TITLE_MAX_BYTES {
            return Err(authoring::SHORTEN_TITLE.into());
        }
        if let Some(index) = self
            .items
            .iter()
            .position(|(id, _)| self.missing_library(*id).is_some())
        {
            return Err(format!(
                "Pick {} needs a library outside your selection. Include it or remove the title.",
                index + 1
            ));
        }
        let source = if let Some(source) = &self.original_source {
            source.clone()
        } else if self.manual {
            ChannelSource::Manual {
                media_ids: self.items.iter().map(|v| v.0).collect(),
            }
        } else {
            let mut clauses = vec![];
            if !self.genre.trim().is_empty() {
                clauses.push(CollectionRulePredicate::Field {
                    field: CollectionRuleField::Genre,
                    operator: CollectionRuleOperator::Contains,
                    value: CollectionRuleValue::String(
                        self.genre.trim().into(),
                    ),
                });
            }
            if !self.filter_title.trim().is_empty() {
                clauses.push(CollectionRulePredicate::Field {
                    field: CollectionRuleField::Title,
                    operator: CollectionRuleOperator::Contains,
                    value: CollectionRuleValue::String(
                        self.filter_title.trim().into(),
                    ),
                });
            }
            if !self.max_runtime.trim().is_empty() {
                let minutes = self.max_runtime.trim().parse::<i64>().map_err(
                    |_| "Runtime must be a positive number of minutes",
                )?;
                if minutes <= 0 {
                    return Err("Runtime must be positive".into());
                }
                clauses.push(CollectionRulePredicate::Field {
                    field: CollectionRuleField::RuntimeMinutes,
                    operator: CollectionRuleOperator::LessThanOrEqual,
                    value: CollectionRuleValue::Integer(minutes),
                });
            }
            ChannelSource::Filter {
                rule: DynamicCollectionRule {
                    predicate: CollectionRulePredicate::All { clauses },
                    ..Default::default()
                },
            }
        };
        Ok(ChannelPreviewRequest {
            title: self.title.trim().into(),
            library_id: self.library_id,
            additional_library_ids: self.additional_library_ids.clone(),
            source,
            policy: self.policy.clone(),
        })
    }
}
#[derive(Debug, Clone)]
pub enum FiniteReviewMenuMessage {
    Toggle(String),
    Close(String),
    Pick(String, Box<ChannelsMessage>),
}
#[derive(Debug, Clone)]
pub enum ChannelsMessage {
    Broadcast(Box<broadcast::Message>),
    ProgrammeArtwork(
        Uuid,
        Option<
            Box<
                ferrex_player_api::media_references::ReferenceHydrationResponse,
            >,
        >,
    ),
    FiniteReviewMenu(FiniteReviewMenuMessage),
    PersonalPlayback(personal_playback::Message),
    RemotePlayback(remote_playback::Message),
    OwnershipRead {
        attempt: u64,
        response: ferrex_player_api::channels::PersonalResult<
            NegotiatedChannelModeResponse,
        >,
    },
    Personal(authoring::personal::Message),
    WatchRecordEscape {
        window: iced::window::Id,
        media: MediaID,
    },
    PersonalDirectory,
    Engine(ferrex_player_playback::channel_mode::ChannelCommand),
    PlayAcknowledged(ChannelPlaybackTicket),
    LibraryVideoReady(
        ChannelPlaybackTicket,
        Option<std::sync::Arc<super::catalog::playback::Programme>>,
    ),
    MetadataReady(
        ChannelPlaybackTicket,
        Result<
            ferrex_player_api::media_references::ReferenceHydrationResponse,
            String,
        >,
    ),
    OrdinaryReconciled(Result<(ChannelModeResponse, Uuid), String>),
    Scoped(Uuid, Box<ChannelsMessage>),
    Open,
    Refresh,
    Loaded(
        Uuid,
        Result<
            (
                Vec<ChannelDefinition>,
                ChannelModeResponse,
                Uuid,
                GuideSupport,
            ),
            String,
        >,
    ),
    ModeLoaded(Result<ChannelModeResponse, String>),
    Select(Uuid),
    New(LibraryId),
    Edit,
    EditDraft,
    Cancel,
    Title(String),
    Genre(String),
    Runtime(String),
    FilterTitle(String),
    Manual(bool),
    Library(LibraryId),
    AllLibraries(Vec<LibraryId>),
    SearchText(String),
    Search,
    SearchLoaded(Uuid, Result<Vec<CollectionPickerItem>, String>),
    Lineup(lineup::Action),
    LineupEditor(lineup::tv::Message),
    Collection(lineup::collection::Message),
    Programme(lineup::Programme),
    SavedOrder(lineup::OrderAction),
    GuideNext(lineup::GuideAdvance),
    PlayerRecovery(PlayerRecovery),
    MovePlaybackHere(Uuid, Uuid),
    Add(CollectionPickerItem),
    Remove(usize),
    Move(usize, bool),
    Preview,
    Previewed(Uuid, Result<ChannelPreview, String>),
    Save,
    Saved(Uuid, Result<ChannelDefinition, ChannelWriteError>),
    RetryRetainedSave(Uuid),
    ReviewSaved,
    SaveReviewed(
        Uuid,
        Result<(Vec<ChannelDefinition>, ChannelModeResponse), String>,
    ),
    SaveVerified(
        Uuid,
        Result<(Vec<ChannelDefinition>, ChannelModeResponse), String>,
    ),
    Archived(Uuid, Result<ChannelDefinition, String>),
    Archive,
    ConfirmArchive(Uuid),
    Start,
    Resume,
    PlayAlone,
    Switch,
    Exit,
    Next,
    Command(ChannelCommand),
    CommandWithId(Uuid, ChannelCommand),
    RetryCommand,
    RecoverControl {
        skip: bool,
    },
    Recover,
    ReloadUpcoming(Uuid),
    CommandCompleted(Uuid, Result<ChannelCommandResponse, String>),
    CommandFailed(Uuid, ferrex_player_api::channels::PersonalChannelError),
    TailRemove(usize),
    BeginTailEdit,
    UpcomingAction(Uuid, Box<ChannelsMessage>),
    /// Current and destination positions within the editable part of this run.
    TailMove(usize, usize),
    UndoTail,
    TailDiscardPrompt(bool),
    DiscardTail,
    ReviewTail,
    EditTail,
    ApplyTail,
}
impl From<ChannelsMessage> for UiMessage {
    fn from(value: ChannelsMessage) -> Self {
        Self::Channels(value)
    }
}
fn task<F>(
    epoch: Uuid,
    future: F,
    map: impl FnOnce(F::Output) -> ChannelsMessage + Send + 'static,
) -> Task<DomainMessage>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    Task::perform(future, move |result| {
        DomainMessage::Ui(
            ChannelsMessage::Scoped(epoch, Box::new(map(result))).into(),
        )
    })
}
fn reset_preview(s: &mut ChannelsState) {
    s.preview = None;
    s.save_command_id = None;
    s.error = None;
}
fn selected_session(s: &ChannelsState) -> Option<&ChannelSession> {
    s.mode
        .sessions
        .iter()
        .find(|session| Some(session.channel_id) == s.selected)
}
fn refresh(state: &mut State) -> Task<DomainMessage> {
    let current = &state.domains.ui.state.channels;
    if current.preview_request.is_some()
        || current.archive_request.is_some()
        || current.save_attempt.as_ref().is_some_and(|a| {
            matches!(
                a.phase,
                authoring::Phase::Pending | authoring::Phase::Verifying
            )
        })
    {
        return Task::none();
    }
    if state.domains.ui.state.channels.server_url.as_ref()
        != Some(&state.server_url)
    {
        state.domains.ui.state.channels = ChannelsState {
            epoch: Uuid::new_v4(),
            server_url: Some(state.server_url.clone()),
            ..Default::default()
        };
    }
    state.domains.ui.state.channels.busy = true;
    if state.domains.ui.state.channels.epoch.is_nil() {
        state.domains.ui.state.channels.epoch = Uuid::new_v4();
    }
    let api = state.api_service.clone();
    let personal_api = state.domains.ui.state.channels.personal_playback.api();
    let auth = state.domains.auth.state.auth_service.clone();
    let request_id = Uuid::new_v4();
    state.domains.ui.state.channels.authoring_scope =
        Some(authoring::Scope::capture(state));
    state.domains.ui.state.channels.refresh_request = Some(request_id);
    task(
        state.domains.ui.state.channels.epoch,
        async move {
            let capabilities = api
                .channel_capabilities()
                .await
                .map_err(|e| feedback::Read::Guide.failure(e))?;
            if capabilities.schema_version != CHANNEL_SCHEMA_VERSION {
                return Err(
                    "This server uses an unsupported channels version".into()
                );
            }
            let definitions = api
                .list_channels()
                .await
                .map_err(|e| feedback::Read::Guide.failure(e))?;
            let mode = if let Some(personal) = personal_api {
                let mode = personal.mode().await.map_err(|e| e.to_string())?;
                ChannelModeResponse {
                    mode: mode.mode,
                    sessions: mode
                        .sessions
                        .into_iter()
                        .filter_map(|session| match session {
                            ChannelSessionDocument::Finite(session) => {
                                Some(session)
                            }
                            ChannelSessionDocument::Personal(_) => None,
                        })
                        .collect(),
                }
            } else {
                api.channel_mode()
                    .await
                    .map_err(|e| feedback::Read::Programme.failure(e))?
            };
            let device_id = auth.current_device_id().await.map_err(|_| {
                String::from(
                    "Couldn’t identify this device. Sign in again to continue.",
                )
            })?;
            Ok((
                definitions,
                mode,
                device_id,
                GuideSupport {
                    collections: capabilities
                        .collection_source
                        .is_some_and(|v| v.supports_v1()),
                    item_navigation: capabilities.item_navigation_version
                        == Some(1),
                },
            ))
        },
        move |result| ChannelsMessage::Loaded(request_id, result),
    )
}
/// Explicit Home playback enters the retained finite Command port with a fresh
/// captured mode/session/device. A pending operation is never queued or rebased
/// by a new Home action. Cross-kind exits remain with personal_playback.
fn local_home(
    state: &mut State,
    mode: NegotiatedChannelModeResponse,
    definition: ChannelDefinition,
    session: ChannelSession,
    device: Uuid,
    caller: super::playback_ui::origin::HomeChannelCaller,
    idle: bool,
) -> Task<DomainMessage> {
    if state.domains.ui.state.channels.connected_finite.is_some()
        || !personal_playback::home_action_available(state)
        || device.is_nil()
        || definition.archived
        || definition.id != session.channel_id
        || mode.mode.revision
            < state.domains.ui.state.channels.mode.mode.revision
    {
        return Task::none();
    }
    let key = super::home_rows::ChannelKey {
        channel_id: definition.id,
        kind: super::home_rows::ChannelKind::Finite,
    };
    let Some(origin) = caller.for_admission(state, key) else {
        return Task::none();
    };
    let channel_id = definition.id;
    if crate::remote::party::invitation(state) {
        return crate::remote::party::offer_channel(
            state,
            channel_id,
            definition.revision,
            definition.preview.request.title,
        );
    }
    let active_personal = mode.mode.active_channel_id.is_some_and(|id| {
        mode.sessions.iter().any(|s|
        matches!(s, ChannelSessionDocument::Personal(s) if s.channel_id == id))
    });
    let active = mode.mode.active_channel_id;
    let has_started = session.has_started;
    let command = match active {
        _ if idle && tuning::foreign(&mode.mode, device) => {
            ChannelCommand::AcquireIdle { channel_id }
        }
        Some(active) if active != channel_id && !active_personal => {
            ChannelCommand::Switch {
                channel_id,
                observation: playback_bridge::outgoing_observation(state),
            }
        }
        _ if has_started => ChannelCommand::Resume { channel_id },
        _ => ChannelCommand::Start { channel_id },
    };
    let admission = super::playback_ui::ordinary::before_finite_admitted(
        state,
        command.clone(),
    );
    let deferred = match admission {
        super::playback_ui::ordinary::TransitionAdmission::Refused(work) => {
            return work.unwrap_or_else(Task::none);
        }
        super::playback_ui::ordinary::TransitionAdmission::Deferred(work) => {
            Some(work)
        }
        super::playback_ui::ordinary::TransitionAdmission::Continue => None,
    };
    super::home_rows::runtime::channels::local_submission(state);
    state.domains.ui.state.channels.home_playback =
        Some((None, caller, origin.clone()));
    if deferred.is_some() {
        super::playback_ui::origin::start(state, origin);
    }
    let channels = &mut state.domains.ui.state.channels;
    channels.mode = ChannelModeResponse {
        mode: mode.mode,
        sessions: mode
            .sessions
            .into_iter()
            .filter_map(|s| match s {
                ChannelSessionDocument::Finite(s) => Some(s),
                _ => None,
            })
            .collect(),
    };
    channels
        .mode
        .sessions
        .retain(|s| s.channel_id != channel_id);
    channels.mode.sessions.push(session);
    channels.device_id = device;
    channels.definitions.retain(|d| d.id != channel_id);
    channels.definitions.push(definition);
    if let Some(work) = deferred {
        return work;
    }
    if matches!(command, ChannelCommand::Switch { .. }) {
        playback_bridge::pause_engine(state);
    }
    update(state, ChannelsMessage::Command(command)).task
}

fn send_command(
    state: &mut State,
    command: ChannelCommand,
) -> Task<DomainMessage> {
    if crate::remote::party::invitation(state)
        && let ChannelCommand::Start { channel_id }
        | ChannelCommand::Resume { channel_id }
        | ChannelCommand::AcquireIdle { channel_id }
        | ChannelCommand::TakeOver { channel_id }
        | ChannelCommand::Switch { channel_id, .. } = &command
    {
        if let Some(d) = state
            .domains
            .ui
            .state
            .channels
            .definitions
            .iter()
            .find(|d| d.id == *channel_id)
        {
            let (revision, title) =
                (d.revision, d.preview.request.title.clone());
            return crate::remote::party::offer_channel(
                state,
                *channel_id,
                revision,
                title,
            );
        }
        return crate::remote::update(
            state,
            crate::remote::Message::OpenController,
        );
    }
    let local = if matches!(
        command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
            | ChannelCommand::AcquireIdle { .. }
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
    ) {
        remote_playback::independent_input(state);
        crate::remote::local_start(state)
    } else {
        Task::none()
    };
    Task::batch([local, send_command_with_id(state, command, None)])
}
fn send_command_with_id(
    state: &mut State,
    command: ChannelCommand,
    command_id: Option<Uuid>,
) -> Task<DomainMessage> {
    if command_id.is_some_and(|id| {
        !remote_playback::receiver_allowed(&state.domains.ui.state.channels, id)
    }) {
        return Task::none();
    }
    if command_id.is_some()
        && state.domains.ui.state.channels.commands.pending.is_some()
    {
        let channels = &mut state.domains.ui.state.channels;
        let id = command_id.unwrap();
        if !channels
            .queued_remote_commands
            .iter()
            .any(|(queued, _)| *queued == id)
        {
            channels.queued_remote_commands.push_back((id, command));
        }
        return Task::none();
    }
    if matches!(
        &command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
            | ChannelCommand::AcquireIdle { .. }
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
    ) && let Some(task) = super::playback_ui::ordinary::before_finite_with_id(
        state,
        command.clone(),
        command_id,
    ) {
        return task;
    }
    if matches!(
        &command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
            | ChannelCommand::AcquireIdle { .. }
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
    ) && personal_playback::selected_for_switch(state).is_some()
    {
        let command = match command {
            ChannelCommand::Switch { channel_id, .. } => {
                ChannelCommand::Start { channel_id }
            }
            command => command,
        };
        return personal_playback::start_finite_with_id(
            state, command, command_id,
        );
    }
    if !playback_bridge::accepts_observed_command(state, &command) {
        return Task::none();
    }
    let mut terminal_binding =
        playback_bridge::terminal_binding(state, &command);
    let s = &mut state.domains.ui.state.channels;
    if let ChannelCommand::ApplyUpcoming {
        channel_id,
        occurrence_ids,
    } = &command
    {
        let validation = if s.busy || s.commands.pending.is_some() {
            Err(
                "Wait for the pending channel operation before applying changes.",
            )
        } else if s.selected != Some(*channel_id) {
            Err("Select the channel whose upcoming changes you reviewed.")
        } else if let Some(draft) = &s.upcoming {
            if draft.base.channel_id != *channel_id
                || draft.order != *occurrence_ids
            {
                Err("Review this exact upcoming order before applying it.")
            } else {
                draft.validate_apply(selected_session(s))
            }
        } else {
            Err("Review upcoming changes before applying them.")
        };
        if let Err(error) = validation {
            s.error = Some(error.into());
            return Task::none();
        }
    }
    if matches!(
        &command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
            | ChannelCommand::AcquireIdle { .. }
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
    ) {
        ordinary_transition::select_channels(s);
    }
    if matches!(
        &command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
            | ChannelCommand::AcquireIdle { .. }
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
            | ChannelCommand::Exit { .. }
            | ChannelCommand::Advance { .. }
            | ChannelCommand::NextItem { .. }
            | ChannelCommand::PreviousItem { .. }
    ) {
        s.runtime_notice = None;
        s.last_saved_definition = None;
    }
    if !command_matches_active(s, &command) {
        return Task::none();
    }
    if s.commands.pending.is_some() {
        if matches!(&command, ChannelCommand::Checkpoint { .. }) {
            s.queued_commands
                .retain(|c| !matches!(c, ChannelCommand::Checkpoint { .. }));
        }
        s.queued_commands.push_back(command);
        return Task::none();
    }
    if s.device_id.is_nil() {
        s.error = Some("Reload channels to identify this device".into());
        return Task::none();
    }
    let channel_id = match &command {
        ChannelCommand::Start { channel_id }
        | ChannelCommand::Resume { channel_id }
        | ChannelCommand::AcquireIdle { channel_id }
        | ChannelCommand::TakeOver { channel_id }
        | ChannelCommand::ApplyUpcoming { channel_id, .. } => Some(*channel_id),
        ChannelCommand::Checkpoint { observation }
        | ChannelCommand::Pause { observation } => {
            Some(observation.ticket.channel_id)
        }
        ChannelCommand::Advance { ticket, .. }
        | ChannelCommand::PreviousItem { ticket, .. }
        | ChannelCommand::NextItem { ticket, .. }
        | ChannelCommand::LoadFailed { ticket } => Some(ticket.channel_id),
        _ => s.mode.mode.active_channel_id,
    };
    let mut expected_session_revision = s
        .mode
        .sessions
        .iter()
        .find(|session| Some(session.channel_id) == channel_id)
        .map(|session| session.revision);
    if matches!(&command, ChannelCommand::ApplyUpcoming { .. }) {
        expected_session_revision =
            s.upcoming.as_ref().map(|draft| draft.base.revision);
    }
    let request = ChannelCommandRequest {
        command_id: command_id.unwrap_or_else(Uuid::new_v4),
        expected_mode_revision: s.mode.mode.revision,
        expected_session_revision,
        expected_definition_revision: match &command {
            ChannelCommand::Start { channel_id } => s
                .definitions
                .iter()
                .find(|d| d.id == *channel_id)
                .map(|d| d.revision),
            _ => None,
        },
        device_id: s.device_id,
        command,
    };
    let upcoming_apply =
        if matches!(request.command, ChannelCommand::ApplyUpcoming { .. }) {
            s.upcoming.as_ref().map(|draft| UpcomingApply {
                command_id: request.command_id,
                draft_id: draft.id,
                channel_id: draft.base.channel_id,
                session_id: draft.base.id,
                revision: draft.base.revision,
                order: draft.order.clone(),
            })
        } else {
            None
        };
    if let Some(binding) = terminal_binding.as_mut() {
        binding.command_id = request.command_id;
    }
    let command_id = request.command_id;
    let exiting = matches!(request.command, ChannelCommand::Exit { .. });
    if let Err(error) = s.commands.begin(request) {
        s.error = Some(error.into());
        return Task::none();
    }
    s.takeover_offer = None;
    let mut admitted_home = None;
    if let Some((operation, caller, origin)) = s.home_playback.as_mut() {
        if operation.is_none()&&s.commands.pending.as_ref().is_some_and(|request|matches!(&request.command,ChannelCommand::Start{channel_id}|ChannelCommand::Resume{channel_id}|ChannelCommand::Switch{channel_id,..} if *channel_id==caller.key().channel_id)){
            *operation=Some(command_id);admitted_home=Some(origin.clone());
        }
    }
    remote_playback::submitted(s, command_id);
    personal_playback::finite_submitted(s, command_id, exiting);
    s.terminal_binding = terminal_binding;
    s.upcoming_apply = upcoming_apply;
    if let Some(origin) = admitted_home {
        super::playback_ui::origin::start(state, origin);
    }
    retry_command(state)
}
fn retry_command(state: &mut State) -> Task<DomainMessage> {
    if let Some(b) = state.domains.ui.state.channels.connected_finite.as_mut() {
        b.submit = true;
        return submit_connected(state);
    }
    let s = &mut state.domains.ui.state.channels;
    let Some(request) = s.commands.pending.clone() else {
        let channel = s.mode.mode.active_channel_id;
        return channel.map_or_else(Task::none, |channel_id| {
            send_command(state, ChannelCommand::Resume { channel_id })
        });
    };
    s.busy = true;
    s.error = None;
    let api = state.api_service.clone();
    let epoch = s.epoch;
    Task::perform(
        async move {
            let id = request.command_id;
            (id, {
                let critical = matches!(
                    request.command,
                    ChannelCommand::Advance { .. }
                        | ChannelCommand::NextItem { .. }
                        | ChannelCommand::PreviousItem { .. }
                        | ChannelCommand::Exit { .. }
                );
                let mut uncertain = false;
                let convert = |e: anyhow::Error| {
                    ferrex_player_api::channels::PersonalChannelError::from_http(
                        e, true,
                    )
                };
                let mut result = api
                    .channel_command(request.clone())
                    .await
                    .map_err(|e| convert(e.into()));
                ferrex_player_api::channels::retain_delivery_history(
                    &mut result,
                    &mut uncertain,
                );
                if critical {
                    for seconds in [1, 2, 4] {
                        if result.is_ok() {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(
                            seconds,
                        ))
                        .await;
                        result = api
                            .channel_command(request.clone())
                            .await
                            .map_err(|e| convert(e.into()));
                        ferrex_player_api::channels::retain_delivery_history(
                            &mut result,
                            &mut uncertain,
                        );
                    }
                }
                result.map_err(|e| {
                    let error = e;
                    log::warn!(
                        "Finite channel command failed: code={:?} status={:?}",
                        error.code,
                        error.status
                    );
                    error
                })
            })
        },
        move |(id, result)| {
            DomainMessage::Ui(
                ChannelsMessage::Scoped(
                    epoch,
                    Box::new(match result {
                        Ok(response) => {
                            ChannelsMessage::CommandCompleted(id, Ok(response))
                        }
                        Err(error) => ChannelsMessage::CommandFailed(id, error),
                    }),
                )
                .into(),
            )
        },
    )
}
fn verify_save_task(
    epoch: Uuid,
    id: Uuid,
    api: std::sync::Arc<dyn ferrex_player_api::services::api::ApiService>,
    review_current: bool,
) -> Task<DomainMessage> {
    Task::perform(
        async move {
            let definitions = api
                .list_channels()
                .await
                .map_err(|e| feedback::Read::Verification.failure(e))?;
            let mode = api
                .channel_mode()
                .await
                .map_err(|e| feedback::Read::Verification.failure(e))?;
            Ok((definitions, mode))
        },
        move |result| {
            DomainMessage::Ui(
                ChannelsMessage::Scoped(
                    epoch,
                    Box::new(if review_current {
                        ChannelsMessage::SaveReviewed(id, result)
                    } else {
                        ChannelsMessage::SaveVerified(id, result)
                    }),
                )
                .into(),
            )
        },
    )
}
/// Activate data for a route already committed by the shell, preserving the
/// existing account/epoch checks and busy-authoring refresh guard.
pub(crate) fn activate(state: &mut State) -> DomainUpdateResult {
    state.domains.ui.state.channels.personal_parent = None;
    state.domains.ui.state.channels.personal_finite = false;
    DomainUpdateResult::task(personal_root::synchronize(state))
}

pub(crate) fn tuned(state: &State) -> bool {
    personal_playback::selected_for_switch(state).is_some()
}

/// Resolve only a direct choice from the guide. A delayed confirmation
/// must still name the same channel, definition and account epoch.
pub(crate) fn destination(
    state: &State,
    message: &ChannelsMessage,
) -> Option<(Uuid, u64, String)> {
    use authoring::personal::Message as Choice;
    let channels = &state.domains.ui.state.channels;
    match message {
        ChannelsMessage::Broadcast(action) => {
            broadcast::destination(state, action)
        }
        ChannelsMessage::Start
        | ChannelsMessage::Resume
        | ChannelsMessage::PlayAlone
        | ChannelsMessage::Switch => {
            let id = channels.selected?;
            let definition = channels
                .definitions
                .iter()
                .find(|d| d.id == id && !d.archived)?;
            Some((
                id,
                definition.revision,
                definition.preview.request.title.clone(),
            ))
        }
        ChannelsMessage::Personal(
            Choice::Play(id)
            | Choice::PlayAlone(id)
            | Choice::Resume(id)
            | Choice::PlayIfIdle(id, _)
            | Choice::TakeOver(id),
        ) => channels
            .personal
            .boards
            .get(id)
            .map(|b| (*id, b.definition_revision, b.title.clone()))
            .or_else(|| {
                channels
                    .personal_playback
                    .definition(*id)
                    .filter(|d| !d.archived)
                    .map(|d| (*id, d.revision, d.title))
            }),
        _ => None,
    }
}

pub fn update(
    state: &mut State,
    message: ChannelsMessage,
) -> DomainUpdateResult {
    if matches!(
        message,
        ChannelsMessage::Personal(authoring::personal::Message::Back)
            | ChannelsMessage::Personal(authoring::personal::Message::Open(_))
            | ChannelsMessage::PersonalDirectory
            | ChannelsMessage::Select(_)
    ) && let Some(result) =
        super::home_rows::runtime::channels::before_navigation(
            state,
            &message.clone().into(),
        )
    {
        return result;
    }
    let scope = authoring::Scope::capture(state);
    if state
        .domains
        .ui
        .state
        .channels
        .authoring_scope
        .as_ref()
        .is_some_and(|previous| previous != &scope)
    {
        state.domains.ui.state.channels = ChannelsState {
            epoch: Uuid::new_v4(),
            server_url: Some(state.server_url.clone()),
            ..Default::default()
        };
    }
    if super::playback_ui::orders::admit_channel(state, &message) {
        return DomainUpdateResult::task(Task::none());
    }
    if let ChannelsMessage::Broadcast(message) = message {
        return broadcast::update(state, *message);
    }
    if let ChannelsMessage::PlayerRecovery(choice) = message {
        return player_recovery::choose(state, choice);
    }
    if let ChannelsMessage::LineupEditor(action) = message {
        return lineup::tv::update(state, action);
    }
    if let ChannelsMessage::GuideNext(choice) = message {
        if matches!(state.domains.ui.state.view, ViewState::Channels)
            && state.domains.ui.state.channels.personal_finite
            && state.domains.ui.state.channels.choose_advance(choice)
        {
            return update(state, ChannelsMessage::Next);
        }
        return DomainUpdateResult::task(Task::none());
    }
    if let ChannelsMessage::UpcomingAction(action, message) = message {
        let channels = &state.domains.ui.state.channels;
        if channels.upcoming.as_ref().is_some_and(|draft| {
            draft.action_id == action
                && channels.selected == Some(draft.base.channel_id)
        }) {
            return update(state, *message);
        }
        return DomainUpdateResult::task(Task::none());
    }
    if let ChannelsMessage::Scoped(epoch, message) = message {
        if epoch != state.domains.ui.state.channels.epoch
            || state.domains.ui.state.channels.server_url.as_ref()
                != Some(&state.server_url)
        {
            return DomainUpdateResult::task(Task::none());
        }
        return update(state, *message);
    }
    if matches!(message, ChannelsMessage::Open) {
        return super::shell_ui::update_shell_ui(
            state,
            super::shell_ui::UiShellMessage::SelectDestination(
                super::shell_ui::Destination::Channels,
            ),
        );
    }
    if let ChannelsMessage::Personal(message) = message {
        return DomainUpdateResult::task(personal_root::update(state, message));
    }
    if let ChannelsMessage::ProgrammeArtwork(id, result) = message {
        programme_art::loaded(state, id, result);
        return DomainUpdateResult::task(Task::none());
    }
    if let ChannelsMessage::Programme(target) = message {
        return target.open(state);
    }
    if let ChannelsMessage::FiniteReviewMenu(message) = message {
        return presentation::update_review_menu(state, message);
    }
    if let ChannelsMessage::WatchRecordEscape { window, media } = message {
        if personal_root::watch_record_keyboard_owner(state)
            != Some((window, media))
        {
            return DomainUpdateResult::task(Task::none());
        }
        // Use the button's existing guarded Back path, including its exact
        // personal caller/scroll/focus restoration and navigation admission.
        return update(
            state,
            ChannelsMessage::Personal(authoring::personal::Message::Back),
        );
    }
    if let ChannelsMessage::PersonalPlayback(message) = message {
        return DomainUpdateResult::task(personal_playback::update(
            state, message,
        ));
    }
    if matches!(message, ChannelsMessage::PersonalDirectory) {
        state.domains.ui.state.channels.close_save_check();
        state.domains.ui.state.channels.last_saved_definition = None;
        state.domains.ui.state.channels.close_lineup_input();
        state.domains.ui.state.channels.lineup.collections = None;
        state.domains.ui.state.channels.lineup.pending = None;
        state.domains.ui.state.channels.lineup.archive = None;
        state.domains.ui.state.channels.lineup.review = None;
        state.domains.ui.state.channels.lineup.ending = None;
        state.domains.ui.state.channels.finite_review_menu = None;
        if state
            .domains
            .ui
            .state
            .channels
            .personal_content
            .as_ref()
            .is_some_and(|authority| authority.is_current(state))
        {
            let channels = &mut state.domains.ui.state.channels;
            if let Some(expected) = channels.personal.authority.clone() {
                channels
                    .personal
                    .return_finite_directory(&expected, channels.selected);
            }
        }
        state.domains.ui.state.channels.personal_finite = false;
        return DomainUpdateResult::task(personal_root::synchronize(state));
    }
    let runtime_failure = matches!(&message, ChannelsMessage::CommandCompleted(id, Err(_))
        if state.domains.ui.state.channels.commands.pending.as_ref().is_some_and(|request|
            request.command_id == *id && !matches!(request.command, ChannelCommand::ApplyUpcoming { .. })));
    match &message {
        ChannelsMessage::Engine(command) => {
            return DomainUpdateResult::task(playback_bridge::command(
                state,
                command.clone(),
            ));
        }
        ChannelsMessage::CommandFailed(id, error) => {
            let ownership = if state
                .domains
                .ui
                .state
                .channels
                .commands
                .pending
                .as_ref()
                .is_some_and(|r| {
                    r.command_id == *id
                        && matches!(
                            r.command,
                            ChannelCommand::Checkpoint { .. }
                                | ChannelCommand::Pause { .. }
                                | ChannelCommand::Advance { .. }
                                | ChannelCommand::NextItem { .. }
                                | ChannelCommand::PreviousItem { .. }
                                | ChannelCommand::LoadFailed { .. }
                        )
                        && command_matches_active(
                            &state.domains.ui.state.channels,
                            &r.command,
                        )
                }) {
                remote_playback::displaced(state)
            } else {
                Task::none()
            };
            let s = &mut state.domains.ui.state.channels;
            if let Some(request) = s
                .commands
                .pending
                .as_ref()
                .filter(|request| request.command_id == *id)
            {
                s.takeover_offer = match &request.command {
                    ChannelCommand::Start { channel_id }
                    | ChannelCommand::Resume { channel_id }
                    | ChannelCommand::AcquireIdle { channel_id }
                    | ChannelCommand::Switch { channel_id, .. }
                        if error.owned_by_another_device() =>
                    {
                        Some((*channel_id, *id))
                    }
                    _ => None,
                };
                s.command_failure = Some(error.clone());
            } else {
                remote_playback::failed(s, *id, error, true);
                return DomainUpdateResult::task(remote_playback::cleanup(
                    state,
                ));
            }
            let mut result = update(
                state,
                ChannelsMessage::CommandCompleted(*id, Err(error.to_string())),
            );
            result.task = Task::batch([result.task, ownership]);
            return result;
        }
        ChannelsMessage::OwnershipRead { attempt, response } => {
            if let Ok(response) = response {
                remote_playback::reconcile_owner(
                    state,
                    *attempt,
                    &response.mode,
                );
            }
            return DomainUpdateResult::task(Task::none());
        }
        ChannelsMessage::RemotePlayback(message) => {
            return DomainUpdateResult::task(remote_playback::update(
                state,
                message.clone(),
            ));
        }
        ChannelsMessage::PlayAcknowledged(ticket) => {
            if remote_playback::cancelled_ticket(state, ticket) {
                return DomainUpdateResult::task(Task::none());
            }
            if !playback_metadata::cached(state, &ticket.media_id) {
                remote_playback::metadata(
                    &mut state.domains.ui.state.channels,
                    ticket.directive_id,
                    true,
                );
                let ticket = ticket.clone();
                let epoch = state.domains.ui.state.channels.epoch;
                return DomainUpdateResult::task(
                    playback_metadata::fetch(state, ticket.media_id).map(
                        move |result| {
                            DomainMessage::Ui(
                                ChannelsMessage::Scoped(
                                    epoch,
                                    Box::new(ChannelsMessage::MetadataReady(
                                        ticket.clone(),
                                        result,
                                    )),
                                )
                                .into(),
                            )
                        },
                    ),
                );
            }
            remote_playback::prepare_native(state, ticket);
            let result =
                playback_bridge::play_acknowledged(state, ticket.clone());
            remote_playback::native_started(state, ticket.directive_id);
            return result;
        }
        ChannelsMessage::MetadataReady(ticket, response) => {
            remote_playback::metadata(
                &mut state.domains.ui.state.channels,
                ticket.directive_id,
                false,
            );
            if remote_playback::cancelled_ticket(state, ticket) {
                return DomainUpdateResult::task(Task::none());
            }
            playback_metadata::install(state, response.clone());
            if !playback_metadata::cached(state, &ticket.media_id)
                && playback_bridge::current_delivery(state, ticket)
                && let Some(authority) =
                    crate::common::messages::ContentTaskAuthority::capture(
                        state,
                    )
                && let Ok(connection) =
                    state.companion_api.catalog_connection(authority.account_id)
            {
                let epoch = state.domains.ui.state.channels.epoch;
                remote_playback::metadata(
                    &mut state.domains.ui.state.channels,
                    ticket.directive_id,
                    true,
                );
                let ticket = ticket.clone();
                return DomainUpdateResult::task(Task::perform(
                    super::catalog::playback::programme(
                        connection,
                        authority,
                        ticket.media_id,
                    ),
                    move |result| {
                        DomainMessage::Ui(
                            ChannelsMessage::Scoped(
                                epoch,
                                Box::new(ChannelsMessage::LibraryVideoReady(
                                    ticket.clone(),
                                    result,
                                )),
                            )
                            .into(),
                        )
                    },
                ));
            }
            remote_playback::prepare_native(state, ticket);
            let result =
                playback_bridge::play_acknowledged(state, ticket.clone());
            remote_playback::native_started(state, ticket.directive_id);
            return result;
        }
        ChannelsMessage::LibraryVideoReady(ticket, response) => {
            remote_playback::metadata(
                &mut state.domains.ui.state.channels,
                ticket.directive_id,
                false,
            );
            if remote_playback::cancelled_ticket(state, ticket)
                || !playback_bridge::current_delivery(state, ticket)
            {
                return DomainUpdateResult::task(Task::none());
            }
            remote_playback::prepare_native(state, ticket);
            let result = playback_bridge::play_library(
                state,
                ticket.clone(),
                response.as_deref(),
            );
            remote_playback::native_started(state, ticket.directive_id);
            return result;
        }
        ChannelsMessage::OrdinaryReconciled(result) => {
            let epoch = state.domains.ui.state.channels.epoch;
            ordinary_transition::complete(
                &mut state.domains.ui.state.channels,
                epoch,
                result.clone(),
            );
            return DomainUpdateResult::task(Task::none());
        }
        ChannelsMessage::Exit => {
            return DomainUpdateResult::task(playback_bridge::exit(state));
        }
        ChannelsMessage::Next => {
            return DomainUpdateResult::task(playback_bridge::next(state));
        }
        _ => {}
    }
    let mut work = Task::none();
    let item_libraries = if matches!(message, ChannelsMessage::Edit) {
        lineup::saved_pick_libraries(state)
    } else {
        Default::default()
    };
    let mut completed_terminal = None;
    let s = &mut state.domains.ui.state.channels;
    if (s.busy
        || s.commands.pending.is_some()
        || s.save_attempt.is_some()
        || s.archive_request.is_some()
        || s.preview_request.is_some())
        && authoring::changes_authoring(&message)
    {
        return DomainUpdateResult::task(Task::none());
    }
    if let ChannelsMessage::Collection(action) = message {
        return DomainUpdateResult::task(lineup::collection::update(
            s,
            scope.user,
            state.api_service.clone(),
            action,
        ));
    }
    if s.lineup.collections.is_some()
        && (authoring::changes_authoring(&message)
            || matches!(
                message,
                ChannelsMessage::Lineup(_) | ChannelsMessage::Save
            ))
    {
        return DomainUpdateResult::task(Task::none());
    }
    if let ChannelsMessage::Lineup(action) = &message {
        if matches!(action, lineup::Action::Keep)
            || (!s.busy
                && s.commands.pending.is_none()
                && s.save_attempt.is_none()
                && s.preview_request.is_none()
                && s.archive_request.is_none())
        {
            lineup::update(s, *action);
        }
        return DomainUpdateResult::task(Task::none());
    }
    if s.lineup.pending.is_some()
        && (authoring::changes_authoring(&message)
            || matches!(message, ChannelsMessage::Save))
    {
        return DomainUpdateResult::task(Task::none());
    }
    if (s.upcoming.is_some() || s.draft.is_some())
        && (matches!(
            message,
            ChannelsMessage::Select(_) | ChannelsMessage::Edit
        ) || matches!(message, ChannelsMessage::New(_))
            && s.unresolved_saves.is_empty())
    {
        s.error =
            Some("Finish or discard the open lineup changes first.".into());
        return DomainUpdateResult::task(Task::none());
    }
    if s.draft
        .as_ref()
        .is_some_and(|d| d.protected_source().is_some())
        && matches!(
            message,
            ChannelsMessage::Genre(_)
                | ChannelsMessage::Runtime(_)
                | ChannelsMessage::FilterTitle(_)
                | ChannelsMessage::Library(_)
                | ChannelsMessage::AllLibraries(_)
                | ChannelsMessage::Manual(_)
                | ChannelsMessage::Add(_)
                | ChannelsMessage::Move(..)
                | ChannelsMessage::Remove(_)
        )
    {
        return DomainUpdateResult::task(Task::none());
    }
    if authoring::changes_authoring(&message) {
        s.draft_generation = Uuid::new_v4();
    }
    match message {
        ChannelsMessage::Scoped(..)
        | ChannelsMessage::Broadcast(_)
        | ChannelsMessage::UpcomingAction(..)
        | ChannelsMessage::FiniteReviewMenu(_)
        | ChannelsMessage::Personal(_)
        | ChannelsMessage::WatchRecordEscape { .. }
        | ChannelsMessage::PersonalPlayback(_)
        | ChannelsMessage::RemotePlayback(_)
        | ChannelsMessage::OwnershipRead { .. }
        | ChannelsMessage::CommandFailed(..)
        | ChannelsMessage::ProgrammeArtwork(..)
        | ChannelsMessage::MetadataReady(..)
        | ChannelsMessage::PersonalDirectory
        | ChannelsMessage::Collection(_)
        | ChannelsMessage::Lineup(_)
        | ChannelsMessage::LineupEditor(_)
        | ChannelsMessage::GuideNext(_)
        | ChannelsMessage::PlayerRecovery(_)
        | ChannelsMessage::Programme(_)
        | ChannelsMessage::Engine(_)
        | ChannelsMessage::PlayAcknowledged(_)
        | ChannelsMessage::LibraryVideoReady(..)
        | ChannelsMessage::OrdinaryReconciled(_) => unreachable!(),
        ChannelsMessage::Open => {
            unreachable!("Open is routed through the shell")
        }
        ChannelsMessage::Refresh => {
            s.lineup.review = None;
            s.lineup.ending = None;
            work = refresh(state);
        }
        ChannelsMessage::Loaded(id, result) => {
            if s.refresh_request != Some(id) {
                return DomainUpdateResult::task(Task::none());
            }
            let discard = s
                .upcoming_reload
                .take()
                .filter(|(request, _)| *request == id);
            s.refresh_request = None;
            let suggested_preview = s.lineup.suggested_preview.take();
            s.busy = s.preview_request.is_some()
                || s.archive_request.is_some()
                || s.save_attempt.as_ref().is_some_and(|a| {
                    matches!(
                        a.phase,
                        authoring::Phase::Pending | authoring::Phase::Verifying
                    )
                });
            s.upcoming_applied = false;
            match result {
                Ok((definitions, mode, device_id, support)) => {
                    s.personal.item_navigation = support.item_navigation;
                    s.collection_supported = support.collections;
                    s.personal.collection_lineups = support.collections;
                    let picker_unavailable = !support.collections
                        && s.lineup.collections.take().is_some();
                    s.device_id = device_id;
                    s.definitions = definitions;
                    s.available = true;
                    s.error = picker_unavailable.then(|| "Collection lineups are no longer available. Choose titles or use filters.".into());
                    if mode.mode.revision >= s.mode.mode.revision {
                        s.mode = mode;
                        if let Some((_, draft)) = discard {
                            s.finish_upcoming_reload(draft);
                        }
                    } else if discard.is_some() {
                        s.error=Some("The session changed during reload. Check it again.".into());
                    }
                    if suggested_preview == Some(s.draft_generation)
                        && s.personal_finite
                        && s.draft.is_some()
                        && support.collections
                        && matches!(
                            state.domains.ui.state.view,
                            ViewState::Channels
                        )
                    {
                        return update(state, ChannelsMessage::Preview);
                    }
                }
                Err(e) => {
                    s.error = Some(e);
                }
            }
        }
        ChannelsMessage::ModeLoaded(result) => match result {
            Ok(mode) if mode.mode.revision >= s.mode.mode.revision => {
                s.mode = mode;
                s.upcoming_applied = false;
            }
            Ok(_) => {}
            Err(error) => s.error = Some(error),
        },
        ChannelsMessage::Select(id) => {
            s.begin_editor();
            if s.selected != Some(id) {
                s.command_failure = None;
                s.takeover_offer = None;
            }
            s.selected = Some(id);
            s.draft = None;
            s.preview = None;
            s.upcoming = None;
            s.upcoming_applied = false;
        }
        ChannelsMessage::New(library_id) => {
            s.begin_editor();
            s.upcoming_applied = false;
            s.draft = Some(ChannelDraft {
                editing: None,
                title: String::new(),
                library_id,
                additional_library_ids: vec![],
                item_libraries: Default::default(),
                manual: true,
                items: vec![],
                genre: String::new(),
                max_runtime: String::new(),
                filter_title: String::new(),
                policy: Default::default(),
                original_source: None,
            });
            reset_preview(s);
        }
        ChannelsMessage::Edit => {
            if s.selected.is_some_and(|id| !s.personal.guide.can_edit(id)) {
                return DomainUpdateResult::task(Task::none());
            }
            s.begin_editor();
            s.upcoming_applied = false;
            if let Some(d) =
                s.definitions.iter().find(|d| Some(d.id) == s.selected)
            {
                let r = &d.preview.request;
                s.draft = Some(ChannelDraft {
                    editing: Some((d.id, d.revision)),
                    title: r.title.clone(),
                    library_id: r.library_id,
                    additional_library_ids: r.additional_library_ids.clone(),
                    manual: matches!(r.source, ChannelSource::Manual { .. }),
                    item_libraries,
                    items: match &r.source {
                        ChannelSource::Manual { media_ids } => media_ids
                            .iter()
                            .map(|id| {
                                (
                                    *id,
                                    d.preview
                                        .entries
                                        .iter()
                                        .find(|e| {
                                            e.source_media_id == *id
                                                && e.media_id == *id
                                        })
                                        .map(|e| e.title.clone())
                                        .unwrap_or_else(|| {
                                            "Unavailable title".into()
                                        }),
                                )
                            })
                            .collect(),
                        _ => vec![],
                    },
                    genre: String::new(),
                    max_runtime: String::new(),
                    filter_title: String::new(),
                    policy: r.policy.clone(),
                    original_source: Some(r.source.clone()),
                });
                if let Some(d) = &mut s.draft {
                    d.hydrate_filter();
                }
                reset_preview(s);
            }
        }
        ChannelsMessage::EditDraft => reset_preview(s),
        ChannelsMessage::Cancel => {
            if s.draft.is_some() {
                s.lineup.pending =
                    Some((s.draft_generation, lineup::Intent::Discard));
            }
        }
        ChannelsMessage::Title(value) => {
            if let Some(d) = &mut s.draft {
                d.title = value;
            }
            reset_preview(s);
        }
        ChannelsMessage::Library(value) => {
            if let Some(d) = &mut s.draft
                && d.toggle_library(value)
            {
                s.invalidate_results();
                reset_preview(s);
            }
        }
        ChannelsMessage::AllLibraries(ids) => {
            if let Some(d) = &mut s.draft
                && !ids.is_empty()
                && ids.len() <= lineup::LIBRARY_LIMIT
            {
                d.library_id = ids[0];
                d.additional_library_ids = ids[1..].to_vec();
                s.invalidate_results();
                reset_preview(s);
            }
        }
        ChannelsMessage::Genre(value) => {
            if let Some(d) = &mut s.draft {
                d.genre = value;
                d.original_source = None;
            }
            reset_preview(s);
        }
        ChannelsMessage::Runtime(value) => {
            if let Some(d) = &mut s.draft {
                d.max_runtime = value;
                d.original_source = None;
            }
            reset_preview(s);
        }
        ChannelsMessage::FilterTitle(value) => {
            if let Some(d) = &mut s.draft {
                d.filter_title = value;
                d.original_source = None;
            }
            reset_preview(s);
        }
        ChannelsMessage::Manual(value) => {
            s.reset_picker();
            if let Some(d) = &mut s.draft {
                d.manual = value;
                d.original_source = None;
            }
            reset_preview(s);
        }
        ChannelsMessage::SearchText(value) => {
            s.reset_picker();
            s.picker_query = value;
        }
        ChannelsMessage::Search => {
            if let Some(draft) = s.draft.as_ref().filter(|draft| {
                draft.manual && draft.protected_source().is_none()
            }) && !s.picker_query.trim().is_empty()
            {
                let filters = ferrex_core::query::types::MediaFilters {
                    library_ids: draft.libraries().map(|id| id.0).collect(),
                    ..Default::default()
                };
                let service = state.domains.search.service.clone();
                let query = s.picker_query.trim().to_owned();
                let id = Uuid::new_v4();
                s.lineup.search = Some(id);
                s.lineup.searched = false;
                s.picker_results.clear();
                s.error = None;
                work = task(
                    s.epoch,
                    async move {
                        super::collections::search_picker_with_filters(
                            service, &query, filters,
                        )
                        .await
                    },
                    move |answer| ChannelsMessage::SearchLoaded(id, answer),
                );
            }
        }
        ChannelsMessage::SearchLoaded(id, result) => {
            s.finish_search(id, result)
        }
        ChannelsMessage::Add(item) => {
            if let Some(d) = &mut s.draft {
                if d.accepts(&item)
                    && s.picker_results.contains(&item)
                    && d.items.len() < CHANNEL_MAX_ENTRIES
                    && !d.items.iter().any(|v| v.0 == item.media_id)
                    && !matches!(item.media_id, MediaID::Season(_))
                {
                    if let Some(library) = item.library_id {
                        d.item_libraries.insert(item.media_id, library);
                    }
                    d.items.push((item.media_id, item.title));
                    d.original_source = None;
                }
            }
            reset_preview(s);
        }
        ChannelsMessage::Remove(index) => {
            if let Some(d) = &mut s.draft {
                if index < d.items.len() {
                    let (id, _) = d.items.remove(index);
                    if !d.items.iter().any(|item| item.0 == id) {
                        d.item_libraries.remove(&id);
                    }
                    d.original_source = None;
                }
            }
            reset_preview(s);
        }
        ChannelsMessage::Move(index, up) => {
            if let Some(d) = &mut s.draft {
                move_row(&mut d.items, index, up);
                d.original_source = None;
            }
            reset_preview(s);
        }
        ChannelsMessage::Preview => {
            match s
                .draft
                .as_ref()
                .ok_or("Create a draft first".into())
                .and_then(ChannelDraft::request)
            {
                Ok(request) => {
                    s.busy = true;
                    s.authoring_scope = Some(scope.clone());
                    let request_id = Uuid::new_v4();
                    s.preview_request = Some(request_id);
                    let api = state.api_service.clone();
                    work = Task::perform(
                        async move {
                            api.preview_channel(request)
                                .await
                                .map_err(|e| feedback::Read::Preview.failure(e))
                        },
                        {
                            let epoch = s.epoch;
                            move |result| {
                                DomainMessage::Ui(
                                    ChannelsMessage::Scoped(
                                        epoch,
                                        Box::new(ChannelsMessage::Previewed(
                                            request_id, result,
                                        )),
                                    )
                                    .into(),
                                )
                            }
                        },
                    );
                }
                Err(e) => s.error = Some(e),
            }
        }
        ChannelsMessage::Previewed(id, result) => {
            if s.preview_request != Some(id) {
                return DomainUpdateResult::task(Task::none());
            }
            s.preview_request = None;
            s.busy = false;
            match result {
                Ok(preview) => {
                    if s.draft.as_ref().is_some_and(|d| {
                        s.matches_programming(d, &preview)
                            && lineup::collection::accepts(
                                d,
                                &preview,
                                scope.user,
                                state.content_access.as_ref(),
                            )
                    }) {
                        s.preview = Some(preview);
                        s.error = None;
                    } else {
                        s.preview = None;
                        s.error=Some("The preview didn’t match this draft. Check the source and try again.".into());
                    }
                }
                Err(e) => s.error = Some(e),
            }
        }
        ChannelsMessage::Save => {
            if s.busy
                || s.commands.pending.is_some()
                || s.archive_request.is_some()
                || s.preview_request.is_some()
                || s.refresh_request.is_some()
            {
                return DomainUpdateResult::task(Task::none());
            }
            let creating = s.save_attempt.is_none();
            if creating {
                if let (Some(preview), Some(draft)) = (&s.preview, &s.draft) {
                    if !s.matches_programming(draft, preview) {
                        s.error = Some("The saved programming or its required titles changed. Reload the channel before saving.".into());
                        return DomainUpdateResult::task(Task::none());
                    }
                    if matches!(
                        preview.request.source,
                        ChannelSource::Collection { .. }
                    ) && (!s.collection_supported
                        || !lineup::collection::accepts(
                            draft,
                            preview,
                            scope.user,
                            state.content_access.as_ref(),
                        ))
                    {
                        s.error=Some("Access to this collection changed. Refresh and review the lineup again before saving.".into());
                        return DomainUpdateResult::task(Task::none());
                    }
                    if lineup::expired(preview) {
                        s.error=Some("This preview expired. Refresh it and check the lineup again.".into());
                        return DomainUpdateResult::task(Task::none());
                    }
                    let command =
                        *s.save_command_id.get_or_insert_with(Uuid::new_v4);
                    s.authoring_scope = Some(scope.clone());
                    s.save_attempt = Some(authoring::SaveAttempt::new(
                        scope.clone(),
                        preview.clone(),
                        draft.editing,
                        command,
                        s.draft_generation,
                    ));
                }
            }
            if let Some(attempt) = &mut s.save_attempt {
                if attempt.scope != scope
                    || (!creating
                        && matches!(
                            attempt.phase,
                            authoring::Phase::Pending
                                | authoring::Phase::Verifying
                        ))
                {
                    return DomainUpdateResult::task(Task::none());
                }
                s.busy = true;
                s.error = None;
                if attempt.returned.is_some() {
                    attempt.phase = authoring::Phase::Verifying;
                    work = verify_save_task(
                        s.epoch,
                        attempt.id,
                        state.api_service.clone(),
                        false,
                    );
                } else {
                    attempt.phase = authoring::Phase::Pending;
                    let attempt = attempt.clone();
                    let api = state.api_service.clone();
                    let epoch = s.epoch;
                    work = Task::perform(
                        async move {
                            match attempt.payload {
                                authoring::Payload::Create(request) => {
                                    api.save_channel(request).await
                                }
                                authoring::Payload::Update(id, request) => {
                                    api.update_channel(id, request).await
                                }
                            }
                        },
                        move |result| {
                            DomainMessage::Ui(
                                ChannelsMessage::Scoped(
                                    epoch,
                                    Box::new(ChannelsMessage::Saved(
                                        attempt.id, result,
                                    )),
                                )
                                .into(),
                            )
                        },
                    );
                }
            }
        }
        ChannelsMessage::Saved(id, result) => {
            let Some(attempt) = s.save_attempt.as_mut().filter(|a| {
                a.id == id
                    && a.phase == authoring::Phase::Pending
                    && a.scope == scope
            }) else {
                return DomainUpdateResult::task(Task::none());
            };
            match result {
                Ok(definition) => {
                    if let Err(error) = attempt.validate_returned(&definition) {
                        attempt.phase = authoring::Phase::Unknown;
                        attempt.was_unknown = true;
                        s.busy = false;
                        s.error =
                            Some(format!("Save is not confirmed. {error}"));
                    } else {
                        attempt.returned = Some(definition);
                        attempt.phase = authoring::Phase::Verifying;
                        s.refresh_request = None;
                        work = verify_save_task(
                            s.epoch,
                            id,
                            state.api_service.clone(),
                            false,
                        );
                    }
                }
                Err(error) => {
                    s.busy = false;
                    if matches!(
                        error,
                        ChannelWriteError::Rejected { .. }
                            | ChannelWriteError::Unavailable
                    ) {
                        let mut attempt = s.save_attempt.take().unwrap();
                        if s.draft_generation == attempt.draft_generation
                            && s.preview.as_ref().is_some_and(|preview| {
                                preview.preview_id == attempt.preview.preview_id
                            })
                        {
                            s.preview = None;
                        }
                        if attempt.was_unknown {
                            attempt.phase = authoring::Phase::Unknown;
                            s.unresolved_saves.push(attempt);
                            s.error = Some("The retry failed. The earlier save may have gone through. Check the guide before saving another copy.".into());
                        } else {
                            s.error = Some(feedback::save(&error));
                        }
                        s.save_command_id = None;
                    } else {
                        attempt.phase = authoring::Phase::Unknown;
                        attempt.was_unknown = true;
                        s.error = Some(feedback::save(&error));
                    }
                }
            }
        }
        ChannelsMessage::SaveVerified(id, result) => {
            let Some(attempt) = s.save_attempt.as_ref().filter(|a| {
                a.id == id
                    && a.phase == authoring::Phase::Verifying
                    && a.scope == scope
            }) else {
                return DomainUpdateResult::task(Task::none());
            };
            let result = result.and_then(|(definitions, mode)| {
                attempt.verify(&definitions, &mode)?;
                Ok((definitions, mode))
            });
            s.busy = false;
            match result {
                Ok((definitions, mode)) => {
                    let definition = attempt.returned.as_ref().unwrap();
                    if attempt.owns_review(s) {
                        s.upcoming_applied = false;
                        if s.selected != Some(definition.id) {
                            s.upcoming = None;
                        }
                        s.selected = Some(definition.id);
                        s.draft = None;
                        s.preview = None;
                    }
                    s.last_saved_definition = Some(definition.clone());
                    s.refresh_request = None;
                    s.definitions = definitions;
                    if mode.mode.revision >= s.mode.mode.revision {
                        s.mode = mode;
                    }
                    s.save_attempt = None;
                    s.save_command_id = None;
                    s.error = None;
                }
                Err(error) => {
                    s.save_attempt.as_mut().unwrap().phase =
                        authoring::Phase::ReadbackRequired;
                    s.error = Some(error);
                }
            }
        }
        ChannelsMessage::RetryRetainedSave(id) => {
            if s.busy
                || s.save_attempt.is_some()
                || s.commands.pending.is_some()
            {
                return DomainUpdateResult::task(Task::none());
            }
            if let Some(index) = s
                .unresolved_saves
                .iter()
                .position(|a| a.id == id && a.scope == scope)
            {
                s.save_attempt = Some(s.unresolved_saves.remove(index));
                return update(state, ChannelsMessage::Save);
            }
        }
        ChannelsMessage::ReviewSaved => {
            if s.busy {
                return DomainUpdateResult::task(Task::none());
            }
            if let Some(attempt) = s.save_attempt.as_mut().filter(|a| {
                a.returned.is_some()
                    && a.phase == authoring::Phase::ReadbackRequired
                    && a.scope == scope
            }) {
                attempt.phase = authoring::Phase::Verifying;
                s.busy = true;
                work = verify_save_task(
                    s.epoch,
                    attempt.id,
                    state.api_service.clone(),
                    true,
                );
            }
        }
        ChannelsMessage::SaveReviewed(id, result) => {
            let Some(attempt) = s.save_attempt.as_ref().filter(|a| {
                a.id == id
                    && a.returned.is_some()
                    && a.phase == authoring::Phase::Verifying
                    && a.scope == scope
            }) else {
                return DomainUpdateResult::task(Task::none());
            };
            s.busy = false;
            match result {
                Ok((definitions, mode))
                    if definitions.iter().any(|d| {
                        d.id == attempt.returned.as_ref().unwrap().id
                    }) && mode.sessions.iter().any(|session| {
                        session.channel_id
                            == attempt.returned.as_ref().unwrap().id
                    }) =>
                {
                    let returned = attempt.returned.as_ref().unwrap();
                    s.last_saved_definition = Some(returned.clone());
                    s.refresh_request = None;
                    if attempt.owns_review(s) {
                        s.selected = Some(returned.id);
                        s.draft = None;
                        s.preview = None;
                    }
                    s.runtime_notice = Some("This is the latest saved channel. It may differ from your preview. Check the order before playing.".into());
                    s.definitions = definitions;
                    if mode.mode.revision >= s.mode.mode.revision {
                        s.mode = mode;
                    }
                    s.save_attempt = None;
                    s.save_command_id = None;
                    s.error = None;
                }
                result => {
                    s.save_attempt.as_mut().unwrap().phase =
                        authoring::Phase::ReadbackRequired;
                    s.error = Some(match result { Err(e) => e, _ => "Couldn’t find the saved channel and its play order. Verify the save again.".into() });
                }
            }
        }
        ChannelsMessage::Archived(id, result) => {
            if s.archive_request != Some(id) {
                return DomainUpdateResult::task(Task::none());
            }
            s.archive_request = None;
            s.busy = false;
            match result {
                Ok(definition) if definition.id == id => {
                    work = refresh(state);
                }
                Ok(_) => {
                    s.error = Some(
                        "The server replied about another channel. Refresh the guide to check this one.".into(),
                    )
                }
                Err(error) => s.error = Some(error),
            }
        }
        ChannelsMessage::Archive => s.offer_archive(),
        ChannelsMessage::ConfirmArchive(token) => {
            if let Some((id, request)) = s.take_archive(token) {
                s.authoring_scope = Some(scope.clone());
                s.archive_request = Some(id);
                let api = state.api_service.clone();
                s.busy = true;
                let epoch = s.epoch;
                work = Task::perform(
                    async move {
                        api.archive_channel(id, request)
                            .await
                            .map_err(feedback::archive)
                    },
                    move |result| {
                        DomainMessage::Ui(
                            ChannelsMessage::Scoped(
                                epoch,
                                Box::new(ChannelsMessage::Archived(id, result)),
                            )
                            .into(),
                        )
                    },
                );
            }
        }
        ChannelsMessage::Start
        | ChannelsMessage::Resume
        | ChannelsMessage::PlayAlone
        | ChannelsMessage::Switch => {
            if let Some(channel_id) = s.selected {
                if matches!(message, ChannelsMessage::Start)
                    && selected_session(s).is_some_and(|run| {
                        s.definitions.iter().any(|d| {
                            d.id == channel_id
                                && run.lineup.definition_revision != d.revision
                        })
                    })
                {
                    s.error=Some(if s.saved_order().is_some(){
                        "Review the updated lineup before starting it."
                    }else{
                        "Exit playback and resolve any unavailable title before starting the saved lineup."
                    }.into());
                    return DomainUpdateResult::task(Task::none());
                }
                let alone = matches!(message, ChannelsMessage::PlayAlone);
                let command = match message {
                    ChannelsMessage::PlayAlone
                        if s.mode
                            .mode
                            .active_channel_id
                            .is_some_and(|active| active != channel_id) =>
                    {
                        ChannelCommand::Switch {
                            channel_id,
                            observation: None,
                        }
                    }
                    ChannelsMessage::PlayAlone
                        if selected_session(s).is_some_and(|r| {
                            r.has_started
                                && r.status != ChannelSessionStatus::Exhausted
                        }) =>
                    {
                        ChannelCommand::Resume { channel_id }
                    }
                    ChannelsMessage::PlayAlone | ChannelsMessage::Start => {
                        ChannelCommand::Start { channel_id }
                    }
                    ChannelsMessage::Resume => {
                        ChannelCommand::Resume { channel_id }
                    }
                    _ => ChannelCommand::Switch {
                        channel_id,
                        observation: None,
                    },
                };
                work = tuning::Start::Lineup(command)
                    .tune(state, channel_id, alone);
            }
        }
        ChannelsMessage::Exit => {
            work =
                send_command(state, ChannelCommand::Exit { observation: None })
        }
        ChannelsMessage::Next => {
            if let Some(ticket) =
                selected_session(s).and_then(|v| v.ticket.clone())
            {
                work = send_command(
                    state,
                    ChannelCommand::Advance {
                        ticket,
                        reason: ChannelAdvanceReason::UserSkip,
                        observation: None,
                    },
                );
            }
        }
        ChannelsMessage::CommandWithId(id, command) => {
            work = send_command_with_id(state, command, Some(id))
        }
        ChannelsMessage::SavedOrder(action) => {
            if matches!(state.domains.ui.state.view, ViewState::Channels)
                && let Some(ChannelCommand::Start { channel_id }) =
                    s.choose_order(action)
                && let lineup::OrderAction::Start(order) = action
            {
                // The viewer explicitly accepted replacing their own saved order.
                work = tuning::Start::ReviewedOrder(order)
                    .tune(state, channel_id, true);
            }
        }
        ChannelsMessage::MovePlaybackHere(channel_id, refused) => {
            if matches!(lineup::takeover(s),Some(ChannelsMessage::MovePlaybackHere(id,token)) if channel_id==id && refused==token)
                && matches!(state.domains.ui.state.view, ViewState::Channels)
            {
                work = tuning::Start::Lineup(ChannelCommand::TakeOver {
                    channel_id,
                })
                .tune(state, channel_id, false);
            }
        }
        ChannelsMessage::Command(command) => {
            work = send_command(state, command)
        }
        ChannelsMessage::RetryCommand => work = retry_command(state),
        ChannelsMessage::RecoverControl { skip } => {
            if s.busy || (skip && s.recovery_needs_retry()) {
                return DomainUpdateResult::task(Task::none());
            }
            if s.commands.pending.is_some() {
                s.recovery_after_settlement = Some(skip);
                return DomainUpdateResult::task(retry_command(state));
            }
            s.queued_commands.clear();
            s.error = None;
            if skip {
                if let Some(ticket) = state
                    .domains
                    .ui
                    .state
                    .channels
                    .mode
                    .sessions
                    .iter()
                    .find(|session| {
                        Some(session.channel_id)
                            == state
                                .domains
                                .ui
                                .state
                                .channels
                                .mode
                                .mode
                                .active_channel_id
                    })
                    .and_then(|session| session.ticket.clone())
                {
                    work = send_command(
                        state,
                        ChannelCommand::Advance {
                            ticket,
                            reason: ChannelAdvanceReason::UserSkip,
                            observation: None,
                        },
                    );
                }
            } else if let Some((channel, _, _)) =
                remote_playback::descriptor(state)
            {
                let _ = channel;
                work = send_command(
                    state,
                    ChannelCommand::Exit { observation: None },
                );
            }
        }
        ChannelsMessage::ReloadUpcoming(draft_id) => {
            if s.upcoming_reload_allowed(draft_id) {
                work = refresh(state);
                let channels = &mut state.domains.ui.state.channels;
                channels.upcoming_reload =
                    channels.refresh_request.map(|id| (id, draft_id));
            }
        }
        ChannelsMessage::Recover => {
            // A read must never replay or drop a pending playback command.
            if !s.busy {
                work = refresh(state);
            }
        }
        ChannelsMessage::CommandCompleted(id, result) => {
            if s.commands.pending.as_ref().map(|r| r.command_id) != Some(id) {
                if let Ok(response) = &result {
                    remote_playback::accepted(
                        s,
                        id,
                        &response.mode,
                        response
                            .session
                            .as_ref()
                            .map(|session| session.revision),
                        response
                            .directive
                            .as_ref()
                            .map(|ticket| ticket.directive_id),
                    );
                } else if let Some(error) = s.command_failure.clone() {
                    remote_playback::failed(s, id, &error, true);
                }
                return DomainUpdateResult::task(remote_playback::cleanup(
                    state,
                ));
            }
            s.busy = false;
            match result {
                Ok(mut response) => {
                    let cancelled = remote_playback::cancelled_channels(s, id);
                    remote_playback::accepted(
                        s,
                        id,
                        &response.mode,
                        response
                            .session
                            .as_ref()
                            .map(|session| session.revision),
                        response
                            .directive
                            .as_ref()
                            .map(|ticket| ticket.directive_id),
                    );
                    if cancelled {
                        response.directive = None;
                    }
                    s.takeover_offer = None;
                    s.command_failure = None;
                    if response.mode.revision < s.mode.mode.revision {
                        response.directive = None;
                        if s.commands.acknowledge(id, &response) {
                            remote_playback::settled(s, id);
                            personal_playback::finite_received(
                                s, id, &response,
                            );
                            s.terminal_binding = None;
                            complete_upcoming_apply(s, id);
                        }
                    } else {
                        let switched =
                            s.commands.pending.as_ref().is_some_and(|r| {
                                matches!(
                                    &r.command,
                                    ChannelCommand::Switch { .. }
                                )
                            });
                        if s.commands.acknowledge(id, &response) {
                            remote_playback::settled(s, id);
                            personal_playback::finite_received(
                                s, id, &response,
                            );
                            completed_terminal = s
                                .terminal_binding
                                .take()
                                .filter(|binding| binding.command_id == id);
                            s.mode.mode = response.mode;
                            if let Some(session) = response.session {
                                s.mode.sessions.retain(|v| {
                                    v.channel_id != session.channel_id
                                });
                                s.mode.sessions.push(session);
                            }
                            complete_upcoming_apply(s, id);
                            s.error = s.mode.sessions.iter().find(|session| Some(session.channel_id) == s.mode.mode.active_channel_id)
                                .filter(|session| session.status == ChannelSessionStatus::NeedsAttention)
                                .map(|session| session.ticket.as_ref()
                                    .and_then(|ticket| interrupted_stream(&state.domains.player.state, ticket.directive_id))
                                    .unwrap_or("The next item could not start. Retry, skip, or exit the channel.").into());
                            if switched {
                                let api = state.api_service.clone();
                                work = task(
                                    s.epoch,
                                    async move {
                                        api.channel_mode().await.map_err(|e| {
                                            feedback::Read::Programme.failure(e)
                                        })
                                    },
                                    ChannelsMessage::ModeLoaded,
                                );
                            }
                        }
                    }
                }
                Err(e) => {
                    let checkpoint =
                        s.commands.pending.as_ref().is_some_and(|r| {
                            matches!(
                                r.command,
                                ChannelCommand::Checkpoint { .. }
                            )
                        });
                    if let Some(error) = s.command_failure.clone() {
                        let retained = s.commands.observe_failure(&error);
                        remote_playback::failed(s, id, &error, retained);
                    }
                    if checkpoint {
                        s.commands.pending = None;
                        s.reconcile_pending = true;
                        s.error = Some(e);
                        work = refresh(state);
                        return DomainUpdateResult::task(work);
                    }
                    if s.personal_playback.waiting_finite_exit() {
                        s.personal_playback.error = Some(ferrex_player_api::channels::PersonalChannelError::protocol(ferrex_player_api::channels::PersonalDelivery::Uncertain));
                    }
                    s.error = Some(
                        if s.upcoming_apply
                            .as_ref()
                            .is_some_and(|sent| sent.command_id == id)
                        {
                            if s.commands.pending.is_some() {
                                "The server hasn’t confirmed the new order. Your changes are still here.".into()
                            } else {
                                "Couldn’t apply these changes. Check the saved order before trying again.".into()
                            }
                        } else {
                            e
                        },
                    )
                }
            }
            if s.commands.pending.is_none()
                && s.home_playback
                    .as_ref()
                    .is_some_and(|(operation, _, _)| *operation == Some(id))
            {
                s.home_playback = None;
            }
        }
        ChannelsMessage::BeginTailEdit => {
            if upcoming_editable(s)
                && s.upcoming.is_none()
                && s.draft.is_none()
                && s.save_attempt.is_none()
            {
                s.upcoming = selected_session(s).map(UpcomingDraft::new);
            }
        }
        ChannelsMessage::TailRemove(index) => {
            edit_upcoming(s, |draft| draft.remove_entry(index));
        }
        ChannelsMessage::TailMove(from, to) => {
            edit_upcoming(s, |draft| draft.move_entry(from, to));
        }
        ChannelsMessage::UndoTail => {
            if upcoming_editable(s) {
                if let Some(draft) = &mut s.upcoming {
                    draft.undo();
                }
            }
        }
        ChannelsMessage::TailDiscardPrompt(show) => {
            if (upcoming_editable(s) || !show)
                && let Some(draft) = &mut s.upcoming
            {
                draft.discard_prompt(show);
            }
        }
        ChannelsMessage::DiscardTail => {
            if !s.busy && s.commands.pending.is_none() {
                s.upcoming_apply = None;
                s.upcoming = None;
            }
        }
        ChannelsMessage::ReviewTail => {
            if upcoming_editable(s) {
                let session = selected_session(s).cloned();
                if let Some(draft) = &mut s.upcoming {
                    if let Err(error) = draft.review(session.as_ref()) {
                        s.error = Some(error.into());
                    }
                }
            }
        }
        ChannelsMessage::EditTail => {
            if upcoming_editable(s) {
                if let Some(draft) = &mut s.upcoming {
                    draft.invalidate_review();
                }
            }
        }
        ChannelsMessage::ApplyTail => {
            if !s.selected_shares_progress()
                && let Some(draft) = &s.upcoming
            {
                let command = ChannelCommand::ApplyUpcoming {
                    channel_id: draft.base.channel_id,
                    occurrence_ids: draft.order.clone(),
                };
                work = send_command(state, command);
            }
        }
    }
    if state.domains.ui.state.channels.commands.pending.is_none()
        && let Some(skip) = state
            .domains
            .ui
            .state
            .channels
            .recovery_after_settlement
            .take()
    {
        work = Task::batch([
            work,
            update(state, ChannelsMessage::RecoverControl { skip }).task,
        ]);
    }
    work = Task::batch([work, remote_playback::cleanup(state)]);
    let session = selected_session(&state.domains.ui.state.channels).cloned();
    if let Some(draft) = &mut state.domains.ui.state.channels.upcoming {
        if draft.is_stale(session.as_ref()) {
            draft.invalidate_review();
        }
    }
    if runtime_failure
        && matches!(
            state.domains.player.state.playback_context,
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(_)
        )
    {
        playback_bridge::pause_engine(state);
    }
    let cancelled_transition = personal_playback::before_finite_retire(state);
    let retired = playback_bridge::retire_completed(state, completed_terminal);
    let transition = personal_playback::finite_acknowledged(state);
    work = Task::batch([
        work,
        retired.task,
        playback_bridge::after_ack(state),
        cancelled_transition,
        transition,
    ]);
    if state.domains.ui.state.channels.commands.pending.is_none() {
        while let Some((id, command)) = state
            .domains
            .ui
            .state
            .channels
            .queued_remote_commands
            .pop_front()
        {
            if !remote_playback::cancelled(state, id) {
                work = Task::batch([
                    work,
                    send_command_with_id(state, command, Some(id)),
                ]);
                break;
            }
        }
    }
    if state.domains.ui.state.channels.commands.pending.is_none() {
        while let Some(command) =
            state.domains.ui.state.channels.queued_commands.pop_front()
        {
            if command_matches_active(
                &state.domains.ui.state.channels,
                &command,
            ) && playback_bridge::accepts_observed_command(state, &command)
            {
                work = Task::batch([work, send_command(state, command)]);
                break;
            }
        }
    }
    DomainUpdateResult::with_events(work, retired.events)
}
fn move_row<T>(rows: &mut [T], index: usize, up: bool) {
    let other = if up {
        index.checked_sub(1)
    } else {
        index.checked_add(1)
    };
    if let Some(other) = other {
        if index < rows.len() && other < rows.len() {
            rows.swap(index, other);
        }
    }
}
fn has_editable_upcoming(session: &ChannelSession) -> bool {
    if session.status == ChannelSessionStatus::Exhausted {
        return false;
    }
    let remaining = session
        .lineup
        .entries
        .get(upcoming_start(session)..)
        .unwrap_or_default();
    match remaining {
        [] => false,
        [last] => !last.locked,
        _ => true,
    }
}
fn upcoming_editable(s: &ChannelsState) -> bool {
    !s.selected_shares_progress()
        && !s.busy
        && s.commands.pending.is_none()
        && selected_session(s).is_some_and(has_editable_upcoming)
        && s.upcoming
            .as_ref()
            .is_none_or(|draft| !draft.is_stale(selected_session(s)))
}

fn edit_upcoming(
    s: &mut ChannelsState,
    edit: impl FnOnce(&mut UpcomingDraft) -> bool,
) {
    if !upcoming_editable(s) {
        return;
    }
    if let Some(draft) = &mut s.upcoming {
        if edit(draft) {
            s.upcoming_applied = false;
        }
    } else if let Some(session) = selected_session(s) {
        let mut draft = UpcomingDraft::new(session);
        if edit(&mut draft) {
            s.upcoming = Some(draft);
            s.upcoming_applied = false;
        }
    }
}

fn complete_upcoming_apply(s: &mut ChannelsState, command_id: Uuid) {
    if s.upcoming_apply
        .as_ref()
        .is_some_and(|receipt| receipt.command_id == command_id)
    {
        let receipt = s.upcoming_apply.take().expect("matching receipt");
        if s.upcoming
            .as_ref()
            .is_some_and(|draft| receipt.matches(draft))
        {
            s.upcoming = None;
            s.upcoming_applied = true;
        }
    }
}

/// Presentation facade for the current controller's original-command recovery.
pub(crate) fn playback_recovery_available(state: &State) -> bool {
    let controller = &state.domains.ui.state.channels.personal_playback;
    controller.error.is_some() && controller.retry_available()
}
/// A retained channel request must be recoverable without leaving the paused
/// player. Keep the video geometry and original request intact, and isolate
/// transport input until that request can be reconciled.
pub(crate) fn player_recovery_visible(state: &State) -> bool {
    matches!(
        state.domains.player.state.playback_context,
        engine::PlaybackContext::Channel(_)
    ) && (state
        .domains
        .ui
        .state
        .channels
        .personal_playback
        .error
        .is_some()
        || state.domains.ui.state.channels.error.is_some())
}

pub(crate) fn recovery_scene(state: &State) -> String {
    let attempt = state.domains.player.state.playback_attempt;
    match state.domains.ui.state.channels.recovery_end {
        Some((id, _)) => format!("channel-player-recovery:{attempt}:{id}"),
        None => format!("channel-player-recovery:{attempt}"),
    }
}
use ferrex_player_playback::channel_mode as engine;

fn interrupted_stream(
    player: &ferrex_player_playback::state::PlayerDomainState,
    directive: Uuid,
) -> Option<&'static str> {
    let engine::PlaybackContext::Channel(ticket) = &player.playback_context
    else {
        return None;
    };
    (ticket.directive_id == directive && player.interrupted_channel_directive == Some(directive))
        .then_some("Playback stopped before the end. Retry this title from the last saved position.")
}

/// Bounds belong to the actual channel pane beneath shell/editor chrome.
/// SizeProvider applies the user's scale once; system DPI stays with Iced.
pub(super) fn viewport_modes(
    state: &State,
    bounds: iced::Size,
) -> (bool, bool) {
    let viewport = state
        .domains
        .ui
        .state
        .size_provider
        .viewport(bounds.width, bounds.height);
    let short = viewport.design_height < 360.0;
    (viewport.design_width < 720.0 || short, short)
}

/// Channel orders, titles and search come from scoped API responses. A
/// verified channel visit may render while the optional poster catalogue
/// loads. Without current access retain the library's retry surface.
fn lineup_ready(state: &State) -> bool {
    if crate::domains::ui::views::library_surface::catalogue_bootstrap::poster_ready(state){return true;}
    let channels = &state.domains.ui.state.channels;
    let Some(grant) = state.content_access.as_ref() else {
        return false;
    };
    channels.personal_finite
        && grant.is_current(crate::host_now())
        && channels.personal_content.as_ref().is_some_and(|scope| {
            scope.account_id == grant.account_id
                && scope.server_url == state.server_url
                && scope.is_current(state)
        })
}

pub fn view(state: &State) -> Element<'_, UiMessage> {
    if let Some(editor) = super::sharing::editor_view(state) {
        return editor;
    }
    if let Some(editor) = super::artwork::editor_view(state) {
        return editor;
    }
    if state.domains.ui.state.channels.broadcast.open {
        return broadcast::view(state);
    }
    if !state.interface_mode.is_tenfoot()
        && !state.domains.ui.state.channels.personal_finite
    {
        use authoring::personal::{self, model::Route};
        let personal = &state.domains.ui.state.channels.personal;
        let dispatch =
            |message| UiMessage::from(ChannelsMessage::Personal(message));
        let view = personal::view(personal, state).map(dispatch);
        let view = if personal.presentation.route == Route::Directory {
            let c = personal::PresentationContext::new(state);
            column![
                container(broadcast::entry(c))
                    .padding([c.scale(6.), c.inset()]),
                view
            ]
            .height(Length::Fill)
            .into()
        } else if let Route::Board(id) = personal.presentation.route
            && let Some(board) = personal.boards.get(&id)
        {
            let c = personal::PresentationContext::new(state);
            let navigation =
                personal::board_navigation(personal, c).map(dispatch);
            let artwork = super::artwork::entry(
                state,
                super::artwork::Entity::Channel(id),
                &board.title,
                personal.guide.can_edit(id),
            );
            let visibility =
                super::sharing::channel_entry(state, id, &board.title, true);
            let tools = row![visibility, artwork]
                .align_y(iced::Alignment::Center)
                .spacing(c.scale(8.))
                .wrap();
            let header = ferrex_player_kit::ends(navigation, tools)
                .keep(c.scale(395.))
                .gap(c.scale(12.))
                .wraps();
            column![container(header).padding([c.scale(8.), c.inset()]), view]
                .height(Length::Fill)
                .into()
        } else {
            view
        };
        return view;
    }
    if !lineup_ready(state) {
        return crate::domains::ui::views::library_surface::catalogue_bootstrap::loading(state);
    }
    let page = lineup::collection::view(state)
        .or_else(|| presentation::view(state))
        .unwrap_or_else(|| {
            let page = move |bounds| authoring_view(state, bounds);
            iced::widget::responsive(page).into()
        });
    let question = lineup::question(state);
    over(page, question.map(|question| lineup::ask(state, question)))
}

fn authoring_view(state: &State, bounds: iced::Size) -> Element<'_, UiMessage> {
    use super::theme;

    let s = &state.domains.ui.state.channels;
    let (compact, short) = viewport_modes(state, bounds);
    let sizes = &state.domains.ui.state.size_provider;
    let probe_sidebar_text = text_probe::enabled(s.text_probe_fixture);
    let c =
        authoring::personal::PresentationContext::new(state).measured(bounds);
    if s.available
        && let Some(draft) = &s.upcoming
    {
        return lineup::changes::view(c, draft, compact);
    }
    let drafting = s.draft.is_some();
    let authoring_editable = !s.busy
        && s.commands.pending.is_none()
        && s.save_attempt.is_none()
        && s.archive_request.is_none();
    let action = |label: &'static str, message: ChannelsMessage| {
        let style = match &message {
            ChannelsMessage::Save
            | ChannelsMessage::Start
            | ChannelsMessage::Resume
            | ChannelsMessage::PlayAlone
            | ChannelsMessage::Switch
            | ChannelsMessage::ApplyTail => theme::Button::Primary,
            ChannelsMessage::Preview if s.preview.is_none() => {
                theme::Button::Primary
            }
            ChannelsMessage::Remove(_)
            | ChannelsMessage::TailRemove(_)
            | ChannelsMessage::Archive
                if label != "Unarchive" =>
            {
                theme::Button::Destructive
            }
            _ => theme::Button::Secondary,
        };
        let enabled = !s.busy
            && (!authoring::changes_authoring(&message) || authoring_editable)
            && (!matches!(&message, ChannelsMessage::Archive)
                || s.save_attempt.is_none())
            && (s.commands.pending.is_none()
                || !matches!(
                    &message,
                    ChannelsMessage::New(_)
                        | ChannelsMessage::Edit
                        | ChannelsMessage::ApplyTail
                        | ChannelsMessage::UndoTail
                        | ChannelsMessage::TailDiscardPrompt(_)
                        | ChannelsMessage::DiscardTail
                        | ChannelsMessage::ReviewTail
                        | ChannelsMessage::EditTail
                        | ChannelsMessage::TailMove(..)
                        | ChannelsMessage::TailRemove(_)
                ));
        let style = if !enabled {
            theme::Button::Disabled
        } else {
            style
        };
        button(text(label))
            .padding([8, 12])
            .style(move |theme, status| {
                // Some owner predicates are attached with on_press_maybe
                // below. Paint their actual native Disabled status as well.
                if status == button::Status::Disabled {
                    theme::Button::Disabled.style()(theme, status)
                } else {
                    style.style()(theme, status)
                }
            })
            .on_press_maybe(enabled.then(|| message.into()))
    };
    // Beside the name of the page or, with little room, below its lineups.
    let back = || {
        let offered = !state.interface_mode.is_tenfoot() && s.personal_finite;
        offered.then(|| {
            let back = ChannelsMessage::PersonalDirectory;
            lineup::control(c, "All channels", back, !s.busy, false)
        })
    };
    let refresh = || {
        let refresh = ChannelsMessage::Refresh;
        lineup::control(c, "Refresh", refresh, !s.busy, false)
    };
    let heading = row![]
        .push(back())
        .push(c.label("Lineups", 26.).width(Length::Fill))
        .push(refresh())
        .align_y(iced::Alignment::Center)
        .spacing(c.scale(12.));
    let mut body = column![].spacing(14).width(Length::Fill);
    let mut sidebar = column![c.label("Saved lineups", 18.)].spacing(10);
    for attempt in &s.unresolved_saves {
        body = body.push(
            row![
                text(format!(
                    "Save not confirmed · {}",
                    attempt.preview.request.title
                ))
                .width(Length::Fill),
                action(
                    attempt.retry_label(),
                    ChannelsMessage::RetryRetainedSave(attempt.id)
                )
                .on_press_maybe(
                    (!s.busy
                        && s.save_attempt.is_none()
                        && s.commands.pending.is_none())
                    .then(|| ChannelsMessage::RetryRetainedSave(attempt.id)
                        .into())
                )
            ]
            .spacing(10),
        );
    }
    if let Some(command) = lineup::takeover(s) {
        body = body.push(action("Move playback here", command));
    }
    if s.commands.pending.is_some() && !s.busy {
        body = body.push(
            row![
                action("Retry", ChannelsMessage::RetryCommand),
                action(
                    if s.upcoming.is_some() {
                        "Discard changes and reload"
                    } else {
                        "Reload channels"
                    },
                    ChannelsMessage::Recover
                )
            ]
            .spacing(10)
            .align_y(iced::Alignment::Center),
        );
    }
    if s.busy {
        body = body.push(text("Working…"));
    }
    if !s.available {
        return container(column![heading, body].spacing(20))
            .padding(24)
            .into();
    }
    if let Some(library) = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|l| l.enabled)
    {
        sidebar = sidebar.push(
            action("Build a lineup", ChannelsMessage::New(library.id))
                .on_press_maybe(
                    (!drafting && authoring_editable)
                        .then(|| ChannelsMessage::New(library.id).into()),
                )
                .width(Length::Fill),
        );
    }
    for d in &s.definitions {
        let session = s.mode.sessions.iter().find(|v| v.channel_id == d.id);
        let status = if d.archived {
            "Archived"
        } else if d.preview.entries.is_empty() {
            "Empty"
        } else {
            match session.map(|v| v.status) {
                Some(ChannelSessionStatus::Playing) => "Playing",
                Some(ChannelSessionStatus::Paused)
                    if session.is_some_and(|session| !session.has_started) =>
                {
                    "Ready"
                }
                Some(ChannelSessionStatus::Paused) => "Paused",
                Some(ChannelSessionStatus::Exhausted) => "Exhausted",
                Some(ChannelSessionStatus::NeedsAttention) => "Needs attention",
                None => "Ready",
            }
        };
        let selected = s.draft.is_none() && s.selected == Some(d.id);
        sidebar = sidebar.push(
            button(
                column![
                    text_probe::label(
                        probe_sidebar_text,
                        d.id,
                        "title",
                        text(&d.preview.request.title),
                    ),
                    text_probe::label(
                        probe_sidebar_text,
                        d.id,
                        "status",
                        text(status).size(14),
                    ),
                ]
                .spacing(4),
            )
            .width(Length::Fill)
            .padding(12)
            .style(if selected {
                theme::Button::Chosen.style()
            } else {
                theme::Button::Secondary.style()
            })
            .on_press_maybe(
                (authoring_editable && !drafting)
                    .then(|| ChannelsMessage::Select(d.id).into()),
            ),
        );
    }
    if let Some(d) = &s.draft {
        body = body.push(lineup::editor(state, bounds, d, authoring_editable));
    }
    if s.draft.is_none() && s.selected.is_none() {
        body = body.push(text(
            "Select a channel, or create one to choose what plays next.",
        ));
    }
    if let Some(draft) = s.draft.as_ref().filter(|_| short) {
        body = body.push(c.muted(
            format!(
                "Up to {} titles · Stops at the end",
                draft.policy.max_entries
            ),
            14.,
        ));
        if draft.editing.is_some() {
            body = body.push(text("Your current session keeps its original order. Exit playback to start the saved lineup.").size(14));
        }
    }
    // Keep the work/input subtree first at every size. Compact navigation lives
    // after it in the same scroll body, never in a clipped keyboard subtree.
    let rail: Element<'_, UiMessage> = if compact {
        if !drafting {
            let ways = row![].push(back()).push(refresh());
            body = body.push(ways.spacing(c.scale(8.)));
            body = body.push(sidebar);
        }
        container(iced::widget::Space::new())
            .width(0)
            .height(Length::Fill)
            .into()
    } else if drafting {
        container(iced::widget::Space::new())
            .width(0)
            .height(Length::Fill)
            .into()
    } else {
        container(scrollable(sidebar).height(Length::Fill))
            .width(sizes.scale(240.))
            .height(Length::Fill)
            .into()
    };
    let mut details = column![
        scrollable(
            container(body)
                .padding(iced::Padding::from(4.).right(c.scale(18.)))
                .width(Length::Fill)
        )
        .id("finite-channel-authoring-body")
        .height(Length::Fill)
    ]
    .spacing(16)
    .width(Length::Fill)
    .height(Length::Fill);
    if let Some(draft) = &s.draft {
        let mut actions = row![].spacing(10).align_y(iced::Alignment::Center);
        if s.preview.as_ref().is_some_and(|p| !lineup::expired(p))
            || s.save_attempt.is_some()
        {
            let label = match s.save_attempt.as_ref().map(|a| a.phase) {
                Some(authoring::Phase::Unknown) => "Retry save",
                Some(authoring::Phase::ReadbackRequired) => {
                    "Verify saved channel"
                }
                _ => "Save channel",
            };
            actions = actions.push(
                action(label, ChannelsMessage::Save).on_press_maybe(
                    (!s.busy
                        && s.save_attempt.as_ref().is_none_or(|a| {
                            matches!(
                                a.phase,
                                authoring::Phase::Unknown
                                    | authoring::Phase::ReadbackRequired
                            )
                        }))
                    .then(|| ChannelsMessage::Save.into()),
                ),
            );
            if s.save_attempt
                .as_ref()
                .is_some_and(|a| a.phase == authoring::Phase::ReadbackRequired)
            {
                actions = actions.push(action(
                    "Review current channel",
                    ChannelsMessage::ReviewSaved,
                ));
            }
        }
        let hint = draft.hint();
        let kit = &state.domains.ui.state.size_provider.kit();
        let discard = ferrex_player_kit::action(kit, "Discard draft")
            .only_icon(ferrex_player_kit::Icon::Trash2)
            .quiet()
            .id("lineup:Discard draft")
            .on_press_maybe(
                authoring_editable.then(|| ChannelsMessage::Cancel.into()),
            );
        let keep = ferrex_player_kit::action(kit, "Keep draft")
            .bare()
            .explained("Keep draft and return to Channels")
            .id("lineup:Keep draft & return")
            .on_press_maybe(
                (!s.busy).then(|| ChannelsMessage::PersonalDirectory.into()),
            );
        let review = if s.preview.is_some() {
            ferrex_player_kit::action(kit, "Refresh")
                .icon(ferrex_player_kit::Icon::RefreshCw)
                .id("lineup:Refresh preview")
                .explained("Refresh preview")
        } else {
            ferrex_player_kit::action(kit, "Review")
                .icon(ferrex_player_kit::Icon::ChevronRight)
                .id("lineup:Review lineup")
                .explained("Review lineup before saving")
        };
        let review = review.lead().on_press_maybe(
            (authoring_editable && hint.is_none())
                .then(|| ChannelsMessage::Preview.into()),
        );
        let actions = ferrex_player_kit::ends(
            discard,
            actions.push(keep).push(review).wrap(),
        )
        .gap(c.scale(8.))
        .keep(c.scale(40.))
        .wraps();
        let mut footer = column![].spacing(c.scale(8.));
        if let Some(hint) = hint {
            footer = footer.push(c.muted(hint, 14.));
        } else if !short {
            footer = footer.push(c.muted(
                format!(
                    "Up to {} titles · Stops at the end",
                    draft.policy.max_entries
                ),
                14.,
            ));
        }
        footer = footer.push(actions);
        if let Some(attempt) = &s.save_attempt {
            footer = footer.push(
                text(format!(
                    "{} · {} in the lineup",
                    attempt.preview.request.title,
                    attempt.preview.entries.len()
                ))
                .size(14),
            );
            footer = footer.push(text(match attempt.phase {
                authoring::Phase::Pending => "Saving your lineup…",
                authoring::Phase::Unknown => "Your draft is here. Retry save checks the same request.",
                authoring::Phase::Verifying => "Checking the saved lineup…",
                authoring::Phase::ReadbackRequired => "Check the saved lineup. Verification won’t save a second copy.",
            }).size(14));
        }
        if draft.editing.is_some() && !short {
            footer = footer.push(text("Your current session keeps its original order. Exit playback to start the saved lineup.").size(14));
        }
        let footer = container(
            scrollable(footer).id("finite-channel-authoring-controls"),
        )
        .max_height(bounds.height * if short { 0.4 } else { 0.75 })
        .padding(if short { 8 } else { 16 })
        .width(Length::Fill)
        .style(theme::Container::Card.style());
        // As wide as the panels above it, which leave room for the scrollbar.
        details = details.push(
            container(footer)
                .padding(iced::Padding::ZERO.left(4.).right(c.scale(18.))),
        );
    }
    let intro: Element<'_, UiMessage> = if compact || drafting {
        container(iced::widget::Space::new())
            .height(0)
            .width(Length::Fill)
            .into()
    } else {
        container(
            column![
                heading,
                c.muted("Select a lineup to see what plays next.", 15.)
            ]
            .spacing(16),
        )
        .width(Length::Fill)
        .into()
    };
    container(
        column![
            intro,
            row![rail, details]
                .spacing(if compact || drafting { 0 } else { 24 })
                .height(Length::Fill)
        ]
        .spacing(if compact || drafting { 0 } else { 16 })
        .height(Length::Fill),
    )
    .padding(sizes.scale(if compact { 12.0 } else { 24.0 }))
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
    .into()
}
fn duration(ms: Option<u64>) -> String {
    ms.map(|ms| format!("{} min", ms.div_ceil(60_000)))
        .unwrap_or_else(|| "Duration unknown".into())
}

fn upcoming_start(session: &ChannelSession) -> usize {
    if !session.has_started {
        0
    } else {
        session.cursor.saturating_add(1)
    }
}

fn command_matches_active(
    state: &ChannelsState,
    command: &ChannelCommand,
) -> bool {
    if let ChannelCommand::Checkpoint { observation } = command {
        if state
            .mode
            .sessions
            .iter()
            .find(|session| session.id == observation.ticket.session_id)
            .and_then(|session| session.last_event_sequence)
            .is_some_and(|sequence| observation.event_sequence <= sequence)
        {
            return false;
        }
    }

    let ticket = match command {
        ChannelCommand::Checkpoint { observation }
        | ChannelCommand::Pause { observation } => Some(&observation.ticket),
        ChannelCommand::Advance { ticket, .. }
        | ChannelCommand::PreviousItem { ticket, .. }
        | ChannelCommand::NextItem { ticket, .. }
        | ChannelCommand::LoadFailed { ticket } => Some(ticket),
        ChannelCommand::Switch { observation, .. }
        | ChannelCommand::Exit { observation } => {
            observation.as_ref().map(|sample| &sample.ticket)
        }
        _ => None,
    };
    ticket.is_none_or(|ticket| {
        state.mode.mode.active_channel_id == Some(ticket.channel_id)
            && state
                .mode
                .sessions
                .iter()
                .any(|session| session.ticket.as_ref() == Some(ticket))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn native_original_retry_is_reachable_and_ok_never_replaces_it_with_play_or_skip()
     {
        use crate::domains::ui::{
            shell_ui::remote_scope,
            widgets::keyboard_action::keyboard_action_with_id,
        };
        use iced::keyboard::{
            self, Key,
            key::{Code, Named, Physical},
        };
        let mut state = State::new("http://127.0.0.1:9".into());
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.view = ViewState::Channels;
        state.domains.ui.state.tenfoot_shell.header_focus = None;
        assert!(!playback_recovery_available(&state));
        state.domains.ui.state.channels.personal_playback.error =
            Some(ferrex_player_api::channels::PersonalChannelError::protocol(
                ferrex_player_api::channels::PersonalDelivery::Uncertain,
            ));
        assert!(
            !playback_recovery_available(&state),
            "An error without a retained command must not offer Retry"
        );
        let finite = Uuid::new_v4();
        let personal = Uuid::new_v4();
        let authority = authoring::personal::model::Authority {
            epoch: state.domains.ui.state.channels.epoch,
            account_id: Uuid::new_v4(),
            server: state.server_url.clone(),
            api_identity: std::sync::Arc::as_ptr(&state.api_service)
                as *const () as usize,
        };
        state.domains.ui.state.channels.personal.authority =
            Some(authority.clone());
        state.domains.ui.state.channels.device_id = Uuid::new_v4();
        state.domains.ui.state.channels.mode.mode.active_channel_id =
            Some(finite);
        state.domains.player.state.playback_context =
            ferrex_player_playback::channel_mode::PlaybackContext::Channel(
                ferrex_player_playback::channel_mode::ChannelPlaybackTicket {
                    directive_id: Uuid::new_v4(),
                    channel_id: finite,
                    session_id: Uuid::new_v4(),
                    occurrence_id: Uuid::new_v4(),
                    server_generation: 1,
                    lease_epoch: None,
                    media_id: MediaID::default(),
                    resume_position_ms: 0,
                },
            );
        // Prepare the existing finite-to-personal transition. Dropping the
        // returned task prevents any API dispatch; the same command is retained.
        drop(personal_playback::control(
            &mut state,
            authority,
            Uuid::new_v4(),
            authoring::personal::PlaybackIntent::Play(personal),
        ));
        assert!(playback_recovery_available(&state));
        let retained = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .as_ref()
            .expect("Original finite Exit must be retained")
            .command_id;
        let play: DomainMessage =
            UiMessage::from(ChannelsMessage::Start).into();
        let skip: DomainMessage = UiMessage::from(ChannelsMessage::Next).into();
        let content = iced::widget::column![
            keyboard_action_with_id(
                button("Play").on_press(play.clone()),
                play,
                1.0,
                "retry-test-play"
            ),
            keyboard_action_with_id(
                button("Skip").on_press(skip.clone()),
                skip,
                1.0,
                "retry-test-skip"
            ),
        ]
        .spacing(20)
        .into();
        state.is_authenticated = true;
        let content = remote_scope::channels(&state, content);
        let content = crate::domains::ui::feedback_ui::alerts::compose(
            &state,
            crate::domains::ui::windows::WindowKind::Main,
            content,
        );
        let mut ui = iced_test::Simulator::new(content);
        // The first frame gives Dismiss focus. Tab then reaches Retry.
        ui.simulate([iced::Event::Window(
            iced::window::Event::RedrawRequested(iced::time::Instant::now()),
        )]);
        ui.tap_key(Named::Tab);
        assert_eq!(ui.tap_key(Named::Enter), iced::event::Status::Captured);
        ui.simulate([iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Enter),
            modified_key: Key::Named(Named::Enter),
            physical_key: Physical::Code(Code::Enter),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::default(),
            text: None,
            repeat: true,
        })]);
        let commands = ui
            .into_messages()
            .filter(|message| {
                matches!(message, DomainMessage::Ui(UiMessage::Channels(_)))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            commands.len(),
            1,
            "OK and a repeat must issue exactly one original Retry"
        );
        assert!(matches!(
            commands[0],
            DomainMessage::Ui(UiMessage::Channels(
                ChannelsMessage::PersonalPlayback(
                    personal_playback::Message::Retry
                )
            ))
        ));
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .commands
                .pending
                .as_ref()
                .unwrap()
                .command_id,
            retained
        );

        // A failed checkpoint can strand a later Exit while the player remains
        // visible. Recovery must be usable there, without emitting another
        // Play/Exit or replacing the retained command identity.
        state.domains.ui.state.view = ViewState::Player;
        state.domains.player.state.channel_suspended = true;
        // This branch represents the retained request after a failed submission,
        // rather than the still-sending task deliberately dropped above.
        state.domains.ui.state.channels.busy = false;
        if let engine::PlaybackContext::Channel(ticket) =
            &state.domains.player.state.playback_context
        {
            let mut session = upcoming_session(ticket.channel_id);
            session.id = ticket.session_id;
            session.ticket = Some(playback_bridge::wire(ticket.clone()));
            state.domains.ui.state.channels.mode.sessions = vec![session];
        }
        for tenfoot in [false, true] {
            state.interface_mode = if tenfoot {
                crate::state::InterfaceMode::TenFoot
            } else {
                crate::state::InterfaceMode::Desktop
            };
            let background: Element<'_, DomainMessage> = button("Play")
                .on_press(UiMessage::from(ChannelsMessage::Start).into())
                .into();
            let mut ui = iced_test::Simulator::new(with_player_recovery(
                &state, background,
            ));
            ui.click("Retry").unwrap();
            let commands = ui
                .into_messages()
                .filter(|message| {
                    matches!(message, DomainMessage::Ui(UiMessage::Channels(_)))
                })
                .collect::<Vec<_>>();
            assert_eq!(commands.len(), 1, "{commands:?}");
            assert!(
                matches!(
                    commands[0],
                    DomainMessage::Ui(UiMessage::Channels(
                        ChannelsMessage::PlayerRecovery(PlayerRecovery::Retry(
                            _
                        ))
                    ))
                ),
                "{commands:?}"
            );
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .commands
                    .pending
                    .as_ref()
                    .unwrap()
                    .command_id,
                retained
            );
        }
    }

    fn upcoming_session(channel_id: Uuid) -> ChannelSession {
        ChannelSession {
            id: Uuid::new_v4(),
            channel_id,
            revision: 4,
            lineup: ChannelLineup {
                id: Uuid::new_v4(),
                definition_revision: 2,
                content_hash: "accepted".into(),
                entries: (0..5)
                    .map(|index| ChannelEntry {
                        occurrence_id: Uuid::new_v4(),
                        media_id: MediaID::default(),
                        source_media_id: MediaID::default(),
                        title: format!("Title {index}"),
                        duration_ms: None,
                        resume_position_ms: 0,
                        locked: index == 3,
                    })
                    .collect(),
            },
            cursor: 0,
            has_started: true,
            position_ms: 420_000,
            duration_ms: None,
            status: ChannelSessionStatus::Paused,
            ticket: None,
            last_engine_generation: None,
            last_event_sequence: None,
        }
    }

    #[test]
    fn upcoming_no_op_and_busy_edits_do_not_create_or_change_draft() {
        let id = Uuid::new_v4();
        let mut state = ChannelsState {
            selected: Some(id),
            ..Default::default()
        };
        state.mode.sessions.push(upcoming_session(id));
        edit_upcoming(&mut state, |draft| draft.move_entry(0, 0));
        assert!(state.upcoming.is_none());
        edit_upcoming(&mut state, |draft| draft.remove_entry(2));
        assert!(
            state.upcoming.is_none(),
            "locked removal never starts a draft"
        );
        state.busy = true;
        edit_upcoming(&mut state, |draft| draft.remove_entry(0));
        assert!(state.upcoming.is_none());
        state.busy = false;
        edit_upcoming(&mut state, |draft| draft.move_entry(1, 2));
        let order = state.upcoming.as_ref().unwrap().order.clone();
        state
            .commands
            .begin(ChannelCommandRequest {
                command_id: Uuid::new_v4(),
                expected_mode_revision: 0,
                expected_session_revision: Some(4),
                expected_definition_revision: None,
                device_id: Uuid::new_v4(),
                command: ChannelCommand::Resume { channel_id: id },
            })
            .unwrap();
        edit_upcoming(&mut state, |draft| draft.remove_entry(0));
        assert_eq!(state.upcoming.as_ref().unwrap().order, order);
        state.commands.pending = None;
        state.mode.sessions[0].revision += 1;
        edit_upcoming(&mut state, |draft| draft.remove_entry(0));
        assert_eq!(
            state.upcoming.as_ref().unwrap().order,
            order,
            "stale draft remains visible and unchanged"
        );
    }

    #[tokio::test]
    async fn late_upcoming_activation_cannot_remove_a_different_occurrence_or_apply_after_undo()
     {
        let id = Uuid::new_v4();
        let mut state = State::new("http://127.0.0.1:9".into());
        let s = &mut state.domains.ui.state.channels;
        s.selected = Some(id);
        let mut session = upcoming_session(id);
        let repeated = session.lineup.entries[1].clone();
        session.lineup.entries[2] = ChannelEntry {
            occurrence_id: Uuid::new_v4(),
            ..repeated
        };
        s.mode.sessions.push(session);
        drop(update(&mut state, ChannelsMessage::BeginTailEdit));
        let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
        let order = draft.order.clone();
        let remove = draft.bind(ChannelsMessage::TailRemove(0));
        let down = draft.bind(ChannelsMessage::TailMove(0, 1));
        drop(update(&mut state, down));
        drop(update(&mut state, remove));
        let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
        assert_eq!(draft.order, [order[1], order[0], order[2], order[3]]);
        let review = draft.bind(ChannelsMessage::ReviewTail);
        drop(update(&mut state, review));
        let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
        assert!(draft.is_reviewed());
        let apply = draft.bind(ChannelsMessage::ApplyTail);
        drop(update(&mut state, ChannelsMessage::UndoTail));
        drop(update(&mut state, ChannelsMessage::TailMove(1, 0)));
        drop(update(&mut state, ChannelsMessage::ReviewTail));
        drop(update(&mut state, apply));
        let s = &state.domains.ui.state.channels;
        assert!(s.upcoming.as_ref().unwrap().is_reviewed());
        assert!(s.commands.pending.is_none());
    }

    #[tokio::test]
    async fn upcoming_apply_requires_exact_review_and_cannot_be_queued() {
        let id = Uuid::new_v4();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.channels = ChannelsState {
            selected: Some(id),
            device_id: Uuid::new_v4(),
            ..Default::default()
        };
        state
            .domains
            .ui
            .state
            .channels
            .mode
            .sessions
            .push(upcoming_session(id));
        let _ = update(&mut state, ChannelsMessage::TailMove(1, 2));
        let _ = update(&mut state, ChannelsMessage::ApplyTail);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        let _ = update(&mut state, ChannelsMessage::ReviewTail);
        let order = state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .order
            .clone();
        let _ = update(
            &mut state,
            ChannelsMessage::Command(ChannelCommand::ApplyUpcoming {
                channel_id: id,
                occurrence_ids: vec![],
            }),
        );
        assert!(
            state.domains.ui.state.channels.commands.pending.is_none(),
            "direct command cannot bypass reviewed order"
        );
        let _ = update(&mut state, ChannelsMessage::ApplyTail);
        let pending = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .clone()
            .unwrap();
        assert_eq!(pending.expected_session_revision, Some(4));
        assert_eq!(
            pending.command,
            ChannelCommand::ApplyUpcoming {
                channel_id: id,
                occurrence_ids: order.clone()
            }
        );
        for message in [
            ChannelsMessage::TailRemove(0),
            ChannelsMessage::TailMove(1, 2),
            ChannelsMessage::UndoTail,
            ChannelsMessage::DiscardTail,
            ChannelsMessage::EditTail,
            ChannelsMessage::ApplyTail,
        ] {
            let _ = update(&mut state, message);
            let channels = &state.domains.ui.state.channels;
            assert_eq!(channels.upcoming.as_ref().unwrap().order, order);
            assert!(channels.upcoming.as_ref().unwrap().is_reviewed());
            assert_eq!(channels.commands.pending.as_ref(), Some(&pending));
            assert!(channels.queued_commands.is_empty());
        }
    }

    #[tokio::test]
    async fn upcoming_selection_is_blocked_while_pending_and_late_ack_preserves_other_draft()
     {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.channels = ChannelsState {
            selected: Some(first),
            device_id: Uuid::new_v4(),
            ..Default::default()
        };
        state.domains.ui.state.channels.mode.sessions =
            vec![upcoming_session(first), upcoming_session(second)];
        let _ = update(&mut state, ChannelsMessage::TailMove(1, 2));
        let _ = update(&mut state, ChannelsMessage::ReviewTail);
        let _ = update(&mut state, ChannelsMessage::Select(second));
        let channels = &state.domains.ui.state.channels;
        assert_eq!(channels.selected, Some(first));
        assert!(channels.upcoming.as_ref().unwrap().is_reviewed());
        let _ = update(&mut state, ChannelsMessage::DiscardTail);
        let _ = update(&mut state, ChannelsMessage::Select(second));
        assert_eq!(state.domains.ui.state.channels.selected, Some(second));
        let _ = update(&mut state, ChannelsMessage::Select(first));
        let _ = update(&mut state, ChannelsMessage::TailMove(1, 2));
        let _ = update(&mut state, ChannelsMessage::ReviewTail);
        let _ = update(&mut state, ChannelsMessage::ApplyTail);
        let pending = state
            .domains
            .ui
            .state
            .channels
            .commands
            .pending
            .clone()
            .unwrap();
        let draft_id = state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .id;
        for message in [
            ChannelsMessage::Select(second),
            ChannelsMessage::New(LibraryId(Uuid::new_v4())),
            ChannelsMessage::Edit,
        ] {
            let _ = update(&mut state, message);
            assert_eq!(state.domains.ui.state.channels.selected, Some(first));
            assert_eq!(
                state
                    .domains
                    .ui
                    .state
                    .channels
                    .upcoming
                    .as_ref()
                    .unwrap()
                    .id,
                draft_id
            );
        }
        let _ = update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                pending.command_id,
                Err("revision conflict".into()),
            ),
        );
        let _ = update(&mut state, ChannelsMessage::Select(second));
        assert_eq!(state.domains.ui.state.channels.selected, Some(first));
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .upcoming
                .as_ref()
                .unwrap()
                .id,
            draft_id
        );
        // The receipt fence must hold even if another draft was restored while
        // the original transport acknowledgment was still in flight.
        let mut replacement = UpcomingDraft::new(
            &state.domains.ui.state.channels.mode.sessions[1],
        );
        replacement.move_entry(1, 2);
        let replacement_id = replacement.id;
        let replacement_order = replacement.order.clone();
        state.domains.ui.state.channels.selected = Some(second);
        state.domains.ui.state.channels.upcoming = Some(replacement);
        let mut accepted =
            state.domains.ui.state.channels.mode.sessions[0].clone();
        accepted.revision += 1;
        let _ = update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                pending.command_id,
                Ok(ChannelCommandResponse {
                    mode: ChannelMode {
                        revision: 1,
                        ..Default::default()
                    },
                    session: Some(accepted),
                    directive: None,
                }),
            ),
        );
        let channels = &state.domains.ui.state.channels;
        assert_eq!(channels.selected, Some(second));
        assert_eq!(channels.upcoming.as_ref().unwrap().id, replacement_id);
        assert_eq!(
            channels.upcoming.as_ref().unwrap().order,
            replacement_order
        );
        assert!(channels.commands.pending.is_none());
    }

    #[tokio::test]
    async fn reloading_upcoming_preserves_an_uncertain_edit_until_the_server_moves_on()
     {
        let id = Uuid::new_v4();
        let mut state = State::new("http://127.0.0.1:9".into());
        let s = &mut state.domains.ui.state.channels;
        s.epoch = Uuid::new_v4();
        s.device_id = Uuid::new_v4();
        s.server_url = Some(state.server_url.clone());
        s.selected = Some(id);
        s.mode.sessions.push(upcoming_session(id));
        drop(update(&mut state, ChannelsMessage::TailMove(1, 2)));
        drop(update(&mut state, ChannelsMessage::ReviewTail));
        drop(update(&mut state, ChannelsMessage::ApplyTail));
        let s = &state.domains.ui.state.channels;
        let request = s.commands.pending.clone().unwrap();
        let draft_id = s.upcoming.as_ref().unwrap().id;
        drop(update(
            &mut state,
            ChannelsMessage::CommandCompleted(
                request.command_id,
                Err("offline".into()),
            ),
        ));
        drop(update(
            &mut state,
            ChannelsMessage::ReloadUpcoming(Uuid::new_v4()),
        ));
        assert!(state.domains.ui.state.channels.refresh_request.is_none());

        let mut latest = state.domains.ui.state.channels.mode.clone();
        for check in 0..=2 {
            drop(update(
                &mut state,
                ChannelsMessage::ReloadUpcoming(draft_id),
            ));
            let s = &state.domains.ui.state.channels;
            let reload = s.refresh_request.expect("reload reads the mode");
            let answer = if check == 0 {
                Err("offline".into())
            } else {
                if check == 2 {
                    latest.mode.revision += 1;
                    latest.sessions[0].revision += 1;
                }
                Ok((vec![], latest.clone(), s.device_id, Default::default()))
            };
            drop(update(&mut state, ChannelsMessage::Loaded(reload, answer)));
            let s = &state.domains.ui.state.channels;
            if check < 2 {
                assert_eq!(s.upcoming.as_ref().unwrap().id, draft_id);
                assert_eq!(s.commands.pending.as_ref(), Some(&request));
                assert!(s.error.is_some());
            } else {
                assert!(s.commands.pending.is_none());
                assert!(s.upcoming.is_none());
                assert!(s.upcoming_apply.is_none());
                assert!(s.error.is_none());
                assert_eq!(s.mode, latest);
            }
        }
    }

    #[tokio::test]
    async fn upcoming_discard_is_local_and_mode_refresh_preserves_stale_draft()
    {
        let id = Uuid::new_v4();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.domains.ui.state.channels.selected = Some(id);
        state
            .domains
            .ui
            .state
            .channels
            .mode
            .sessions
            .push(upcoming_session(id));
        let _ = update(&mut state, ChannelsMessage::TailRemove(0));
        let _ = update(&mut state, ChannelsMessage::ReviewTail);
        let order = state
            .domains
            .ui
            .state
            .channels
            .upcoming
            .as_ref()
            .unwrap()
            .order
            .clone();
        let mut latest = state.domains.ui.state.channels.mode.clone();
        latest.mode.revision += 1;
        latest.sessions[0].revision += 1;
        latest.sessions[0].lineup.entries.remove(1);
        let _ =
            update(&mut state, ChannelsMessage::ModeLoaded(Ok(latest.clone())));
        let draft = state.domains.ui.state.channels.upcoming.as_ref().unwrap();
        assert_eq!(draft.order, order);
        assert!(!draft.is_reviewed());
        assert_eq!(
            draft.before().len(),
            4,
            "stale title provenance is retained"
        );
        let _ = update(&mut state, ChannelsMessage::ApplyTail);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        let _ = update(&mut state, ChannelsMessage::DiscardTail);
        assert!(state.domains.ui.state.channels.upcoming.is_none());
        assert_eq!(state.domains.ui.state.channels.mode, latest);
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
    }

    #[test]
    fn queued_old_channel_events_and_accepted_checkpoints_are_discarded() {
        let ticket = ChannelPlaybackTicket {
            directive_id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            occurrence_id: Uuid::new_v4(),
            server_generation: 2,
            lease_epoch: None,
            media_id: MediaID::default(),
            resume_position_ms: 123_000,
        };
        let mut state = ChannelsState::default();
        state.mode.mode.active_channel_id = Some(ticket.channel_id);
        state.mode.sessions.push(ChannelSession {
            id: ticket.session_id,
            channel_id: ticket.channel_id,
            revision: 4,
            lineup: ChannelLineup {
                id: Uuid::new_v4(),
                definition_revision: 1,
                content_hash: String::new(),
                entries: vec![],
            },
            cursor: 0,
            position_ms: 123_000,
            duration_ms: Some(300_000),
            status: ChannelSessionStatus::Playing,
            has_started: true,
            ticket: Some(ticket.clone()),
            last_engine_generation: Some(7),
            last_event_sequence: Some(9),
        });
        let sample = ChannelPlaybackObservation {
            ticket: ticket.clone(),
            local_engine_generation: 7,
            event_sequence: 9,
            position_ms: 123_000,
            duration_ms: Some(300_000),
        };
        assert!(!command_matches_active(
            &state,
            &ChannelCommand::Checkpoint {
                observation: sample.clone()
            }
        ));
        assert!(command_matches_active(
            &state,
            &ChannelCommand::Pause {
                observation: sample.clone()
            }
        ));
        let old_eof = ChannelCommand::Advance {
            ticket,
            reason: ChannelAdvanceReason::Eof,
            observation: Some(sample),
        };
        state.mode.mode.active_channel_id = Some(Uuid::new_v4());
        assert!(!command_matches_active(&state, &old_eof));
    }
}

// The finite SDK's existing command port remains the one request owner.
pub(crate) fn connected_inputs(
    state: &State,
) -> (
    Option<ferrex_core::api::types::companion::connected::PlaybackContext>,
    Option<
        ferrex_core::api::types::companion::connected::IdentifiedObservation,
    >,
) {
    let context = playback_bridge::connected_context(state);
    let progress=state.domains.ui.state.channels.commands.pending.as_ref().filter(|r|matches!(r.command,ChannelCommand::Checkpoint{..})).cloned().map(|request|ferrex_core::api::types::companion::connected::IdentifiedObservation::FiniteChannel{request});
    (context, progress)
}
pub(crate) fn can_receive_connected(state: &State) -> bool {
    crate::companion_receiver_root::normal::capacity(
        &state.domains.ui.state.channels.connected_finite,
    )
}
pub(crate) fn hold_connected_eof(
    state: &mut State,
    eof: ferrex_player_playback::companion_receiver::NativeEofBoundary,
    context: ferrex_core::api::types::companion::connected::PlaybackContext,
) -> Result<(), ferrex_player_playback::companion_receiver::NativeEofBoundary> {
    if state.domains.ui.state.channels.connected_finite.is_some() {
        return Err(eof);
    }
    let mut b = crate::companion_receiver_root::normal::Boundary::new(
        crate::companion_receiver_root::normal::Purpose::Eof,
        context,
    );
    b.original_native = Some(eof.readback().binding.clone());
    b.original_owner = Some(eof.owner());
    b.native = Some(eof);
    state.domains.ui.state.channels.connected_finite = Some(b);
    Ok(())
}
fn freeze_connected(
    state: &mut State,
    context: ferrex_core::api::types::companion::connected::PlaybackContext,
    purpose: crate::companion_receiver_root::normal::Purpose,
    generation: u64,
    position: ferrex_core::api::types::companion::connected::ConfirmedPosition,
) -> Option<crate::domains::companion_receiver::runtime::SourceObservationInput>
{
    use crate::companion_receiver_root::normal::{Boundary, Purpose};
    use ferrex_core::api::types::companion::connected::{
        IdentifiedObservation, PlaybackContext,
    };
    let PlaybackContext::FiniteChannel {
        mode_revision,
        session_revision,
        ticket,
    } = context.clone()
    else {
        return None;
    };
    let c = &state.domains.ui.state.channels;
    if let Some(b) = &c.connected_finite {
        if b.purpose != purpose || b.context != context {
            return None;
        }
        if b.observation.is_some() {
            return b.source_input();
        }
    }
    if c.commands.pending.is_some() || !c.queued_commands.is_empty() || c.busy {
        return None;
    }
    let session = c.mode.sessions.iter().find(|s| {
        s.id == ticket.session_id
            && s.ticket.as_ref() == Some(&ticket)
            && s.revision >= session_revision
    })?;
    if c.mode.mode.revision < mode_revision
        || c.mode.mode.active_channel_id != Some(ticket.channel_id)
        || c.mode.mode.device_id != Some(c.device_id)
    {
        return None;
    }
    let mode_revision = c.mode.mode.revision;
    let session_revision = session.revision;
    let command = playback_bridge::connected_command(
        &context,
        generation,
        &position,
        purpose == Purpose::Eof,
    )?;
    let request = ChannelCommandRequest {
        command_id: Uuid::new_v4(),
        device_id: c.device_id,
        expected_mode_revision: mode_revision,
        expected_session_revision: Some(session_revision),
        expected_definition_revision: None,
        command,
    };
    let api = state.api_service.personal_channel_api().ok()?;
    let prepared = api.prepare_finite_command(&request).ok()?;
    let c = &mut state.domains.ui.state.channels;
    if c.commands.begin(request.clone()).is_err() {
        return None;
    }
    let mut b = c
        .connected_finite
        .take()
        .unwrap_or_else(|| Boundary::new(purpose, context));
    b.bytes = prepared.body().to_vec();
    b.observation = Some(IdentifiedObservation::FiniteChannel { request });
    let input = b.source_input();
    c.connected_finite_prepared = Some((api, prepared));
    c.connected_finite = Some(b);
    input
}
pub(crate) fn stage_connected_source(
    state: &mut State,
    source: &crate::domains::companion_receiver::driver::PausedSource,
) -> Option<crate::domains::companion_receiver::runtime::SourceObservationInput>
{
    freeze_connected(
        state,
        source.snapshot().context.clone()?,
        crate::companion_receiver_root::normal::Purpose::Source(
            source.operation(),
        ),
        source.native_binding().generation.get(),
        source.snapshot().position.clone()?,
    )
}
pub(crate) fn stage_connected_transfer(
    state: &mut State,
    source: &dyn crate::domains::companion_receiver::driver::TransferCheckpoint,
) -> Option<crate::domains::companion_receiver::runtime::SourceObservationInput>
{
    freeze_connected(
        state,
        source.snapshot().context.clone()?,
        crate::companion_receiver_root::normal::Purpose::Transfer(
            source.operation(),
        ),
        source.native_binding().generation.get(),
        source.snapshot().position.clone()?,
    )
}
pub(crate) fn take_connected_eof(
    state: &mut State,
) -> Option<crate::domains::companion_receiver::runtime::EofInput> {
    use crate::companion_receiver_root::normal::Purpose;
    use ferrex_core::api::types::companion::connected::ConfirmedPosition;
    let b = state.domains.ui.state.channels.connected_finite.as_ref()?;
    if b.purpose != Purpose::Eof {
        return None;
    }
    if b.observation.is_none() {
        let frame = &b.native.as_ref()?.readback().snapshot;
        let position = ConfirmedPosition {
            event_sequence: frame.last_sequence?.get(),
            position_ms: frame.position.as_millis().min(u64::MAX as u128)
                as u64,
            duration_ms: frame
                .duration
                .map(|d| d.as_millis().min(u64::MAX as u128) as u64),
        };
        let generation = frame.generation.get();
        let context = b.context.clone();
        freeze_connected(state, context, Purpose::Eof, generation, position);
    }
    state
        .domains
        .ui
        .state
        .channels
        .connected_finite
        .as_mut()?
        .take_eof()
}
pub(crate) fn restore_connected_eof(
    state: &mut State,
    input: crate::domains::companion_receiver::runtime::EofInput,
) {
    if let Some(b) = state.domains.ui.state.channels.connected_finite.as_mut() {
        b.returned_eof = Some(input)
    }
}
pub(crate) fn accept_connected_packet(
    state: &mut State,
    value: crate::companion_receiver_root::normal::Accepted,
) {
    crate::companion_receiver_root::normal::retain_accepted(
        &mut state.domains.ui.state.channels.connected_finite,
        value,
    );

    prepare_historical(state);
}
fn prepare_historical(state: &mut State) {
    let c = &state.domains.ui.state.channels;
    let Some(b) = c.connected_finite.as_ref().filter(|b| {
        b.historical
            && b.accepted.as_ref().is_some_and(|value| {
                crate::companion_receiver_root::normal::scope_current(
                    state,
                    &value.scope,
                )
            })
    }) else {
        return;
    };
    let Some(ferrex_core::api::types::companion::connected::IdentifiedObservation::FiniteChannel{request})=b.observation.clone()else{return};
    if c.commands.pending.is_some() || c.connected_finite_prepared.is_some() {
        return;
    }
    let Ok(api) = state.api_service.personal_channel_api() else {
        return;
    };
    let Ok(prepared) = api.prepare_finite_command(&request) else {
        return;
    };
    if prepared.body() != b.bytes {
        return;
    }
    let c = &mut state.domains.ui.state.channels;
    if c.commands.begin(request).is_ok() {
        c.connected_finite_prepared = Some((api, prepared));
    }
}
pub(crate) fn delegate_connected_eof(
    state: &mut State,
    value: crate::domains::companion_receiver::driver::NormalEofDelegation,
) {
    crate::companion_receiver_root::normal::retain_delegate(
        &mut state.domains.ui.state.channels.connected_finite,
        value,
    )
}
pub(crate) fn submit_connected(state: &mut State) -> Task<DomainMessage> {
    prepare_historical(state);
    if state
        .domains
        .ui
        .state
        .channels
        .connected_finite
        .as_ref()
        .and_then(|b| b.accepted.as_ref())
        .is_some_and(|value| {
            !crate::companion_receiver_root::normal::scope_current(
                state,
                &value.scope,
            )
        })
    {
        return Task::none();
    }
    use crate::companion_receiver_root::normal::{self, Owner, Response};
    if state.endpoint.draining() {
        return Task::none();
    }
    let c = &mut state.domains.ui.state.channels;
    let Some(b) = c.connected_finite.as_ref() else {
        return Task::none();
    };
    if !b.submit || b.receipt.is_some() || c.busy {
        return Task::none();
    }
    let Some((api, prepared)) = c.connected_finite_prepared.clone() else {
        return Task::none();
    };
    let command = prepared.command_id();
    let factual = b.accepted.is_some();
    c.busy = true;
    c.connected_finite.as_mut().unwrap().submit = false;
    Task::perform(
        async move {
            if factual {
                api.execute_receipt_only(&prepared).await.and_then(ferrex_player_api::channels::normalize_finite_command_response)
            } else {
                api.execute_finite_command(&prepared).await
            }
        },
        move |value| {
            normal::completed(Owner::Finite, command, Response::Finite(value))
        },
    )
}
pub(crate) fn complete_connected(
    state: &mut State,
    command: Uuid,
    response: crate::companion_receiver_root::normal::Response,
) -> Task<DomainMessage> {
    use crate::companion_receiver_root::normal::Response;
    use crate::domains::companion_receiver::journal::NormalObservationReceipt;
    let Response::Finite(response) = response else {
        return Task::none();
    };
    let fence = state
        .domains
        .ui
        .state
        .channels
        .connected_finite
        .as_ref()
        .and_then(
        crate::companion_receiver_root::normal::Boundary::continuation_fence,
    );
    let native_current =
        crate::companion_receiver_root::normal::continuation_current(
            state, fence,
        );
    let c = &mut state.domains.ui.state.channels;
    let Some(b) = c
        .connected_finite
        .as_mut()
        .filter(|b| b.command() == Some(command))
    else {
        return Task::none();
    };
    c.busy = false;
    let response = match response {
        Ok(value) => value,
        Err(error) => {
            c.error = Some(error.to_string());
            return Task::none();
        }
    };
    if response.receipt.command_id != command
        || c.commands
            .pending
            .as_ref()
            .is_none_or(|r| r.command_id != command)
    {
        return Task::none();
    }
    let mut quiet = response.response.clone();
    quiet.directive = None;
    if !c.commands.acknowledge(command, &quiet) {
        return Task::none();
    }
    // Keep the existing SDK's queued directive only for original delegated EOF.
    if native_current
        && b.delegate.is_some()
        && response.response.mode.revision >= c.mode.mode.revision
    {
        c.mode.mode = response.response.mode.clone();
        if let Some(session) = response.response.session.clone() {
            c.mode
                .sessions
                .retain(|s| s.channel_id != session.channel_id);
            c.mode.sessions.push(session);
        }
    }
    if b.delegate.is_some() {
        c.connected_finite_response = Some(response.response);
    }
    b.receipt = Some(NormalObservationReceipt::FiniteChannel {
        receipt: response.receipt,
    });
    b.request_ack();
    Task::none()
}
pub(crate) fn take_connected_ack(
    state: &mut State,
) -> Option<(Uuid, crate::companion_receiver_root::normal::Ack)> {
    let b = state.domains.ui.state.channels.connected_finite.as_mut()?;
    let command = b.command()?;
    Some((command, b.ack.take()?))
}
pub(crate) fn restore_connected_ack(
    state: &mut State,
    ack: crate::companion_receiver_root::normal::Ack,
) {
    if let Some(b) = state.domains.ui.state.channels.connected_finite.as_mut() {
        b.ack = Some(ack)
    }
}
pub(crate) fn connected_ack_submitted(state: &mut State) {
    if let Some(b) = state.domains.ui.state.channels.connected_finite.as_mut() {
        b.ack_submitted = true
    }
}
pub(crate) fn connected_ack_returned(
    state: &mut State,
    command: Uuid,
    ready: bool,
) -> Task<DomainMessage> {
    if !ready {
        return Task::none();
    }
    let Some(b) = state
        .domains
        .ui
        .state
        .channels
        .connected_finite
        .as_ref()
        .filter(|b| b.command() == Some(command) && b.receipt.is_some())
    else {
        return Task::none();
    };
    if b.original_scope.as_ref().is_some_and(|scope| {
        !crate::companion_receiver_root::normal::scope_current(state, scope)
    }) {
        state.domains.ui.state.error_message = Some(
            "Playback ended. Original continuation needs reconciliation."
                .into(),
        );
        return Task::none();
    }
    let fence = b.continuation_fence();
    let request=match b.observation.clone(){Some(ferrex_core::api::types::companion::connected::IdentifiedObservation::FiniteChannel{request})=>request,_=>return Task::none()};
    let current = crate::companion_receiver_root::normal::continuation_current(
        state, fence,
    ) && !state.endpoint.draining();
    let c = &mut state.domains.ui.state.channels;
    c.connected_finite = None;
    c.connected_finite_prepared = None;
    c.error = None;
    let response = c.connected_finite_response.take();
    if current && let Some(response) = response {
        if response.directive.is_some() {
            return playback_bridge::deliver_connected_directive(
                state, request, response,
            );
        } else {
            return crate::domains::player::update::update_player(
                state,
                crate::domains::player::messages::PlayerMessage::ResetAfterStop,
            )
            .task;
        }
    }
    Task::none()
}

pub(crate) fn retire_home_transition(
    state: &mut State,
    command: &ChannelCommand,
) {
    let target = match command {
        ChannelCommand::Start { channel_id }
        | ChannelCommand::Resume { channel_id }
        | ChannelCommand::AcquireIdle { channel_id }
        | ChannelCommand::TakeOver { channel_id }
        | ChannelCommand::Switch { channel_id, .. } => Some(*channel_id),
        _ => None,
    };
    let c = &mut state.domains.ui.state.channels;
    if c.home_playback
        .as_ref()
        .is_some_and(|(operation, caller, _)| {
            operation.is_none() && Some(caller.key().channel_id) == target
        })
    {
        c.home_playback = None;
    }
}
pub(super) fn install_home_transition(
    state: &mut State,
    command: &ChannelCommand,
) {
    let target = match command {
        ChannelCommand::Start { channel_id }
        | ChannelCommand::Resume { channel_id }
        | ChannelCommand::AcquireIdle { channel_id }
        | ChannelCommand::TakeOver { channel_id }
        | ChannelCommand::Switch { channel_id, .. } => Some(*channel_id),
        _ => None,
    };
    if let Some(origin) = state
        .domains
        .ui
        .state
        .channels
        .home_playback
        .as_ref()
        .filter(|(operation, caller, _)| {
            operation.is_none() && Some(caller.key().channel_id) == target
        })
        .map(|(_, _, origin)| origin.clone())
    {
        super::playback_ui::origin::start(state, origin);
    }
}

#[cfg(test)]
pub(crate) mod desktop_rework_tests;
#[cfg(test)]
mod question_tests;
