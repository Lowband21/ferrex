//! Ordinary desktop channel authoring. Opening, previewing and saving stay silent.
pub(crate) mod ordinary_transition;
pub(crate) mod playback_bridge;
use super::{
    messages::UiMessage, tabs::CollectionPickerItem, types::ViewState,
};
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    state::State,
};
use ferrex_core::api::types::{channels::*, collections::*};
use ferrex_model::{LibraryId, MediaID};
use ferrex_player_api::channels::ChannelCommandPort;
use iced::{
    Element, Length, Task,
    widget::{button, column, container, row, scrollable, text, text_input},
};
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct ChannelsState {
    pub epoch: Uuid,
    pub server_url: Option<String>,
    pub ordinary_selected: bool,
    pub reconcile_pending: bool,
    pub(crate) reconciliation_lease:
        Option<ordinary_transition::ReconciliationLease>,
    pub definitions: Vec<ChannelDefinition>,
    pub mode: ChannelModeResponse,
    pub commands: ChannelCommandPort,
    pub queued_commands: std::collections::VecDeque<ChannelCommand>,
    pub device_id: Uuid,
    pub selected: Option<Uuid>,
    pub draft: Option<ChannelDraft>,
    pub preview: Option<ChannelPreview>,
    pub save_command_id: Option<Uuid>,
    pub picker_query: String,
    pub picker_results: Vec<CollectionPickerItem>,
    pub tail: Option<Vec<Uuid>>,
    pub tail_revision: Option<u64>,
    pub busy: bool,
    pub error: Option<String>,
    pub runtime_notice: Option<String>,
    pub available: bool,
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
                let minutes = self.max_runtime.parse::<i64>().map_err(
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
pub enum ChannelsMessage {
    Engine(ferrex_player_playback::channel_mode::ChannelCommand),
    PlayAcknowledged(ChannelPlaybackTicket),
    OrdinaryReconciled(Result<(ChannelModeResponse, Uuid), String>),
    Scoped(Uuid, Box<ChannelsMessage>),
    Open,
    Refresh,
    Loaded(Result<(Vec<ChannelDefinition>, ChannelModeResponse, Uuid), String>),
    ModeLoaded(Result<ChannelModeResponse, String>),
    Select(Uuid),
    New(LibraryId),
    Edit,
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
    Previewed(Result<ChannelPreview, String>),
    Save,
    Saved(Result<ChannelDefinition, String>),
    Archive,
    Start,
    Resume,
    Switch,
    Exit,
    Next,
    Command(ChannelCommand),
    RetryCommand,
    Recover,
    CommandCompleted(Uuid, Result<ChannelCommandResponse, String>),
    TailRemove(usize),
    TailMove(usize, bool),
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
    map: fn(F::Output) -> ChannelsMessage,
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
    let auth = state.domains.auth.state.auth_service.clone();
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
            let mode = api.channel_mode().await.map_err(|e| e.to_string())?;
            let device_id =
                auth.current_device_id().await.map_err(|e| e.to_string())?;
            Ok((definitions, mode, device_id))
        },
        ChannelsMessage::Loaded,
    )
}
fn send_command(
    state: &mut State,
    command: ChannelCommand,
) -> Task<DomainMessage> {
    let s = &mut state.domains.ui.state.channels;
    if matches!(
        &command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
            | ChannelCommand::Switch { .. }
    ) {
        ordinary_transition::select_channels(s);
    }
    if matches!(
        &command,
        ChannelCommand::Start { .. }
            | ChannelCommand::Resume { .. }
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
        expected_session_revision = s.tail_revision;
    }
    let request = ChannelCommandRequest {
        command_id: Uuid::new_v4(),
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
    if let Err(error) = s.commands.begin(request) {
        s.error = Some(error.into());
        return Task::none();
    }
    retry_command(state)
}
fn retry_command(state: &mut State) -> Task<DomainMessage> {
    let s = &mut state.domains.ui.state.channels;
    let Some(request) = s.commands.pending.clone() else {
        return Task::none();
    };
    s.busy = true;
    s.error = None;
    let api = state.api_service.clone();
    let epoch = s.epoch;
    Task::perform(
        async move {
            let id = request.command_id;
            (
                id,
                api.channel_command(request)
                    .await
                    .map_err(|e| e.to_string()),
            )
        },
        move |(id, result)| {
            DomainMessage::Ui(
                ChannelsMessage::Scoped(
                    epoch,
                    Box::new(ChannelsMessage::CommandCompleted(id, result)),
                )
                .into(),
            )
        },
    )
}
pub fn update(
    state: &mut State,
    message: ChannelsMessage,
) -> DomainUpdateResult {
    if let ChannelsMessage::Scoped(epoch, message) = message {
        if epoch != state.domains.ui.state.channels.epoch
            || state.domains.ui.state.channels.server_url.as_ref()
                != Some(&state.server_url)
        {
            return DomainUpdateResult::task(Task::none());
        }
        return update(state, *message);
    }
    let runtime_failure = matches!(&message, ChannelsMessage::CommandCompleted(id, Err(_)) if state.domains.ui.state.channels.commands.pending.as_ref().map(|request| request.command_id) == Some(*id));
    match &message {
        ChannelsMessage::Engine(command) => {
            return DomainUpdateResult::task(playback_bridge::command(
                state,
                command.clone(),
            ));
        }
        ChannelsMessage::PlayAcknowledged(ticket) => {
            return playback_bridge::play_acknowledged(state, ticket.clone());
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
    let s = &mut state.domains.ui.state.channels;
    match message {
        ChannelsMessage::Scoped(..)
        | ChannelsMessage::Engine(_)
        | ChannelsMessage::PlayAcknowledged(_)
        | ChannelsMessage::OrdinaryReconciled(_) => unreachable!(),
        ChannelsMessage::Open => {
            state.domains.ui.state.view = ViewState::Channels;
            work = refresh(state);
        }
        ChannelsMessage::Refresh => work = refresh(state),
        ChannelsMessage::Loaded(result) => {
            s.busy = false;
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
                s.mode = mode
            }
            Ok(_) => {}
            Err(error) => s.error = Some(error),
        },
        ChannelsMessage::Select(id) => {
            s.selected = Some(id);
            s.draft = None;
            s.preview = None;
            s.tail = None;
            s.tail_revision = None;
        }
        ChannelsMessage::New(library_id) => {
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
                    let api = state.api_service.clone();
                    work = task(
                        s.epoch,
                        async move {
                            api.preview_channel(request)
                                .await
                                .map_err(|e| e.to_string())
                        },
                        ChannelsMessage::Previewed,
                    );
                }
                Err(e) => s.error = Some(e),
            }
        }
        ChannelsMessage::Previewed(result) => {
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
            if let (Some(preview), Some(draft)) = (&s.preview, &s.draft) {
                let preview_id = preview.preview_id;
                let editing = draft.editing;
                let command_id =
                    *s.save_command_id.get_or_insert_with(Uuid::new_v4);
                let api = state.api_service.clone();
                s.busy = true;
                work = task(
                    s.epoch,
                    async move {
                        if let Some((id, expected_revision)) = editing {
                            api.update_channel(
                                id,
                                UpdateChannelRequest {
                                    preview_id,
                                    command_id,
                                    expected_revision,
                                },
                            )
                            .await
                        } else {
                            api.save_channel(SaveChannelRequest {
                                preview_id,
                                command_id,
                            })
                            .await
                        }
                        .map_err(|e| e.to_string())
                    },
                    ChannelsMessage::Saved,
                );
            }
        }
        ChannelsMessage::Saved(result) => {
            s.busy = false;
            match result {
                Ok(definition) => {
                    s.selected = Some(definition.id);
                    s.draft = None;
                    s.preview = None;
                    work = refresh(state);
                }
                Err(e) => s.error = Some(e),
            }
        }
        ChannelsMessage::Archive => {
            if let Some(d) =
                s.definitions.iter().find(|d| Some(d.id) == s.selected)
            {
                let id = d.id;
                let request = ArchiveChannelRequest {
                    expected_revision: d.revision,
                    archived: !d.archived,
                };
                let api = state.api_service.clone();
                s.busy = true;
                work = task(
                    s.epoch,
                    async move {
                        api.archive_channel(id, request)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    ChannelsMessage::Saved,
                );
            }
        }
        ChannelsMessage::Start
        | ChannelsMessage::Resume
        | ChannelsMessage::Switch => {
            if let Some(channel_id) = s.selected {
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
        ChannelsMessage::Command(command) => {
            work = send_command(state, command)
        }
        ChannelsMessage::RetryCommand => work = retry_command(state),
        ChannelsMessage::Recover => {
            s.commands.pending = None;
            s.queued_commands.clear();
            s.tail = None;
            s.tail_revision = None;
            work = refresh(state);
        }
        ChannelsMessage::CommandCompleted(id, result) => {
            if s.commands.pending.as_ref().map(|r| r.command_id) != Some(id) {
                return DomainUpdateResult::task(Task::none());
            }
            s.busy = false;
            match result {
                Ok(mut response) => {
                    if response.mode.revision < s.mode.mode.revision {
                        response.directive = None;
                        s.commands.acknowledge(id, &response);
                    } else {
                        let switched =
                            s.commands.pending.as_ref().is_some_and(|r| {
                                matches!(
                                    &r.command,
                                    ChannelCommand::Switch { .. }
                                )
                            });
                        let applied_tail =
                            s.commands.pending.as_ref().is_some_and(|r| {
                                matches!(
                                    &r.command,
                                    ChannelCommand::ApplyUpcoming { .. }
                                )
                            });
                        if s.commands.acknowledge(id, &response) {
                            s.mode.mode = response.mode;
                            if let Some(session) = response.session {
                                s.mode.sessions.retain(|v| {
                                    v.channel_id != session.channel_id
                                });
                                s.mode.sessions.push(session);
                            }
                            if applied_tail {
                                s.tail = None;
                                s.tail_revision = None;
                            }
                            s.error = None;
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
                    s.error =
                        Some(format!("{e}. You can retry or reload channels."))
                }
            }
        }
        ChannelsMessage::TailRemove(index) => {
            init_tail(s);
            if let Some(tail) = &mut s.tail {
                if index < tail.len() {
                    tail.remove(index);
                }
            }
        }
        ChannelsMessage::TailMove(index, up) => {
            init_tail(s);
            if let Some(tail) = &mut s.tail {
                move_row(tail, index, up);
            }
        }
        ChannelsMessage::ApplyTail => {
            if let (Some(channel_id), Some(occurrence_ids)) =
                (s.selected, s.tail.clone())
            {
                work = send_command(
                    state,
                    ChannelCommand::ApplyUpcoming {
                        channel_id,
                        occurrence_ids,
                    },
                );
            }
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
    work = Task::batch([work, playback_bridge::after_ack(state)]);
    let s = &mut state.domains.ui.state.channels;
    if s.commands.pending.is_none() {
        while let Some(command) = s.queued_commands.pop_front() {
            if command_matches_active(s, &command) {
                work = Task::batch([work, send_command(state, command)]);
                break;
            }
        }
    }
    DomainUpdateResult::task(work)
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
fn init_tail(s: &mut ChannelsState) {
    if s.tail.is_none() {
        s.tail_revision = selected_session(s).map(|session| session.revision);
        s.tail = selected_session(s).map(|session| {
            session
                .lineup
                .entries
                .iter()
                .skip(upcoming_start(session))
                .map(|e| e.occurrence_id)
                .collect()
        });
    }
}

pub fn view(state: &State) -> Element<'_, UiMessage> {
    use super::theme;

    let s = &state.domains.ui.state.channels;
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
        button(text(label))
            .padding([8, 12])
            .style(if s.busy {
                theme::Button::Disabled.style()
            } else {
                style.style()
            })
            .on_press_maybe((!s.busy).then(|| message.into()))
    };
    let heading = row![
        text("Your channels").size(30).width(Length::Fill),
        action("Refresh", ChannelsMessage::Refresh)
    ]
    .align_y(iced::Alignment::Center)
    .spacing(20);
    let mut body = column![].spacing(14).width(Length::Fill);
    let mut sidebar = column![text("Choose a channel").size(18)].spacing(10);
    if let Some(notice) = &s.runtime_notice {
        body = body.push(text(notice));
    }
    if let Some(error) = &s.error {
        body = body.push(text(error));
    }
    if s.commands.pending.is_some() && !s.busy {
        body = body.push(
            row![
                action("Retry", ChannelsMessage::RetryCommand),
                action("Reload channels", ChannelsMessage::Recover)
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
                column![text(&d.preview.request.title), text(status).size(14)]
                    .spacing(4),
            )
            .width(Length::Fill)
            .padding(12)
            .style(if selected {
                theme::Button::Primary.style()
            } else {
                theme::Button::Secondary.style()
            })
            .on_press(ChannelsMessage::Select(d.id).into()),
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
                text_input("Channel name", &d.title)
                    .on_input(|v| ChannelsMessage::Title(v).into()),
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
                .on_press(ChannelsMessage::Library(library.id).into()),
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
                        .on_input(|v| ChannelsMessage::SearchText(v).into())
                        .on_submit(ChannelsMessage::Search.into()),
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
                            .on_press_maybe((!s.busy && index > 0).then(
                                || ChannelsMessage::Move(index, true).into()
                            )),
                        action("Down", ChannelsMessage::Move(index, false))
                            .style(if index + 1 == d.items.len() {
                                theme::Button::Disabled.style()
                            } else {
                                theme::Button::Secondary.style()
                            })
                            .on_press_maybe(
                                (!s.busy && index + 1 < d.items.len()).then(
                                    || ChannelsMessage::Move(index, false)
                                        .into()
                                )
                            ),
                        action("Remove", ChannelsMessage::Remove(index))
                    ]
                    .spacing(8)
                    .align_y(iced::Alignment::Center),
                );
            }
        } else {
            body = body.push(text("Filter results use server collection ordering. Episodes expand in available unwatched order; specials are excluded."))
                .push(text_input("Title contains", &d.filter_title).on_input(|v| ChannelsMessage::FilterTitle(v).into()))
                .push(text_input("Genre", &d.genre).on_input(|v| ChannelsMessage::Genre(v).into()))
                .push(text_input("Maximum runtime in minutes", &d.max_runtime).on_input(|v| ChannelsMessage::Runtime(v).into()));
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
                    || session.status == ChannelSessionStatus::Exhausted
            }) {
                controls = controls.push(action(
                    "Start updated lineup",
                    ChannelsMessage::Start,
                ));
            }
            body = body.push(controls);
        }
        if let Some(session) = selected_session(s) {
            if let Some(current) = session.lineup.entries.get(session.cursor) {
                body = body.push(text(format!(
                    "Resume at {}:{:02} · {}",
                    session.position_ms / 60_000,
                    (session.position_ms / 1000) % 60,
                    current.title
                )));
            }
            body = body.push(text("Up next"));
            let ids: Vec<_> = s.tail.clone().unwrap_or_else(|| {
                session
                    .lineup
                    .entries
                    .iter()
                    .skip(upcoming_start(session))
                    .map(|e| e.occurrence_id)
                    .collect()
            });
            for (index, id) in ids.iter().enumerate() {
                if let Some(entry) = session
                    .lineup
                    .entries
                    .iter()
                    .find(|e| e.occurrence_id == *id)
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
                            .style(if index == 0 {
                                theme::Button::Disabled.style()
                            } else {
                                theme::Button::Secondary.style()
                            })
                            .on_press_maybe(
                                (!s.busy && index > 0).then(|| {
                                    ChannelsMessage::TailMove(index, true)
                                        .into()
                                })
                            ),
                            action(
                                "Down",
                                ChannelsMessage::TailMove(index, false)
                            )
                            .style(if index + 1 == ids.len() {
                                theme::Button::Disabled.style()
                            } else {
                                theme::Button::Secondary.style()
                            })
                            .on_press_maybe(
                                (!s.busy && index + 1 < ids.len()).then(|| {
                                    ChannelsMessage::TailMove(index, false)
                                        .into()
                                })
                            ),
                            if entry.locked {
                                button(text("Locked"))
                                    .padding([8, 12])
                                    .style(theme::Button::Disabled.style())
                            } else {
                                action(
                                    "Remove",
                                    ChannelsMessage::TailRemove(index),
                                )
                            }
                        ]
                        .spacing(8)
                        .align_y(iced::Alignment::Center),
                    );
                }
            }
            if s.tail.is_some() {
                body = body.push(action(
                    "Apply upcoming changes",
                    ChannelsMessage::ApplyTail,
                ));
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
    let mut details = column![
        scrollable(container(body).padding(4).width(Length::Fill))
            .height(Length::Fill)
    ]
    .spacing(16)
    .width(Length::Fill)
    .height(Length::Fill);
    if let Some(draft) = &s.draft {
        let mut actions = row![].spacing(10).align_y(iced::Alignment::Center);
        if s.preview.is_some() {
            actions =
                actions.push(action("Save channel", ChannelsMessage::Save));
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
        let mut footer =
            column![text("Up to 50 titles · Stops at end"), actions]
                .spacing(10);
        if draft.editing.is_some() {
            footer = footer.push(text("Your current lineup stays the same until you start the updated channel.").size(14));
        }
        details = details.push(
            container(footer)
                .padding(16)
                .width(Length::Fill)
                .style(theme::Container::Card.style()),
        );
    }
    container(column![
        heading,
        text("Start when you are ready. Other channels wait where you left them."),
        row![
            scrollable(sidebar).width(240).height(Length::Fill),
            details
        ].spacing(24).height(Length::Fill)
    ].spacing(16).height(Length::Fill))
    .padding(24).width(Length::Fill).height(Length::Fill).into()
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
