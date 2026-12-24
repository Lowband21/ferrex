//! Personal libraries share the shell's picker, grid and admin forms. Title,
//! artwork and player state stay with the selected library's current grant.
pub(crate) mod playback;
mod view;
mod viewing;
use super::{messages::UiMessage, types::ViewState};
use super::{shell_ui::Scope, views::library_surface::ViewMode};
use crate::domains::auth::permissions::StatePermissionExt;
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
use ferrex_core::player_prelude::LibraryId;
use ferrex_player_api::{
    catalog::*,
    history::{HistoryError, HistoryFailure},
};
use ferrex_presentation::catalog::{
    CatalogAction, CatalogNavigation, CatalogRoute, catalog_action,
};
use iced::{Subscription, Task, widget::image};
pub(crate) use playback::remote_item;
use std::{
    collections::HashMap,
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;
pub(crate) use view::{
    browse_targets, folders, library_content, management_rows,
};

const WINDOW: u16 = 12;
const CHECK_EVERY: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(crate) struct Controller {
    surface: Option<Surface>,
    pending: Option<playback::Session>,
}

impl fmt::Debug for Controller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Catalog").finish_non_exhaustive()
    }
}

struct Surface {
    id: Uuid,
    authority: ContentTaskAuthority,
    connection: CatalogConnection,
    grant: FeatureGrant,
    session: Option<CatalogSession>,
    folders: Vec<CatalogFolder>,
    controls: CatalogControls,
    nav: CatalogNavigation,
    page: Option<CatalogPage>,
    next: Option<CatalogCall>,
    previous: Vec<CatalogCall>,
    detail: Option<CatalogDetail>,
    covers: HashMap<String, image::Handle>,
    mode: ViewMode,
    grid: super::views::library_surface::SurfaceState,
    grid_pages: Vec<CatalogCall>,
    managing: bool,
    registering: bool,
    reviewing: bool,
    parent: String,
    sources: Vec<CatalogSource>,
    roots: Vec<String>,
    query: String,
    people: Vec<CatalogRecipient>,
    notice: Option<String>,
    busy: bool,
    replay: bool,
    play_on_open: bool,
    last_check: Instant,
}

