//! One bounded, non-executable Home channel projection. API and operation
//! authority stay with the existing channel owners; no media-window identity.
#[cfg(test)]
mod tests;
use super::super::presentation::{
    ChannelAction, ChannelCard, ChannelKey, ChannelKind,
};
use crate::domains::ui::{
    channels::authoring::personal, library_ui::LibraryUiMessage,
    messages::UiMessage, shell_ui, types::ViewState, windows::WindowKind,
};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
use ferrex_core::api::types::channels::{
    ChannelDocument, ChannelSessionDocument, NegotiatedChannelModeResponse,
};
use ferrex_player_api::channels::{
    HomeChannelSummariesRequestV1, HomeChannelSummariesV1,
    HomeChannelSummaryV1, PersonalChannelApi,
};
use iced::Task;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Loading,
    Ready,
    Unsupported,
    Unavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardStatus {
    Idle,
    Loading,
    Ready,
    Unavailable,
}
#[derive(Debug, Clone)]
struct Owner {
    authority: ContentTaskAuthority,
    auth: usize,
    endpoint: Uuid,
}
impl Owner {
    fn capture(state: &State) -> Option<Self> {
        let authority = ContentTaskAuthority::capture(state)
            .filter(|a| a.snapshot.is_some() && a.is_current(state))?;
        state.domains.auth.state.is_authenticated.then(|| Self {
            authority,
            auth: std::sync::Arc::as_ptr(&state.domains.auth.state.auth_service)
                as *const () as usize,
            endpoint: state.endpoint.generation,
        })
    }
    fn current(&self, state: &State) -> bool {
        self.authority.is_current(state)
            && state.domains.auth.state.is_authenticated
            && self.endpoint == state.endpoint.generation
            && self.auth
                == std::sync::Arc::as_ptr(
                    &state.domains.auth.state.auth_service,
                ) as *const () as usize
    }
}
#[derive(Debug, Clone)]
pub struct Token {
    owner: Owner,
    visit: Uuid,
    generation: u64,
    scene: (iced::window::Id, crate::state::InterfaceMode),
}
impl Token {
    fn current(&self, state: &State) -> bool {
        eligible(state)
            && self.owner.current(state)
            && state.windows.get(WindowKind::Main) == Some(self.scene.0)
            && state.interface_mode == self.scene.1
            && data(state).visit == self.visit
            && data(state).generation == self.generation
    }
}
#[derive(Debug, Clone)]
pub struct Read {
    token: Token,
    request_id: Uuid,
    keys: Vec<ChannelKey>,
    visible_set: Uuid,
}
#[derive(Debug, Clone)]
pub struct Demand {
    token: Token,
    keys: Vec<ChannelKey>,
}
#[derive(Debug, Clone)]
pub struct Action {
    token: Token,
    key: ChannelKey,
    intent: personal::home::HomeChannelIntent,
    projection: Uuid,
    window: iced::window::Id,
    input: u64,
    player_attempt: u64,
}
impl Action {
    fn current(&self, state: &State) -> bool {
        self.token.current(state)
            && state.windows.get(WindowKind::Main) == Some(self.window)
            && state.windows.focused == Some(self.window)
            && state.focus.input_generation() == self.input
            && state.domains.player.state.playback_attempt
                == self.player_attempt
            && data(state).published == Some(self.projection)
            && card(state, self.key).is_some()
    }
}
#[derive(Debug, Clone)]
pub enum Message {
    Directory(Read, Result<Option<Vec<ChannelKey>>, ()>),
    Summaries(Read, Result<Option<HomeChannelSummariesV1>, ()>),
    Demand(Demand),
    Action(Action),
    Prepared {
        action: Action,
        request_id: Uuid,
        result: Result<Prepared, ()>,
    },
    Retry(Token),
}
#[derive(Debug, Clone)]
pub struct Prepared {
    mode: NegotiatedChannelModeResponse,
    session: ChannelSessionDocument,
    definition: ChannelDocument,
    device: Uuid,
    limits: personal::model::Limits,
}
#[derive(Debug, Default)]
pub struct StateData {
    owner: Option<Owner>,
    pub visit: Uuid,
    generation: u64,
    active: bool,
    scene: Option<(iced::window::Id, crate::state::InterfaceMode)>,
    pub status: Status,
    directory_ready: bool,
    entries: Vec<ChannelKey>,
    requested: Vec<ChannelKey>,
    completed: HashSet<ChannelKey>,
    cards: HashMap<ChannelKey, HomeChannelSummaryV1>,
    directory: Option<Read>,
    summaries: Option<Read>,
    operation: Option<Uuid>,
    published: Option<Uuid>,
    submitted: Option<Uuid>,
    return_to: Option<HomeReturn>,
    pub error: Option<&'static str>,
}
fn data(state: &State) -> &StateData {
    &state.domains.ui.state.home_rows.channel_rows
}
fn data_mut(state: &mut State) -> &mut StateData {
    &mut state.domains.ui.state.home_rows.channel_rows
}
pub fn eligible(state: &State) -> bool {
    super::active(state)
        && state.is_authenticated
        && state.domains.auth.state.is_authenticated
        && !state.endpoint.retiring
        && state.windows.get(WindowKind::Main).is_some()
        && !state.domains.search.state.presentation.is_open()
        && !state.domains.ui.state.collection_save.visible
        && !crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        && !shell_ui::tenfoot::editor_active(state)
        && !crate::domains::ui::views::tenfoot::access::server_editing(state)
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && state.domains.ui.state.poster_menu_open.is_none()
        && state
            .domains
            .ui
            .state
            .library_maintenance_confirmation
            .is_none()
        && state.windows.player_overlay_state()
            == crate::domains::ui::windows::PlayerOverlayWindowState::Closed
}
fn token(state: &State) -> Option<Token> {
    let d = data(state);
    let owner = d.owner.as_ref()?.clone();
    let scene = (state.windows.get(WindowKind::Main)?, state.interface_mode);
    (eligible(state) && owner.current(state) && d.scene == Some(scene))
        .then_some(Token {
            owner,
            visit: d.visit,
            generation: d.generation,
            scene,
        })
}
/// Candidate identities only. The directory provides no Home row selection or
/// ordering authority. Callers must use the canonical Home selection contract.
pub fn entries(state: &State) -> &[ChannelKey] {
    if token(state).is_some() {
        &data(state).entries
    } else {
        &[]
    }
}
pub fn card(state: &State, key: ChannelKey) -> Option<ChannelCard<'_>> {
    token(state)?;
    let d = data(state);
    if d.status != Status::Ready || !d.requested.contains(&key) {
        return None;
    }
    let c = d.cards.get(&key)?;
    Some(ChannelCard {
        key,
        title: &c.title,
        current: c.current.as_ref(),
        next: (!c.preview_stale)
            .then_some(c.next_preview.as_ref())
            .flatten(),
        future_empty: c.future_empty,
        source_count: c.source_count,
        preview_stale: c.preview_stale,
        server_state: c.server_state,
    })
}
pub fn card_status(state: &State, key: ChannelKey) -> Option<CardStatus> {
    token(state)?;
    if key.channel_id.is_nil() {
        return None;
    }
    let d = data(state);
    Some(
        if matches!(d.status, Status::Unsupported | Status::Unavailable) {
            CardStatus::Unavailable
        } else if !d.directory_ready || d.directory.is_some() {
            CardStatus::Loading
        } else if !d.entries.contains(&key) {
            CardStatus::Unavailable
        } else if !d.requested.contains(&key) {
            CardStatus::Idle
        } else if d.cards.contains_key(&key) {
            CardStatus::Ready
        } else if !d.completed.contains(&key) {
            CardStatus::Loading
        } else {
            CardStatus::Unavailable
        },
    )
}
/// The selected Home row's renderer reports only intersecting visible slots.
/// Directory order, overscan and an arbitrary first-N subset are not demand.
pub fn demand(
    state: &State,
    visible: impl IntoIterator<Item = ChannelKey>,
) -> Option<UiMessage> {
    let token = token(state)?;
    let d = data(state);
    let mut seen = HashSet::new();
    let keys = visible
        .into_iter()
        .filter(|k| d.entries.contains(k) && seen.insert(k.channel_id))
        .collect();
    Some(message(Message::Demand(Demand { token, keys })))
}
pub fn action(
    state: &State,
    key: ChannelKey,
    action: ChannelAction,
) -> Option<UiMessage> {
    card(state, key)?;
    if action == ChannelAction::PlayOrResume
        && (data(state).operation.is_some()
            || data(state).submitted == data(state).published
            || unresolved(state))
    {
        return None;
    }
    let summary = data(state).cards.get(&key)?;
    let intent = match action {
        ChannelAction::Open => personal::home::HomeChannelIntent::body(summary),
        ChannelAction::PlayOrResume => {
            personal::home::HomeChannelIntent::play(summary)
        }
    };
    Some(message(Message::Action(Action {
        token: token(state)?,
        key,
        intent,
        projection: data(state).published?,
        window: state.windows.get(WindowKind::Main)?,
        input: state.focus.input_generation(),
        player_attempt: state.domains.player.state.playback_attempt,
    })))
}
pub fn retry(state: &State) -> Option<UiMessage> {
    Some(message(Message::Retry(token(state)?)))
}
pub fn status(state: &State) -> Option<Status> {
    token(state).map(|_| data(state).status)
}
pub fn error(state: &State) -> Option<&'static str> {
    token(state).and(data(state).error)
}
pub fn message(m: Message) -> UiMessage {
    LibraryUiMessage::HomeRows(super::Message::Channels(m)).into()
}
fn root(m: Message) -> DomainMessage {
    DomainMessage::Ui(message(m))
}
pub fn start_visit(state: &mut State) {
    *data_mut(state) = StateData {
        visit: Uuid::new_v4(),
        ..Default::default()
    };
}
fn suspend(d: &mut StateData) {
    if d.active {
        d.generation = d.generation.wrapping_add(1);
    }
    d.active = false;
    d.scene = None;
    d.directory = None;
    d.summaries = None;
    d.operation = None;
    d.published = None;
    d.submitted = None;
    d.directory_ready = false;
    d.cards.clear();
    d.completed.clear();
    d.requested.clear();
    d.status = Status::Loading;
}
pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let Some(owner) = Owner::capture(state) else {
        *data_mut(state) = Default::default();
        return Task::none();
    };
    if data(state)
        .owner
        .as_ref()
        .is_some_and(|old| !old.current(state))
    {
        *data_mut(state) = Default::default();
    }
    if data(state)
        .return_to
        .as_ref()
        .is_some_and(|saved| !saved.retained(state))
    {
        data_mut(state).return_to = None;
    }
    if !eligible(state) {
        suspend(data_mut(state));
        return Task::none();
    }
    let scene = (
        state.windows.get(WindowKind::Main).unwrap(),
        state.interface_mode,
    );
    if data(state).scene != Some(scene) {
        suspend(data_mut(state));
    }
    let d = data_mut(state);
    d.owner = Some(owner);
    d.active = true;
    d.scene = Some(scene);
    if d.visit.is_nil() {
        d.visit = Uuid::new_v4();
    }
    if !d.directory_ready
        && d.directory.is_none()
        && d.status == Status::Loading
    {
        return read_directory(state);
    }
    Task::none()
}
fn read_directory(state: &mut State) -> Task<DomainMessage> {
    let Some(token) = token(state) else {
        return Task::none();
    };
    let api = match state.api_service.personal_channel_api() {
        Ok(api) => api,
        Err(_) => {
            data_mut(state).status = Status::Unavailable;
            return Task::none();
        }
    };
    let read = Read {
        token,
        request_id: Uuid::new_v4(),
        keys: vec![],
        visible_set: Uuid::nil(),
    };
    data_mut(state).directory = Some(read.clone());
    Task::perform(async move { directory(api).await }, move |result| {
        root(Message::Directory(read.clone(), result))
    })
}
async fn directory(
    api: PersonalChannelApi,
) -> Result<Option<Vec<ChannelKey>>, ()> {
    let caps = api.capabilities().await.map_err(|_| ())?;
    let primary = caps
        .personal_channels
        .as_ref()
        .and_then(personal::commands::limits);
    let Some(primary) = primary else {
        return Ok(None);
    };
    let standard = api.standard_desktop_capabilities().await.map_err(|_| ())?;
    let mut available = personal::PersonalState::default();
    available.limits = Some(primary);
    available.standard = standard;
    if !personal::standard::home_summaries_available(&available) {
        return Ok(None);
    }
    let mut seen = HashSet::new();
    let mut keys = vec![];
    for document in api.list().await.map_err(|_| ())? {
        let (id, kind, archived) = match document {
            ChannelDocument::Finite(d) => {
                (d.id, ChannelKind::Finite, d.archived)
            }
            ChannelDocument::Personal(d) => {
                (d.id, ChannelKind::Personal, d.archived)
            }
        };
        if id.is_nil() || !seen.insert(id) {
            return Err(());
        }
        if !archived {
            keys.push(ChannelKey {
                channel_id: id,
                kind,
            });
        }
    }
    api.check_current().map_err(|_| ())?;
    Ok(Some(keys))
}
fn read_summaries(
    state: &mut State,
    keys: Vec<ChannelKey>,
) -> Task<DomainMessage> {
    let Some(token) = token(state) else {
        return Task::none();
    };
    let Some(visible_set) = data(state).published else {
        return Task::none();
    };
    let request = HomeChannelSummariesRequestV1 {
        version: 1,
        channel_ids: keys.iter().map(|k| k.channel_id).collect(),
    };
    if request.validate().is_err() {
        return Task::none();
    }
    let api = match state.api_service.personal_channel_api() {
        Ok(api) => api,
        Err(_) => {
            data_mut(state).status = Status::Unavailable;
            return Task::none();
        }
    };
    let read = Read {
        token,
        request_id: Uuid::new_v4(),
        keys,
        visible_set,
    };
    let d = data_mut(state);
    d.summaries = Some(read.clone());
    Task::perform(
        async move { api.home_channel_summaries(&request).await.map_err(|_| ()) },
        move |result| root(Message::Summaries(read.clone(), result)),
    )
}
pub fn update(state: &mut State, message: Message) -> Task<DomainMessage> {
    match message {
        Message::Directory(read, result) => {
            if !read.token.current(state)
                || data(state).directory.as_ref().map(|r| r.request_id)
                    != Some(read.request_id)
            {
                return Task::none();
            }
            let d = data_mut(state);
            d.directory = None;
            d.directory_ready = true;
            match result {
                Ok(Some(keys)) => {
                    d.entries = keys;
                    d.status = Status::Ready;
                }
                Ok(None) => {
                    d.entries.clear();
                    d.status = Status::Unsupported;
                }
                Err(()) => {
                    d.entries.clear();
                    d.status = Status::Unavailable;
                }
            }
        }
        Message::Demand(demand) => {
            if !demand.token.current(state)
                || !data(state).directory_ready
                || matches!(
                    data(state).status,
                    Status::Unsupported | Status::Unavailable
                )
            {
                return Task::none();
            }
            if demand.keys.iter().any(|k| !data(state).entries.contains(k)) {
                return Task::none();
            }
            if data(state).requested == demand.keys {
                return Task::none();
            }
            data_mut(state).requested = demand.keys.clone();
            data_mut(state).cards.clear();
            data_mut(state).completed.clear();
            data_mut(state).summaries = None;
            data_mut(state).published = Some(Uuid::new_v4());
            if !demand.keys.is_empty() {
                return read_summaries(
                    state,
                    demand.keys.into_iter().take(20).collect(),
                );
            }
        }
        Message::Summaries(read, result) => {
            if !read.token.current(state)
                || data(state).summaries.as_ref().map(|r| r.request_id)
                    != Some(read.request_id)
                || data(state).published != Some(read.visible_set)
                || read.keys.iter().any(|k| !data(state).requested.contains(k))
            {
                return Task::none();
            }
            let d = data_mut(state);
            d.summaries = None;
            match result {
                Ok(Some(response)) => {
                    let request = HomeChannelSummariesRequestV1 {
                        version: 1,
                        channel_ids: read
                            .keys
                            .iter()
                            .map(|k| k.channel_id)
                            .collect(),
                    };
                    if response.validate_response(&request).is_err()
                        || response.cards.iter().any(|c| {
                            !read.keys.contains(&ChannelKey::from_summary(c))
                        })
                    {
                        d.status = Status::Unavailable;
                        d.cards.clear();
                        d.completed.clear();
                        d.published = None;
                        return Task::none();
                    }
                    d.cards.extend(
                        response
                            .cards
                            .into_iter()
                            .map(|c| (ChannelKey::from_summary(&c), c)),
                    );
                    d.completed.extend(read.keys);
                    d.status = Status::Ready;
                    let next = d
                        .requested
                        .iter()
                        .filter(|k| !d.completed.contains(k))
                        .take(20)
                        .copied()
                        .collect::<Vec<_>>();
                    if !next.is_empty() {
                        return read_summaries(state, next);
                    }
                }
                result => {
                    d.status = if result.is_ok() {
                        Status::Unsupported
                    } else {
                        Status::Unavailable
                    };
                    d.cards.clear();
                    d.completed.clear();
                    d.published = None;
                }
            }
        }
        Message::Retry(t) => {
            if !t.current(state)
                || data(state).directory.is_some()
                || data(state).summaries.is_some()
            {
                return Task::none();
            }
            let d = data_mut(state);
            d.status = Status::Loading;
            d.directory_ready = false;
            d.cards.clear();
            d.completed.clear();
            d.entries.clear();
            d.requested.clear();
            d.generation = d.generation.wrapping_add(1);
            d.published = None;
            d.submitted = None;
            d.operation = None;
            return read_directory(state);
        }
        Message::Action(action) => return activate(state, action),
        Message::Prepared {
            action,
            request_id,
            result,
        } => return prepared(state, action, request_id, result),
    }
    Task::none()
}

