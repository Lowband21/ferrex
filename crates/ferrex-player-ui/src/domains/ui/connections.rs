//! Opt-in exploration over server-verified local titles and credit evidence.
//! Short request breadcrumbs survive a trip to Details. No result is kept
//! across a change of access, account, server or originating navigation frame.
use super::{messages::UiMessage, shell_ui::UiShellMessage, types::ViewState};
use crate::{
    common::{
        focus::{SpatialAction, SpatialDirection},
        input_focus::{self, RevealMeasurement},
        messages::{ContentTaskAuthority, DomainMessage, DomainUpdateResult},
    },
    state::State,
};
use ferrex_core::api::types::connections::*;
use ferrex_model::{LibraryId, MediaID, SeriesID};
use ferrex_player_api::{
    content_access::now,
    media_references::{
        ReferenceHydrationRequest, ReferenceHydrationResponse, same_authority,
    },
};
use ferrex_presentation::navigation::CallerToken;
use iced::{Task, widget::Id};
use page::{Command, Page};
use rkyv::util::AlignedVec;
use uuid::Uuid;

mod page;
mod view;
pub use view::compose;
#[cfg(test)]
mod tests;

const FIELD: &str = "connections-picker";
const SCROLL: &str = "connections-results";
const MAX_STEPS: usize = 48;
const MAX_RETURNS: usize = 6;
const KEYS: [&str; 40] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O",
    "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "0", "1", "2", "3",
    "4", "5", "6", "7", "8", "9", "Space", "Erase", "Clear", "Go",
];

pub struct Detail {
    request: ReferenceHydrationRequest,
    response: ReferenceHydrationResponse,
    series: Option<(SeriesID, AlignedVec)>,
    link: ConnectionLink,
}

impl std::fmt::Debug for Detail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Selected connection")
    }
}

#[derive(Clone)]
pub enum Message {
    Start,
    Back,
    Press(Uuid, usize),
    Move(SpatialDirection),
    Activate,
    Type(Uuid, String),
    Submit(Uuid),
    Key(Uuid, usize),
    Loaded(Uuid, Option<Box<ConnectionResponse>>, bool),
    Details(Uuid, Option<std::sync::Arc<Detail>>),
    Reveal(Uuid, usize, RevealMeasurement),
}
impl std::fmt::Debug for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connections")
    }
}
impl From<Message> for UiMessage {
    fn from(value: Message) -> Self {
        Self::Connections(value)
    }
}
fn message(value: Message) -> DomainMessage {
    DomainMessage::Ui(value.into())
}
fn result(task: Task<DomainMessage>) -> DomainUpdateResult {
    DomainUpdateResult::task(task)
}
fn idle() -> DomainUpdateResult {
    result(Task::none())
}

#[derive(Default)]
pub struct Connections {
    panel: Option<Panel>,
    returns: Vec<Trail>,
}
impl std::fmt::Debug for Connections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connections")
            .field("active", &self.active())
            .finish()
    }
}
impl Connections {
    pub fn active(&self) -> bool {
        self.panel.is_some()
    }
}
struct Trail {
    authority: ContentTaskAuthority,
    caller: CallerToken,
    origin: ConnectionNode,
    depth: u32,
    history: Vec<(ConnectionRequest, usize)>,
    request: ConnectionRequest,
    focus: usize,
}
impl Trail {
    fn current(&self, state: &State) -> bool {
        let a = &self.authority;
        a.is_current(state)
            && a.server_url == state.server_url
            && a.snapshot
                .as_ref()
                .zip(state.content_access.as_ref())
                .is_some_and(|(old, new)| {
                    same_authority(old, new)
                        && new.account_id == a.account_id
                        && new.is_current(now())
                })
    }
    fn advance(&mut self, new: ConnectionRequest) {
        if self.request != new {
            if self.history.len() >= MAX_STEPS {
                self.history.remove(0);
            }
            self.history
                .push((std::mem::replace(&mut self.request, new), self.focus));
            self.focus = 2;
        }
    }
    fn back(&mut self) -> bool {
        let Some((prior, focus)) = self.history.pop() else {
            return false;
        };
        self.request = prior;
        self.focus = focus;
        true
    }
}
fn authority(state: &State) -> Option<ConnectionAuthority> {
    let grant = state.content_access.as_ref()?;
    Some(ConnectionAuthority {
        account_id: grant.account_id,
        server_id: grant.server_id,
        policy_revision: grant.policy_revision,
        corpus_revision: grant.corpus_revision,
    })
}