impl Surface {
    fn new(
        authority: ContentTaskAuthority,
        connection: CatalogConnection,
        grant: FeatureGrant,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            authority,
            connection,
            grant,
            session: None,
            folders: vec![],
            controls: Default::default(),
            nav: Default::default(),
            page: None,
            next: None,
            previous: vec![],
            detail: None,
            covers: HashMap::new(),
            mode: ViewMode::Posters,
            grid: view::fresh_grid(),
            grid_pages: vec![],
            managing: false,
            registering: false,
            reviewing: false,
            parent: String::new(),
            sources: vec![],
            roots: vec![],
            query: String::new(),
            people: vec![],
            notice: None,
            replay: false,
            play_on_open: false,
            busy: false,
            last_check: Instant::now(),
        }
    }
    fn attached(&self, state: &State) -> bool {
        state.is_authenticated
            && state.connection.network_actions()
            && state.server_url == self.authority.server_url
            && state.connection.authority() == Some(&self.authority.authority)
            && state.content_access.as_ref().is_some_and(|access| {
                access.account_id == self.authority.account_id
                    && self.authority.snapshot.as_ref().is_some_and(
                        |original| {
                            access.server_id == original.server_id
                                && access.permitted_library_ids
                                    == original.permitted_library_ids
                        },
                    )
                    && access.policy_revision == self.grant.policy_revision
                    && access.corpus_revision == self.grant.corpus_revision
                    && access
                        .is_current(ferrex_player_api::content_access::now())
            })
    }
    fn current(&self, state: &State) -> bool {
        self.attached(state)
            && self.connection.grant().is_ok_and(|g| g == self.grant)
    }
    fn restore_grid(&self) -> Task<DomainMessage> {
        iced::widget::operation::scroll_to(
            self.grid.scroll_id.clone(),
            iced::widget::scrollable::AbsoluteOffset {
                x: 0.0,
                y: self.grid.scroll_y,
            },
        )
    }
    fn token(&self) -> Visit {
        Visit(self.id, self.nav.visit().serial)
    }
    fn selected(&self) -> Option<&CatalogFolder> {
        let id = match self.nav.visit().route {
            CatalogRoute::Titles { library }
            | CatalogRoute::Children { library, .. }
            | CatalogRoute::Detail { library, .. }
            | CatalogRoute::Playing { library, .. }
            | CatalogRoute::Sharing { library } => library,
            _ => return None,
        };
        self.folders.iter().find(|s| s.id == id)
    }
    fn session(&self) -> Option<&CatalogSession> {
        self.session.as_ref()
    }
    fn clear_page(&mut self) {
        self.page = None;
        self.play_on_open = false;
        self.covers.clear();
        self.detail = None;
        self.previous.clear();
        self.next = None;
        self.people.clear();
        self.sources.clear();
    }
    fn reset(&mut self) {
        self.nav.reset();
        self.clear_page();
        self.grid_pages.clear();
        self.grid = view::fresh_grid();
        self.parent.clear();
        self.roots.clear();
        self.query.clear();
        self.notice = None;
        self.busy = false;
        self.managing = false;
        self.registering = false;
        self.reviewing = false;
    }
    fn unavailable(&mut self) {
        self.reset();
        self.folders.clear();
        self.session = None;
        self.controls = Default::default();
    }
    fn request(&mut self, call: CatalogCall) -> Task<DomainMessage> {
        self.reviewing = false;
        self.busy = true;
        self.nav.refresh();
        self.last_check = Instant::now();
        let token = self.token();
        let connection = self.connection.clone();
        Task::perform(
            async move { connection.exchange(&call).await },
            move |result| msg(Message::Reply(token, Box::new(result))),
        )
    }
    fn on_route(&mut self) -> Option<Task<DomainMessage>> {
        let call = match self.nav.visit().route {
            CatalogRoute::Libraries => {
                CatalogCall::directory(&self.grant).ok()?
            }
            CatalogRoute::Children {
                library,
                parent,
                scheme,
            } => self
                .session()?
                .children(
                    &CatalogTarget {
                        library,
                        item: parent,
                    },
                    scheme,
                )
                .ok()?,
            CatalogRoute::Titles { library } => {
                self.session()?.page(&library, WINDOW).ok()?
            }
            CatalogRoute::Sharing { library } => {
                self.session()?.people(&library, &self.query).ok()?
            }
            CatalogRoute::Create => {
                self.session()?.folders(&self.parent).ok()?
            }
            CatalogRoute::Detail { library, item } => self
                .session()?
                .detail(&CatalogTarget { library, item })
                .ok()?,
            CatalogRoute::Playing { .. } => return None,
        };
        self.previous = vec![call.clone()];
        self.next = None;
        Some(self.request(call))
    }
    fn visit(&mut self, route: CatalogRoute) -> Option<Task<DomainMessage>> {
        let detail = matches!(route, CatalogRoute::Detail { .. })
            && matches!(self.nav.visit().route, CatalogRoute::Titles { .. });
        self.nav.push(self.nav.visit().serial, route)?;
        if detail {
            self.grid_pages = std::mem::take(&mut self.previous);
        }
        self.clear_page();
        self.notice = None;
        self.on_route()
    }
    fn action(&mut self, command: Action) -> Option<Task<DomainMessage>> {
        use Action::*;
        if self.registering || self.busy && !matches!(command, Back) {
            return Some(Task::none());
        }
        let share_editor = matches!(command, People(_));
        let play_on_open = matches!(command, PlayTitle(_));
        let call = match command {
            Back => {
                if self.managing {
                    self.reset();
                    return Some(Task::none());
                }
                self.nav.back(self.nav.visit().serial)?;
                self.clear_page();
                self.notice = None;
                self.query.clear();
                self.roots.clear();
                self.parent.clear();
                if matches!(self.nav.visit().route, CatalogRoute::Titles { .. })
                    && !self.grid_pages.is_empty()
                {
                    self.previous = std::mem::take(&mut self.grid_pages);
                    return Some(self.request(self.previous.last()?.clone()));
                }
                return self.on_route();
            }
            Refresh => {
                self.notice = None;
                return self.on_route();
            }
            Layout(mode) => {
                self.grid = view::fresh_grid();
                self.mode = mode;
                return Some(self.restore_grid());
            }
            Parent(folder) => {
                self.parent = folder;
                self.sources.clear();
                return self.on_route();
            }
            Choose(path) => {
                if self.roots.contains(&path) {
                    self.roots.retain(|r| r != &path)
                } else if self.roots.len() < 64
                    && self
                        .sources
                        .iter()
                        .any(|s| s.selectable && self.path(&s.name) == path)
                {
                    self.roots.push(path);
                }
                return Some(Task::none());
            }
            Register(name)
                if self.controls.create
                    && matches!(
                        self.nav.visit().route,
                        CatalogRoute::Create
                    ) =>
            {
                let call =
                    self.session()?.create(&name, self.roots.clone()).ok()?;
                self.registering = true;
                call
            }
            Scan(id) | People(id) => {
                if !self.controls.owned.contains(&id) {
                    return None;
                }
                self.reset();
                self.managing = true;
                let route = CatalogRoute::Titles {
                    library: id.clone(),
                };
                self.nav.push(self.nav.visit().serial, route)?;
                if share_editor {
                    return self.visit(CatalogRoute::Sharing { library: id });
                }
                self.session()?.scan(&id).ok()?
            }
            Username(value) => {
                self.query = value;
                return Some(Task::none());
            }
            Find => return self.on_route(),
            Share(recipient) => {
                self.people.iter().find(|r| **r == recipient)?;
                self.session()?
                    .share(&self.selected()?.id, &recipient, !recipient.shared)
                    .ok()?
            }
            Children => {
                let detail = self.detail.as_ref()?;
                let scheme = match detail.summary.kind.as_str() {
                    "tv.series" => "season",
                    "tv.season" => "episode",
                    _ => return None,
                };
                if !detail.orderings.iter().any(|order| order == scheme) {
                    return None;
                }
                let target = detail.summary.target.clone();
                return self.visit(CatalogRoute::Children {
                    library: target.library,
                    parent: target.item,
                    scheme: scheme.to_owned(),
                });
            }
            Detail(item) | PlayTitle(item) => {
                let library = self.selected()?.id.clone();
                self.page
                    .as_ref()?
                    .titles
                    .iter()
                    .find(|t| t.target.item == item)?;
                let task =
                    self.visit(CatalogRoute::Detail { library, item })?;
                self.play_on_open = play_on_open;
                return Some(task);
            }
            Next => {
                let next = self.next.take()?;
                self.grid = view::fresh_grid();
                self.previous.push(next.clone());
                next
            }
            Previous if self.previous.len() > 1 => {
                self.grid = view::fresh_grid();
                self.previous.pop();
                self.previous.last()?.clone()
            }
            Play(_) => {
                let detail = self.detail.as_ref()?;
                self.session()?.play(detail, None).ok()?
            }
            _ => return None,
        };
        self.notice = None;
        Some(self.request(call))
    }

    fn path(&self, name: &str) -> String {
        if self.parent.is_empty() {
            name.into()
        } else {
            format!("{}/{name}", self.parent)
        }
    }

    fn art(&mut self) -> Task<DomainMessage> {
        let Some(session) = self.session.clone() else {
            return Task::none();
        };
        let titles: Vec<_> = self
            .page
            .as_ref()
            .into_iter()
            .flat_map(|p| p.titles.iter())
            .chain(self.detail.iter().map(|d| &d.summary))
            .collect();
        self.covers.retain(|k, _| {
            titles.iter().any(|t| t.cover_path.as_ref() == Some(k))
        });
        let token = self.token();
        Task::batch(titles.into_iter().filter_map(|title| {
            let path = title.cover_path.clone()?;
            if self.covers.contains_key(&path) {
                return None;
            }
            let session = session.clone();
            let title = title.clone();
            let connection = self.connection.clone();
            Some(Task::perform(
                async move {
                    connection
                        .cover(&session, &title)
                        .await
                        .map(image::Handle::from_bytes)
                },
                move |answer| msg(Message::Cover(token, path.clone(), answer)),
            ))
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Visit(Uuid, u64);

#[derive(Clone)]
pub enum Action {
    Back,
    Refresh,
    Layout(ViewMode),
    Parent(String),
    Choose(String),
    Register(String),
    Scan(String),
    People(String),
    Username(String),
    Find,
    Share(CatalogRecipient),
    Detail(String),
    PlayTitle(String),
    Children,
    Next,
    Previous,
    Play(bool),
    Viewing,
    RetryLibrary,
    Retry,
}

#[derive(Clone)]
pub enum Message {
    Tick,
    Scrolled(Visit, iced::widget::scrollable::Viewport),
    Click(Visit, Action),
    Reply(Visit, Box<Result<CatalogAnswer, HistoryError>>),
    Cover(Visit, String, Result<image::Handle, HistoryError>),
    Viewing(Visit, Box<viewing::Answer>),
    Ready(Visit, Option<Arc<playback::Prepared>>),
    Guard(Uuid, bool),
    Reviewed(Visit, bool),
    Review(Visit, Box<Result<CatalogAnswer, HistoryError>>),
    Saved(Uuid, String, Result<CatalogReceipt, HistoryError>),
}

// These messages pass through the shell's diagnostics. Keep entered names,
// account and item identifiers, authenticated resource paths and bytes private.
impl fmt::Debug for Visit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogVisit").finish_non_exhaustive()
    }
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogAction").finish_non_exhaustive()
    }
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogMessage").finish_non_exhaustive()
    }
}

