//! Ordinary desktop channel authoring. Opening, previewing and saving stay silent.
pub mod authoring;
pub(crate) mod mark;
pub(crate) mod ordinary_transition;
pub(crate) mod personal_playback;
pub(crate) mod personal_root;
pub(crate) mod playback_bridge;
mod playback_metadata;
mod presentation;
pub(crate) mod remote_playback;
pub(crate) use presentation::{
    finite_review_tab_active, finite_tenfoot_preferred_focus,
    finite_tenfoot_view, review_tab,
};
mod text_probe;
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
use iced::{
    Element, Length, Task,
    widget::{button, column, container, row, scrollable, text, text_input},
};
use upcoming::{UpcomingApply, UpcomingDraft};
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct ChannelsState {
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
        Option<(String, super::shell_ui::tenfoot::RemotePoint)>,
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
    pub(crate) device_names: std::collections::HashMap<Uuid, String>,
    pub preview_request: Option<Uuid>,
    pub refresh_request: Option<Uuid>,
    pub archive_request: Option<Uuid>,
    pub draft_generation: Uuid,
    pub unresolved_saves: Vec<authoring::SaveAttempt>,
    pub last_saved_definition: Option<ChannelDefinition>,
    pub picker_query: String,
    pub picker_results: Vec<CollectionPickerItem>,
    pub upcoming: Option<UpcomingDraft>,
    pub upcoming_apply: Option<UpcomingApply>,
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
}
impl ChannelsState {
    /// Select the fixed-lineup workspace without losing its editor or
    /// claiming playback. The guide owns the return context.
    pub fn open_lineup(&mut self) {
        self.personal_finite = true;
    }
}
#[derive(Debug, Clone)]
pub struct ChannelDraft {
    pub editing: Option<(Uuid, u64)>,
    pub title: String,
    pub library_id: LibraryId,
    pub additional_library_ids: Vec<LibraryId>,
    pub manual: bool,
    pub items: Vec<(MediaID, String)>,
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
        Result<(Vec<ChannelDefinition>, ChannelModeResponse, Uuid), String>,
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
    SearchLoaded(Result<Vec<CollectionPickerItem>, String>),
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
    Start,
    Resume,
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
    CommandCompleted(Uuid, Result<ChannelCommandResponse, String>),
    CommandFailed(Uuid, ferrex_player_api::channels::PersonalChannelError),
    TailRemove(usize),
    BeginTailEdit,
    TailMove(usize, bool),
    UndoTail,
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
                .map_err(|e| e.to_string())?;
            if capabilities.schema_version != CHANNEL_SCHEMA_VERSION {
                return Err(
                    "This server uses an unsupported channels version".into()
                );
            }
            let definitions =
                api.list_channels().await.map_err(|e| e.to_string())?;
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
                api.channel_mode().await.map_err(|e| e.to_string())?
            };
            let device_id =
                auth.current_device_id().await.map_err(|e| e.to_string())?;
            Ok((definitions, mode, device_id))
        },
        move |result| ChannelsMessage::Loaded(request_id, result),
    )
}
/// Explicit Home playback enters the retained finite Command port with a fresh
/// captured mode/session/device. A pending operation is never queued or rebased
/// by a new Home action. Cross-kind exits remain with personal_playback.
pub(crate) fn home_play_or_resume(
    state: &mut State,
    mode: NegotiatedChannelModeResponse,
    definition: ChannelDefinition,
    session: ChannelSession,
    device: Uuid,
    caller: super::playback_ui::origin::HomeChannelCaller,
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
    if crate::remote::party::continuous(state) {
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
    if crate::remote::party::continuous(state)
        && let (ChannelCommand::Start { channel_id }
        | ChannelCommand::Resume { channel_id }
        | ChannelCommand::TakeOver { channel_id }
        | ChannelCommand::Switch { channel_id, .. }) = &command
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
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
    ) && playback_bridge::personal::retained_ticket(state).is_some()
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
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
    ) {
        ordinary_transition::select_channels(s);
    }
    if matches!(
        &command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
            | ChannelCommand::TakeOver { .. }
            | ChannelCommand::Switch { .. }
            | ChannelCommand::Exit { .. }
            | ChannelCommand::Advance { .. }
    ) {
        s.runtime_notice = None;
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
        | ChannelCommand::TakeOver { channel_id }
        | ChannelCommand::ApplyUpcoming { channel_id, .. } => Some(*channel_id),
        ChannelCommand::Checkpoint { observation }
        | ChannelCommand::Pause { observation } => {
            Some(observation.ticket.channel_id)
        }
        ChannelCommand::Advance { ticket, .. }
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
            let definitions =
                api.list_channels().await.map_err(|e| e.to_string())?;
            let mode = api.channel_mode().await.map_err(|e| e.to_string())?;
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
            state.domains.ui.state.channels.command_failure =
                Some(error.clone());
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
            remote_playback::prepare_native(state, ticket);
            let result =
                playback_bridge::play_acknowledged(state, ticket.clone());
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
        ChannelsMessage::Switch => {
            if let Some(id) = state.domains.ui.state.channels.selected {
                if playback_bridge::personal::retained_ticket(state).is_some() {
                    return DomainUpdateResult::task(
                        personal_playback::start_finite(
                            state,
                            ChannelCommand::Start { channel_id: id },
                        ),
                    );
                }
                return DomainUpdateResult::task(playback_bridge::switch(
                    state, id,
                ));
            }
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
    if authoring::changes_authoring(&message) {
        s.draft_generation = Uuid::new_v4();
    }
    match message {
        ChannelsMessage::Scoped(..)
        | ChannelsMessage::FiniteReviewMenu(_)
        | ChannelsMessage::Personal(_)
        | ChannelsMessage::WatchRecordEscape { .. }
        | ChannelsMessage::PersonalPlayback(_)
        | ChannelsMessage::RemotePlayback(_)
        | ChannelsMessage::OwnershipRead { .. }
        | ChannelsMessage::CommandFailed(..)
        | ChannelsMessage::MetadataReady(..)
        | ChannelsMessage::PersonalDirectory
        | ChannelsMessage::Engine(_)
        | ChannelsMessage::PlayAcknowledged(_)
        | ChannelsMessage::OrdinaryReconciled(_) => unreachable!(),
        ChannelsMessage::Open => {
            unreachable!("Open is routed through the shell")
        }
        ChannelsMessage::Refresh => work = refresh(state),
        ChannelsMessage::Loaded(id, result) => {
            if s.refresh_request != Some(id) {
                return DomainUpdateResult::task(Task::none());
            }
            s.refresh_request = None;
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
                Ok((definitions, mode, device_id)) => {
                    s.device_id = device_id;
                    s.definitions = definitions;
                    if mode.mode.revision >= s.mode.mode.revision {
                        s.mode = mode;
                    }
                    s.available = true;
                    s.error = None;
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
            s.selected = Some(id);
            s.draft = None;
            s.preview = None;
            s.upcoming = None;
            s.upcoming_applied = false;
        }
        ChannelsMessage::New(library_id) => {
            s.upcoming_applied = false;
            s.draft = Some(ChannelDraft {
                editing: None,
                title: String::new(),
                library_id,
                additional_library_ids: vec![],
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
                    items: match &r.source {
                        ChannelSource::Manual { media_ids } => media_ids
                            .iter()
                            .map(|id| {
                                (
                                    *id,
                                    d.preview
                                        .entries
                                        .iter()
                                        .find(|e| e.source_media_id == *id)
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
                reset_preview(s);
            }
        }
        ChannelsMessage::EditDraft => reset_preview(s),
        ChannelsMessage::Cancel => {
            s.draft = None;
            reset_preview(s);
        }
        ChannelsMessage::Title(value) => {
            if let Some(d) = &mut s.draft {
                d.title = value;
            }
            reset_preview(s);
        }
        ChannelsMessage::Library(value) => {
            if let Some(d) = &mut s.draft {
                d.library_id = value;
                d.additional_library_ids.clear();
            }
            reset_preview(s);
        }
        ChannelsMessage::AllLibraries(ids) => {
            if let Some(d) = &mut s.draft {
                d.additional_library_ids =
                    ids.into_iter().filter(|id| *id != d.library_id).collect();
            }
            reset_preview(s);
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
            if let Some(d) = &mut s.draft {
                d.manual = value;
                d.original_source = None;
            }
            reset_preview(s);
        }
        ChannelsMessage::SearchText(value) => s.picker_query = value,
        ChannelsMessage::Search => {
            let service = state.domains.search.service.clone();
            let query = s.picker_query.clone();
            work = task(
                s.epoch,
                super::collections::search_collection_picker(service, query),
                ChannelsMessage::SearchLoaded,
            );
        }
        ChannelsMessage::SearchLoaded(result) => match result {
            Ok(rows) => s.picker_results = rows,
            Err(e) => s.error = Some(e),
        },
        ChannelsMessage::Add(item) => {
            if let Some(d) = &mut s.draft {
                if d.items.len() < CHANNEL_MAX_ENTRIES
                    && !d.items.iter().any(|v| v.0 == item.media_id)
                    && !matches!(item.media_id, MediaID::Season(_))
                {
                    d.items.push((item.media_id, item.title));
                    d.original_source = None;
                }
            }
            reset_preview(s);
        }
        ChannelsMessage::Remove(index) => {
            if let Some(d) = &mut s.draft {
                if index < d.items.len() {
                    d.items.remove(index);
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
                                .map_err(|e| e.to_string())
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
                    if s.draft.as_ref().and_then(|d| d.request().ok()).as_ref()
                        == Some(&preview.request)
                    {
                        s.preview = Some(preview);
                        s.error = None;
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
                            s.error = Some(format!(
                                "Retry was rejected. The earlier save remains unresolved and its original request is retained. {error}"
                            ));
                        } else {
                            s.error = Some(format!(
                                "Save was rejected. Your draft is retained; review or refresh the preview. {error}"
                            ));
                        }
                        s.save_command_id = None;
                    } else {
                        attempt.phase = authoring::Phase::Unknown;
                        attempt.was_unknown = true;
                        s.error = Some(format!(
                            "Save is not confirmed; it may have completed. Retry save uses the same request. {error}"
                        ));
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
                    if s.draft_generation == attempt.draft_generation {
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
                    s.error = Some(format!(
                        "Save returned, but readback is not verified. {error}"
                    ));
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
                    if s.draft_generation == attempt.draft_generation {
                        s.selected = Some(returned.id);
                        s.draft = None;
                        s.preview = None;
                    }
                    s.runtime_notice = Some(format!(
                        "Save returned revision {}. Current channel read back; it may differ from that accepted preview.",
                        returned.revision
                    ));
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
                    s.error = Some(match result { Err(e) => e, _ => "Current channel or session was not found. The returned Save identity is retained.".into() });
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
                        "Archive returned a different channel identity".into(),
                    )
                }
                Err(error) => s.error = Some(error),
            }
        }
        ChannelsMessage::Archive => {
            if s.busy || s.save_attempt.is_some() || s.archive_request.is_some()
            {
                return DomainUpdateResult::task(Task::none());
            }
            s.authoring_scope = Some(scope.clone());
            if let Some(d) =
                s.definitions.iter().find(|d| Some(d.id) == s.selected)
            {
                let id = d.id;
                s.archive_request = Some(id);
                let request = ArchiveChannelRequest {
                    expected_revision: d.revision,
                    archived: !d.archived,
                };
                let api = state.api_service.clone();
                s.busy = true;
                let epoch = s.epoch;
                work = Task::perform(
                    async move {
                        api.archive_channel(id, request)
                            .await
                            .map_err(|e| e.to_string())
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
        | ChannelsMessage::Switch => {
            if let Some(channel_id) = s.selected {
                if matches!(message, ChannelsMessage::Start)
                    && s.definitions
                        .iter()
                        .find(|d| d.id == channel_id)
                        .is_some_and(|d| {
                            selected_session(s).is_some_and(|session| {
                                session.lineup.definition_revision != d.revision
                            }) && !authoring::can_install_definition(s, d)
                        })
                {
                    s.error = Some("The current lineup remains pinned. Exit playback and resolve any unavailable item before starting the saved revision.".into());
                    return DomainUpdateResult::task(Task::none());
                }
                let command = match message {
                    ChannelsMessage::Start => {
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
                work = send_command(state, command);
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
        ChannelsMessage::Command(command) => {
            work = send_command(state, command)
        }
        ChannelsMessage::RetryCommand => work = retry_command(state),
        ChannelsMessage::RecoverControl { skip } => {
            if s.busy {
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
        ChannelsMessage::Recover => {
            if s.personal_playback.waiting_finite_exit() {
                return DomainUpdateResult::task(retry_command(state));
            }
            if s.busy {
                return DomainUpdateResult::task(Task::none());
            }
            if s.commands.pending.is_some() {
                return DomainUpdateResult::task(retry_command(state));
            }
            let abandoned: Option<Uuid> = None;
            if abandoned.is_some()
                && s.home_playback
                    .as_ref()
                    .is_some_and(|(operation, _, _)| *operation == abandoned)
            {
                s.home_playback = None;
            }
            s.terminal_binding = None;
            s.queued_commands.clear();
            s.upcoming = None;
            s.upcoming_apply = None;
            work = refresh(state);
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
                                .map(|_| "The next item could not start. Retry, skip, or exit the channel.".into());
                            if switched {
                                let api = state.api_service.clone();
                                work = task(
                                    s.epoch,
                                    async move {
                                        api.channel_mode()
                                            .await
                                            .map_err(|e| e.to_string())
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
                        if s.commands.pending.as_ref().is_some_and(|request| {
                            matches!(
                                request.command,
                                ChannelCommand::ApplyUpcoming { .. }
                            )
                        }) {
                            format!(
                                "{e}. Changes are not confirmed; your draft is retained. Retry checks the same request. Reload keeps the accepted session and discards this draft."
                            )
                        } else {
                            format!("{e}. You can retry or reload channels.")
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
        ChannelsMessage::TailMove(index, up) => {
            edit_upcoming(s, |draft| draft.move_entry(index, up));
        }
        ChannelsMessage::UndoTail => {
            if upcoming_editable(s) {
                if let Some(draft) = &mut s.upcoming {
                    draft.undo();
                }
            }
        }
        ChannelsMessage::DiscardTail => {
            if !s.busy && s.commands.pending.is_none() {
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
            if let Some(draft) = &s.upcoming {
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
fn upcoming_editable(s: &ChannelsState) -> bool {
    !s.busy
        && s.commands.pending.is_none()
        && selected_session(s).is_some()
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
pub(crate) fn playback_recovery_id() -> iced::widget::Id {
    iced::widget::Id::from("tenfoot-channel-original-retry")
}
pub(crate) fn playback_recovery(
    state: &State,
) -> Option<Element<'_, UiMessage>> {
    playback_recovery_available(state).then(|| {
        let scale = state.domains.ui.state.size_provider.scale;
        let retry: UiMessage = ChannelsMessage::PersonalPlayback(
            personal_playback::Message::Retry,
        ).into();
        row![
            text("The playback action is not confirmed.").size(24.0 * scale),
            crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                button(text("Retry original action").size(24.0 * scale))
                    .padding(16.0 * scale).on_press(retry.clone()),
                retry, scale, playback_recovery_id(),
            ),
        ]
        .spacing(12.0 * scale)
        .into()
    })
}

pub(crate) fn with_playback_recovery<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    if let Some(recovery) = playback_recovery(state) {
        column![recovery.map(DomainMessage::from), content]
            .spacing(12.0 * state.domains.ui.state.size_provider.scale)
            .into()
    } else {
        content
    }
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

pub(crate) fn with_player_recovery<'a>(
    state: &'a State,
    content: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let Some((_, personal, title)) = remote_playback::descriptor(state) else {
        return content;
    };
    let channels = &state.domains.ui.state.channels;
    let controller = &channels.personal_playback;
    let Some(problem) = controller
        .error
        .as_ref()
        .map(ToString::to_string)
        .or_else(|| channels.error.clone())
    else {
        // Healthy channel information belongs to the requested lineup panel.
        // This wrapper owns blocking recovery only, on every player root.
        return content;
    };
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let mut status =
        column![text(title).size(sizes.scale_font(20.0))].spacing(10.0 * scale);
    if let Some(session) = remote_playback::queue_session(state) {
        let (position, next) = match session {
            ChannelSessionDocument::Finite(session) => (
                Some(format!(
                    "Channel · Item {} of {}",
                    session.cursor + 1,
                    session.lineup.entries.len()
                )),
                session
                    .lineup
                    .entries
                    .get(session.cursor as usize + 1)
                    .map(|item| format!("Up next · {}", item.title)),
            ),
            ChannelSessionDocument::Personal(session) => (
                session.current_turn.as_ref().map(|turn| {
                    format!(
                        "Channel · Item {} of {} in this turn",
                        session.item_index + 1,
                        turn.items.len()
                    )
                }),
                session
                    .current_turn
                    .as_ref()
                    .and_then(|turn| {
                        turn.items.get(session.item_index as usize + 1)
                    })
                    .map(|item| {
                        format!(
                            "Up next · {}",
                            if item.notice.is_some() {
                                "Unavailable item"
                            } else {
                                item.title.as_str()
                            }
                        )
                    })
                    .or_else(|| {
                        session
                            .future
                            .turns
                            .first()
                            .and_then(|turn| turn.items.first())
                            .map(|item| {
                                format!("Next turn preview · {}", item.title)
                            })
                    }),
            ),
        };
        if let Some(position) = position {
            status = status.push(text(position).size(sizes.scale_font(16.0)));
        }
        if let Some(next) = next {
            status = status.push(text(next).size(sizes.scale_font(16.0)));
        }
    }
    let back: DomainMessage = UiMessage::from(if personal {
        ChannelsMessage::PersonalPlayback(
            personal_playback::Message::RecoverControl { skip: false },
        )
    } else {
        ChannelsMessage::RecoverControl { skip: false }
    })
    .into();
    {
        let message = |kind| -> DomainMessage { UiMessage::from(kind).into() };
        let retry = message(if personal {
            ChannelsMessage::PersonalPlayback(personal_playback::Message::Retry)
        } else {
            ChannelsMessage::RetryCommand
        });
        let skip = message(if personal {
            ChannelsMessage::PersonalPlayback(
                personal_playback::Message::RecoverControl { skip: true },
            )
        } else {
            ChannelsMessage::RecoverControl { skip: true }
        });
        let exit = message(if personal {
            ChannelsMessage::PersonalPlayback(
                personal_playback::Message::RecoverControl { skip: false },
            )
        } else {
            ChannelsMessage::RecoverControl { skip: false }
        });
        let busy = if personal {
            controller.is_sending()
        } else {
            channels.busy
        };
        let action = |label,
                      event: DomainMessage,
                      id|
         -> Element<'a, DomainMessage> {
            let button = button(text(label).size(sizes.scale_font(16.0)))
                .padding(12.0 * scale)
                .on_press_maybe((!busy).then_some(event.clone()));
            if busy {
                button.into()
            } else {
                crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(button, event, scale, id)
            }
        };
        status = status
            .push(text(problem).size(sizes.scale_font(16.0)))
            .push(
                row![
                    action("Retry", retry, "channel-player-retry"),
                    action("Skip", skip, "channel-player-skip"),
                    action("Exit channel", exit, "channel-player-exit"),
                ]
                .spacing(10.0 * scale),
            );
    }
    let surface: Element<'a, DomainMessage> = container(status)
        .padding(16.0 * scale)
        .max_width(680.0 * scale)
        .style(super::theme::resolved_modal_style(
            crate::infra::design_tokens::SurfaceTokens::from_sizes(sizes),
        ))
        .into();
    let surface = super::shell_ui::remote_scope::player_recovery(
        state,
        surface,
        iced::widget::Id::from("channel-player-retry"),
        back,
    );
    crate::domains::ui::widgets::modal_scope::optional_modal_scope(
        content,
        Some(surface),
        |_, _, _, _| None,
    )
}
use ferrex_player_playback::channel_mode as engine;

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

pub fn view(state: &State) -> Element<'_, UiMessage> {
    if let Some(editor) = super::artwork::editor_view(state) {
        return editor;
    }
    if !state.interface_mode.is_tenfoot()
        && !state.domains.ui.state.channels.personal_finite
    {
        let view = authoring::personal::view(
            &state.domains.ui.state.channels.personal,
            state,
        )
        .map(|message| ChannelsMessage::Personal(message).into());
        let playback = &state.domains.ui.state.channels.personal_playback;
        if playback.error.is_some() && playback.retry_available() {
            return column![
                row![
                    text("The playback action is not confirmed."),
                    button("Retry original action").on_press(
                        ChannelsMessage::PersonalPlayback(
                            personal_playback::Message::Retry
                        )
                        .into()
                    )
                ]
                .spacing(12),
                view,
            ]
            .height(Length::Fill)
            .into();
        }
        use authoring::personal::model::Route;
        if let Route::Board(id) =
            state.domains.ui.state.channels.personal.presentation.route
        {
            if let Some(board) =
                state.domains.ui.state.channels.personal.boards.get(&id)
            {
                let entry = super::artwork::entry(
                    state,
                    super::artwork::Entity::Channel(id),
                    &board.title,
                    true,
                );
                return column![container(entry).padding([8, 28]), view]
                    .height(Length::Fill)
                    .into();
            }
        }
        return view;
    }
    // Personal channels read their directory, board and pickers through the
    // authorized server API; missing catalogue art already has a placeholder.
    // Only the finite editor requires the full local catalogue to operate.
    if !crate::domains::ui::views::library_surface::catalogue_bootstrap::poster_ready(state) {
        return crate::domains::ui::views::library_surface::catalogue_bootstrap::loading(state);
    }
    if let Some(view) = presentation::view(state) {
        if !state.interface_mode.is_tenfoot()
            && state.domains.ui.state.channels.personal_finite
        {
            return column![
                button("All channels")
                    .on_press(ChannelsMessage::PersonalDirectory.into()),
                view,
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }
        return view;
    }
    iced::widget::responsive(move |bounds| authoring_view(state, bounds)).into()
}

fn authoring_view(state: &State, bounds: iced::Size) -> Element<'_, UiMessage> {
    use super::theme;

    let s = &state.domains.ui.state.channels;
    let (compact, short) = viewport_modes(state, bounds);
    let sizes = &state.domains.ui.state.size_provider;
    let probe_sidebar_text = text_probe::enabled(s.text_probe_fixture);
    let authoring_editable = !s.busy
        && s.commands.pending.is_none()
        && s.save_attempt.is_none()
        && s.archive_request.is_none();
    let action = |label: &'static str, message: ChannelsMessage| {
        let style = match &message {
            ChannelsMessage::Save
            | ChannelsMessage::Start
            | ChannelsMessage::Resume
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
    let mut heading = row![
        text("Your channels").size(30).width(Length::Fill),
        action("Refresh", ChannelsMessage::Refresh)
    ]
    .align_y(iced::Alignment::Center)
    .spacing(20);
    if !state.interface_mode.is_tenfoot() && s.personal_finite {
        heading = heading
            .push(action("All channels", ChannelsMessage::PersonalDirectory));
    }
    let mut body = column![].spacing(14).width(Length::Fill);
    let mut sidebar = column![text("Choose a channel").size(18)].spacing(10);
    for attempt in &s.unresolved_saves {
        body = body.push(
            row![
                text(format!(
                    "Unresolved save · {}",
                    attempt.preview.request.title
                ))
                .width(Length::Fill),
                action(
                    "Retry save",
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
    if let Some(notice) = &s.preview_notice {
        body = body.push(text(notice).size(14));
    }
    if let Some(notice) = &s.runtime_notice {
        body = body.push(text(notice));
    }
    if s.upcoming_applied && s.draft.is_none() {
        body = body.push(text("Upcoming changes applied to this session. The saved channel program is unchanged.").size(14));
    }
    if let Some(error) = &s.error {
        body = body.push(text(error));
    }
    if s.command_failure.as_ref().is_some_and(|error| matches!(&error.code, ferrex_player_api::channels::PersonalChannelCode::OtherServer(code) if code == "channel_playback_owned_by_another_device")) {
        if let Some(channel_id) = s.selected { body = body.push(action("Play this channel here", ChannelsMessage::Command(ChannelCommand::TakeOver { channel_id }))); }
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
            action("New channel", ChannelsMessage::New(library.id))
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
                theme::Button::Primary.style()
            } else {
                theme::Button::Secondary.style()
            })
            .on_press_maybe(
                authoring_editable
                    .then(|| ChannelsMessage::Select(d.id).into()),
            ),
        );
    }
    if let Some(d) = &s.draft {
        body = body
            .push(
                text(if d.editing.is_some() {
                    "Edit channel"
                } else {
                    "Create a channel"
                })
                .size(24),
            )
            .push(
                text_input("Channel name", &d.title).on_input_maybe(
                    authoring_editable
                        .then_some(|v| ChannelsMessage::Title(v).into()),
                ),
            )
            .push(
                row![
                    action("Choose titles", ChannelsMessage::Manual(true))
                        .style(if d.manual {
                            theme::Button::Primary.style()
                        } else {
                            theme::Button::Secondary.style()
                        }),
                    action("Filters", ChannelsMessage::Manual(false)).style(
                        if !d.manual {
                            theme::Button::Primary.style()
                        } else {
                            theme::Button::Secondary.style()
                        }
                    )
                ]
                .spacing(10)
                .align_y(iced::Alignment::Center),
            );
        let mut libraries = row![].spacing(8);
        for library in state
            .domains
            .library
            .state
            .libraries
            .iter()
            .filter(|l| l.enabled)
        {
            libraries = libraries.push(
                button(text(format!(
                    "{}{}",
                    if d.library_id == library.id
                        && d.additional_library_ids.is_empty()
                    {
                        "✓ "
                    } else {
                        ""
                    },
                    library.name
                )))
                .padding([8, 12])
                .style(
                    if d.library_id == library.id
                        && d.additional_library_ids.is_empty()
                    {
                        theme::Button::Primary.style()
                    } else {
                        theme::Button::Secondary.style()
                    },
                )
                .on_press_maybe(
                    authoring_editable
                        .then(|| ChannelsMessage::Library(library.id).into()),
                ),
            );
        }
        libraries = libraries.push(
            action(
                "All accessible libraries",
                ChannelsMessage::AllLibraries(
                    state
                        .domains
                        .library
                        .state
                        .libraries
                        .iter()
                        .filter(|l| l.enabled)
                        .map(|l| l.id)
                        .collect(),
                ),
            )
            .style(if !d.additional_library_ids.is_empty() {
                theme::Button::Primary.style()
            } else {
                theme::Button::Secondary.style()
            }),
        );
        body = body.push(text("Library")).push(libraries.wrap());
        if d.manual {
            body = body.push(
                row![
                    text_input("Search for movies or shows", &s.picker_query)
                        .on_input_maybe(authoring_editable.then_some(|v| {
                            ChannelsMessage::SearchText(v).into()
                        }))
                        .on_submit_maybe(
                            authoring_editable
                                .then(|| ChannelsMessage::Search.into())
                        ),
                    action("Search", ChannelsMessage::Search)
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center),
            );
            for item in s
                .picker_results
                .iter()
                .filter(|item| {
                    item.library_id.is_some_and(|id| {
                        id == d.library_id
                            || d.additional_library_ids.contains(&id)
                    }) && !matches!(item.media_id, MediaID::Season(_))
                })
                .take(20)
            {
                body = body.push(
                    row![
                        text(item.title.clone()).width(Length::Fill),
                        action("Add", ChannelsMessage::Add(item.clone()))
                    ]
                    .spacing(10)
                    .align_y(iced::Alignment::Center),
                );
            }
            for (index, (_, title)) in d.items.iter().enumerate() {
                body = body.push(
                    row![
                        text(format!("{}. {title}", index + 1))
                            .width(Length::Fill),
                        action("Up", ChannelsMessage::Move(index, true))
                            .style(if index == 0 {
                                theme::Button::Disabled.style()
                            } else {
                                theme::Button::Secondary.style()
                            })
                            .on_press_maybe(
                                (authoring_editable && index > 0).then(|| {
                                    ChannelsMessage::Move(index, true).into()
                                })
                            ),
                        action("Down", ChannelsMessage::Move(index, false))
                            .style(if index + 1 == d.items.len() {
                                theme::Button::Disabled.style()
                            } else {
                                theme::Button::Secondary.style()
                            })
                            .on_press_maybe(
                                (authoring_editable
                                    && index + 1 < d.items.len())
                                .then(|| ChannelsMessage::Move(index, false)
                                    .into())
                            ),
                        action("Remove", ChannelsMessage::Remove(index))
                    ]
                    .spacing(8)
                    .align_y(iced::Alignment::Center),
                );
            }
        } else {
            body = body.push(text("Filter results use server collection ordering. Episodes expand in available unwatched order; specials are excluded."))
                .push(text_input("Title contains", &d.filter_title).on_input_maybe(authoring_editable.then_some(|v| ChannelsMessage::FilterTitle(v).into())))
                .push(text_input("Genre", &d.genre).on_input_maybe(authoring_editable.then_some(|v| ChannelsMessage::Genre(v).into())))
                .push(text_input("Maximum runtime in minutes", &d.max_runtime).on_input_maybe(authoring_editable.then_some(|v| ChannelsMessage::Runtime(v).into())));
            if d.original_source.is_some() {
                body = body.push(text("Saved filters are preserved until a filter field is changed."));
            }
        }
        if let Some(preview) = &s.preview {
            body = body.push(
                text(format!("Preview · {} titles", preview.entries.len()))
                    .size(22),
            );
            for warning in &preview.warnings {
                body = body.push(text(warning));
            }
            for (index, entry) in preview.entries.iter().enumerate() {
                body = body.push(text(format!(
                    "{}. {} · {}",
                    index + 1,
                    entry.title,
                    duration(entry.duration_ms)
                )));
            }
        }
    } else if let Some(d) =
        s.definitions.iter().find(|d| Some(d.id) == s.selected)
    {
        body = body.push(text(&d.preview.request.title).size(26)).push(
            row![
                action("Edit", ChannelsMessage::Edit),
                action(
                    if d.archived { "Unarchive" } else { "Archive" },
                    ChannelsMessage::Archive
                )
            ]
            .spacing(10)
            .align_y(iced::Alignment::Center),
        );
        if !d.archived && !d.preview.entries.is_empty() {
            let mut controls = row![].spacing(10);
            if s.mode.mode.active_channel_id.is_some()
                && s.mode.mode.active_channel_id != s.selected
            {
                controls = controls
                    .push(action("Switch channel", ChannelsMessage::Switch));
            } else if selected_session(s).is_some_and(|session| {
                session.status != ChannelSessionStatus::Exhausted
                    && session.has_started
            }) {
                controls = controls
                    .push(action("Resume channel", ChannelsMessage::Resume));
            } else {
                controls = controls
                    .push(action("Start channel", ChannelsMessage::Start));
            }
            if s.mode.mode.active_channel_id == s.selected {
                controls = controls
                    .push(action("Next item", ChannelsMessage::Next))
                    .push(action("Exit channels", ChannelsMessage::Exit));
            }
            if selected_session(s).is_some_and(|session| {
                session.lineup.definition_revision != d.revision
            }) && authoring::can_install_definition(s, d)
            {
                controls = controls.push(action(
                    "Start updated lineup",
                    ChannelsMessage::Start,
                ));
            }
            body = body.push(controls);
            if let Some(session) = selected_session(s) {
                body = body.push(
                    text(format!(
                        "Saved revision {} · Viewing lineup revision {}",
                        d.revision, session.lineup.definition_revision
                    ))
                    .size(14),
                );
                if session.lineup.definition_revision != d.revision
                    && !authoring::can_install_definition(s, d)
                {
                    body = body.push(text("Resume keeps the current lineup. Exit playback and resolve any unavailable item before starting the saved revision.").size(14));
                }
            }
        }
        if let Some(session) = selected_session(s).or_else(|| {
            s.upcoming
                .as_ref()
                .filter(|draft| Some(draft.base.channel_id) == s.selected)
                .map(|draft| &draft.base)
        }) {
            if let Some(current) = session.lineup.entries.get(session.cursor) {
                body = body.push(text(format!(
                    "Saved position {}:{:02} · {}",
                    session.position_ms / 60_000,
                    (session.position_ms / 1000) % 60,
                    current.title
                )));
            }
            let draft = s
                .upcoming
                .as_ref()
                .filter(|draft| Some(draft.base.channel_id) == s.selected);
            let stale =
                draft.is_some_and(|draft| draft.is_stale(selected_session(s)));
            let editable = upcoming_editable(s);
            body = body.push(text(if draft.is_some() {
                "Upcoming draft · not applied"
            } else {
                "Up next"
            }));
            if stale {
                body = body.push(text("This session changed. Your draft is still shown. Discard it and reload to review the latest session.").size(14))
                    .push(action("Discard changes and reload", ChannelsMessage::Recover));
            }
            let source = draft.map(|draft| &draft.base).unwrap_or(session);
            let ids: Vec<_> =
                draft.map(|draft| draft.order.clone()).unwrap_or_else(|| {
                    source
                        .lineup
                        .entries
                        .iter()
                        .skip(upcoming_start(source))
                        .map(|entry| entry.occurrence_id)
                        .collect()
                });
            if !draft.is_some_and(|draft| draft.is_reviewed()) || stale {
                for (index, id) in ids.iter().enumerate() {
                    if let Some(entry) = source
                        .lineup
                        .entries
                        .iter()
                        .find(|entry| entry.occurrence_id == *id)
                    {
                        body = body.push(
                            row![
                                text(format!(
                                    "{}. {} · {}",
                                    index + 1,
                                    entry.title,
                                    duration(entry.duration_ms)
                                ))
                                .width(Length::Fill),
                                action(
                                    "Up",
                                    ChannelsMessage::TailMove(index, true)
                                )
                                .style(if editable && index > 0 {
                                    theme::Button::Secondary.style()
                                } else {
                                    theme::Button::Disabled.style()
                                })
                                .on_press_maybe((editable && index > 0).then(
                                    || {
                                        ChannelsMessage::TailMove(index, true)
                                            .into()
                                    }
                                )),
                                action(
                                    "Down",
                                    ChannelsMessage::TailMove(index, false)
                                )
                                .style(if editable && index + 1 < ids.len() {
                                    theme::Button::Secondary.style()
                                } else {
                                    theme::Button::Disabled.style()
                                })
                                .on_press_maybe(
                                    (editable && index + 1 < ids.len()).then(
                                        || ChannelsMessage::TailMove(
                                            index, false
                                        )
                                        .into()
                                    )
                                ),
                                action(
                                    if entry.locked {
                                        "Locked"
                                    } else {
                                        "Remove"
                                    },
                                    ChannelsMessage::TailRemove(index)
                                )
                                .style(if editable && !entry.locked {
                                    theme::Button::Destructive.style()
                                } else {
                                    theme::Button::Disabled.style()
                                })
                                .on_press_maybe(
                                    (editable && !entry.locked).then(|| {
                                        ChannelsMessage::TailRemove(index)
                                            .into()
                                    })
                                ),
                            ]
                            .spacing(8)
                            .align_y(iced::Alignment::Center),
                        );
                    }
                }
            }
            if let Some(draft) = draft {
                body = body.push(text(if draft.base.has_started {
                    "Only this session’s future changes. Current item and saved position stay unchanged; the saved channel program stays the same."
                } else {
                    "Only this session’s lineup changes. Its starting position follows the first title; the saved channel program stays the same."
                }).size(14));
                let mut controls = row![
                    action("Undo last change", ChannelsMessage::UndoTail)
                        .on_press_maybe(
                            (editable && draft.can_undo())
                                .then(|| ChannelsMessage::UndoTail.into())
                        ),
                    action("Discard changes", ChannelsMessage::DiscardTail)
                        .on_press_maybe(
                            (!s.busy && s.commands.pending.is_none())
                                .then(|| ChannelsMessage::DiscardTail.into())
                        ),
                ]
                .spacing(10);
                if draft.is_reviewed() {
                    controls = controls.push(
                        action("Back to editing", ChannelsMessage::EditTail)
                            .on_press_maybe(
                                editable
                                    .then(|| ChannelsMessage::EditTail.into()),
                            ),
                    );
                } else {
                    controls = controls.push(
                        action("Review changes", ChannelsMessage::ReviewTail)
                            .on_press_maybe(
                                (editable && draft.is_dirty()).then(|| {
                                    ChannelsMessage::ReviewTail.into()
                                }),
                            ),
                    );
                }
                body = body.push(controls.wrap());
                if draft.is_reviewed() && !stale {
                    let mut review = column![
                        text("Review changes").size(18),
                        row![
                            text("Before").width(Length::Fill),
                            text("After").width(Length::Fill)
                        ]
                        .spacing(16),
                    ]
                    .spacing(5);
                    let before = draft.before();
                    for index in 0..before.len().max(draft.order.len()) {
                        let before = before
                            .get(index)
                            .map(|entry| {
                                format!("{}. {}", index + 1, entry.title)
                            })
                            .unwrap_or_else(|| "—".into());
                        let after = draft
                            .order
                            .get(index)
                            .and_then(|id| draft.entry(*id))
                            .map(|entry| {
                                format!("{}. {}", index + 1, entry.title)
                            })
                            .unwrap_or_else(|| "—".into());
                        review = review.push(
                            row![
                                text(before).size(14).width(Length::Fill),
                                text(after).size(14).width(Length::Fill)
                            ]
                            .spacing(16),
                        );
                    }
                    let removed = draft.removed();
                    review = review.push(
                        text(if removed.is_empty() {
                            "Removed: none".into()
                        } else {
                            format!(
                                "Removed: {}",
                                removed
                                    .iter()
                                    .map(|entry| entry.title.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        })
                        .size(14),
                    );
                    body = body.push(review).push(
                        action(
                            "Apply upcoming changes",
                            ChannelsMessage::ApplyTail,
                        )
                        .on_press_maybe(
                            (editable
                                && draft
                                    .validate_apply(selected_session(s))
                                    .is_ok())
                            .then(|| ChannelsMessage::ApplyTail.into()),
                        ),
                    );
                }
            }
        } else {
            for (index, entry) in d.preview.entries.iter().enumerate() {
                body = body.push(text(format!(
                    "{}. {} · {}",
                    index + 1,
                    entry.title,
                    duration(entry.duration_ms)
                )));
            }
        }
    }
    if s.draft.is_none() && s.selected.is_none() {
        body = body.push(text(
            "Select a channel, or create one to choose what plays next.",
        ));
    }
    if let Some(draft) = s.draft.as_ref().filter(|_| short) {
        body = body.push(text("Up to 50 titles · Stops at end"));
        if draft.editing.is_some() {
            body = body.push(text("Your current lineup stays pinned. Resume keeps it; starting the saved revision requires exiting playback first.").size(14));
        }
    }
    // Keep the work/input subtree first at every size. Compact navigation lives
    // after it in the same scroll body, never in a clipped keyboard subtree.
    let rail: Element<'_, UiMessage> = if compact {
        let mut navigation =
            row![action("Refresh", ChannelsMessage::Refresh)].spacing(10);
        if !state.interface_mode.is_tenfoot() && s.personal_finite {
            navigation = navigation.push(action(
                "All channels",
                ChannelsMessage::PersonalDirectory,
            ));
        }
        body = body.push(navigation.wrap()).push(sidebar);
        container(iced::widget::Space::new())
            .width(0)
            .height(Length::Fill)
            .into()
    } else {
        container(scrollable(sidebar).height(Length::Fill))
            .width(240)
            .height(Length::Fill)
            .into()
    };
    let mut details = column![
        scrollable(container(body).padding(4).width(Length::Fill))
            .id("finite-channel-authoring-body")
            .height(Length::Fill)
    ]
    .spacing(16)
    .width(Length::Fill)
    .height(Length::Fill);
    if let Some(draft) = &s.draft {
        let mut actions = row![].spacing(10).align_y(iced::Alignment::Center);
        if s.preview.is_some() || s.save_attempt.is_some() {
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
        actions = actions
            .push(action(
                if s.preview.is_some() {
                    "Refresh preview"
                } else {
                    "Preview"
                },
                ChannelsMessage::Preview,
            ))
            .push(action("Cancel", ChannelsMessage::Cancel));
        let mut footer = column![].spacing(if short { 0 } else { 10 });
        if !short {
            footer = footer.push(text("Up to 50 titles · Stops at end"));
        }
        footer = footer.push(actions.wrap());
        if let Some(attempt) = &s.save_attempt {
            footer = footer.push(
                text(format!(
                    "Save request · {} · {} entries",
                    attempt.preview.request.title,
                    attempt.preview.entries.len()
                ))
                .size(14),
            );
            footer = footer.push(text(match attempt.phase {
                authoring::Phase::Pending => "Saving the accepted preview…",
                authoring::Phase::Unknown => "Save is not confirmed. Retry save uses the same request; your draft is retained.",
                authoring::Phase::Verifying => "Save returned. Verifying the saved channel…",
                authoring::Phase::ReadbackRequired => "Save returned, but readback needs attention. Verification does not save again.",
            }).size(14));
        }
        if draft.editing.is_some() && !short {
            footer = footer.push(text("Your current lineup stays pinned. Resume keeps it; starting the saved revision requires exiting playback first.").size(14));
        }
        details = details.push(
            container(
                scrollable(footer).id("finite-channel-authoring-controls"),
            )
            .max_height(bounds.height * if short { 0.4 } else { 0.75 })
            .padding(if short { 8 } else { 16 })
            .width(Length::Fill)
            .style(theme::Container::Card.style()),
        );
    }
    let intro: Element<'_, UiMessage> = if compact {
        container(iced::widget::Space::new())
            .height(0)
            .width(Length::Fill)
            .into()
    } else {
        container(column![
            heading,
            text("Start when you are ready. Other channels wait where you left them.")
        ].spacing(16))
        .width(Length::Fill)
        .into()
    };
    container(
        column![
            intro,
            row![rail, details]
                .spacing(if compact { 0 } else { 24 })
                .height(Length::Fill)
        ]
        .spacing(if compact { 0 } else { 16 })
        .height(Length::Fill),
    )
    .padding(sizes.scale(if compact { 12.0 } else { 24.0 }))
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
fn duration(ms: Option<u64>) -> String {
    ms.map(|ms| format!("{} min", ms / 60_000))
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
        assert!(playback_recovery(&state).is_none());
        state.domains.ui.state.channels.personal_playback.error =
            Some(ferrex_player_api::channels::PersonalChannelError::protocol(
                ferrex_player_api::channels::PersonalDelivery::Uncertain,
            ));
        assert!(
            playback_recovery(&state).is_none(),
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
        let content = with_playback_recovery(&state, content);
        let mut ui =
            iced_test::Simulator::new(remote_scope::channels(&state, content));
        ui.tap_key(Named::ArrowDown);
        ui.tap_key(Named::ArrowUp);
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
                        ChannelsMessage::RetryCommand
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
        edit_upcoming(&mut state, |draft| draft.move_entry(0, true));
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
        edit_upcoming(&mut state, |draft| draft.move_entry(1, false));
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
        let _ = update(&mut state, ChannelsMessage::TailMove(1, false));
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
            ChannelsMessage::TailMove(1, false),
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
        let _ = update(&mut state, ChannelsMessage::TailMove(1, false));
        let _ = update(&mut state, ChannelsMessage::ReviewTail);
        let _ = update(&mut state, ChannelsMessage::Select(second));
        assert!(
            state.domains.ui.state.channels.upcoming.is_none(),
            "ordinary selection discards the old local draft"
        );
        let _ = update(&mut state, ChannelsMessage::Select(first));
        let _ = update(&mut state, ChannelsMessage::TailMove(1, false));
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
        replacement.move_entry(1, false);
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