struct Panel {
    trail: Trail,
    nonce: Uuid,
    page: Page,
    loading: bool,
    query: String,
    key: Option<usize>,
}
impl Panel {
    fn new(trail: Trail) -> Self {
        Self {
            trail,
            nonce: Uuid::new_v4(),
            page: Page::empty(),
            loading: false,
            query: String::new(),
            key: None,
        }
    }
    fn action(&self, nonce: Uuid, index: usize) -> Option<Command> {
        if nonce != self.nonce
            || self.key.is_some()
            || (self.loading && index >= 2)
        {
            return None;
        }
        self.page.choices.get(index).map(|(_, c)| c.clone())
    }
    fn read(
        &mut self,
        state: &State,
        change: Option<InterestUpdate>,
    ) -> Task<DomainMessage> {
        self.nonce = Uuid::new_v4();
        let nonce = self.nonce;
        self.key = None;
        self.query = self.trail.request.text.clone();
        if !self.trail.current(state) {
            self.loading = false;
            self.page =
                Page::failed("Reconnect to verify access to your library.");
            return Task::none();
        }
        self.loading = true;
        self.page = Page::empty();
        let saving = change.is_some();
        let mut request = self.trail.request.clone();
        request.expected = authority(state);
        let read = state.api_service.media_connections(request, change);
        Task::perform(read, move |response| {
            message(Message::Loaded(nonce, response.ok().map(Box::new), saving))
        })
    }
    fn reveal(&self, state: &State) -> Task<DomainMessage> {
        let focus = self.trail.focus;
        let nonce = self.nonce;
        if focus < 2 {
            return Task::none();
        }
        input_focus::measure_reveal(state, control_id(focus), Id::from(SCROLL))
            .map(move |m| message(Message::Reveal(nonce, focus, m)))
    }
    fn load_title(
        &mut self,
        state: &State,
        link: ConnectionLink,
    ) -> Task<DomainMessage> {
        let library = LibraryId(link.library_id);
        let Some(authority) = state
            .content_access
            .clone()
            .filter(|a| a.permitted_library_ids.contains(&library))
        else {
            self.page = Page::failed("Refresh to check access to this title.");
            self.trail.focus = 2;
            return Task::none();
        };
        self.nonce = Uuid::new_v4();
        let nonce = self.nonce;
        self.loading = true;
        let request = ReferenceHydrationRequest {
            request_id: nonce,
            authority,
            media_ids: vec![link.media_id],
        };
        let api = state.api_service.clone();
        let read = api.hydrate_media_references(request.clone());
        Task::perform(
            async move {
                let response = read.await.ok()?;
                request.validate_response(&response).ok()?;
                use ferrex_model::Media;
                let item = response.items.first()?;
                if item.library_id != Some(library) {
                    return None;
                }
                let series = match item.media.as_ref()? {
                    Media::Movie(_) => None,
                    Media::Series(m) => Some(m.id),
                    Media::Episode(m)
                        if Some(m.series_id.0) == link.series_id
                            && Some(m.season_id.0) == link.season_id =>
                    {
                        Some(m.series_id)
                    }
                    _ => return None,
                };
                let series = if let Some(id) = series {
                    let bytes =
                        api.fetch_series_bundle(library, id).await.ok()?;
                    super::home_rows::actions::validate_bundle_owner(
                        library, id, &bytes,
                    )
                    .ok()?;
                    if let MediaID::Episode(episode) = link.media_id {
                        let bundle=rkyv::access::<
                        rkyv::Archived<ferrex_core::player_prelude::SeriesBundleResponse>,
                        rkyv::rancor::Error,
                    >(&bytes).ok()?;
                        if !bundle.episodes.iter().any(|e| {
                            e.id.to_uuid() == episode.0
                                && Some(e.season_id.to_uuid()) == link.season_id
                        }) {
                            return None;
                        }
                    }
                    Some((id, bytes))
                } else {
                    None
                };
                Some(std::sync::Arc::new(Detail {
                    request,
                    response,
                    series,
                    link,
                }))
            },
            move |data| message(Message::Details(nonce, data)),
        )
    }
}