impl fmt::Debug for viewing::Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogViewing").finish_non_exhaustive()
    }
}

impl fmt::Debug for playback::Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedPlayback").finish_non_exhaustive()
    }
}

fn msg(m: Message) -> DomainMessage {
    DomainMessage::Ui(UiMessage::Catalog(m))
}
fn done(task: Task<DomainMessage>) -> DomainUpdateResult {
    DomainUpdateResult::task(task)
}
fn none() -> DomainUpdateResult {
    done(Task::none())
}
fn stale(epoch: u64) -> Task<DomainMessage> {
    Task::done(DomainMessage::Connection(
        crate::connection::Message::AccessStale { epoch },
    ))
}

pub(crate) fn subscription(state: &State) -> Subscription<DomainMessage> {
    if state.catalog.pending.is_some()
        || state.catalog.surface.as_ref().is_some_and(|s| {
            s.session.is_some()
                && (admin(state)
                    || (matches!(
                        state.domains.ui.state.view,
                        ViewState::Library
                    ) && matches!(
                        state.domains.ui.state.scope,
                        Scope::Library(_) | Scope::BrowseAll
                    )))
        })
    {
        iced::time::every(Duration::from_secs(1)).map(|_| msg(Message::Tick))
    } else {
        Subscription::none()
    }
}