fn unresolved(state: &State) -> bool {
    !crate::domains::ui::channels::personal_playback::home_action_available(
        state,
    )
}
fn activate(state: &mut State, action: Action) -> Task<DomainMessage> {
    if !action.current(state) {
        return Task::none();
    }
    if matches!(
        action.intent,
        personal::home::HomeChannelIntent::Open { .. }
    ) {
        return open(state, action);
    }
    if data(state).operation.is_some()
        || data(state).submitted == Some(action.projection)
        || unresolved(state)
    {
        data_mut(state).error = Some("Channel operation pending");
        return Task::none();
    }
    let api = match state.api_service.personal_channel_api() {
        Ok(api) => api,
        Err(_) => {
            data_mut(state).error = Some("Playback unavailable");
            return Task::none();
        }
    };
    let auth = state.domains.auth.state.auth_service.clone();
    let request_id = Uuid::new_v4();
    data_mut(state).operation = Some(request_id);
    data_mut(state).error = None;
    let id = action.key.channel_id;
    Task::perform(
        async move {
            let (mode, definition, caps, device) = futures::join!(
                api.mode(),
                api.definition(id),
                api.capabilities(),
                auth.current_device_id()
            );
            let mode = mode.map_err(|_| ())?;
            let mut matching = mode.sessions.iter().filter(|s| match s {
                ChannelSessionDocument::Finite(s) => s.channel_id == id,
                ChannelSessionDocument::Personal(s) => s.channel_id == id,
            });
            let session = matching.next().cloned().ok_or(())?;
            if matching.next().is_some() {
                return Err(());
            }
            let caps = caps.map_err(|_| ())?;
            let limits = caps
                .personal_channels
                .as_ref()
                .and_then(personal::commands::limits)
                .ok_or(())?;
            let prepared = Prepared {
                mode,
                session,
                definition: definition.map_err(|_| ())?,
                device: device.map_err(|_| ())?,
                limits,
            };
            api.check_current().map_err(|_| ())?;
            Ok(prepared)
        },
        move |result| {
            root(Message::Prepared {
                action: action.clone(),
                request_id,
                result,
            })
        },
    )
}
fn prepared(
    state: &mut State,
    action: Action,
    request_id: Uuid,
    result: Result<Prepared, ()>,
) -> Task<DomainMessage> {
    if data(state).operation != Some(request_id) {
        return Task::none();
    }
    data_mut(state).operation = None;
    if !action.current(state) || unresolved(state) {
        return Task::none();
    }
    let Ok(prepared) = result else {
        data_mut(state).error = Some("Channel state unavailable");
        return Task::none();
    };
    if !prepared.matches(action.key)
        || prepared.mode.mode.revision
            < state.domains.ui.state.channels.mode.mode.revision
    {
        data_mut(state).error = Some("Channel changed");
        return Task::none();
    }
    // The renderer records its existing semantic caller before dispatch. No
    // renderer slot or selected Home row is inferred from this read adapter.
    let bound = crate::domains::ui::channels::personal_root::synchronize(state);
    data_mut(state).submitted = Some(action.projection);
    match (prepared.definition, prepared.session) {
        (
            ChannelDocument::Personal(_),
            ChannelSessionDocument::Personal(session),
        ) => {
            state.domains.ui.state.channels.personal.limits =
                Some(prepared.limits);
            Task::batch([bound, crate::domains::ui::channels::personal_playback::home_play_or_resume(state, prepared.mode, session, prepared.device)])
        }
        (
            ChannelDocument::Finite(definition),
            ChannelSessionDocument::Finite(session),
        ) => Task::batch([
            bound,
            crate::domains::ui::channels::home_play_or_resume(
                state,
                prepared.mode,
                definition,
                session,
                prepared.device,
            ),
        ]),
        _ => Task::none(),
    }
}
impl Prepared {
    fn matches(&self, key: ChannelKey) -> bool {
        if self.device.is_nil() {
            return false;
        }
        match (&self.definition, &self.session, key.kind) {
            (
                ChannelDocument::Finite(d),
                ChannelSessionDocument::Finite(s),
                ChannelKind::Finite,
            ) => {
                d.id == key.channel_id
                    && s.channel_id == key.channel_id
                    && !d.archived
                    && !s.id.is_nil()
                    && s.lineup.definition_revision <= d.revision
            }
            (
                ChannelDocument::Personal(d),
                ChannelSessionDocument::Personal(s),
                ChannelKind::Personal,
            ) => {
                d.id == key.channel_id
                    && s.channel_id == key.channel_id
                    && !d.archived
                    && !s.id.is_nil()
                    && s.definition_revision <= d.revision
            }
            _ => false,
        }
    }
}

