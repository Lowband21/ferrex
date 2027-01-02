//! Foundation application of personal-channel effects. The feature reducer
//! owns presentation; captured API handles and existing playback own authority.
use super::{ChannelsMessage, ChannelsState, authoring, authoring::personal};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::{types::ViewState, windows::WindowKind},
    state::State,
};
use ferrex_player_auth::AuthenticationFlow;
use ferrex_player_search::SearchService;
use iced::{
    Subscription, Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    account: Option<Uuid>,
    authenticated: (bool, bool),
    server: String,
    api: usize,
    auth: usize,
}
impl Scope {
    fn capture(state: &State) -> Self {
        Self {
            account: match &state.domains.auth.state.auth_flow {
                AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
                _ => None,
            },
            authenticated: (
                state.is_authenticated,
                state.domains.auth.state.is_authenticated,
            ),
            server: state.server_url.clone(),
            api: Arc::as_ptr(&state.api_service) as *const () as usize,
            auth: Arc::as_ptr(&state.domains.auth.state.auth_service)
                as *const () as usize,
        }
    }
}

fn authority(state: &State) -> Option<personal::model::Authority> {
    if !state.is_authenticated || !state.domains.auth.state.is_authenticated {
        return None;
    }
    if ContentTaskAuthority::capture(state)
        .is_some_and(|current| !current.is_current(state))
    {
        return None;
    }
    let AuthenticationFlow::Authenticated { user, .. } =
        &state.domains.auth.state.auth_flow
    else {
        return None;
    };
    Some(personal::model::Authority {
        epoch: state.domains.ui.state.channels.epoch,
        account_id: user.id,
        server: state.server_url.clone(),
        api_identity: Arc::as_ptr(&state.api_service) as *const () as usize,
    })
}

pub(super) fn visible(state: &State) -> bool {
    authority(state).is_some()
        && !state.domains.ui.state.channels.personal_finite
        && matches!(state.domains.ui.state.view, ViewState::Channels)
        && !state.domains.search.state.presentation.is_open()
        && state.windows.get(WindowKind::Main).is_some()
}

/// Called after every root update so logout, navigation and window closure
/// revoke reads even when they do not pass through the Channels reducer.
pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let scope = Scope::capture(state);
    let content_changed = state
        .domains
        .ui
        .state
        .channels
        .personal_content
        .as_ref()
        .is_some_and(|old| !old.is_current(state));
    let channels = &mut state.domains.ui.state.channels;
    if content_changed
        || channels
            .personal_scope
            .as_ref()
            .is_some_and(|old| old != &scope)
    {
        *channels = ChannelsState {
            epoch: Uuid::new_v4(),
            server_url: Some(state.server_url.clone()),
            ..Default::default()
        };
    }
    if state.domains.ui.state.channels.epoch.is_nil() {
        state.domains.ui.state.channels.epoch = Uuid::new_v4();
    }
    state.domains.ui.state.channels.authoring_scope =
        Some(authoring::Scope::capture(state));
    state.domains.ui.state.channels.personal_scope = Some(scope);
    state.domains.ui.state.channels.server_url = Some(state.server_url.clone());
    let Some(authority) = authority(state) else {
        return Task::none();
    };
    let changed = state.domains.ui.state.channels.personal.authority.as_ref()
        != Some(&authority);
    if changed {
        let content = ContentTaskAuthority::capture(state);
        let channels = &mut state.domains.ui.state.channels;
        channels.personal = personal::PersonalState::default();
        personal::update(
            &mut channels.personal,
            personal::Message::Bind(authority.clone()),
        );
        channels.personal_content = content;
        bind_io(state, authority);
    }
    let visible = visible(state);
    if !visible {
        state.domains.ui.state.channels.broadcast.leave_directory();
    }
    if !state.interface_mode.is_tenfoot()
        || !state.domains.ui.state.channels.personal_finite
        || !matches!(state.domains.ui.state.view, ViewState::Channels)
        || state.domains.search.state.presentation.is_open()
    {
        state.domains.ui.state.channels.close_lineup_input();
    }
    if !state.interface_mode.is_tenfoot() {
        state.domains.ui.state.channels.personal.close_keypad();
    }
    let personal = &mut state.domains.ui.state.channels.personal;
    let mut effects = Vec::new();
    if state.interface_mode.is_tenfoot()
        && personal.presentation.route == personal::model::Route::Builder
    {
        effects.extend(personal::update(personal, personal::Message::Back));
    }
    effects.extend(personal::update(
        personal,
        personal::Message::Visible(visible),
    ));
    apply(state, effects)
}

/// Capture only the current login. The directory's Reload action also
/// comes through here if the initial handle couldn't be obtained.
fn bind_io(state: &mut State, authority: personal::model::Authority) {
    let channels = &mut state.domains.ui.state.channels;
    channels.personal_io = None;
    channels.personal_runtime = None;
    channels.personal_binding_error = None;
    match state.api_service.personal_channel_api() {
        Ok(api) => {
            channels.personal_playback =
                super::personal_playback::Controller::new(api.clone());
            channels.personal_runtime =
                Some(personal::runtime::Runtime::new(api.clone()));
            channels.personal_io = Some(personal::Io::new(
                authority,
                api,
                state.api_service.clone(),
                Arc::new(SearchService::new(
                    Some(state.api_service.clone()),
                    None,
                )),
            ));
        }
        Err(error) => {
            channels.personal.error = Some(error.to_string());
            channels.personal_binding_error = Some(error);
        }
    }
}