/// The initial directory request is also capability negotiation. Remember a
/// missing service for this login and grant, without adding any shell actions.
fn discover(state: &mut State) -> Task<DomainMessage> {
    if !state.is_authenticated
        || !state.connection.network_actions()
        || state.content_access.is_none()
    {
        return Task::none();
    }
    let Some(authority) = ContentTaskAuthority::capture(state)
        .filter(|a| a.snapshot.is_some() && a.is_current(state))
    else {
        return Task::none();
    };
    let Ok(connection) =
        state.companion_api.catalog_connection(authority.account_id)
    else {
        return Task::none();
    };
    let Ok(grant) = connection.grant() else {
        return Task::none();
    };
    let mut surface = Surface::new(authority, connection, grant);
    let task = surface.on_route().unwrap_or_default();
    state.catalog.surface = Some(surface);
    task
}

fn active(state: &State) -> Option<&Surface> {
    state
        .catalog
        .surface
        .as_ref()
        .filter(|s| s.session.is_some() && s.attached(state))
}

pub(crate) fn libraries(
    state: &State,
) -> impl Iterator<Item = (LibraryId, &CatalogFolder)> {
    active(state)
        .into_iter()
        .flat_map(|s| &s.folders)
        .filter_map(|folder| {
            if !folder.enabled
                || !folder.is_private
                || folder.family != "personal_videos"
            {
                return None;
            }
            let id = LibraryId(Uuid::parse_str(&folder.id).ok()?);
            (!state
                .domains
                .library
                .state
                .libraries
                .iter()
                .any(|l| l.id == id))
            .then_some((id, folder))
        })
}

fn admin(state: &State) -> bool {
    matches!(
        state.domains.ui.state.view,
        ViewState::UserSettings | ViewState::LibraryManagement
    ) && state.domains.settings.current_section
        == crate::domains::settings::SettingsSection::Libraries
        && state.permission_checker().can_view_library_settings()
}

pub(crate) fn can_create(state: &State) -> bool {
    admin(state)
        && state
            .permission_checker()
            .has_permission("libraries:create")
        && state.permission_checker().can_scan_libraries()
        && active(state).is_some_and(|s| s.controls.create)
}

pub(crate) const PERSONAL: &str = "PersonalVideos";

pub(crate) fn registering(state: &State) -> bool {
    active(state).is_some_and(|s| s.registering)
}

pub(crate) fn can_submit(state: &State) -> bool {
    can_create(state)
        && state
            .domains
            .library
            .state
            .library_form_data
            .as_ref()
            .is_some_and(|form| !form.name.trim().is_empty())
        && active(state).is_some_and(|s| {
            !s.busy
                && !s.roots.is_empty()
                && matches!(s.nav.visit().route, CatalogRoute::Create)
        })
}

pub(crate) fn personal_form(state: &State) -> bool {
    state
        .domains
        .library
        .state
        .library_form_data
        .as_ref()
        .is_some_and(|form| !form.editing && form.library_type == PERSONAL)
}

pub(crate) fn form_type(
    state: &mut State,
    kind: &str,
) -> Option<Task<DomainMessage>> {
    if state.domains.settings.workspace.busy {
        return Some(Task::none());
    }
    let personal = kind == PERSONAL;
    if personal
        && (!can_create(state)
            || !state
                .domains
                .library
                .state
                .library_form_data
                .as_ref()
                .is_some_and(|form| !form.editing))
    {
        return Some(Task::none());
    }
    let surface = state.catalog.surface.as_mut()?;
    if surface.registering {
        return Some(Task::none());
    }
    if matches!(surface.nav.visit().route, CatalogRoute::Create) {
        if personal {
            return Some(Task::none());
        }
        surface.reset();
    }
    if !personal {
        return None;
    }
    let form = state.domains.library.state.library_form_data.as_mut()?;
    form.library_type = kind.into();
    state.domains.library.state.library_form_errors.clear();
    surface.reset();
    surface.visit(CatalogRoute::Create)
}

pub(crate) fn submit_form(state: &mut State) -> DomainUpdateResult {
    let Some(form) = state.domains.library.state.library_form_data.as_ref()
    else {
        return none();
    };
    let Some(s) = active(state) else {
        return none();
    };
    if !can_submit(state) || !personal_form(state) {
        return none();
    }
    update(
        state,
        Message::Click(
            s.token(),
            Action::Register(form.name.trim().to_string()),
        ),
    )
}