#[derive(Debug)]
struct HomeReturn {
    owner: Owner,
    visit: Uuid,
    key: ChannelKey,
    window: iced::window::Id,
    channel_epoch: Uuid,
    navigation: shell_ui::return_point::NavigationReturnPoint,
    home: crate::domains::ui::views::tenfoot::home::TenFootHomeState,
    focus: Option<crate::domains::ui::tabs::HomeFocusState>,
    carousel: crate::domains::ui::views::virtual_carousel::CarouselFocus,
}
impl HomeReturn {
    fn capture(state: &State, action: &Action) -> Self {
        use crate::domains::ui::tabs::{TabId, TabState};
        Self {
            owner: action.token.owner.clone(),
            visit: action.token.visit,
            key: action.key,
            window: action.window,
            channel_epoch: state.domains.ui.state.channels.epoch,
            navigation: shell_ui::return_point::NavigationReturnPoint::capture(
                &state.domains.ui.state,
                &state.tab_manager,
            ),
            home: state.domains.ui.state.tenfoot_home.clone(),
            focus: match state.tab_manager.get_tab(TabId::Home) {
                Some(TabState::Home(h)) => Some(h.focus.clone()),
                _ => None,
            },
            carousel: state.domains.ui.state.carousel_focus.clone(),
        }
    }
    fn retained(&self, state: &State) -> bool {
        if !self.owner.current(state)
            || state.windows.get(WindowKind::Main) != Some(self.window)
            || self.visit != data(state).visit
            || self.channel_epoch != state.domains.ui.state.channels.epoch
        {
            return false;
        }
        if matches!(
            state.domains.ui.state.view,
            ViewState::Player
                | ViewState::LoadingVideo { .. }
                | ViewState::VideoError { .. }
        ) {
            return state.domains.ui.state.playback_origin.is_some();
        }
        if !matches!(state.domains.ui.state.view, ViewState::Channels) {
            return false;
        }
        let channels = &state.domains.ui.state.channels;
        match self.key.kind {
            ChannelKind::Finite => {
                channels.personal_finite
                    && channels.selected == Some(self.key.channel_id)
            }
            ChannelKind::Personal => {
                !channels.personal_finite
                    && match channels.personal.presentation.route {
                        personal::model::Route::Board(id) => {
                            id == self.key.channel_id
                        }
                        personal::model::Route::Sources(id)
                        | personal::model::Route::Picker(id)
                        | personal::model::Route::SourceSettings(id, _)
                        | personal::model::Route::TurnSettings(id) => {
                            channels.personal.draft.as_ref().is_some_and(|d| {
                                d.id == id
                                    && d.editing.map(|v| v.0)
                                        == Some(self.key.channel_id)
                            })
                        }
                        _ => false,
                    }
            }
        }
    }
    fn board(&self, state: &State) -> bool {
        if !self.retained(state)
            || !matches!(state.domains.ui.state.view, ViewState::Channels)
        {
            return false;
        }
        let c = &state.domains.ui.state.channels;
        match self.key.kind {
            ChannelKind::Finite => c.draft.is_none() && c.upcoming.is_none(),
            ChannelKind::Personal => {
                matches!(c.personal.presentation.route, personal::model::Route::Board(id) if id == self.key.channel_id)
            }
        }
    }
}
fn open(state: &mut State, action: Action) -> Task<DomainMessage> {
    if action.key.kind == ChannelKind::Finite {
        let c = &state.domains.ui.state.channels;
        if c.busy
            || c.commands.pending.is_some()
            || c.save_attempt.is_some()
            || c.archive_request.is_some()
            || c.preview_request.is_some()
        {
            data_mut(state).error = Some("Channel operation pending");
            return Task::none();
        }
    }
    let mut saved = HomeReturn::capture(state, &action);
    let navigate = shell_ui::update_shell_ui(
        state,
        shell_ui::UiShellMessage::SelectDestination(
            shell_ui::Destination::Channels,
        ),
    )
    .task;
    let open = match action.key.kind {
        ChannelKind::Personal => {
            crate::domains::ui::channels::update(
                state,
                crate::domains::ui::channels::ChannelsMessage::Personal(
                    personal::Message::Open(action.key.channel_id),
                ),
            )
            .task
        }
        ChannelKind::Finite => {
            state.domains.ui.state.channels.personal_finite = true;
            let select = crate::domains::ui::channels::update(
                state,
                crate::domains::ui::channels::ChannelsMessage::Select(
                    action.key.channel_id,
                ),
            )
            .task;
            let refresh = crate::domains::ui::channels::update(
                state,
                crate::domains::ui::channels::ChannelsMessage::Refresh,
            )
            .task;
            Task::batch([select, refresh])
        }
    };
    saved.channel_epoch = state.domains.ui.state.channels.epoch;
    data_mut(state).return_to = Some(saved);
    Task::batch([navigate, open])
}
/// Both native Back and the visible board Back use this one guarded caller.
/// Modal/editor Back remains with its current owner.
pub fn before_navigation(
    state: &mut State,
    message: &UiMessage,
) -> Option<DomainUpdateResult> {
    use crate::domains::ui::channels::ChannelsMessage;
    if matches!(
        message,
        UiMessage::Shell(shell_ui::UiShellMessage::SelectDestination(_))
            | UiMessage::Channels(ChannelsMessage::Select(_))
            | UiMessage::Channels(ChannelsMessage::Personal(
                personal::Message::Open(_)
            ))
    ) {
        data_mut(state).return_to = None;
        return None;
    }
    if state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.collection_save.visible
        || crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        || state.domains.ui.state.tenfoot_shell.confirm_sign_out
        || shell_ui::tenfoot::editor_active(state)
        || crate::domains::ui::views::tenfoot::access::server_editing(state)
        || state.domains.ui.state.poster_menu_open.is_some()
    {
        return None;
    }
    let saved = data(state).return_to.as_ref()?;
    let back = match message {
        UiMessage::Shell(shell_ui::UiShellMessage::NavigateBack) => true,
        UiMessage::Channels(ChannelsMessage::Personal(
            personal::Message::Back,
        )) => saved.key.kind == ChannelKind::Personal,
        UiMessage::Channels(ChannelsMessage::PersonalDirectory) => {
            saved.key.kind == ChannelKind::Finite
        }
        _ => false,
    };
    if !back || !saved.board(state) {
        return None;
    }
    let saved = data_mut(state).return_to.take()?;
    if saved.key.kind == ChannelKind::Personal {
        // Pop the existing Board presentation parent. Its Directory read/focus
        // effects are superseded by leaving Channels immediately below; no
        // runtime or pending operation is replaced by the outer Home return.
        drop(personal::update(
            &mut state.domains.ui.state.channels.personal,
            personal::Message::Back,
        ));
    }
    saved
        .navigation
        .restore(&mut state.domains.ui.state, &mut state.tab_manager);
    state.domains.ui.state.tenfoot_home = saved.home;
    state.domains.ui.state.carousel_focus = saved.carousel;
    let scroll = if state.interface_mode.is_tenfoot() {
        Some((
            state.domains.ui.state.tenfoot_home.scrollable_id.clone(),
            state.domains.ui.state.tenfoot_home.scroll_y,
        ))
    } else {
        saved
            .focus
            .as_ref()
            .map(|f| (f.scrollable_id.clone(), f.scroll_y))
    };
    if let Some(focus) = saved.focus {
        if let Some(crate::domains::ui::tabs::TabState::Home(home)) = state
            .tab_manager
            .get_tab_mut(crate::domains::ui::tabs::TabId::Home)
        {
            home.focus = focus;
        }
    }
    let scroll = scroll.map_or_else(Task::none, |(id, y)| {
        iced::widget::operation::scroll_to(
            id,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
        )
    });
    Some(DomainUpdateResult::task(Task::batch([
        scroll,
        crate::domains::ui::channels::personal_root::synchronize(state),
        reconcile(state),
    ])))
}