fn control_id(index: usize) -> Id {
    Id::from(format!("connections-control-{index}"))
}

pub(crate) fn source(state: &State) -> Option<ConnectionNode> {
    let media = match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id } => MediaID::Movie(movie_id),
        ViewState::SeriesDetail { series_id }
        | ViewState::SeasonDetail { series_id, .. } => {
            MediaID::Series(series_id)
        }
        ViewState::EpisodeDetail { episode_id } => MediaID::Episode(episode_id),
        ViewState::CollectionDetail { collection_id } => {
            return Some(ConnectionNode::Collection(collection_id.0));
        }
        _ => return None,
    };
    Some(ConnectionNode::Work(media))
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let current = &state.domains.ui.state.connections;
    if !current.active() && current.returns.is_empty() {
        return Task::none();
    }
    let mut c = std::mem::take(&mut state.domains.ui.state.connections);
    let navigation = &state.domains.ui.state.navigation;
    let caller = navigation.caller();
    let depth = navigation.depth();
    let origin = source(state);
    if c.panel.as_ref().is_some_and(|p| {
        !p.trail.current(state)
            || p.trail.caller != caller
            || Some(p.trail.origin) != origin
    }) {
        c.panel = None;
    }
    c.returns.retain(|t| {
        t.current(state)
            && (t.depth < depth
                || (t.depth == depth
                    && t.caller == caller
                    && Some(t.origin) == origin))
    });
    let mut task = Task::none();
    // Back reveals the existing parent frame with the *same* caller token.
    // Only a transition to a deeper child adds a suspended trail below.
    if c.panel.is_none()
        && c.returns
            .last()
            .is_some_and(|t| t.depth == depth && t.caller == caller)
        && let Some(trail) = c.returns.pop()
    {
        let mut panel = Panel::new(trail);
        task = panel.read(state, None);
        c.panel = Some(panel);
    }
    state.domains.ui.state.connections = c;
    task
}

fn prepare_details(
    state: &mut State,
    detail: &Detail,
) -> Option<UiShellMessage> {
    use ferrex_model::Media;
    detail.request.validate_response(&detail.response).ok()?;
    let item = detail.response.items.first()?;
    let library = item.library_id?;
    if library.0 != detail.link.library_id
        || item.media_id != detail.link.media_id
    {
        return None;
    }
    let media = item.media.as_ref()?;
    let route = match media {
        Media::Movie(m) => UiShellMessage::ViewMovieDetails(m.id),
        Media::Series(m) => UiShellMessage::ViewTvShow(m.id),
        Media::Episode(m)
            if Some(m.series_id.0) == detail.link.series_id
                && Some(m.season_id.0) == detail.link.season_id =>
        {
            UiShellMessage::ViewEpisode(m.id)
        }
        _ => return None,
    };
    let accessor = &state.domains.library.state.repo_accessor;
    if let Some((series, bytes)) = &detail.series {
        let installed = accessor
            .install_series_bundle(library, *series, bytes.clone())
            .ok()?;
        let ui = &mut state.domains.ui.state;
        ui.series_yoke_cache.remove(&installed.series_id);
        for id in installed.season_ids {
            ui.season_yoke_cache.remove(&id);
        }
        for id in installed.episode_ids {
            ui.episode_yoke_cache.remove(&id);
        }
    } else if let MediaID::Movie(id) = item.media_id {
        accessor.upsert(media.clone(), &library).ok()?;
        state.domains.ui.state.movie_yoke_cache.remove(&id.0);
    } else {
        return None;
    }
    Some(route)
}