pub(super) fn update(
    state: &mut State,
    message: personal::Message,
) -> Task<DomainMessage> {
    use personal::Message::{Play, PlayAlone, Resume};
    if let personal::Message::Open(id) = &message
        && let Some(task) =
            crate::domains::ui::playback_ui::orders::view_channel(state, *id)
    {
        return task;
    }
    if let personal::Message::TakeOver(id) = message {
        if !state
            .domains
            .ui
            .state
            .channels
            .personal
            .takeover_offered(id)
        {
            return Task::none();
        }
        return super::tuning::Start::MovePersonal.tune(state, id, false);
    }
    if let Play(id) | Resume(id) | PlayAlone(id) = message {
        let resume = matches!(message, Resume(_))
            || (matches!(message, PlayAlone(_))
                && state
                    .domains
                    .ui
                    .state
                    .channels
                    .personal
                    .boards
                    .get(&id)
                    .is_some_and(|b| b.has_started));
        return super::tuning::Start::Personal { resume }.tune(
            state,
            id,
            matches!(message, PlayAlone(_)),
        );
    }
    update_local(state, message)
}

pub(super) fn update_local(
    state: &mut State,
    mut message: personal::Message,
) -> Task<DomainMessage> {
    let bound = synchronize(state);
    if authority(state).as_ref()
        != state.domains.ui.state.channels.personal.authority.as_ref()
        || state.domains.ui.state.channels.personal.authority.is_none()
    {
        return bound;
    }
    if matches!(
        message,
        personal::Message::Load | personal::Message::Refresh
    ) && state
        .domains
        .ui
        .state
        .channels
        .personal_binding_error
        .is_some()
        && let Some(owner) = authority(state)
    {
        bind_io(state, owner);
    }
    if matches!(message, personal::Message::Back)
        && state
            .domains
            .ui
            .state
            .channels
            .personal_parent
            .as_ref()
            .is_some_and(|(authority, id, _)| {
                Some(authority)
                    == state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .authority
                        .as_ref()
                    && state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .presentation
                        .route
                        == personal::model::Route::Board(*id)
            })
    {
        let (_, _, parent) = state
            .domains
            .ui
            .state
            .channels
            .personal_parent
            .take()
            .unwrap();
        // Back to the frame the board was opened over (D17).
        let returned =
            crate::domains::ui::shell_ui::navigation::return_to(state, parent)
                .unwrap_or_else(Task::none);
        return Task::batch([bound, returned, synchronize(state)]);
    }
    if crate::remote::party::invitation(state)
        && let personal::Message::Play(id)
        | personal::Message::Resume(id)
        | personal::Message::PlayIfIdle(id, _)
        | personal::Message::TakeOver(id) = &message
    {
        let channels = &state.domains.ui.state.channels;
        let listing = channels
            .personal
            .boards
            .get(id)
            .map(|b| (b.definition_revision, b.title.clone()))
            .or_else(|| {
                channels
                    .personal_playback
                    .definition(*id)
                    .map(|d| (d.revision, d.title))
            });
        let offer = if let Some((revision, title)) = listing {
            crate::remote::party::offer_channel(state, *id, revision, title)
        } else {
            crate::remote::update(state, crate::remote::Message::OpenController)
        };
        return Task::batch([bound, offer]);
    }
    // Bind is a foundation event, never a way for a delayed task to rebind itself.
    if matches!(&message, personal::Message::Bind(a) if Some(a) != authority(state).as_ref())
    {
        return bound;
    }
    if let personal::Message::Guide(
        personal::guide::Action::Ask(change)
        | personal::guide::Action::Apply(change),
    ) = &message
        && !personal::can_archive(
            &state.domains.ui.state.channels.personal,
            state,
            *change,
        )
    {
        state.domains.ui.state.channels.personal.guide.confirm = None;
        return bound;
    }
    let current = &state.domains.ui.state.channels.personal;
    if let personal::Message::ReadCompleted {
        key,
        result:
            Ok(personal::ReadResponse::DirectoryStandard {
                facts, channels, ..
            }),
    } = &mut message
        && current.visible
        && Some(&key.authority) == current.authority.as_ref()
        && key.scene == current.scene
    {
        let context = personal::PresentationContext::new(state);
        personal::guide::add_series_titles(channels, facts, |episode| {
            context.media_subtitle(episode, None)
        });
    }
    let effects = personal::update(
        &mut state.domains.ui.state.channels.personal,
        message,
    );
    let ui = &mut state.domains.ui.state;
    if let Some(words) = ui.channels.personal.guide.feedback.take() {
        ui.toast_manager.success(words);
    }
    Task::batch([bound, apply(state, effects)])
}

fn open_collection(state: &mut State) -> Task<DomainMessage> {
    use crate::domains::ui::{exploration, search_sessions};
    let ui = &state.domains.ui.state;
    let parent = ui.navigation.view().top.id;
    let builder = &ui.channels.personal.builder;
    let Some(prompt) = builder.collection_prompt().map(str::to_owned) else {
        return Task::none();
    };
    if state.interface_mode.is_tenfoot() {
        return Task::none();
    }
    if let Some(handoff) = builder.handoff() {
        let session = handoff.session;
        if handoff.saved.is_some() {
            return Task::none();
        }
        // Resuming never starts another discovery operation.
        let resumed = search_sessions::update(
            state,
            search_sessions::Message::Resume(session),
        );
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .builder
            .begin_collection(session, parent);
        return resumed.task;
    }
    let opened = search_sessions::collection_for_channel(state, prompt);
    let session = state.domains.ui.state.search_sessions.active;
    state
        .domains
        .ui
        .state
        .channels
        .personal
        .builder
        .begin_collection(session, parent);
    let started = exploration::update(state, exploration::Message::Start);
    Task::batch([opened.task, started.task])
}