/// Keep the shell's ordinary Browse destination and Back stack. No private
/// grid is installed in the film index, bulk selection or library preferences.
pub(crate) fn choose(
    state: &mut State,
    id: LibraryId,
) -> Option<Task<DomainMessage>> {
    let library = libraries(state).find(|(key, _)| *key == id)?.1.id.clone();
    if state.domains.player.state.catalog_playback
        || state.catalog.surface.as_ref()?.registering
    {
        return Some(Task::none());
    }
    if visible(state) && state.domains.ui.state.scope == Scope::Library(id) {
        return Some(Task::none());
    }
    super::library_ui::query_state::capture(state);
    let ui = &mut state.domains.ui.state;
    ui.scope = Scope::Library(id);
    ui.current_library_id = Some(id);
    ui.view = ViewState::Library;
    ui.show_filter_panel = false;
    let s = state.catalog.surface.as_mut()?;
    s.reset();
    s.mode = ui.library_surfaces.preferences.browse;
    Some(
        s.visit(CatalogRoute::Titles { library })
            .unwrap_or_default(),
    )
}

pub(crate) fn mode(state: &State) -> Option<ViewMode> {
    visible(state).then(|| state.catalog.surface.as_ref().unwrap().mode)
}

pub(crate) fn layout(state: &State, choice: ViewMode) -> Option<UiMessage> {
    if !visible(state) {
        return None;
    }
    Some(UiMessage::Catalog(Message::Click(
        active(state)?.token(),
        Action::Layout(choice),
    )))
}

pub(crate) fn visible(state: &State) -> bool {
    matches!(state.domains.ui.state.view, ViewState::Library)
        && !state.domains.player.state.catalog_playback
        && active(state).is_some_and(|s| {
            !s.managing
                && s.selected().is_some_and(|folder| {
                    state
                        .domains
                        .ui
                        .state
                        .scope
                        .lib_id()
                        .is_some_and(|id| id.0.to_string() == folder.id)
                })
        })
}

pub(crate) fn handles_back(state: &State) -> bool {
    if state.domains.search.state.presentation.is_open()
        || state.domains.ui.state.tenfoot_shell.browse_library_picker
        || state
            .domains
            .ui
            .state
            .library_surfaces
            .browse_controls
            .menu
            .is_some()
    {
        return false;
    }
    active(state).is_some_and(|s| match s.nav.visit().route {
        CatalogRoute::Detail { .. } | CatalogRoute::Children { .. } => {
            visible(state)
        }
        CatalogRoute::Sharing { .. } => admin(state),
        _ => false,
    })
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    if state.catalog.surface.as_ref().is_some_and(|s| {
        !s.attached(state) || (s.session.is_some() && !s.current(state))
    }) {
        let task = retire(state);
        return Task::batch([task, discover(state)]);
    }
    if state.catalog.surface.is_none() {
        return discover(state);
    }
    let play = playback::synchronize(state);
    // ResetAfterStop clears the player before NavigateAfterPlayback restores
    // the caller. Keep its detail and viewport until that layer actually exits.
    let ui = &state.domains.ui.state;
    if state.domains.player.state.catalog_playback
        || (matches!(
            ui.view,
            ViewState::Player
                | ViewState::LoadingVideo { .. }
                | ViewState::VideoError { .. }
        ) && state
            .catalog
            .surface
            .as_ref()
            .is_some_and(|s| s.detail.is_some()))
    {
        return play;
    }
    if state
        .catalog
        .surface
        .as_ref()
        .is_none_or(|s| s.session.is_none())
    {
        return play;
    }
    let settings = admin(state);
    let in_settings = matches!(
        ui.view,
        ViewState::UserSettings | ViewState::LibraryManagement
    );
    let form = personal_form(state);
    let restore_form = settings && form && can_create(state);
    let selected =
        state.domains.ui.state.scope.lib_id().filter(|_| {
            matches!(state.domains.ui.state.view, ViewState::Library)
        });
    let Some(s) = state.catalog.surface.as_mut() else {
        return play;
    };
    if s.registering {
        return play;
    }
    if let Some(id) = selected {
        if !s.managing
            && s.selected()
                .is_some_and(|folder| folder.id == id.0.to_string())
        {
            return play;
        }
        if let Some(task) = choose(state, id) {
            return Task::batch([play, task]);
        }
    }
    let Some(s) = state.catalog.surface.as_mut() else {
        return play;
    };
    // Switching settings sections preserves the form draft. After leaving
    // Settings entirely the shell may still own the name and type, but the
    // source list must be read again under the current grant.
    if restore_form && !matches!(s.nav.visit().route, CatalogRoute::Create) {
        s.reset();
        let folders = s.visit(CatalogRoute::Create).unwrap_or_default();
        return Task::batch([play, folders]);
    }
    let retained = matches!(s.nav.visit().route, CatalogRoute::Libraries)
        || (s.managing && settings && !form)
        || (in_settings
            && form
            && matches!(s.nav.visit().route, CatalogRoute::Create));
    if !retained {
        s.reset();
    }
    play
}