fn close_panel(state: &mut State) -> DomainUpdateResult {
    if state.interface_mode.is_tenfoot() {
        state.domains.ui.state.tenfoot_shell.header_focus =
            Some(super::shell_ui::tenfoot::HeaderTarget::Connections);
    }
    idle()
}

pub fn update(state: &mut State, event: Message) -> DomainUpdateResult {
    if matches!(event, Message::Start) {
        let (Some(origin), Some(authority)) =
            (source(state), ContentTaskAuthority::capture(state))
        else {
            return idle();
        };
        let nav = &state.domains.ui.state.navigation;
        let mut panel = Panel::new(Trail {
            authority,
            caller: nav.caller(),
            origin,
            depth: nav.depth(),
            history: vec![],
            request: ConnectionRequest::new(origin),
            focus: 2,
        });
        let task = panel.read(state, None);
        state.domains.ui.state.connections.panel = Some(panel);
        return result(task);
    }
    let Some(mut p) = state.domains.ui.state.connections.panel.take() else {
        return idle();
    };
    if !p.trail.current(state)
        || p.trail.caller != state.domains.ui.state.navigation.caller()
        || Some(p.trail.origin) != source(state)
    {
        return idle();
    }
    let mut task = Task::none();
    let mut command = None;
    match event {
        Message::Start => {}
        Message::Back => {
            if p.key.take().is_none() {
                command = Some(Command::Back)
            }
        }
        Message::Press(n, i) => {
            command = p.action(n, i);
            if command.is_some() && i >= 2 {
                p.trail.focus = i;
            }
        }
        Message::Activate => {
            if let Some(i) = p.key {
                command = press_key(&mut p, i)
            } else {
                command = p.action(p.nonce, p.trail.focus);
            }
        }
        Message::Key(n, i) if p.nonce == n && p.key.is_some() => {
            command = press_key(&mut p, i)
        }
        Message::Move(direction) => {
            if let Some(i) = p.key {
                p.key = Some(next_key(i, direction));
            } else {
                let last = if p.loading {
                    1
                } else {
                    p.page.choices.len() - 1
                };
                let forward = matches!(
                    direction,
                    SpatialDirection::Down | SpatialDirection::Right
                );
                p.trail.focus = if forward {
                    p.trail.focus.saturating_add(1).min(last)
                } else {
                    p.trail.focus.saturating_sub(1).min(last)
                };
                task = p.reveal(state);
            }
        }
        Message::Type(n, text)
            if p.nonce == n && p.page.hint.is_some() && !p.loading =>
        {
            p.query = text.chars().take(96).collect();
            p.trail.focus = p
                .page
                .choices
                .iter()
                .position(|(_, c)| matches!(c, Command::Search))
                .unwrap_or(2);
        }
        Message::Submit(n)
            if p.nonce == n && !p.loading && p.page.hint.is_some() =>
        {
            command = Some(Command::Search)
        }
        Message::Loaded(n, response, saving) if p.nonce == n && p.loading => {
            p.loading = false;
            let expected = authority(state);
            p.page = if let Some(data) = response.filter(|r| {
                Some(&r.authority) == expected.as_ref()
                    && r.groups.iter().all(|g| {
                        g.interest
                            .as_ref()
                            .is_none_or(|change| change.expected == r.authority)
                            && g.items
                                .iter()
                                .filter_map(|i| i.open.as_ref())
                                .all(|link| {
                                    state.content_access.as_ref().is_some_and(
                                        |a| {
                                            a.permitted_library_ids.contains(
                                                &LibraryId(link.library_id),
                                            )
                                        },
                                    )
                                })
                    })
            }) {
                Page::new(*data, state.interface_mode.is_tenfoot())
            } else if saving {
                Page::failed(
                    "The change couldn’t be confirmed. Refresh to see whether the reason is followed.",
                )
            } else {
                Page::failed(
                    "Check your connection and access, then refresh. This feature needs a server with Connections.",
                )
            };
            p.trail.focus = if p.page.choices.len() == 2 {
                0
            } else {
                p.trail.focus.clamp(2, p.page.choices.len() - 1)
            };
            if p.trail.focus > 2 {
                task = p.reveal(state);
            } else if p.page.hint.is_some()
                && !state.interface_mode.is_tenfoot()
            {
                task = iced::widget::operation::focus(Id::new(FIELD));
            }
        }
        Message::Reveal(n, i, m)
            if p.nonce == n && p.trail.focus == i && !p.loading =>
        {
            task = m.apply(state, Id::from(SCROLL))
        }
        Message::Details(n, data) if p.nonce == n && p.loading => {
            p.loading = false;
            if let Some(route) =
                data.as_ref().and_then(|d| prepare_details(state, d))
            {
                let opened = super::shell_ui::update_shell_ui(state, route);
                if state.domains.ui.state.navigation.depth() > p.trail.depth
                    && state.domains.ui.state.navigation.caller().frame
                        != p.trail.caller.frame
                {
                    let returns =
                        &mut state.domains.ui.state.connections.returns;
                    if returns.len() >= MAX_RETURNS {
                        returns.remove(0);
                    }
                    returns.push(p.trail);
                    return opened;
                }
                if source(state) != Some(p.trail.origin) {
                    return opened;
                }
            }
            p.page.notice=Some("This title couldn’t be opened. Check access and try another result.".into());
        }
        _ => {}
    }
    match command {
        Some(Command::Close) => return close_panel(state),
        Some(Command::Back) => {
            if !p.trail.back() {
                return close_panel(state);
            }
            task = p.read(state, None);
        }
        Some(Command::Refresh) => task = p.read(state, None),
        Some(Command::Keyboard) => p.key = Some(0),
        Some(Command::Search) => {
            let mut request = p.trail.request.clone();
            request.text = p.query.trim().to_owned();
            request.page = 0;
            p.trail.advance(request);
            task = p.read(state, None);
        }
        Some(Command::Read(request)) => {
            p.trail.advance(request);
            task = p.read(state, None);
        }
        Some(Command::Change(change)) => task = p.read(state, Some(change)),
        Some(Command::Open(link)) => task = p.load_title(state, link),
        None => {}
    }
    state.domains.ui.state.connections.panel = Some(p);
    result(task)
}