/// A saved source can belong to a draft even after the viewer moves on.
/// Promise a return only while this visit can actually take them back.
fn source_visit(
    state: &State,
    session: Uuid,
) -> Option<&personal::builder::Handoff> {
    let ui = &state.domains.ui.state;
    let handoff = ui.channels.personal.builder.handoff()?;
    ui.channels.personal.builder.collection_prompt()?;
    let current = authority(state)?;
    (handoff.session == session
        && !state.interface_mode.is_tenfoot()
        && matches!(ui.view, ViewState::Search(route) if route.session() == Some(session))
        && ui.navigation.view().below.as_ref().is_some_and(|frame| frame.id == handoff.parent)
        && ui.channels.personal.presentation.route == personal::model::Route::Builder
        && ui.channels.personal.authority.as_ref() == Some(&current)
        && ui.channels.personal_content.as_ref().is_some_and(|a| a.is_current(state)))
        .then_some(handoff)
}

pub(crate) fn returning_channel(state: &State) -> Option<&str> {
    let ui = &state.domains.ui.state;
    let session = ui.search_sessions.active;
    let (name, _) = ui.channels.personal.builder.collection_context(session)?;
    source_visit(state, session)?;
    Some(name)
}

pub(crate) fn collection_saved(
    state: &mut State,
    session: Uuid,
) -> Task<DomainMessage> {
    use crate::domains::ui::{search_sessions, shell_ui::navigation};
    let Some(handoff) =
        source_visit(state, session).filter(|h| h.saved.is_some())
    else {
        return Task::none();
    };
    let parent = handoff.parent;
    let close = if state.domains.search.state.presentation
        == crate::domains::search::types::SearchPresentation::DetachedWindow
    {
        crate::domains::ui::search_surface::close(state).task
    } else {
        Task::none()
    };
    let Some(back) = navigation::return_to(state, parent) else {
        return close;
    };
    Task::batch([
        close,
        back,
        search_sessions::reconcile(state),
        synchronize(state),
    ])
}

fn open_suggested_lineup(
    state: &mut State,
    lineup: personal::builder::Lineup,
) -> Task<DomainMessage> {
    let channels = &mut state.domains.ui.state.channels;
    if !channels.personal.collection_lineups || channels.has_lineup_changes() {
        channels.personal.error =
            Some("Finish your open lineup before starting another one.".into());
        return Task::none();
    }
    let Some(library) = state
        .domains
        .library
        .state
        .libraries
        .iter()
        .find(|l| l.enabled)
        .map(|l| l.id)
    else {
        channels.personal.error =
            Some("Enable a library to make a lineup.".into());
        return Task::none();
    };
    let opened = super::update(state, ChannelsMessage::New(library));
    let channels = &mut state.domains.ui.state.channels;
    let Some(draft) = &mut channels.draft else {
        channels.personal.error = Some("A channel change is still in progress. Try again when it finishes.".into());
        return opened.task;
    };
    draft.title = lineup.title;
    draft.policy.max_entries = lineup.max_entries;
    channels.collection_supported = channels.personal.collection_lineups;
    super::lineup::collection::choose(
        channels,
        lineup.id,
        lineup.collection_title,
    );
    channels.lineup.suggested_preview = Some(channels.draft_generation);
    personal::builder::finish_lineup(&mut channels.personal);
    channels.open_lineup();
    Task::batch([opened.task, super::refresh(state)])
}

fn mapped(task: Task<personal::Message>) -> Task<DomainMessage> {
    task.map(|message| {
        DomainMessage::Ui(ChannelsMessage::Personal(message).into())
    })
}

