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
    domains::library::series::{self, SeriesBundle},
    state::State,
};
use ferrex_core::api::types::connections::*;
use ferrex_model::{LibraryId, MediaID};
use ferrex_player_api::{
    content_access::now,
    media_references::{
        ReferenceHydrationRequest, ReferenceHydrationResponse, same_authority,
    },
};
use ferrex_presentation::navigation::CallerToken;
use iced::{Task, widget::Id};
use page::{Command, Navigation, Page};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub mod credits;
mod grid;
mod page;
mod profile;
mod view;
pub use view::compose;
pub(crate) use view::detail_art;
#[cfg(test)]
mod tests;

const FIELD: &str = "connections-picker";
const SCROLL: &str = "connections-results";
const INDEX_SCROLL: &str = "connections-index";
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
    series: Option<SeriesBundle>,
    link: ConnectionLink,
}

impl std::fmt::Debug for Detail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Selected connection")
    }
}

#[derive(Clone)]
pub struct PosterEntry {
    caller: CallerToken,
    id: MediaID,
    cover: Option<Uuid>,
    backdrop: Option<Uuid>,
    authority: Option<ContentTaskAuthority>,
}

impl std::fmt::Debug for PosterEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connections from poster")
    }
}

#[derive(Clone)]
pub enum Message {
    Start,
    FromPoster(Box<PosterEntry>),
    Credit(credits::Event),
    DismissProfile(Uuid),
    GridScroll(Uuid, f32, bool),
    FromCollection(CallerToken, Uuid),
    Back,
    Tab(bool),
    Frame(Uuid, Instant),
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
    credits: credits::Shelf,
}
impl std::fmt::Debug for Connections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connections")
            .field("active", &self.active())
            .finish()
    }
}
impl Connections {
    pub(crate) fn alert(
        &self,
        state: &State,
    ) -> Option<super::feedback_ui::alerts::Alert> {
        let p = self
            .panel
            .as_ref()
            .filter(|p| p.on_current_screen(state) && !p.loading)?;
        let alert = super::feedback_ui::alerts::Alert::new(
            "Connections",
            p.page.notice.as_deref()?,
        )
        .about(p.nonce);
        Some(if p.page.hint.is_some() {
            alert.quietly()
        } else {
            alert
        })
    }

    pub fn active(&self) -> bool {
        self.panel.is_some()
    }
}