/// A withdrawn personal selection has no indexed tab to restore. Retire
/// its transient scope with its pictures, including after a playback guard.
fn clear_selection(state: &mut State) {
    let Some(surface) = &state.catalog.surface else {
        return;
    };
    let ui = &mut state.domains.ui.state;
    for folder in &surface.folders {
        if !folder.is_private || folder.family != "personal_videos" {
            continue;
        }
        let Ok(id) = Uuid::parse_str(&folder.id) else {
            continue;
        };
        let id = LibraryId(id);
        ui.navigation.retire_library(id);
        if ui.scope == Scope::Library(id) {
            ui.scope = Scope::BrowseAll;
            ui.current_library_id = None;
            ui.show_filter_panel = false;
            ui.library_surfaces.browse_controls.menu = None;
            ui.tenfoot_shell.browse_library_picker = false;
        }
    }
}

fn retire(state: &mut State) -> Task<DomainMessage> {
    let form = if personal_form(state) {
        state.domains.library.state.library_form_data = None;
        crate::domains::settings::workspace::finish_library_form(state)
    } else {
        Task::none()
    };
    Task::batch([form, playback::revoke(state)])
}

fn failure(state: &mut State, error: HistoryError) -> DomainUpdateResult {
    let Some(s) = state.catalog.surface.as_mut() else {
        return none();
    };
    s.busy = false;
    s.play_on_open = false;
    // Even an unreadable response may follow a committed creation. Never
    // replay the write. Verify the resulting library set on a fresh grant.
    let unconfirmed = s.registering
        && error.delivery == ferrex_player_api::history::Delivery::Uncertain;
    if !unconfirmed
        && (s.session.is_none()
            || matches!(
                error.failure,
                HistoryFailure::Unsupported | HistoryFailure::Protocol
            ))
    {
        clear_selection(state);
        state
            .catalog
            .surface
            .as_mut()
            .expect("active controller")
            .unavailable();
        if personal_form(state) {
            return crate::domains::library::update::update_library(
                state, crate::domains::library::messages::LibraryMessage::HideLibraryForm,
            );
        }
        return none();
    }
    s.registering = false;
    if unconfirmed
        || (error.failure == HistoryFailure::Conflict
            && error.delivery == ferrex_player_api::history::Delivery::ReadOnly)
        || matches!(
            error.failure,
            HistoryFailure::AccessDenied
                | HistoryFailure::Reauthentication
                | HistoryFailure::IdentityChanged
                | HistoryFailure::Missing
                | HistoryFailure::Gone
        )
    {
        let epoch = s.authority.authority.epoch;
        if state.catalog.pending.is_none() {
            state.domains.ui.state.toast_manager.push(
                super::feedback_ui::ToastNotification::warning(if unconfirmed {
                    "Creation was not confirmed. Check your libraries before trying again."
                } else {
                    "Library access changed. Checking your libraries."
                }),
                Duration::from_secs(5));
        }
        return done(Task::batch([retire(state), stale(epoch)]));
    }
    let explanation = match error.failure {
        HistoryFailure::Conflict => {
            "The library, account or item changed. Refresh before trying again."
        }
        HistoryFailure::Unavailable => {
            "The server did not confirm this request. Refresh to check the result."
        }
        HistoryFailure::InvalidRequest => {
            "Check the name and folder selection. Folders must be separate and available."
        }
        _ => {
            "The server could not complete this action. Refresh the library to check access."
        }
    };
    s.notice = Some(explanation.into());
    none()
}

