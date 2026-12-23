//! A private, login-scoped surface in the normal library shell. Credentials,
//! titles and art live only for this visit. No catalog item joins the ordinary
//! movie watch queue or the persistent artwork cache.
pub(crate) mod playback;
mod view;
mod viewing;
use super::{messages::UiMessage, types::ViewState};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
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
pub(crate) use view::view;

const WINDOW: u16 = 12;
const CHECK_EVERY: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(crate) struct Controller {
    surface: Option<Surface>,
    pending: Option<playback::Session>,
    refresh: Option<(ContentTaskAuthority, CatalogConnection, String, Instant)>,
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
    name: String,
    parent: String,
    sources: Vec<CatalogSource>,
    roots: Vec<String>,
    query: String,
    people: Vec<CatalogRecipient>,
    notice: Option<String>,
    busy: bool,
    replay: bool,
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
            name: "Personal Videos".into(),
            parent: String::new(),
            sources: vec![],
            roots: vec![],
            query: String::new(),
            people: vec![],
            notice: None,
            replay: false,
            busy: false,
            last_check: Instant::now(),
        }
    }
    fn current(&self, state: &State) -> bool {
        state.is_authenticated
            && self.authority.is_current(state)
            && self.connection.grant().is_ok_and(|g| g == self.grant)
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
        self.covers.clear();
        self.detail = None;
        self.previous.clear();
        self.next = None;
        self.people.clear();
        self.sources.clear();
    }
    fn request(&mut self, call: CatalogCall) -> Task<DomainMessage> {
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
        self.nav.push(self.nav.visit().serial, route)?;
        self.clear_page();
        self.notice = None;
        self.on_route()
    }
    fn action(&mut self, command: Action) -> Option<Task<DomainMessage>> {
        use Action::*;
        if self.busy && !matches!(command, Back) {
            return Some(Task::none());
        }
        let call = match command {
            Back => {
                self.nav.back(self.nav.visit().serial)?;
                self.clear_page();
                self.notice = None;
                self.query.clear();
                self.roots.clear();
                self.parent.clear();
                return self.on_route();
            }
            Refresh => {
                self.notice = None;
                return self.on_route();
            }
            Titles(id) => {
                self.folders.iter().find(|l| l.id == id && l.enabled)?;
                return self.visit(CatalogRoute::Titles { library: id });
            }
            Create if self.controls.create => {
                return self.visit(CatalogRoute::Create);
            }
            Name(value) => {
                self.name = value;
                return Some(Task::none());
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
            Register => self
                .session()?
                .create(&self.name, self.roots.clone())
                .ok()?,
            Scan => self.session()?.scan(&self.selected()?.id).ok()?,
            People => {
                let library = self.selected()?.id.clone();
                return self.visit(CatalogRoute::Sharing { library });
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
            Detail(item) => {
                let library = self.selected()?.id.clone();
                self.page
                    .as_ref()?
                    .titles
                    .iter()
                    .find(|t| t.target.item == item)?;
                return self.visit(CatalogRoute::Detail { library, item });
            }
            Next => {
                let next = self.next.take()?;
                self.previous.push(next.clone());
                next
            }
            Previous if self.previous.len() > 1 => {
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
    Create,
    Titles(String),
    Name(String),
    Parent(String),
    Choose(String),
    Register,
    Scan,
    People,
    Username(String),
    Find,
    Share(CatalogRecipient),
    Detail(String),
    Children,
    Next,
    Previous,
    Play(bool),
    Viewing,
    RetryLibrary,
    Retry,
    Close,
}

#[derive(Clone)]
pub enum Message {
    Open,
    Tick,
    Click(Visit, Action),
    Reply(Visit, Box<Result<CatalogAnswer, HistoryError>>),
    Cover(Visit, String, Result<image::Handle, HistoryError>),
    Viewing(Visit, Box<viewing::Answer>),
    Ready(Visit, Option<Arc<playback::Prepared>>),
    Guard(Uuid, bool),
    Reviewed(Visit, bool),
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
    if state.catalog.surface.is_some()
        || state.catalog.pending.is_some()
        || state.catalog.refresh.is_some()
    {
        iced::time::every(Duration::from_secs(1)).map(|_| msg(Message::Tick))
    } else {
        Subscription::none()
    }
}

/// The header and the empty library use the same admission as a queued tap.
pub(crate) fn entry(state: &State) -> Option<UiMessage> {
    (state.is_authenticated
        && state.content_access.is_some()
        && state.domains.player.state.current_source.is_none()
        && !state
            .catalog
            .pending
            .as_ref()
            .is_some_and(|p| p.active.is_some()))
    .then_some(UiMessage::Catalog(Message::Open))
}

fn open(state: &mut State, created: Option<String>) -> DomainUpdateResult {
    let Some(authority) = ContentTaskAuthority::capture(state)
        .filter(|a| a.snapshot.is_some() && a.is_current(state))
    else {
        return none();
    };
    if entry(state).is_none() {
        return none();
    }
    let Ok(conn) = state.companion_api.catalog_connection(authority.account_id)
    else {
        return done(stale(authority.authority.epoch));
    };
    let Ok(grant) = conn.grant() else {
        return done(stale(authority.authority.epoch));
    };
    let mut surface = Surface::new(authority, conn, grant);
    if let Some(library) = created {
        if surface.grant.permitted_libraries.contains(&library) {
            surface.nav.push(0, CatalogRoute::Titles { library });
            surface.notice =
                Some("Private library created. Scan to add videos.".into());
        } else {
            surface.notice = Some(
                "Library created. Check your content permissions to open it."
                    .into(),
            );
        }
    }
    let task = CatalogCall::directory(&surface.grant)
        .map_or_else(|_| Task::none(), |call| surface.request(call));
    state.catalog.surface = Some(surface);
    done(task)
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    if let Some((authority, login, library, at)) = &state.catalog.refresh {
        if !state.is_authenticated || at.elapsed() > Duration::from_secs(30) {
            state.catalog.refresh = None;
        } else if let Some(current) = ContentTaskAuthority::capture(state)
            && current.snapshot.is_some()
            && (current.authority.corpus_revision
                != authority.authority.corpus_revision
                || current.snapshot.as_ref().map(|s| s.policy_revision)
                    != authority.snapshot.as_ref().map(|s| s.policy_revision))
            && login
                .grant()
                .is_ok_and(|g| g.permitted_libraries.contains(library))
            && current.account_id == authority.account_id
            && current.authority.server == authority.authority.server
        {
            let library = library.clone();
            state.catalog.refresh = None;
            return open(state, Some(library)).task;
        }
    }
    if state
        .catalog
        .surface
        .as_ref()
        .is_some_and(|s| !s.current(state))
    {
        return playback::revoke(state);
    }
    playback::synchronize(state)
}

pub(crate) fn visible(state: &State) -> bool {
    state
        .catalog
        .surface
        .as_ref()
        .is_some_and(|s| s.current(state))
        && !state.domains.player.state.catalog_playback
        && !matches!(
            state.domains.ui.state.view,
            ViewState::Player | ViewState::LoadingVideo { .. }
        )
}

fn failure(state: &mut State, error: HistoryError) -> DomainUpdateResult {
    let Some(s) = state.catalog.surface.as_mut() else {
        return none();
    };
    s.busy = false;
    // An unanswered creation can already have changed the library set.
    // Reverify on a lost acknowledgement and never repeat this operation.
    let unconfirmed = matches!(s.nav.visit().route, CatalogRoute::Create)
        && error.delivery == ferrex_player_api::history::Delivery::Uncertain;
    if unconfirmed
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
                    "The catalog changed. Reopen it to see available titles."
                }),
                Duration::from_secs(5));
        }
        return done(Task::batch([playback::revoke(state), stale(epoch)]));
    }
    let explanation = match error.failure {
        HistoryFailure::Unsupported => {
            "This server has no compatible catalog. Enable the catalog rehearsal on an isolated server to try Personal Videos."
        }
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
            "The server could not complete this action. Refresh the catalog to check access."
        }
    };
    if s.session.is_none()
        || matches!(
            error.failure,
            HistoryFailure::Unsupported | HistoryFailure::Protocol
        )
    {
        s.clear_page();
        s.folders.clear();
        s.session = None;
        s.nav.reset();
        s.controls = Default::default();
    }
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
    if matches!(message, Message::Open) {
        return open(state, None);
    }
    if let Message::Saved(id, operation, ack) = message {
        return done(playback::saved(state, id, operation, ack));
    }
    let Some(s) = state.catalog.surface.as_ref() else {
        return none();
    };
    if !s.current(state) {
        return done(playback::revoke(state));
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
        Message::Click(visit, command)
            if visit == token
                && !state.domains.player.state.catalog_playback =>
        {
            let s = state.catalog.surface.as_ref().expect("checked controller");
            if matches!(command, Action::Retry) {
                return done(playback::retry(state));
            }
            if matches!(command, Action::Close)
                || (matches!(command, Action::Back)
                    && s.nav.visit().route == CatalogRoute::Libraries)
            {
                state.catalog.surface = None;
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
        Message::Reply(visit, result) if visit == token && s.busy => {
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
                        s.session = None;
                        s.controls = Default::default();
                        s.folders.clear();
                        s.notice = Some(
                            "A newer catalog server is required to use Personal Videos.".into(),
                        );
                        return none();
                    };
                    s.session = Some(session);
                    s.controls = controls;
                    s.folders = libraries;
                    if matches!(
                        s.nav.visit().route,
                        CatalogRoute::Titles { .. }
                    ) {
                        return done(s.on_route().unwrap_or_default());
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
                    return done(s.art());
                }
                CatalogData::Page(page) => {
                    s.next = answer.next;
                    s.page = Some(page);
                    return done(s.art());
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
                    s.detail = Some(detail);
                    return done(s.art());
                }
                CatalogData::Managed(result) => {
                    s.next = answer.next;
                    match result {
                        CatalogManaged::Created { library } => {
                            let authority = s.authority.clone();
                            let epoch = authority.authority.epoch;
                            state.catalog.refresh = Some((
                                authority,
                                s.connection.clone(),
                                library,
                                Instant::now(),
                            ));
                            state.catalog.surface = None;
                            return done(stale(epoch));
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
                            return done(s.on_route().unwrap_or_default());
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
        Message::Reviewed(visit, false) if token == visit => {
            let epoch = s.authority.authority.epoch;
            done(Task::batch([playback::revoke(state), stale(epoch)]))
        }
        Message::Tick if !s.busy && s.last_check.elapsed() >= CHECK_EVERY => {
            s.last_check = Instant::now();
            let call = match s.nav.visit().route {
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
            done(call.map_or_else(Task::none, |c| s.request(c)))
        }
        _ => none(),
    }
}

#[cfg(all(test, feature = "mpv"))]
mod tests;