fn apply(
    state: &mut State,
    effects: Vec<personal::Effect>,
) -> Task<DomainMessage> {
    let mut tasks = Vec::new();
    if effects.iter().any(|effect| {
        matches!(
            effect,
            personal::Effect::Read {
                request: personal::ReadRequest::Directory,
                ..
            }
        )
    }) {
        tasks.push(crate::domains::ui::playback_ui::orders::load_channels(
            state,
        ));
        tasks.push(super::broadcast::check_access(state));
    }
    let mut pending = std::collections::VecDeque::from(effects);
    while let Some(effect) = pending.pop_front() {
        // A failed login capture cannot dispatch a request. Settle the
        // matching operation now so the page can offer Reload.
        let channels = &mut state.domains.ui.state.channels;
        if let Some(error) = channels.personal_binding_error.clone() {
            let failure = match &effect {
                personal::Effect::Read { key, .. } => {
                    Some(personal::Message::ReadCompleted {
                        key: key.clone(),
                        result: Err(error),
                    })
                }
                personal::Effect::Write {
                    authority,
                    command_id,
                    ..
                } => Some(personal::Message::WriteCompleted {
                    authority: authority.clone(),
                    command_id: *command_id,
                    result: Err(error),
                }),
                personal::Effect::Archive {
                    authority,
                    operation,
                    ..
                } => Some(personal::guide::send(
                    personal::guide::Action::Answer {
                        authority: authority.clone(),
                        operation: *operation,
                        success: false,
                    },
                )),
                _ => None,
            };
            if let Some(message) = failure {
                pending
                    .extend(personal::update(&mut channels.personal, message));
                continue;
            }
        }
        let effect = match state.domains.ui.state.channels.personal_io.as_mut()
        {
            Some(io) => match io.dispatch(effect) {
                Ok(task) => {
                    tasks.push(mapped(task));
                    continue;
                }
                Err(effect) => effect,
            },
            None => effect,
        };
        match effect {
            personal::Effect::Focus(key) => tasks.push(
                crate::common::input_focus::main(personal::focus_id(&key)),
            ),
            personal::Effect::Restore(token) => tasks.push(restore(&token)),
            personal::Effect::BuildCollection if visible(state) => {
                tasks.push(open_collection(state));
            }
            personal::Effect::BuildLineup(lineup) if visible(state) => {
                tasks.push(open_suggested_lineup(state, lineup));
            }
            personal::Effect::BuildCollection
            | personal::Effect::BuildLineup(_) => {}
            personal::Effect::Lineup(start) => {
                use personal::guide::LineupStart;
                if !visible(state) {
                    continue;
                }
                if let LineupStart::CheckSave(id) = start {
                    let scope = authoring::Scope::capture(state);
                    state.domains.ui.state.channels.open_save_check(&scope, id);
                    continue;
                }
                let channels = &state.domains.ui.state.channels;
                if start == LineupStart::Collection
                    && !channels.personal.collection_lineups
                {
                    continue;
                }
                if start == LineupStart::Resume {
                    if !channels.has_lineup_changes() {
                        continue;
                    }
                } else {
                    if channels.has_lineup_changes() {
                        state.domains.ui.state.channels.personal.error=Some("Finish your lineup changes before making a new one.".into());
                        continue;
                    }
                    let Some(library) = state
                        .domains
                        .library
                        .state
                        .libraries
                        .iter()
                        .find(|l| l.enabled)
                        .map(|l| l.id)
                    else {
                        state.domains.ui.state.channels.personal.error =
                            Some("Enable a library to make a lineup.".into());
                        continue;
                    };
                    tasks.push(
                        super::update(state, ChannelsMessage::New(library))
                            .task,
                    );
                    if state.domains.ui.state.channels.draft.is_none() {
                        state.domains.ui.state.channels.personal.error=Some("A channel change is still in progress. Try again when it finishes.".into());
                        continue;
                    }
                }
                let channels = &mut state.domains.ui.state.channels;
                channels.open_lineup();
                if start == LineupStart::Collection {
                    // The guide negotiated collection support for this account.
                    // Reuse the editor's read-only picker and recheck support
                    // with the normal lineup refresh before enabling a choice.
                    channels.collection_supported =
                        channels.personal.collection_lineups;
                    let token = channels.draft_generation;
                    tasks.push(
                        super::update(
                            state,
                            ChannelsMessage::Collection(
                                super::lineup::collection::Message::Begin(
                                    token,
                                ),
                            ),
                        )
                        .task,
                    );
                }
                tasks.push(super::refresh(state));
            }
            personal::Effect::Details(media) => {
                use crate::domains::ui::shell_ui::{
                    UiShellMessage, update_shell_ui,
                };
                if !visible(state) {
                    continue;
                }
                let message = match media {
                    ferrex_model::MediaID::Movie(id) => {
                        UiShellMessage::ViewMovieDetails(id)
                    }
                    ferrex_model::MediaID::Episode(id) => {
                        UiShellMessage::ViewEpisode(id)
                    }
                    _ => continue,
                };
                tasks.push(update_shell_ui(state, message).task);
            }
            personal::Effect::OpenFinite(id) => {
                let channels = &state.domains.ui.state.channels;
                if channels.has_lineup_changes() {
                    state.domains.ui.state.channels.personal.error=Some("Finish the current lineup changes before opening another lineup.".into());
                    continue;
                }
                state.domains.ui.state.channels.open_lineup();
                if state.domains.ui.state.channels.selected != Some(id) {
                    state.domains.ui.state.channels.command_failure = None;
                    state.domains.ui.state.channels.takeover_offer = None;
                }
                state.domains.ui.state.channels.selected = Some(id);
                tasks.push(super::refresh(state));
            }
            personal::Effect::OpenPersonal(id) => {
                let parent = state.domains.ui.state.navigation.view().top.id;
                let authority =
                    state.domains.ui.state.channels.personal.authority.clone();
                // The board opens as a frame over its caller, under Channels.
                tasks.push(crate::domains::ui::shell_ui::navigation::open_channel_board(state));
                if let Some(authority) = authority {
                    state.domains.ui.state.channels.personal_parent =
                        Some((authority, id, parent));
                    tasks.push(update(state, personal::Message::Open(id)));
                }
            }
            personal::Effect::InvalidateGlobal(_) => {
                // Invalidate projections only. Ordinary Resume/Next Up state is
                // never reconstructed from global watched/count responses.
                crate::domains::ui::library_ui::all_libraries::invalidate(
                    state,
                );
                crate::domains::ui::views::library_surface::card_summaries::invalidate_content(state);
                state
                    .tab_manager
                    .mark_tab_needs_refresh(state.tab_manager.active_tab_id());
                tasks.push(
                    super::super::playback_ui::ordinary::read_after_invalidation(
                        state,
                    ),
                );
            }
            personal::Effect::Playback {
                authority,
                intent_id,
                intent,
            } => {
                tasks.push(super::personal_playback::control(
                    state, authority, intent_id, intent,
                ));
            }
            personal::Effect::Archive { .. }
            | personal::Effect::Read { .. }
            | personal::Effect::Write { .. } => {}
        }
    }
    let channels = &mut state.domains.ui.state.channels;
    if let Some(io) = &mut channels.personal_io {
        io.settled(&channels.personal);
    }
    Task::batch(tasks)
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    if !visible(state)
        || authority(state).as_ref()
            != state.domains.ui.state.channels.personal.authority.as_ref()
    {
        return Subscription::none();
    }
    personal::subscription(&state.domains.ui.state.channels.personal).map(
        |message| DomainMessage::Ui(ChannelsMessage::Personal(message).into()),
    )
}