pub(crate) fn back(state: &mut State) -> DomainUpdateResult {
    let Some(s) = state.catalog.surface.as_ref() else {
        return none();
    };
    update(state, Message::Click(s.token(), Action::Back))
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> DomainUpdateResult {
    if let Message::Saved(id, operation, ack) = message {
        return done(playback::saved(state, id, operation, ack));
    }
    let Some(s) = state.catalog.surface.as_ref() else {
        return none();
    };
    if !s.current(state) {
        return done(retire(state));
    }
    let token = s.token();
    if let Message::Guard(id, ok) = message {
        return done(playback::guard(state, id, ok));
    }
    if matches!(message, Message::Tick)
        && state
            .catalog
            .pending
            .as_ref()
            .is_some_and(|p| p.active.is_some())
    {
        return done(playback::tick(state));
    }
    let s = state.catalog.surface.as_mut().expect("checked controller");
    match message {
        Message::Scrolled(visit, viewport)
            if visit == token && s.page.is_some() =>
        {
            s.grid.scrolled(viewport);
            none()
        }
        Message::Click(visit, command)
            if visit == token
                && !state.domains.player.state.catalog_playback =>
        {
            let s = state.catalog.surface.as_ref().expect("checked controller");
            if matches!(command, Action::Retry) {
                return done(playback::retry(state));
            }
            let allowed = match &command {
                Action::Register(_) | Action::Choose(_) | Action::Parent(_) => {
                    can_create(state) && personal_form(state)
                }
                Action::Scan(_) => {
                    admin(state)
                        && state.permission_checker().can_scan_libraries()
                        && s.controls.scan
                        && state
                            .domains
                            .library
                            .state
                            .library_form_data
                            .is_none()
                }
                Action::People(_) => {
                    admin(state)
                        && state
                            .domains
                            .library
                            .state
                            .library_form_data
                            .is_none()
                }
                Action::Find | Action::Username(_) | Action::Share(_) => {
                    admin(state)
                        && s.managing
                        && matches!(
                            s.nav.visit().route,
                            CatalogRoute::Sharing { .. }
                        )
                }
                Action::Refresh
                | Action::Next
                | Action::Previous
                | Action::Back => {
                    visible(state)
                        || (admin(state)
                            && (s.managing || personal_form(state)))
                }
                _ => visible(state),
            };
            if !allowed {
                return none();
            }
            if matches!(command, Action::RetryLibrary)
                && !s.busy
                && !viewing::ready(state)
            {
                return done(Task::done(DomainMessage::LibraryStartup(
                    crate::domains::library::startup::Message::Ensure,
                )));
            }
            if matches!(command, Action::Viewing) && !s.busy {
                return viewing::start(state, None);
            }
            if let Action::Play(replay) = command {
                if s.busy
                    || !playback::can_start(state)
                    || !playback::supported(state)
                    || (!viewing::ready(state)
                        && s.detail.as_ref().is_some_and(|d| {
                            matches!(
                                catalog_action(
                                    &d.summary.kind,
                                    true,
                                    true,
                                    true
                                ),
                                CatalogAction::Viewing
                            )
                        }))
                {
                    return none();
                }
                state.catalog.surface.as_mut().unwrap().replay = replay;
            }
            let s = state.catalog.surface.as_mut().unwrap();
            if let Some(task) = s.action(command) {
                return done(task);
            }
            s.notice = Some(
                "Check the name and access. Choose separate folders on the server.".into(),
            );
            none()
        }
        Message::Reply(visit, result) | Message::Review(visit, result)
            if visit == token && (s.busy || s.reviewing) =>
        {
            let checking = s.reviewing;
            s.reviewing = false;
            s.busy = false;
            let answer = match *result {
                Ok(answer) => answer,
                Err(error) => return failure(state, error),
            };
            match answer.data {
                CatalogData::Directory(session) => {
                    let (Ok(controls), Ok(libraries)) = (
                        session.controls(&s.grant),
                        session.libraries(&s.grant),
                    ) else {
                        s.unavailable();
                        return none();
                    };
                    if checking
                        && (s.controls != controls || s.folders != libraries)
                    {
                        s.nav.refresh();
                    }
                    s.session = Some(session);
                    s.controls = controls;
                    s.folders = libraries;
                    if s.managing
                        && !s.selected().is_some_and(|folder| {
                            s.controls.owned.contains(&folder.id)
                        })
                    {
                        s.reset();
                    }
                }
                CatalogData::Children(children) => {
                    let Some(page) = children.page else {
                        s.notice = Some(
                            "Use Full details on this server to browse episodes.".into(),
                        );
                        return none();
                    };
                    s.next = answer.next;
                    s.page = Some(page);
                    return done(Task::batch([s.art(), s.restore_grid()]));
                }
                CatalogData::Page(page) => {
                    s.next = answer.next;
                    s.page = Some(page);
                    return done(Task::batch([s.art(), s.restore_grid()]));
                }
                CatalogData::Changes(changes) => {
                    if changes.reset
                        || s.page
                            .as_ref()
                            .is_none_or(|p| p.revision != changes.head)
                    {
                        return done(s.on_route().unwrap_or_default());
                    }
                }
                CatalogData::Detail(detail) => {
                    if checking {
                        if s.detail.as_ref() == Some(&detail) {
                            return none();
                        }
                        s.nav.refresh();
                    }
                    let start = std::mem::take(&mut s.play_on_open)
                        && detail.summary.available
                        && detail.summary.kind == "personal.video"
                        && detail.choices.iter().any(|choice| choice.playable);
                    s.detail = Some(detail);
                    let art = s.art();
                    if start {
                        let visit = s.token();
                        let play = update(
                            state,
                            Message::Click(visit, Action::Play(false)),
                        );
                        return done(Task::batch([art, play.task]));
                    }
                    return done(art);
                }
                CatalogData::Managed(result) => {
                    s.next = answer.next;
                    match result {
                        CatalogManaged::Created { .. } => {
                            let epoch = s.authority.authority.epoch;
                            s.unavailable();
                            let finish = crate::domains::library::update::update_library(
                                state, crate::domains::library::messages::LibraryMessage::HideLibraryForm,
                            );
                            state.domains.library.state.library_form_success =
                                Some(
                                    "Library created. Checking library access…"
                                        .to_string(),
                                );
                            return done(Task::batch([
                                finish.task,
                                stale(epoch),
                            ]));
                        }
                        CatalogManaged::Folders { parent, entries } => {
                            s.parent = parent;
                            s.sources = entries
                        }
                        CatalogManaged::People { entries, .. } => {
                            s.people = entries
                        }
                        CatalogManaged::Shared { shared, .. } => {
                            s.people.clear();
                            s.notice = Some(
                                if shared {
                                    "Access granted."
                                } else {
                                    "Access revoked."
                                }
                                .into(),
                            );
                            return done(s.on_route().unwrap_or_default());
                        }
                        CatalogManaged::Scanned { report, .. } => {
                            s.notice = Some(format!(
                                "Scan finished. {} new or changed · {} unchanged · {} unavailable · {} skipped · {} warnings",
                                report.published,
                                report.unchanged,
                                report.unavailable,
                                report.quarantined,
                                report.warnings
                            ));
                        }
                    }
                }
                CatalogData::Opened(plan) => {
                    if plan.summary(&s.grant).is_ok_and(|p| p.film_ticket) {
                        return viewing::start(state, Some(plan));
                    }
                    if !matches!(
                        s.nav.visit().route,
                        CatalogRoute::Detail { .. }
                    ) || state.catalog.pending.is_some()
                    {
                        return none();
                    }
                    s.busy = true;
                    let connection = s.connection.clone();
                    return done(Task::perform(
                        playback::prepare(connection, plan),
                        move |result| msg(Message::Ready(token, result)),
                    ));
                }
                _ => {}
            }
            none()
        }
        Message::Cover(visit, path, Ok(handle)) if visit == token => {
            s.covers.insert(path, handle);
            none()
        }
        Message::Cover(visit, _, Err(err))
            if visit == token
                && matches!(
                    err.failure,
                    HistoryFailure::AccessDenied
                        | HistoryFailure::IdentityChanged
                        | HistoryFailure::Reauthentication
                ) =>
        {
            failure(state, err)
        }
        Message::Viewing(visit, answer) if visit == token && s.busy => {
            viewing::finish(state, *answer)
        }
        Message::Ready(visit, prepared) if visit == token && s.busy => {
            playback::start(state, prepared)
        }
        Message::Reviewed(visit, ok) if token == visit => {
            s.reviewing = false;
            if ok {
                return none();
            }
            let epoch = s.authority.authority.epoch;
            done(Task::batch([retire(state), stale(epoch)]))
        }
        Message::Tick
            if !s.busy
                && !s.reviewing
                && s.last_check.elapsed() >= CHECK_EVERY =>
        {
            s.last_check = Instant::now();
            let call = match s.nav.visit().route {
                CatalogRoute::Titles { .. } if s.managing => {
                    CatalogCall::directory(&s.grant).ok()
                }
                CatalogRoute::Titles { library }
                | CatalogRoute::Children { library, .. } => s
                    .session()
                    .zip(s.page.as_ref())
                    .and_then(|(session, page)| {
                        session.changes(&library, page.revision).ok()
                    }),
                CatalogRoute::Detail { library, item } => {
                    s.session().and_then(|session| {
                        session.detail(&CatalogTarget { library, item }).ok()
                    })
                }
                CatalogRoute::Create | CatalogRoute::Sharing { .. } => {
                    // This stack contains only read handles. Keep typing and
                    // paging usable while rechecking the displayed people or roots.
                    let Some(read) = s.previous.last().cloned() else {
                        return none();
                    };
                    let connection = s.connection.clone();
                    s.reviewing = true;
                    return done(Task::perform(
                        async move { connection.exchange(&read).await.is_ok() },
                        move |ok| msg(Message::Reviewed(token, ok)),
                    ));
                }
                CatalogRoute::Libraries if s.session.is_some() => {
                    CatalogCall::directory(&s.grant).ok()
                }
                _ => None,
            };
            let Some(call) = call else { return none() };
            let connection = s.connection.clone();
            // Passive reads never disable a control or move focus. A user
            // request changes the visit, immediately retiring the old reply.
            s.reviewing = true;
            done(Task::perform(
                async move { connection.exchange(&call).await },
                move |result| msg(Message::Review(token, Box::new(result))),
            ))
        }
        _ => none(),
    }
}

#[cfg(all(test, feature = "mpv"))]
mod tests;