fn next_key(index: usize, direction: SpatialDirection) -> usize {
    match direction {
        SpatialDirection::Left => index - index % 10 + (index % 10 + 9) % 10,
        SpatialDirection::Right => index - index % 10 + (index + 1) % 10,
        SpatialDirection::Up => (index + 30) % KEYS.len(),
        SpatialDirection::Down => (index + 10) % KEYS.len(),
    }
}
fn press_key(panel: &mut Panel, index: usize) -> Option<Command> {
    let key = *KEYS.get(index)?;
    panel.key = Some(index);
    match key {
        "Go" => {
            panel.key = None;
            return Some(Command::Search);
        }
        "Clear" => panel.query.clear(),
        "Erase" => {
            panel.query.pop();
        }
        _ if panel.query.chars().count() < 96 => {
            panel.query.push_str(if key == "Space" { " " } else { key })
        }
        _ => {}
    }
    None
}
pub(crate) fn spatial_input(
    state: &mut State,
    action: SpatialAction,
) -> Option<DomainUpdateResult> {
    if !state.domains.ui.state.connections.active() {
        return None;
    }
    let event = match action {
        SpatialAction::Back => Message::Back,
        SpatialAction::Activate => Message::Activate,
        SpatialAction::Move(d) => Message::Move(d),
        _ => return Some(idle()),
    };
    Some(update(state, event))
}