pub(super) fn watch_record_keyboard_owner(
    state: &State,
) -> Option<(iced::window::Id, ferrex_model::MediaID)> {
    if state.interface_mode.is_tenfoot()
        || !visible(state)
        || state.domains.ui.state.artwork.editor.is_some()
        || state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.collection_save.visible
        || crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        || authority(state).as_ref()
            != state.domains.ui.state.channels.personal.authority.as_ref()
    {
        return None;
    }
    let personal::model::Route::WatchRecord(media) =
        state.domains.ui.state.channels.personal.presentation.route
    else {
        return None;
    };
    state
        .windows
        .get(WindowKind::Main)
        .map(|window| (window, media))
}

pub(crate) fn keyboard_subscription(
    state: &State,
) -> Subscription<DomainMessage> {
    let Some((owner, media)) = watch_record_keyboard_owner(state) else {
        return Subscription::none();
    };
    let epoch = state.domains.ui.state.channels.epoch;
    // Reuse the existing desktop ignored-Escape selector: child overlays/IME
    // receive input first, and secondary windows never navigate this caller.
    iced::event::listen_with(
        crate::domains::ui::settings_ui::keyboard::ignored_escape_window,
    )
    .with((owner, media, epoch))
    .map(|((owner, media, epoch), window)| {
        if owner != window {
            DomainMessage::NoOp
        } else {
            DomainMessage::Ui(
                ChannelsMessage::Scoped(
                    epoch,
                    Box::new(ChannelsMessage::WatchRecordEscape {
                        window,
                        media,
                    }),
                )
                .into(),
            )
        }
    })
}

pub(crate) fn invalidate(state: &mut State) -> Task<DomainMessage> {
    if visible(state) {
        update(state, personal::Message::Refresh)
    } else {
        Task::none()
    }
}