/// A title opened over a search returns to that search on the way to its
/// parent. Only name it while the exact parent visit can still restore it.
pub(crate) fn back_returns_here(state: &State) -> bool {
    let ui = &state.domains.ui.state;
    let nav = ui.navigation.view();
    ui.connections.returns.last().is_some_and(|trail| {
        trail.depth + 1 == nav.depth
            && nav.below.as_ref().is_some_and(|parent| {
                trail.caller.frame == parent.id
                    && trail.caller.visit == parent.visit
                    && trail.caller.epoch == nav.caller.epoch
            })
            && trail.current(state)
    })
}
fn current_authority(a: &ContentTaskAuthority, state: &State) -> bool {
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

struct Stop {
    request: ConnectionRequest,
    focus: usize,
    section: usize,
    cover: Option<Uuid>,
    backdrop: Option<Uuid>,
}

struct Trail {
    authority: ContentTaskAuthority,
    caller: CallerToken,
    origin: Option<ConnectionNode>,
    return_to_sidebar: bool,
    section: usize,
    depth: u32,
    history: Vec<Stop>,
    cover: Option<Uuid>,
    backdrop: Option<Uuid>,
    request: ConnectionRequest,
    focus: usize,
}
impl Trail {
    fn current(&self, state: &State) -> bool {
        current_authority(&self.authority, state)
    }
    fn advance(&mut self, new: ConnectionRequest, cover: Option<Uuid>) {
        if self.request != new {
            if self.history.len() >= MAX_STEPS {
                self.history.remove(0);
            }
            let prior = Stop {
                request: std::mem::replace(&mut self.request, new),
                focus: self.focus,
                section: self.section,
                cover: self.cover,
                backdrop: self.backdrop,
            };
            if self.request.source != prior.request.source {
                self.cover = cover;
                self.backdrop = None;
            }
            self.history.push(prior);
            self.section = 0;
            self.focus = 2;
        }
    }
    fn back(&mut self) -> bool {
        let Some(prior) = self.history.pop() else {
            return false;
        };
        self.section = prior.section;
        self.request = prior.request;
        self.focus = prior.focus;
        self.cover = prior.cover;
        self.backdrop = prior.backdrop;
        true
    }
}
/// A local cover may be available even when the server has only the
/// work identity. This lookup must never hydrate the rest of the page.
fn library_art(
    state: &State,
    node: ConnectionNode,
) -> Option<(Option<Uuid>, Option<Uuid>)> {
    use ferrex_core::player_prelude::{Media, MediaOps};
    let ConnectionNode::Work(id) = node else {
        return None;
    };
    let grant = state.content_access.as_ref()?;
    if let Some(card) =
        super::views::library_surface::card_summaries::lookup(state, id, None)
        && card.media_id == id
        && card.library_id.is_some_and(|library| {
            grant.permitted_library_ids.contains(&library)
        })
        && let Some(summary) = card.summary
        && (summary.poster_iid.is_some() || summary.backdrop_iid.is_some())
    {
        return Some((summary.poster_iid, summary.backdrop_iid));
    }
    let media = state.domains.ui.state.repo_accessor.get(&id).ok()?;
    if media.media_id() != id {
        return None;
    }
    let (library, cover, backdrop) = match media {
        Media::Movie(m) => (
            m.library_id,
            m.details.primary_poster_iid,
            m.details.primary_backdrop_iid,
        ),
        Media::Series(s) => (
            s.library_id,
            s.details.primary_poster_iid,
            s.details.primary_backdrop_iid,
        ),
        Media::Episode(e) => (e.library_id, e.details.primary_still_iid, None),
        Media::Season(_) => return None,
    };
    grant
        .permitted_library_ids
        .contains(&library)
        .then_some((cover, backdrop))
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

fn admitted(state: &State, r: &ConnectionResponse) -> bool {
    let expected = authority(state);
    Some(&r.authority) == expected.as_ref()
        && r.groups.iter().all(|g| {
            g.interest
                .as_ref()
                .is_none_or(|change| change.expected == r.authority)
                && g.items.iter().filter_map(|i| i.open.as_ref()).all(|link| {
                    state.content_access.as_ref().is_some_and(|a| {
                        a.permitted_library_ids
                            .contains(&LibraryId(link.library_id))
                    })
                })
        })
}

#[derive(Clone, Copy)]
enum Motion {
    Turn { control: usize, opening: bool },
    Travel { back: bool },
}

struct Panel {
    trail: Trail,
    nonce: Uuid,
    page: Page,
    loading: bool,
    query: String,
    key: Option<usize>,
    turned: Option<usize>,
    motion: Option<(Instant, Motion)>,
    about: Option<profile::About>,
    inline: Option<profile::Inline>,
    grid: Option<grid::Grid>,
    returning: bool,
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
            turned: None,
            motion: None,
            about: None,
            inline: None,
            grid: None,
            returning: false,
        }
    }
    fn on_current_screen(&self, state: &State) -> bool {
        self.trail.current(state)
            && self.trail.caller == state.domains.ui.state.navigation.caller()
            && self.trail.origin == source(state)
    }

    fn show_artwork(&self) -> bool {
        !self.loading && self.page.accepted
    }

    fn navigation(&self, state: &State) -> Navigation {
        if let Some(grid) = &self.grid
            && !self.loading
        {
            return Navigation::for_grid(
                grid.films.len(),
                view::grid_columns(state),
                grid.next.is_some(),
            );
        }
        Navigation::for_panel(self, view::wide(state, self))
    }
    /// The phone-width layout shows all chapters in one scroll. Remember
    /// the active one so a later resize or Back opens the matching pane.
    fn track_section(&mut self, state: &State) {
        let focus = self.trail.focus;
        if !view::wide(state, self)
            && let Some(section) = self.page.sections.iter().position(|g| {
                g.controls.contains(&focus)
                    || g.cards.iter().any(|card| {
                        card.turn == Some(focus)
                            || card.front.contains(&focus)
                            || card.reverse.contains(&focus)
                    })
            })
        {
            self.trail.section = section;
        }
    }

    fn action(
        &self,
        state: &State,
        nonce: Uuid,
        index: usize,
    ) -> Option<Command> {
        if nonce != self.nonce
            || self.key.is_some()
            || !self.navigation(state).contains(index)
        {
            return None;
        }
        self.page.choices.get(index).map(|(_, c)| c.clone())
    }
    fn frame(&mut self, state: &State, start: Instant) -> Task<DomainMessage> {
        if state.domains.settings.display.reduce_poster_motion
            || start.elapsed() >= Duration::from_millis(280)
        {
            self.motion = None;
            return Task::none();
        }
        let nonce = self.nonce;
        Task::perform(
            async { tokio::time::sleep(Duration::from_millis(16)).await },
            move |()| message(Message::Frame(nonce, start)),
        )
    }

    fn animate(
        &mut self,
        state: &State,
        motion: Motion,
    ) -> Task<DomainMessage> {
        let start = Instant::now();
        self.motion = Some((start, motion));
        self.frame(state, start)
    }

    fn turn(&mut self, state: &State, control: usize) -> Task<DomainMessage> {
        let opening = self.turned != Some(control);
        self.turned = opening.then_some(control);
        // The server actions immediately follow their turn control.
        self.trail.focus = if opening { control + 1 } else { control };
        let frame = self.animate(state, Motion::Turn { control, opening });
        Task::batch([frame, self.reveal(state)])
    }

    fn read(
        &mut self,
        state: &State,
        change: Option<InterestUpdate>,
    ) -> Task<DomainMessage> {
        self.nonce = Uuid::new_v4();
        let nonce = self.nonce;
        self.key = None;
        self.turned = None;
        self.motion = None;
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
    fn region(&self, state: &State, i: usize) -> Id {
        if view::wide(state, self) && self.navigation(state).index.contains(&i)
        {
            Id::from(INDEX_SCROLL)
        } else {
            Id::from(SCROLL)
        }
    }
    fn reveal(&self, state: &State) -> Task<DomainMessage> {
        let focus = self.trail.focus;
        let nonce = self.nonce;
        if focus < 2 {
            return Task::none();
        }
        input_focus::measure_reveal(
            state,
            control_id(focus),
            self.region(state, focus),
        )
        .map(move |m| message(Message::Reveal(nonce, focus, m)))
    }
    fn load_title(
        &mut self,
        state: &State,
        link: ConnectionLink,
    ) -> Task<DomainMessage> {
        self.turned = None;
        self.motion = None;
        self.nonce = Uuid::new_v4();
        if let Some(task) = hydrate(state, link, self.nonce) {
            if let Some(grid) = &mut self.grid {
                grid.interrupt();
                grid.pending = None;
                self.page.notice = None;
                if let Some((label, Command::More)) =
                    self.page.choices.last_mut()
                {
                    *label = "Load more".into();
                }
            }
            self.loading = true;
            task
        } else if self.grid.is_some() {
            self.page.notice =
                Some("Check access to this title and try again.".into());
            Task::none()
        } else {
            self.page = Page::failed("Refresh to check access to this title.");
            self.trail.focus = 2;
            Task::none()
        }
    }
}

/// A poster in Details and a title inside the explorer open identically.
fn hydrate(
    state: &State,
    link: ConnectionLink,
    nonce: Uuid,
) -> Option<Task<DomainMessage>> {
    let library = LibraryId(link.library_id);
    let authority = state
        .content_access
        .clone()
        .filter(|a| a.permitted_library_ids.contains(&library))?;
    let request = ReferenceHydrationRequest {
        request_id: nonce,
        authority,
        media_ids: vec![link.media_id],
    };
    let api = state.api_service.clone();
    let read = api.hydrate_media_references(request.clone());
    Some(Task::perform(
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
                let bundle = series::fetch(api, library, id).await.ok()?;
                if let MediaID::Episode(episode) = link.media_id
                    && !bundle.archived().episodes.iter().any(|e| {
                        e.id.to_uuid() == episode.0
                            && Some(e.season_id.to_uuid()) == link.season_id
                    })
                {
                    return None;
                }
                Some(bundle)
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
    ))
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
    let explorer = synchronize_panel(state);
    let row = credits::synchronize(state);
    Task::batch([explorer, row])
}

fn synchronize_panel(state: &mut State) -> Task<DomainMessage> {
    let current = &state.domains.ui.state.connections;
    if !current.active() && current.returns.is_empty() {
        return Task::none();
    }
    let mut c = std::mem::take(&mut state.domains.ui.state.connections);
    let navigation = &state.domains.ui.state.navigation;
    let caller = navigation.caller();
    let depth = navigation.depth();
    let origin = source(state);
    if c.panel
        .as_ref()
        .is_some_and(|p| !p.on_current_screen(state))
    {
        c.panel = None;
    }
    c.returns.retain(|t| {
        t.current(state)
            && (t.depth < depth
                || (t.depth == depth
                    && t.caller == caller
                    && t.origin == origin))
    });
    let mut task = Task::none();
    if let Some(panel) = &mut c.panel
        && !panel.loading
        && panel.about.is_none()
        && panel.key.is_none()
    {
        let nav = panel.navigation(state);
        if panel.turned.is_some_and(|id| !nav.contains(id)) {
            panel.turned = None;
        }
        if !nav.contains(panel.trail.focus) {
            panel.trail.focus = nav.first_card().unwrap_or_else(|| nav.first());
            task = panel.reveal(state);
        }
    }
    // Back reveals the existing parent frame with the *same* caller token.
    // Only a transition to a deeper child adds a suspended trail below.
    if c.panel.is_none()
        && c.returns
            .last()
            .is_some_and(|t| t.depth == depth && t.caller == caller)
        && let Some(trail) = c.returns.pop()
    {
        let mut panel = Panel::new(trail);
        panel.returning = true;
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
    if let Some(bundle) = &detail.series {
        series::install(state, bundle.clone()).ok()?;
    } else if let MediaID::Movie(id) = item.media_id {
        let accessor = &state.domains.library.state.repo_accessor;
        accessor.upsert(media.clone(), &library).ok()?;
        state.domains.ui.state.movie_yoke_cache.remove(&id.0);
    } else {
        return None;
    }
    Some(route)
}

pub(crate) fn poster(state: &State, id: MediaID) -> Message {
    poster_with_art(state, id, None, None)
}

pub(crate) fn poster_with_art(
    state: &State,
    id: MediaID,
    cover: Option<Uuid>,
    backdrop: Option<Uuid>,
) -> Message {
    Message::FromPoster(Box::new(PosterEntry {
        caller: state.domains.ui.state.navigation.caller(),
        id,
        cover: cover.filter(|id| !id.is_nil()),
        backdrop: backdrop.filter(|id| !id.is_nil()),
        authority: ContentTaskAuthority::capture(state),
    }))
}

fn close_panel(state: &mut State, panel: &Panel) -> DomainUpdateResult {
    if let Some(grid) = &panel.grid {
        return result(credits::reveal_all(state, grid.position));
    }
    if state.interface_mode.is_tenfoot() && panel.trail.return_to_sidebar {
        state.domains.ui.state.tenfoot_shell.header_focus =
            Some(super::shell_ui::tenfoot::HeaderTarget::Connections);
    }
    idle()
}

fn scroll_to_start(region: &'static str) -> Task<DomainMessage> {
    iced::widget::operation::scroll_to(
        Id::from(region),
        iced::widget::scrollable::AbsoluteOffset { x: 0., y: 0. },
    )
}

pub fn update(state: &mut State, event: Message) -> DomainUpdateResult {
    if credits::handles(state, &event) {
        return credits::update(state, event);
    }
    if matches!(
        event,
        Message::Start | Message::FromPoster(..) | Message::FromCollection(..)
    ) {
        if state.domains.ui.state.connections.active() {
            return idle();
        }
        let nav = &state.domains.ui.state.navigation;
        let origin = source(state);
        let return_to_sidebar = matches!(event, Message::Start)
            && matches!(origin, Some(ConnectionNode::Collection(_)));
        let (root, cover, backdrop, authority) = match event {
            Message::Start => {
                (origin, None, None, ContentTaskAuthority::capture(state))
            }
            Message::FromCollection(caller, id)
                if caller == nav.caller()
                    && origin == Some(ConnectionNode::Collection(id)) =>
            {
                (origin, None, None, ContentTaskAuthority::capture(state))
            }
            Message::FromPoster(entry)
                if entry.caller == nav.caller()
                    && !matches!(entry.id, MediaID::Season(_))
                    && (origin.is_some()
                        || matches!(
                            state.domains.ui.state.view,
                            ViewState::Library
                        )) =>
            {
                (
                    Some(ConnectionNode::Work(entry.id)),
                    entry.cover,
                    entry.backdrop,
                    entry.authority,
                )
            }
            _ => return idle(),
        };
        let (Some(root), Some(authority)) = (root, authority) else {
            return idle();
        };
        let mut panel = Panel::new(Trail {
            authority,
            caller: nav.caller(),
            origin,
            return_to_sidebar,
            section: 0,
            depth: nav.depth(),
            history: vec![],
            cover,
            backdrop,
            request: ConnectionRequest::new(root),
            focus: 2,
        });
        if !return_to_sidebar && !panel.trail.current(state) {
            return idle();
        }
        let task = panel.read(state, None);
        state.domains.ui.state.connections.panel = Some(panel);
        return result(task);
    }
    let Some(mut p) = state.domains.ui.state.connections.panel.take() else {
        return idle();
    };
    if !p.on_current_screen(state) {
        return idle();
    }
    if p.about.is_some() {
        let task = p.profile_event(state, event);
        if let Some(inline) = p.inline.as_ref() {
            if let Some(profile) = &p.page.profile {
                credits::update_summary(state, inline.ticket, profile);
            }
            if p.about.is_none() {
                return result(task);
            }
        }
        state.domains.ui.state.connections.panel = Some(p);
        return result(task);
    }
    let mut task = Task::none();
    let mut command = None;
    if let Some(grid) = &mut p.grid
        && matches!(event, Message::Tab(_) | Message::Move(_))
    {
        grid.interrupt();
    }
    match event {
        Message::Start
        | Message::FromPoster(..)
        | Message::FromCollection(..) => {}
        Message::Frame(n, start)
            if n == p.nonce && p.motion.is_some_and(|(t, _)| t == start) =>
        {
            task = p.frame(state, start);
        }
        Message::Tab(forward) if p.key.is_none() => {
            p.trail.focus = p.navigation(state).tab(p.trail.focus, forward);
            task = p.reveal(state);
        }
        Message::Back => {
            if p.key.take().is_none() {
                command = Some(Command::Back)
            }
        }
        Message::Press(n, i) => {
            command = p.action(state, n, i);
            if command.is_some() && i >= 2 {
                p.trail.focus = i;
            }
        }
        Message::Activate => {
            if let Some(i) = p.key {
                command = press_key(&mut p, i)
            } else {
                command = p.action(state, p.nonce, p.trail.focus);
            }
        }
        Message::Key(n, i) if p.nonce == n && p.key.is_some() => {
            command = press_key(&mut p, i)
        }
        Message::Move(direction) => {
            if let Some(i) = p.key {
                p.key = Some(next_key(i, direction));
            } else {
                p.trail.focus = p.navigation(state).step(
                    p.trail.focus,
                    direction,
                    view::wide(state, &p),
                );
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
        Message::GridScroll(n, y, near_end)
            if p.nonce == n && y.is_finite() && !p.loading =>
        {
            if let Some(grid) = &mut p.grid {
                grid.scroll_y = y.max(0.);
                if near_end {
                    task = p.more_credits(state, false);
                }
            }
        }
        Message::Loaded(n, response, false)
            if p.grid.as_ref().is_some_and(|g| g.pending == Some(n)) =>
        {
            task = p.receive_credits(state, response);
        }
        Message::Loaded(n, response, saving)
            if p.nonce == n && p.loading && p.grid.is_none() =>
        {
            p.loading = false;
            p.page = if let Some(data) = response.filter(|r| {
                admitted(state, r)
                    && profile::matches(&p.trail.request, r.profile.as_ref())
            }) {
                if (p.trail.cover.is_none() || p.trail.backdrop.is_none())
                    && let Some((cover, backdrop)) =
                        library_art(state, p.trail.request.source)
                {
                    p.trail.cover =
                        p.trail.cover.or(cover.filter(|iid| !iid.is_nil()));
                    p.trail.backdrop = p
                        .trail
                        .backdrop
                        .or(backdrop.filter(|iid| !iid.is_nil()));
                }
                if let Some(request) = view::backdrop_request(state, &p.trail)
                    && state.image_service.get(&request).is_none()
                {
                    state.image_service.request_image(request);
                }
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
            p.trail.section =
                p.trail.section.min(p.page.sections.len().saturating_sub(1));
            let nav = p.navigation(state);
            let back = std::mem::take(&mut p.returning);
            // Start a wide film page on the first match, using its cover when it turns.
            // A return, refresh after following, or search preserves its own focus.
            let fresh = !back && !saving && p.trail.focus == 2;
            if fresh
                && p.page.related()
                && view::wide(state, &p)
                && let Some(first) = nav.first_card()
                && matches!(
                    p.page.choices[first].1,
                    Command::Turn | Command::Open(_)
                )
            {
                p.trail.focus = first;
            } else if p.trail.focus < 2 || !nav.contains(p.trail.focus) {
                p.trail.focus = nav.first();
            }
            if p.trail.focus > 2 {
                task = p.reveal(state);
            } else if p.page.hint.is_some()
                && !state.interface_mode.is_tenfoot()
            {
                task = iced::widget::operation::focus(Id::new(FIELD));
            }
            // A fast response can reuse the previous picker’s scroll state
            // without an intervening loading frame. Show the new heading
            // before measuring the first control. Back keeps its place.
            if fresh && !p.trail.history.is_empty() {
                task = Task::batch([
                    scroll_to_start(SCROLL),
                    scroll_to_start(INDEX_SCROLL),
                ])
                .chain(task);
            }
            if !saving && !p.page.sections.is_empty() {
                task = Task::batch([
                    task,
                    p.animate(state, Motion::Travel { back }),
                ]);
            }
        }
        Message::Reveal(n, i, m)
            if p.nonce == n && p.trail.focus == i && !p.loading =>
        {
            if let Some(grid) = &mut p.grid
                && m.is_current(state)
            {
                grid.scroll_y = m.y;
            }
            task = m.apply(state, p.region(state, i))
        }
        Message::Details(n, data) if p.nonce == n && p.loading => {
            p.loading = false;
            if let Some(route) =
                data.as_ref().and_then(|d| prepare_details(state, d))
                && p.grid.as_ref().is_none_or(|grid| {
                    data.as_ref().is_some_and(|d| {
                        grid.remember(state, p.trail.focus, &d.link)
                    })
                })
            {
                let opened = super::shell_ui::update_shell_ui(state, route);
                if state.domains.ui.state.navigation.depth() > p.trail.depth
                    && state.domains.ui.state.navigation.caller().frame
                        != p.trail.caller.frame
                {
                    // The drawer re-admits its person and first page on
                    // Back. It also owns the expanded grid's return point.
                    if p.grid.is_some() {
                        return opened;
                    }
                    let returns =
                        &mut state.domains.ui.state.connections.returns;
                    if returns.len() >= MAX_RETURNS {
                        returns.remove(0);
                    }
                    returns.push(p.trail);
                    return opened;
                }
                if source(state) != p.trail.origin {
                    return opened;
                }
            }
            p.page.notice=Some("This title couldn’t be opened. Check access and try another result.".into());
            // The loading indicator replaced the scrolling view. Re-anchor a
            // failed open on the same credit even deep into a virtual grid.
            if p.grid.is_some() {
                task = p.reveal(state);
            }
        }
        _ => {}
    }
    p.track_section(state);
    match command {
        Some(Command::Close) => return close_panel(state, &p),
        Some(Command::Back) if p.turned.is_some() => {
            if let Some(turn) = p.turned {
                task = p.turn(state, turn);
            }
        }
        Some(Command::Back) => {
            if !p.trail.back() {
                return close_panel(state, &p);
            }
            p.returning = true;
            task = p.read(state, None);
        }
        Some(Command::Turn) => {
            let control = p.trail.focus;
            task = p.turn(state, control);
        }
        Some(Command::Section(section)) => {
            let back = section < p.trail.section;
            p.trail.section = section;
            p.turned = None;
            if let Some(first) = p.navigation(state).first_card() {
                p.trail.focus = first;
            }
            task = Task::batch([
                scroll_to_start(SCROLL).chain(p.reveal(state)),
                p.animate(state, Motion::Travel { back }),
            ]);
        }
        Some(Command::More) => task = p.more_credits(state, true),
        Some(Command::Refresh) => task = p.read(state, None),
        Some(Command::Keyboard) => p.key = Some(0),
        Some(Command::Search) => {
            let mut request = p.trail.request.clone();
            request.text = p.query.trim().to_owned();
            request.page = 0;
            p.trail.advance(request, None);
            task = p.read(state, None);
        }
        Some(Command::Read(request))
            if request.view == ConnectionView::Profile =>
        {
            task = p.open_profile(state, request);
        }
        Some(Command::Read(request)) => {
            if let Some(turn) = p.turned
                && p.page.sections.iter().flat_map(|g| &g.cards).any(|item| {
                    item.turn == Some(turn)
                        && item.reverse.contains(&p.trail.focus)
                })
            {
                p.trail.focus = turn;
            }
            let cover = p
                .page
                .sections
                .iter()
                .flat_map(|g| &g.cards)
                .filter_map(|card| card.art.as_ref())
                .find(|link| {
                    request.source == ConnectionNode::Work(link.media_id)
                })
                .and_then(|link| link.poster_iid);
            p.trail.advance(request, cover);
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