pub(crate) fn restore(
    token: &personal::model::ReturnToken,
) -> Task<DomainMessage> {
    use personal::model::Route;
    let p = &token.presentation;
    let scroll = match p.route {
        Route::Board(id) => {
            Some((Id::from(format!("personal-board:{id}")), p.board_scroll))
        }
        Route::Sources(id) => Some((
            Id::from(format!("personal-sources:{id:?}")),
            p.sources_scroll,
        )),
        Route::Picker(id) => Some((
            Id::from(format!("personal-picker-list:{id:?}:{:?}", p.picker_tab)),
            match p.picker_tab {
                personal::model::PickerTab::Series => p.series_scroll,
                personal::model::PickerTab::Collections => p.collections_scroll,
            },
        )),
        _ => None,
    };
    let scroll = scroll.map_or_else(Task::none, |(id, y)| {
        scroll_to(id, AbsoluteOffset { x: 0.0, y })
    });
    let focus = p.focus.as_ref().map_or_else(Task::none, |key| {
        crate::common::input_focus::main(personal::focus_id(key))
    });
    Task::batch([scroll, focus])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };

    async fn fixture() -> State {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.interface_mode = crate::state::InterfaceMode::Desktop;
        state.is_authenticated = true;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user: user.clone(),
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        let now = chrono::Utc::now();
        state.content_access =
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ferrex_core::domain::content_access::ContentAccessSnapshot {
                    account_id: user.id,
                    server_id: Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        crate::connection::testing::bind(&mut state);
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
        state.domains.ui.state.view = ViewState::Channels;
        let _ = synchronize(&mut state);
        state
    }

    #[tokio::test]
    async fn channel_builder_opens_one_shot_lineup_and_previews_once_after_refresh()
     {
        use crate::domains::ui::channels::{GuideSupport, update as finite};
        use ferrex_core::{
            api::types::{channels::ChannelSource, collections::CollectionId},
            player_prelude::{Library, LibraryType},
        };
        use ferrex_model::LibraryLikeMut;
        let mut state = fixture().await;
        state.domains.library.state.libraries =
            vec![Library::new("Movies".into(), LibraryType::Movies, vec![])];
        let id = CollectionId(Uuid::new_v4());
        let lineup = personal::builder::Lineup {
            title: "Evening".into(),
            max_entries: 3,
            id,
            collection_title: "Picks".into(),
        };
        state.domains.ui.state.channels.personal.collection_lineups = true;
        drop(open_suggested_lineup(&mut state, lineup.clone()));
        let channels = &state.domains.ui.state.channels;
        assert!(channels.personal_finite);
        let draft = channels.draft.as_ref().unwrap();
        assert_eq!(draft.title, "Evening");
        assert_eq!(draft.policy.max_entries, 3);
        assert_eq!(
            draft.original_source,
            Some(ChannelSource::Collection { collection_id: id })
        );
        assert!(
            channels.preview_request.is_none()
                && channels.commands.pending.is_none()
        );
        let refresh = channels.refresh_request.unwrap();
        drop(finite(
            &mut state,
            ChannelsMessage::Loaded(
                refresh,
                Ok((
                    vec![],
                    Default::default(),
                    Uuid::new_v4(),
                    GuideSupport {
                        collections: true,
                        ..Default::default()
                    },
                )),
            ),
        ));
        let preview = state.domains.ui.state.channels.preview_request.unwrap();
        // Preview starts a new generation. A second handoff must preserve
        // that preview and the draft that owns it.
        let generation = state.domains.ui.state.channels.draft_generation;
        drop(open_suggested_lineup(&mut state, lineup));
        let channels = &state.domains.ui.state.channels;
        assert_eq!(channels.draft_generation, generation);
        assert_eq!(channels.preview_request, Some(preview));
        assert!(
            channels.save_attempt.is_none()
                && channels.commands.pending.is_none()
        );
    }

    #[tokio::test]
    async fn collection_starter_reuses_the_silent_picker_only_for_supported_lineups()
     {
        use crate::domains::ui::channels::{GuideSupport, update as finite};
        use ferrex_core::player_prelude::{Library, LibraryType};
        use ferrex_model::LibraryLikeMut;
        let mut state = fixture().await;
        let library =
            Library::new("Movies".into(), LibraryType::Movies, vec![]);
        state.domains.library.state.libraries = vec![library];
        let open =
            || personal::guide::send(personal::guide::Action::CollectionLineup);
        drop(update(&mut state, open()));
        assert!(state.domains.ui.state.channels.draft.is_none());

        state.domains.ui.state.channels.personal.collection_lineups = true;
        drop(update(&mut state, open()));
        let channels = &state.domains.ui.state.channels;
        assert!(channels.personal_finite);
        assert!(channels.lineup.collections.is_some());
        assert!(channels.draft.as_ref().unwrap().items.is_empty());
        assert!(
            channels.commands.pending.is_none()
                && channels.preview_request.is_none()
        );
        assert!(
            channels.personal.writes.is_empty()
                && channels.personal.playback_pending.is_none()
        );
        let token = channels.draft_generation;
        let refresh = channels.refresh_request.unwrap();

        // A repeated activation must not replace the editor. A refresh may
        // remove the capability while the picker read is outstanding.
        drop(update(&mut state, open()));
        assert_eq!(state.domains.ui.state.channels.draft_generation, token);
        drop(finite(
            &mut state,
            ChannelsMessage::Loaded(
                refresh,
                Ok((
                    vec![],
                    Default::default(),
                    Uuid::new_v4(),
                    GuideSupport::default(),
                )),
            ),
        ));
        let channels = &state.domains.ui.state.channels;
        assert!(
            !channels.collection_supported
                && !channels.personal.collection_lineups
        );
        assert!(channels.lineup.collections.is_none());
        assert!(
            channels
                .error
                .as_deref()
                .is_some_and(|message| message.contains("Collection"))
        );
        assert!(channels.draft.is_some() && channels.preview.is_none());
        assert!(
            channels.commands.pending.is_none()
                && channels.save_attempt.is_none()
        );
    }

    #[tokio::test]
    async fn guide_can_reload_after_a_missing_personal_handle_without_staying_busy()
     {
        use personal::model::ReadTarget;
        let mut state = fixture().await;
        for action in [personal::Message::Load, personal::Message::Refresh] {
            let s = &state.domains.ui.state.channels;
            assert!(s.personal.error.is_some());
            assert!(!s.personal.reads.in_flight(&ReadTarget::Directory));
            drop(update(&mut state, action));
        }
        let s = &state.domains.ui.state.channels;
        assert!(!s.personal.reads.in_flight(&ReadTarget::Directory));
        assert!(s.personal.writes.is_empty());
        assert!(s.personal.playback_pending.is_none());
    }

    #[tokio::test]
    async fn personal_watch_escape_restores_exact_caller_without_watch_or_playback_mutation()
     {
        use ferrex_model::{MediaID, MovieID};
        use personal::model::{
            Board, FocusKey, ForecastView, GlobalItem, ItemView,
            PlaybackStatus, Progress, Route, SourceOrder, TurnSize, TurnView,
        };

        let mut state = fixture().await;
        let channel = Uuid::new_v4();
        let media = MediaID::Movie(MovieID(Uuid::new_v4()));
        let owner = state.windows.get(WindowKind::Main).unwrap();
        let epoch = state.domains.ui.state.channels.epoch;
        let current = state.domains.ui.state.view.clone();
        crate::domains::ui::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Library, current],
        );
        let p = &mut state.domains.ui.state.channels.personal;
        p.boards.insert(
            channel,
            Board {
                channel_id: channel,
                definition_revision: 3,
                session_revision: 7,
                title: "Original channel".into(),
                sources: vec![],
                source_order: SourceOrder::Ordered,
                turn_size: TurnSize::OneItem,
                status: PlaybackStatus::Paused,
                has_started: true,
                replaying: false,
                current: Some(TurnView {
                    key: "committed-turn".into(),
                    source_id: Uuid::new_v4(),
                    source_title: "Original source".into(),
                    progress: Progress::Ordinary,
                    items: vec![ItemView {
                        media_id: media,
                        title: "Current movie".into(),
                        subtitle: None,
                        duration_ms: Some(120_000),
                        position_ms: 18_000,
                        occurrence_id: Some(Uuid::new_v4()),
                    }],
                    partial: false,
                }),
                item_index: 0,
                future: ForecastView::default(),
            },
        );
        p.global.observe(GlobalItem {
            media_id: media,
            canonical_key: "v1:tmdb:movie:71".into(),
            watched: false,
            completion_count: 0,
            revision: 4,
        });
        let _ = personal::update(p, personal::Message::Open(channel));
        p.presentation.board_scroll = 147.5;
        let _ = personal::update(p, personal::Message::Watch(media));
        assert_eq!(watch_record_keyboard_owner(&state), Some((owner, media)));

        // An overlay can open after the subscription queued Escape. Recheck
        // ownership at reduction so closing its child never also pops Watch.
        let queued_escape_stays_in_watch = |state: &mut State| {
            assert_eq!(watch_record_keyboard_owner(state), None);
            drop(super::super::update(
                state,
                ChannelsMessage::Scoped(
                    epoch,
                    Box::new(ChannelsMessage::WatchRecordEscape {
                        window: owner,
                        media,
                    }),
                ),
            ));
            assert_eq!(
                state.domains.ui.state.channels.personal.presentation.route,
                Route::WatchRecord(media)
            );
        };
        use crate::domains::search::SearchPresentation;
        state.domains.search.state.presentation = SearchPresentation::Overlay;
        queued_escape_stays_in_watch(&mut state);
        state.domains.search.state.presentation = SearchPresentation::Hidden;
        state.domains.ui.state.collection_save.visible = true;
        queued_escape_stays_in_watch(&mut state);
        state.domains.ui.state.collection_save.visible = false;

        use crate::common::messages::ContentTaskAuthority;
        use crate::domains::ui::{
            collections::state::{BrowseSaveDraft, BrowseSavePhase},
            tabs::{TabId, TabState},
        };
        let authority = ContentTaskAuthority::capture(&state).unwrap();
        state.domains.auth.state.user_permissions =
            Some(ferrex_core::domain::users::rbac::UserPermissions {
                user_id: authority.account_id,
                ..Default::default()
            });
        let origin =
            crate::domains::ui::collection_save::capture_origin(&state, None)
                .unwrap();
        let TabState::Collections(tab) =
            state.tab_manager.get_or_create_tab(TabId::Collections)
        else {
            unreachable!()
        };
        tab.browse_save = Some(BrowseSaveDraft {
            visible: true,
            authority,
            origin,
            generation: Uuid::new_v4(),
            input: ferrex_player_api::collection_authoring::BrowseCollectionInput::Expression {
                query: ferrex_player_api::collection_authoring::CollectionBrowseQuery {
                    filters: Default::default(),
                    search: None,
                    expression: None,
                    sort: Default::default(),
                },
            },
            title: String::new(),
            error: None,
            phase: BrowseSavePhase::Loading,
            result_checked: false,
            checking_result: false,
        });
        queued_escape_stays_in_watch(&mut state);
        let TabState::Collections(tab) =
            state.tab_manager.get_or_create_tab(TabId::Collections)
        else {
            unreachable!()
        };
        tab.browse_save.as_mut().unwrap().visible = false;

        // A queued key from a different window, old authority epoch, or old
        // target must not pop the newly active presentation's caller.
        for (event_epoch, window, target) in [
            (epoch, iced::window::Id::unique(), media),
            (Uuid::new_v4(), owner, media),
            (epoch, owner, MediaID::Movie(MovieID(Uuid::new_v4()))),
        ] {
            drop(super::super::update(
                &mut state,
                ChannelsMessage::Scoped(
                    event_epoch,
                    Box::new(ChannelsMessage::WatchRecordEscape {
                        window,
                        media: target,
                    }),
                ),
            ));
            assert_eq!(
                state.domains.ui.state.channels.personal.presentation.route,
                Route::WatchRecord(media)
            );
        }
        drop(super::super::update(
            &mut state,
            ChannelsMessage::Scoped(
                epoch,
                Box::new(ChannelsMessage::WatchRecordEscape {
                    window: owner,
                    media,
                }),
            ),
        ));
        let p = &state.domains.ui.state.channels.personal;
        assert_eq!(p.presentation.route, Route::Board(channel));
        assert_eq!(p.presentation.focus, Some(FocusKey::Watch(media)));
        assert_eq!(p.presentation.board_scroll, 147.5);
        assert!(p.writes.is_empty() && p.playback_pending.is_none());
        let watched = p.global.get(&media).unwrap();
        assert!(!watched.watched);
        assert_eq!((watched.completion_count, watched.revision), (0, 4));
        let board = &p.boards[&channel];
        assert_eq!((board.definition_revision, board.session_revision), (3, 7));
        let current = board.current.as_ref().unwrap();
        assert_eq!(current.key, "committed-turn");
        assert_eq!(current.items[0].position_ms, 18_000);
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert!(
            state.domains.ui.state.navigation.depth() == 2
                && matches!(
                    crate::domains::ui::shell_ui::navigation::below_view(
                        &state
                    ),
                    Some(ViewState::Library)
                )
        );
        assert!(state.domains.ui.state.channels.commands.pending.is_none());
        assert_eq!(watch_record_keyboard_owner(&state), None);
    }

    #[tokio::test]
    async fn personal_root_replacement_and_policy_revision_revoke_old_return_and_callbacks()
     {
        let mut state = fixture().await;
        // Reuse this authority fixture for the real canonical OpenFollowing
        // effect and personal_parent Back owner. Membership is an acknowledged
        // fixture row; no HTTP/read/write/native task is polled in this case.
        use crate::domains::ui::views::tenfoot::detail::tests::resting_on;
        use ferrex_core::player_prelude::SeriesID;
        use ferrex_presentation::couch_detail::{CouchFocus, CouchRow};
        let series = SeriesID(Uuid::new_v4());
        // Follow waits behind `⋯`, the bar's last control.
        let more = CouchFocus {
            row: CouchRow::Bar,
            index: 3,
        };
        let channel = Uuid::new_v4();
        let canonical = ferrex_model::channels::CanonicalSeriesKey {
            provider: ferrex_model::channels::CanonicalProvider::Tmdb,
            series_id: 42,
        };
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.view =
            ViewState::SeriesDetail { series_id: series };
        let current = state.domains.ui.state.view.clone();
        crate::domains::ui::shell_ui::navigation::stack(
            &mut state,
            &[ViewState::Library, current],
        );
        state.domains.ui.state.tenfoot_detail = resting_on(more);
        state.domains.ui.state.tenfoot_detail.scroll_y = 237.0;
        let scroll =
            state.domains.ui.state.tenfoot_detail.scrollable_id.clone();
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .following
            .bind_alias(series, canonical);
        assert!(state.domains.ui.state.channels.personal.following.replace(
            vec![personal::model::FollowMembership {
                canonical_series_key: canonical,
                channel_id: channel,
                source_id: Uuid::new_v4(),
            }]
        ));
        crate::common::input_focus::synchronize(&mut state);
        let old_input = state.focus.input_generation();
        drop(update(&mut state, personal::Message::OpenFollowing(series)));
        assert!(matches!(state.domains.ui.state.view, ViewState::Channels));
        assert_eq!(
            state.domains.ui.state.channels.personal.presentation.route,
            personal::model::Route::Board(channel)
        );
        assert!(state.domains.ui.state.channels.personal_parent.is_some());
        // Destroy the old widget/presentation model as the actual channel view
        // does. The return owner, not its previous tree, restores the caller.
        state.domains.ui.state.tenfoot_detail = Default::default();
        crate::common::input_focus::synchronize(&mut state);
        drop(update(&mut state, personal::Message::Back));
        assert!(
            matches!(state.domains.ui.state.view, ViewState::SeriesDetail { series_id, .. } if series_id == series)
        );
        assert_eq!(state.domains.ui.state.navigation.depth(), 2);
        assert!(matches!(
            crate::domains::ui::shell_ui::navigation::below_view(&state),
            Some(ViewState::Library)
        ));
        assert_eq!(state.domains.ui.state.tenfoot_detail.focus(), Some(more));
        assert_eq!(state.domains.ui.state.tenfoot_detail.scrollable_id, scroll);
        assert_eq!(state.domains.ui.state.tenfoot_detail.scroll_y, 237.0);
        assert!(
            state.focus.input_generation() > old_input,
            "the return binds a fresh current caller scope"
        );
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .personal
                .following
                .get(series)
                .unwrap()
                .channel_id,
            channel,
            "navigation restores presentation, never overwrites current membership/runtime"
        );

        drop(update(&mut state, personal::Message::OpenFollowing(series)));
        assert!(state.domains.ui.state.channels.personal_parent.is_some());
        ferrex_player_api::testing::stubs::api::edit_receipt(
            state.content_access.as_mut().unwrap(),
            |a| a.policy_revision += 1,
        );
        crate::connection::testing::bind(&mut state);
        drop(update(&mut state, personal::Message::Back));
        assert!(
            matches!(state.domains.ui.state.view, ViewState::Channels),
            "a changed current authority refuses the saved Detail caller"
        );
        assert!(state.domains.ui.state.channels.personal_parent.is_none());

        let old = state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation_return()
            .unwrap();
        ferrex_player_api::testing::stubs::api::edit_receipt(
            state.content_access.as_mut().unwrap(),
            |a| a.policy_revision += 1,
        );
        crate::connection::testing::bind(&mut state);
        let _ = synchronize(&mut state);
        assert!(
            !state
                .domains
                .ui
                .state
                .channels
                .personal
                .restore_presentation(&old)
        );
        assert_ne!(
            state.domains.ui.state.channels.personal.authority,
            Some(old.authority.clone())
        );
        let _ = update(&mut state, personal::Message::Bind(old.authority));
        assert_eq!(
            state.domains.ui.state.channels.personal.authority,
            authority(&state)
        );
        let returned = state
            .domains
            .ui
            .state
            .channels
            .personal
            .presentation_return()
            .unwrap();
        state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        crate::connection::testing::bind(&mut state);
        let _ = synchronize(&mut state);
        assert!(
            !state
                .domains
                .ui
                .state
                .channels
                .personal
                .restore_presentation(&returned)
        );
    }

    #[tokio::test]
    async fn personal_root_hide_revokes_scene_without_discarding_draft_or_refocusing_edits()
     {
        let mut state = fixture().await;
        let draft = personal::model::Draft::new();
        state.domains.ui.state.channels.personal.presentation.route =
            personal::model::Route::Sources(draft.id);
        state.domains.ui.state.channels.personal.draft = Some(draft);
        crate::common::input_focus::synchronize(&mut state);
        let focus = state.focus.input_generation();
        let scene = state.domains.ui.state.channels.personal.scene;
        let _ = update(
            &mut state,
            personal::Message::NameChanged("Edited channel".into()),
        );
        crate::common::input_focus::synchronize(&mut state);
        assert_eq!(state.focus.input_generation(), focus);
        assert_eq!(state.domains.ui.state.channels.personal.scene, scene);
        state.domains.ui.state.view = ViewState::Player;
        let _ = synchronize(&mut state);
        assert!(!state.domains.ui.state.channels.personal.visible);
        assert_ne!(state.domains.ui.state.channels.personal.scene, scene);
        assert_eq!(
            state
                .domains
                .ui
                .state
                .channels
                .personal
                .draft
                .as_ref()
                .unwrap()
                .title,
            "Edited channel"
        );
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.domains.ui.state.view = ViewState::Channels;
        let _ = synchronize(&mut state);
        // Couch uses the same personal controller; returning to its channel
        // route reactivates the retained draft after the Player scene revoked it.
        let personal = &state.domains.ui.state.channels.personal;
        assert!(personal.visible);
        assert!(matches!(
            personal.presentation.route,
            personal::model::Route::Sources(_)
        ));
        assert_eq!(personal.draft.as_ref().unwrap().title, "Edited channel");
    }

    #[tokio::test]
    async fn personal_root_finite_delivery_epoch_preserves_its_selected_definition_and_draft()
     {
        let mut state = fixture().await;
        let id = Uuid::new_v4();
        let channels = &mut state.domains.ui.state.channels;
        channels.personal_finite = true;
        channels.selected = Some(id);
        channels.picker_query = "Retained finite edit".into();
        channels.epoch = Uuid::new_v4();
        let _ = synchronize(&mut state);
        let channels = &state.domains.ui.state.channels;
        assert!(channels.personal_finite);
        assert_eq!(channels.selected, Some(id));
        assert_eq!(channels.picker_query, "Retained finite edit");
        assert!(!channels.personal.visible);
    }
}
