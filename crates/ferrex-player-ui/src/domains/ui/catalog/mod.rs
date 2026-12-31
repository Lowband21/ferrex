//! The shared picker and grid can host libraries outside the film index.
//! Title, artwork and player state stay
//! with the selected library's current grant.
mod dock;
pub(crate) mod downloads;
mod feed;
pub(crate) mod member;
pub(crate) use dock::{bar, minimized};
pub(crate) use feed::with_shelves;
mod exchange;
mod lyrics;
mod page;
pub(crate) mod playback;
mod playlists;
mod sequence;
pub use lyrics::LyricAction;
mod view;
mod viewing;
use super::{messages::UiMessage, types::ViewState};
use super::{shell_ui::Scope, views::library_surface::ViewMode};
use crate::domains::{
    auth::permissions::StatePermissionExt, settings::SettingsSection,
};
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
use ferrex_player_playback::state::Untitled;
use ferrex_presentation::catalog::{
    CatalogAction, CatalogNavigation, CatalogRoute, catalog_action,
};
use iced::{Subscription, Task, widget::image};
pub(crate) use page::{details, has_page, new_library, page};
pub(crate) use playback::remote_item;
pub use playlists::ListInput;
pub use sequence::Transport;
pub(crate) use sequence::overlay;
use std::{
    collections::HashMap,
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;
pub(crate) use view::{browse_targets, library_content};

const WINDOW: u16 = 12;
const CHECK_EVERY: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(crate) struct Controller {
    downloads: downloads::Device,
    surface: Option<Surface>,
    pending: Option<playback::Session>,
    listening: Option<Surface>,
    // Consent to replace a minimized player is scoped to its exact
    // installation and this playlist visit, including the selected repeat.
    after_listening: Option<(Visit, Uuid, Instant, ListInput)>,
    docked: bool,
    feed: feed::Feed,
    /// A library that was just added, until the server names it as one of
    /// this account. Then the first search for its videos begins.
    added: Option<String>,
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
    inline: view::detail::Inline,
    covers: HashMap<String, image::Handle>,
    mode: ViewMode,
    grid: super::views::library_surface::SurfaceState,
    grid_pages: Vec<CatalogCall>,
    managing: bool,
    registering: bool,
    reviewing: bool,
    name: String,
    parent: String,
    sources: Vec<CatalogSource>,
    roots: Vec<String>,
    query: String,
    shelf: &'static str,
    search: String,
    submitted: String,
    refining: bool,
    /// The user name somebody looked for, or nothing for all who may watch,
    /// and whether the server has answered.
    asked: String,
    answered: bool,
    people: Vec<CatalogRecipient>,
    notice: Option<String>,
    busy: bool,
    /// The last request did more than read.
    changing: bool,
    replay: bool,
    play_on_open: bool,
    sequence: sequence::Program,
    audio_kbps: Option<u16>,
    playlist_output: bool,
    room_key: Option<String>,
    room_controls: bool,
    room_replacement: Option<(MusicRoom, Option<MusicRoom>)>,
    lists: playlists::Panel,
    transfer: exchange::Panel,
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
            inline: Default::default(),
            covers: HashMap::new(),
            mode: ViewMode::Posters,
            grid: view::fresh_grid(),
            grid_pages: vec![],
            managing: false,
            registering: false,
            reviewing: false,
            name: String::new(),
            parent: String::new(),
            sources: vec![],
            roots: vec![],
            query: String::new(),
            shelf: "library",
            search: String::new(),
            submitted: String::new(),
            refining: false,
            asked: String::new(),
            answered: false,
            people: vec![],
            notice: None,
            replay: false,
            play_on_open: false,
            sequence: Default::default(),
            audio_kbps: None,
            playlist_output: false,
            room_key: None,
            room_controls: false,
            room_replacement: None,
            lists: Default::default(),
            transfer: Default::default(),
            busy: false,
            changing: false,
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
    fn library_label(&self) -> &'static str {
        match self.selected().map(|f| f.family.as_str()) {
            Some("music") => "Music",
            Some("mixed_video") => "Anime",
            Some("tvshows") => "Series",
            Some("movies") => "Movies",
            Some("personal_videos") => "Personal Videos",
            _ => "Library",
        }
    }
    fn is_collection(&self) -> bool {
        self.selected().is_some_and(|f| {
            matches!(f.family.as_str(), "music" | "mixed_video")
        })
    }

    fn profile_library(&self, library: &str) -> bool {
        self.controls.anime_profiles.iter().any(|id| id == library)
            && self.folders.iter().any(|f| {
                f.id == library
                    && f.enabled
                    && !f.is_private
                    && matches!(f.family.as_str(), "movies" | "tvshows")
            })
    }
    fn video_profile(&self) -> bool {
        self.selected().is_some_and(|f| self.profile_library(&f.id))
    }
    fn series_profile(&self) -> bool {
        self.selected().is_some_and(|f| {
            f.family == "tvshows" && self.profile_library(&f.id)
        })
    }
    fn local_video(&self) -> bool {
        self.selected().is_some_and(|f| f.family == "mixed_video")
    }

    fn refinements(&self) -> &'static [(&'static str, &'static str)] {
        match self.selected().map(|f| f.family.as_str()) {
            Some("music") => &[
                ("composers", "Composers"),
                ("works", "Works"),
                ("conductors", "Conductors"),
                ("performers", "Performers"),
                ("labels", "Labels"),
                ("years", "Years"),
                ("codecs", "Codecs"),
            ],
            Some("mixed_video") => &[
                ("genres", "Genres"),
                ("studios", "Studios"),
                ("premieres", "Premieres"),
                ("formats", "Formats"),
                ("staff", "Staff"),
                ("cast", "Cast"),
                ("years", "Years"),
                ("languages", "Languages"),
                ("subtitles", "Subtitles"),
            ],
            _ => &[],
        }
    }

    fn refinement(&self) -> Option<&'static str> {
        self.refinements()
            .iter()
            .find(|(key, _)| *key == self.shelf)
            .map(|(_, label)| *label)
    }

    fn shelves(&self) -> &'static [(&'static str, &'static str)] {
        match self.selected().map(|f| f.family.as_str()) {
            Some("music") => &[
                ("library", "Library"),
                ("albums", "Albums"),
                ("artists", "Artists"),
                ("songs", "Songs"),
                ("genres", "Genres"),
                ("folders", "Folders"),
                ("videos", "Videos"),
                ("favorites", "Favorites"),
                ("resume", "Resume"),
                ("recent", "Recent"),
                ("top", "Most played"),
                ("rated", "Rated"),
                ("unplayed", "Unplayed"),
            ],
            Some("mixed_video") => &[
                ("library", "Library"),
                ("series", "Series"),
                ("franchises", "Franchises"),
                ("films", "Films"),
                ("episodes", "Episodes"),
                ("resume", "Resume"),
                ("favorites", "Favorites"),
                ("recent", "Recent"),
                ("unplayed", "Unwatched"),
                ("rated", "Rated"),
            ],
            _ => &[],
        }
    }

    /// Whether somebody is about to add a library.
    fn creating(&self) -> bool {
        matches!(self.nav.visit().route, CatalogRoute::Create)
    }
    /// A search for new videos or a change is on its way. Its answer should
    /// find the page it belongs to.
    fn occupied(&self) -> bool {
        self.busy && self.changing
    }
    fn session(&self) -> Option<&CatalogSession> {
        self.session.as_ref()
    }
    fn clear_page(&mut self) {
        self.refining = false;
        self.room_controls = false;
        self.room_replacement = None;
        self.lists = Default::default();
        self.transfer = Default::default();
        self.page = None;
        self.play_on_open = false;
        self.covers.clear();
        self.detail = None;
        self.inline.clear();
        self.previous.clear();
        self.next = None;
        self.people.clear();
        self.answered = false;
        self.sources.clear();
    }
    fn reset(&mut self) {
        self.nav.reset();
        self.clear_page();
        self.inline.forget();
        self.grid_pages.clear();
        self.grid = view::fresh_grid();
        self.name.clear();
        self.parent.clear();
        self.roots.clear();
        self.sequence = Default::default();
        self.shelf = "library";
        self.search.clear();
        self.submitted.clear();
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
        self.changing = call
            .request(&self.grant)
            .is_ok_and(|request| !request.read_only);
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
                if self.is_collection() {
                    let view = if self.shelf == "library"
                        && !self.submitted.is_empty()
                    {
                        "all"
                    } else {
                        self.shelf
                    };
                    self.session()?
                        .browse(&library, view, &self.submitted)
                        .ok()?
                } else if self.video_profile() {
                    let shelf = if self.series_profile() {
                        "series"
                    } else {
                        "films"
                    };
                    self.session()?
                        .browse(&library, shelf, &self.submitted)
                        .ok()?
                } else {
                    self.session()?.page(&library, WINDOW).ok()?
                }
            }
            CatalogRoute::Sharing { library } => {
                self.asked = self.query.trim().to_owned();
                self.answered = false;
                self.session()?.people(&library, &self.asked).ok()?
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
        let from = self.nav.visit().route;
        let opens = matches!(route, CatalogRoute::Detail { .. });
        let detail = opens && matches!(from, CatalogRoute::Titles { .. });
        self.nav.push(self.nav.visit().serial, route)?;
        if detail {
            self.grid_pages = std::mem::take(&mut self.previous);
        }
        view::detail::leaving(self, &from);
        self.clear_page();
        self.notice = None;
        let task = self.on_route()?;
        Some(if opens {
            Task::batch([task, view::detail::top()])
        } else {
            task
        })
    }
    fn action(&mut self, command: Action) -> Option<Task<DomainMessage>> {
        use Action::*;
        let free = match command {
            Name(_) | Username(_) | Back | Search(_) => true,
            // The page itself may still be read again.
            Inline(ref input) => input.stays() || !self.occupied(),
            // Whoever goes on need not wait for what is only being read.
            New | People(_) | Find => !self.occupied(),
            _ => !self.busy,
        };
        if self.registering || !free {
            return Some(Task::none());
        }
        let share_editor = matches!(command, People(_));
        let play_on_open = matches!(command, PlayTitle(_));
        let call = match command {
            Theme(_) | SaveCollection => return None,
            Inline(input) => return Some(view::detail::act(self, input)),
            Transfer(input) => return exchange::act(self, input),
            Back if self.transfer.visible => {
                if self.busy {
                    return Some(Task::none());
                }
                self.transfer = Default::default();
                return self.on_route();
            }
            Lists(input) if self.is_collection() => {
                return playlists::act(self, input);
            }
            Refine
                if self.is_collection()
                    && matches!(
                        self.nav.visit().route,
                        CatalogRoute::Titles { .. }
                    ) =>
            {
                self.refining = true;
                return Some(Task::none());
            }
            ChooseTerm(index) if self.refining => {
                self.search = self.page.as_ref()?.terms.get(index)?.clone();
                self.refining = false;
                return self.action(Shelf(self.shelf));
            }
            Back if self.room_controls => {
                if self.room_replacement.take().is_none() {
                    self.room_controls = false;
                }
                return Some(Task::none());
            }
            Back if self.refining => {
                self.refining = false;
                return Some(Task::none());
            }
            Back if self.lists.visible => {
                return playlists::act(self, ListInput::Back);
            }
            Back => {
                if self.managing
                    || self.creating()
                    || (self.video_profile()
                        && matches!(
                            self.nav.visit().route,
                            CatalogRoute::Titles { .. }
                        ))
                {
                    self.reset();
                    return Some(Task::none());
                }
                self.nav.back(self.nav.visit().serial)?;
                self.clear_page();
                self.notice = None;
                self.query.clear();
                if matches!(self.nav.visit().route, CatalogRoute::Titles { .. })
                    && !self.grid_pages.is_empty()
                {
                    self.previous = std::mem::take(&mut self.grid_pages);
                    return Some(self.request(self.previous.last()?.clone()));
                }
                let place = view::detail::returned(self);
                let task = self.on_route()?;
                return Some(Task::batch([task, place]));
            }
            Search(value) if self.is_collection() || self.video_profile() => {
                if value.len() <= 256 {
                    self.search = value;
                }
                return Some(Task::none());
            }
            Shelf(view)
                if matches!(
                    self.nav.visit().route,
                    CatalogRoute::Titles { .. }
                ) =>
            {
                let topic =
                    self.refinements().iter().any(|(key, _)| *key == view);
                let profile_search = self.video_profile() && view == "library";
                if !profile_search
                    && !topic
                    && !self.shelves().iter().any(|(key, _)| key == &view)
                {
                    return None;
                }
                if self.shelf != view && (topic || self.refinement().is_some())
                {
                    self.search.clear();
                }
                let choosing = self.refining && topic;
                self.shelf = view;
                self.submitted = self.search.trim().to_owned();
                self.clear_page();
                self.refining = choosing;
                self.nav.refresh();
                self.grid = view::fresh_grid();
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
            New => {
                self.reset();
                return self.visit(CatalogRoute::Create);
            }
            Name(name) => {
                self.name = name;
                return Some(Task::none());
            }
            Register if self.controls.create && self.creating() => {
                let session = self.session()?;
                let name = self.name.trim();
                let call = session.create(name, self.roots.clone()).ok()?;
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
            OpenRoom if self.selected_room().is_some() => {
                self.room_controls = true;
                self.room_replacement = None;
                return Some(Task::none());
            }
            ChooseDestination if self.room_controls => {
                let selected = self.selected_room()?.clone();
                let rooms = &self.detail.as_ref()?.media.as_ref()?.rooms;
                let choices = rooms
                    .iter()
                    .filter(|other| **other != selected)
                    .collect::<Vec<_>>();
                if choices.is_empty() {
                    return None;
                }
                let current = self
                    .room_replacement
                    .as_ref()
                    .and_then(|(_, v)| v.as_ref());
                let index = choices
                    .iter()
                    .position(|room| Some(*room) == current)
                    .map_or(0, |n| (n + 1) % choices.len());
                self.room_replacement =
                    Some((selected, Some(choices[index].clone())));
                return Some(Task::none());
            }
            ConfirmRoom if self.room_controls => {
                let (from, destination) = self.room_replacement.take()?;
                if self.selected_room() != Some(&from) {
                    return None;
                }
                let detail = self.detail.as_ref()?;
                let session = self.session()?;
                if let Some(to) = destination {
                    if !detail.media.as_ref()?.rooms.contains(&to) {
                        return None;
                    }
                    session
                        .transfer_room(&detail.summary.target, from, to)
                        .ok()?
                } else {
                    session
                        .room(&detail.summary.target, from, RoomAction::Replace)
                        .ok()?
                }
            }
            SelectRoom => {
                self.room_replacement = None;
                let selected = self.selected_room()?;
                let rooms = &self.detail.as_ref()?.media.as_ref()?.rooms;
                let index = rooms.iter().position(|room| room == selected)?;
                self.room_key =
                    Some(rooms[(index + 1) % rooms.len()].key.clone());
                return Some(Task::none());
            }
            Room(room, action)
                if self.room_controls
                    && self.selected_room() == Some(&room) =>
            {
                if action == RoomAction::Replace {
                    self.room_replacement = Some((room, None));
                    return Some(Task::none());
                }
                let target = &self.detail.as_ref()?.summary.target;
                self.session()?.room(target, room, action).ok()?
            }
            MoveQueue if self.controls.resume_queue && self.is_collection() => {
                self.session()?.move_queue(&self.selected()?.id).ok()?
            }
            ResumeQueue
                if self.controls.resume_queue && self.is_collection() =>
            {
                self.session()?.resume_queue(&self.selected()?.id).ok()?
            }
            PlayOrder(scheme) if self.is_collection() => {
                return sequence::begin(self, scheme);
            }
            Related(item) => {
                self.sequence.reset_order();
                let detail = self.detail.as_ref()?;
                if !detail
                    .media
                    .as_ref()?
                    .related
                    .iter()
                    .any(|r| r.item == item)
                {
                    return None;
                }
                let library = detail.summary.target.library.clone();
                return self.visit(CatalogRoute::Detail { library, item });
            }
            Ordered(scheme) => {
                let detail = self.detail.as_ref()?;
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
                self.sequence.reset_order();
                if self.is_collection()
                    && let Some(page) = &self.page
                {
                    self.sequence.start_at(
                        page,
                        &item,
                        &self.nav.visit().route,
                    );
                }
                let library = self.selected()?.id.clone();
                let title = self
                    .page
                    .as_ref()?
                    .titles
                    .iter()
                    .find(|t| t.target.item == item)?;
                let seed = view::detail::Seed::of(self, title);
                let task =
                    self.visit(CatalogRoute::Detail { library, item })?;
                seed.sow(self);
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
            EpisodeTitles if self.local_video() => {
                let d = self
                    .detail
                    .as_ref()
                    .filter(|d| d.summary.kind == "tv.series")?;
                let viewer = d.media.as_ref()?.viewer.as_ref()?;
                self.session()?
                    .episode_titles(
                        &d.summary.target,
                        viewer,
                        !viewer.hide_episode_titles,
                    )
                    .ok()?
            }
            WatchOrder if self.local_video() || self.series_profile() => {
                let d = self.detail.as_ref()?;
                let viewer = d.media.as_ref()?.viewer.as_ref()?;
                let (scheme, _) = sequence::preferred(d)?;
                let choices: Vec<_> = d
                    .orderings
                    .iter()
                    .filter(|o| {
                        matches!(
                            o.as_str(),
                            "story"
                                | "broadcast"
                                | "absolute"
                                | "disc"
                                | "chronological"
                                | "release"
                        )
                    })
                    .collect();
                let i = choices.iter().position(|o| o.as_str() == scheme)?;
                self.session()?
                    .choose_order(
                        &d.summary.target,
                        viewer,
                        choices[(i + 1) % choices.len()].clone(),
                    )
                    .ok()?
            }
            Favorite | Rate(_) | Dialogue
                if self.is_collection()
                    || (self.series_profile()
                        && matches!(command, Dialogue)) =>
            {
                let d = self.detail.as_ref()?;
                let v = d.media.as_ref()?.viewer.as_ref()?;
                let favorite = if matches!(command, Favorite) {
                    !v.favorite
                } else {
                    v.favorite
                };
                let rating = if let Rate(value) = command {
                    value
                } else {
                    v.rating
                };
                let dialogue = if matches!(command, Dialogue)
                    && (self.local_video() || self.series_profile())
                {
                    let tags = d.media.as_ref()?;
                    let options = ferrex_presentation::dialogue::choices(
                        &tags.languages,
                        &tags.subtitles,
                        v.dialogue.as_deref(),
                    );
                    let i =
                        options.iter().position(|o| o.code == v.dialogue)?;
                    options[(i + 1) % options.len()].code.clone()
                } else {
                    v.dialogue.clone()
                };
                self.session()?
                    .edit_viewer(
                        &d.summary.target,
                        v.revision,
                        favorite,
                        rating,
                        v.lyric_offset_ms,
                        dialogue,
                    )
                    .ok()?
            }
            Enqueue(_) => return None,
            Bitrate => {
                self.audio_kbps = match self.audio_kbps {
                    None => Some(256),
                    Some(256) => Some(128),
                    _ => None,
                };
                return Some(Task::none());
            }
            Spectrum => {
                self.sequence.spectrum = !self.sequence.spectrum;
                return Some(Task::none());
            }
            Gain => {
                self.sequence.gain = self.sequence.gain.next_mode();
                return Some(Task::none());
            }
            Play(_) => {
                let detail = self.detail.as_ref()?;
                Self::play_call(
                    self.session()?,
                    detail,
                    self.sequence.spectrum,
                )?
                .for_playlist(self.sequence.lineup.publication())
                .ok()?
            }
            _ => return None,
        };
        self.notice = None;
        Some(self.request(call))
    }

    fn selected_room(&self) -> Option<&MusicRoom> {
        let rooms = &self.detail.as_ref()?.media.as_ref()?.rooms;
        self.room_key
            .as_ref()
            .and_then(|key| rooms.iter().find(|room| room.key == *key))
            .or_else(|| rooms.first())
    }

    fn play_call(
        session: &CatalogSession,
        detail: &CatalogDetail,
        spectrum: bool,
    ) -> Option<CatalogCall> {
        Some(
            if spectrum
                && detail.summary.kind == "music.recording"
                && detail.media.as_ref().is_some_and(|n| !n.video)
            {
                let choice = detail
                    .choices
                    .iter()
                    .find(|c| c.playable && c.content == "audio")?;
                session
                    .open(
                        &detail.summary,
                        CatalogOptions {
                            presentation: Presentation::Visualize,
                            outputs: Outputs {
                                audio: true,
                                visualization: true,
                                ..Default::default()
                            },
                            edition: Some(choice.edition.clone()),
                            rendition: Some(choice.rendition.clone()),
                        },
                    )
                    .ok()?
            } else {
                session.play(detail, None).ok()?
            },
        )
    }

    fn path(&self, name: &str) -> String {
        if self.parent.is_empty() {
            name.into()
        } else {
            format!("{}/{name}", self.parent)
        }
    }

    /// The titles whose covers are drawn, on a grid or on a page.
    fn pictured(&self) -> Vec<&CatalogTitle> {
        self.page
            .iter()
            .flat_map(|page| &page.titles)
            .chain(self.detail.iter().map(|detail| &detail.summary))
            .chain(self.inline.titles())
            .collect()
    }

    fn art(&mut self) -> Task<DomainMessage> {
        let Some(session) = self.session.clone() else {
            return Task::none();
        };
        let titles: Vec<_> = self.pictured().into_iter().cloned().collect();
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
    Profile(String),
    Transfer(exchange::Input),
    Back,
    Refresh,
    Layout(ViewMode),
    New,
    Name(String),
    Parent(String),
    Choose(String),
    Register,
    Scan(String),
    People(String),
    Username(String),
    Find,
    Share(CatalogRecipient),
    Detail(String),
    Search(String),
    Shelf(&'static str),
    Refine,
    ChooseTerm(usize),
    Lists(ListInput),
    Ordered(&'static str),
    PlayOrder(&'static str),
    ResumeQueue,
    MoveQueue,
    SelectRoom,
    OpenRoom,
    ChooseDestination,
    ConfirmRoom,
    Room(MusicRoom, RoomAction),
    Enqueue(bool),
    Spectrum,
    Bitrate,
    Downloads,
    Download,
    Gain,
    Favorite,
    Rate(u8),
    Dialogue,
    WatchOrder,
    EpisodeTitles,
    Related(String),
    Theme(usize),
    SaveCollection,
    /// Something inside the open page.
    Inline(view::detail::Input),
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
    ListeningFrame,
    SkipEpisodeMarker { attempt: u64, start: u64, end: u64 },
    Device(Uuid, downloads::Event),
    Transfer(Visit, Arc<exchange::Event>),
    Feed(Uuid, feed::Event),
    Member(Box<member::Lookup>),
    Scrolled(Visit, iced::widget::scrollable::Viewport),
    Click(Visit, Action),
    Ordered(Visit, Option<Arc<CatalogLineup>>),
    Insert(Visit, Visit, bool, Option<Arc<CatalogLineup>>),
    Transport(Visit, Transport),
    TimingSaved(Visit, Uuid, Box<Result<CatalogAnswer, HistoryError>>),
    Reply(Visit, Box<Result<CatalogAnswer, HistoryError>>),
    Cover(Visit, String, Result<image::Handle, HistoryError>),
    Inline(view::detail::Ticket, view::detail::Event),
    Viewing(Visit, Box<viewing::Answer>),
    Ready(Visit, Option<Arc<playback::Prepared>>),
    Continue(Visit, Option<Arc<dock::Continuation>>),
    Preloaded(Uuid, u64, Option<Arc<dock::Continuation>>),
    Guard(Uuid, bool),
    TextFiles(Uuid, Arc<playback::SubtitleFiles>),
    Remembered(Uuid, bool),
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
        || state.catalog.downloads.ticking()
        || state.catalog.surface.as_ref().is_some_and(|s| {
            s.session.is_some()
                && (on_page(state)
                    || (matches!(
                        state.domains.ui.state.view,
                        ViewState::Library
                    ) && matches!(
                        state.domains.ui.state.scope,
                        Scope::Library(_) | Scope::BrowseAll
                    )))
        })
    {
        let tick = iced::time::every(Duration::from_secs(1))
            .map(|_| msg(Message::Tick));
        if let Some(display) = sequence::display(state) {
            Subscription::batch([
                tick,
                iced::time::every(match display {
                    sequence::Display::Spectrum => {
                        Duration::from_nanos(1_000_000_000 / 30)
                    }
                    sequence::Display::Lyrics => Duration::from_millis(40),
                })
                .map(|_| msg(Message::ListeningFrame)),
            ])
        } else {
            tick
        }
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

/// Whether something of a personal library plays.
pub(crate) fn plays(state: &State) -> bool {
    state.domains.player.state.untitled == Some(Untitled::Catalog)
}

pub(crate) fn alerts(
    state: &State,
    all: &mut Vec<super::feedback_ui::alerts::Alert>,
) {
    let Some(s) = active(state) else { return };
    if !s.creating()
        && let Some(words) = &s.notice
    {
        let mut alert = super::feedback_ui::alerts::Alert::new(
            if s.managing {
                "Personal videos"
            } else {
                s.library_label()
            },
            words,
        );
        if !s.occupied() {
            alert = alert.ui(
                "Refresh",
                "personal-refresh",
                s.click(Action::Refresh),
            );
        }
        all.push(alert);
    }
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
            if !folder.browsable() {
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

/// Libraries of one's own that this device may look after.
fn own(state: &State) -> impl Iterator<Item = &CatalogFolder> {
    let owned = active(state).map(|s| &s.controls.owned);
    libraries(state)
        .map(|(_, folder)| folder)
        .filter(move |folder| {
            owned.is_some_and(|owned| owned.contains(&folder.id))
        })
}

/// The page of the settings for personal videos is open.
fn on_page(state: &State) -> bool {
    matches!(state.domains.ui.state.view, ViewState::UserSettings)
        && state.domains.settings.current_section
            == SettingsSection::PersonalVideos
}

fn may_create(state: &State) -> bool {
    let rights = state.permission_checker();
    rights.has_permission("libraries:create")
        && rights.can_scan_libraries()
        && active(state).is_some_and(|s| s.controls.create)
}

fn can_create(state: &State) -> bool {
    on_page(state) && may_create(state)
}

fn can_submit(state: &State) -> bool {
    can_create(state)
        && active(state).is_some_and(|s| {
            !s.busy
                && s.creating()
                && !s.name.trim().is_empty()
                && !s.roots.is_empty()
        })
}

/// Keep the shell's ordinary Browse destination and Back stack. No private
/// grid is installed in the film index, bulk selection or library preferences.
pub(crate) fn choose(
    state: &mut State,
    id: LibraryId,
) -> Option<Task<DomainMessage>> {
    let (_, folder) = libraries(state).find(|(key, _)| *key == id)?;
    let library = folder.id.clone();
    let remember = !folder.is_private;
    if (plays(state) && !minimized(state))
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
    if remember {
        ui.library_surfaces.browse_library = Some(id);
    }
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

pub(crate) fn profile_toggle(
    state: &State,
) -> Option<(&'static str, UiMessage)> {
    let s = active(state)?;
    let library = state.domains.ui.state.scope.lib_id()?.0.to_string();
    if !s.profile_library(&library)
        || !matches!(state.domains.ui.state.view, ViewState::Library)
    {
        return None;
    }
    let label = if visible(state) {
        "Standard view"
    } else if s
        .folders
        .iter()
        .any(|f| f.id == library && f.family == "movies")
    {
        "Anime films"
    } else {
        "Anime orders"
    };
    Some((
        label,
        UiMessage::Catalog(Message::Click(s.token(), Action::Profile(library))),
    ))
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

pub(crate) fn loading(state: &State) -> bool {
    state.catalog.surface.as_ref().is_some_and(|s| s.busy) && visible(state)
}

pub(crate) fn visible_library_label(state: &State) -> Option<&'static str> {
    if !visible(state) {
        return None;
    }
    Some(active(state)?.library_label())
}

pub(crate) fn visible(state: &State) -> bool {
    matches!(state.domains.ui.state.view, ViewState::Library)
        && (!plays(state) || minimized(state))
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

/// One title of the Music or Anime libraries has the window to itself, with
/// all of its lists laid out.
pub(crate) fn shows_a_page(state: &State) -> bool {
    visible(state)
        && active(state).is_some_and(|s| view::detail::shows(state, s))
}

pub(crate) fn page_grid(
    state: &State,
) -> Option<&super::views::library_surface::SurfaceState> {
    let s = active(state)?;
    (s.detail.is_none() && s.page.is_some()).then_some(&s.grid)
}

pub(crate) fn reset_grid_scroll(state: &mut State) {
    if let Some(s) = state.catalog.surface.as_mut() {
        s.grid.scroll_y = 0.0;
    }
}

/// Only bounded desktop pages can reveal every target on keyboard traversal.
/// Grids keep their own virtualized scroll position.
pub(crate) fn whole_page(state: &State) -> bool {
    if state.interface_mode.is_tenfoot() {
        return false;
    }
    if matches!(state.domains.ui.state.view, ViewState::Player) {
        return plays(state)
            && state.catalog.output().is_some_and(|s| {
                s.detail
                    .as_ref()
                    .is_some_and(|d| d.summary.kind == "music.recording")
            });
    }
    visible(state)
        && active(state).is_some_and(|s| {
            s.is_collection()
                && (s.detail.is_some()
                    || s.lists.visible
                    || s.transfer.visible
                    || s.refining)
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
        CatalogRoute::Titles { .. } => {
            (s.video_profile() || whole_page(state)) && visible(state)
        }
        CatalogRoute::Sharing { .. } => on_page(state),
        CatalogRoute::Create => on_page(state) && !s.registering,
        _ => false,
    })
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    Task::batch([downloads::synchronize(state), synchronize_online(state)])
}

fn synchronize_online(state: &mut State) -> Task<DomainMessage> {
    if state.catalog.surface.as_ref().is_some_and(|s| {
        !s.attached(state) || (s.session.is_some() && !s.current(state))
    }) {
        let task = playback::revoke(state);
        return Task::batch([task, discover(state)]);
    }
    if state.catalog.surface.is_none() {
        return discover(state);
    }
    let status = playback::synchronize(state);
    let play = Task::batch([status, dock::advance(state), feed::sync(state)]);
    if let Some((visit, id, started, next)) =
        state.catalog.after_listening.take()
    {
        let same = started.elapsed() < Duration::from_secs(15)
            && playlist_station(state, visit).is_some()
            && state.catalog.pending.as_ref().is_none_or(|p| p.id == id);
        if same && playback::can_start(state) {
            return Task::batch([
                play,
                Task::done(msg(Message::Click(visit, Action::Lists(next)))),
            ]);
        }
        if same && !state.ordinary_playback.starting() {
            state.catalog.after_listening = Some((visit, id, started, next));
        }
    }
    // ResetAfterStop clears the player before NavigateAfterPlayback restores
    // the caller. Keep its detail and viewport until that layer actually exits.
    let ui = &state.domains.ui.state;
    if (plays(state) && !minimized(state))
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
    let ready = playback::can_start(state);
    let on_page = on_page(state);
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
            if ready
                && !s.busy
                && let Some(next) = sequence::resume(s)
            {
                return Task::batch([play, next]);
            }
            return play;
        }
        if let Some(task) = choose(state, id) {
            return Task::batch([play, task]);
        }
    }
    let Some(s) = state.catalog.surface.as_mut() else {
        return play;
    };
    let retained = matches!(s.nav.visit().route, CatalogRoute::Libraries)
        || (on_page && (s.managing || s.creating()));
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
        if !folder.browsable() {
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
        let s = state.catalog.surface.as_mut().expect("active controller");
        s.unavailable();
        s.notice = Some(page::unread(error.failure).into());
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
                if unconfirmed {
                    super::feedback_ui::ToastNotification::error(
                        "Creation was not confirmed. Check your libraries before trying again.")
                } else {
                    super::feedback_ui::ToastNotification::warning(
                        "Library access changed. Checking your libraries.")
                },
                Duration::from_secs(5));
        }
        return done(Task::batch([playback::revoke(state), stale(epoch)]));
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
    // After a search for new videos the page goes back to who may watch.
    let library = s.selected().filter(|_| s.managing).map(|s| s.id.clone());
    let titles = matches!(s.nav.visit().route, CatalogRoute::Titles { .. });
    let people = library
        .filter(|_| titles)
        .and_then(|library| s.visit(CatalogRoute::Sharing { library }));
    s.notice = Some(explanation.into());
    done(people.unwrap_or_default())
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
    if matches!(message, Message::ListeningFrame) {
        if let Some(display) = sequence::display(state)
            && let Some(player) = state.domains.player.state.video_opt.as_mut()
        {
            player.request_position_sample();
            if display == sequence::Display::Spectrum {
                player.request_spectrum();
            }
        }
        return none();
    }
    if let Message::SkipEpisodeMarker {
        attempt,
        start,
        end,
    } = message
    {
        return sequence::skip_episode_marker(state, attempt, start, end);
    }
    if let Message::Device(stamp, event) = message {
        return downloads::handle(state, stamp, event);
    }
    if matches!(message, Message::Tick)
        && state.catalog.downloads.reader.is_some()
    {
        downloads::observe(state,&crate::domains::player::messages::PlayerMessage::PlaybackEventsReady);
        return none();
    }
    if let Message::TimingSaved(visit, id, result) = message {
        return lyrics::saved(state, visit, id, *result);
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
    if let Message::Cover(visit, path, result) = &message
        && let Some(output) = state.catalog.listening.as_ref()
        && output.token() == *visit
    {
        if !output.current(state) {
            return done(playback::revoke(state));
        }
        match result {
            Ok(handle)
                if output
                    .detail
                    .as_ref()
                    .and_then(|d| d.summary.cover_path.as_ref())
                    == Some(path) =>
            {
                if let Some(output) = state.catalog.listening.as_mut() {
                    output.covers.insert(path.clone(), handle.clone());
                }
            }
            Err(err)
                if matches!(
                    err.failure,
                    HistoryFailure::AccessDenied
                        | HistoryFailure::IdentityChanged
                        | HistoryFailure::Reauthentication
                ) =>
            {
                return done(playback::revoke(state));
            }
            _ => {}
        }
        return none();
    }
    if let Message::Member(answer) = message {
        return member::complete(state, *answer);
    }
    if let Message::Feed(id, event) = message {
        return feed::update(state, id, event);
    }
    if let Message::Inline(ticket, event) = message {
        return view::detail::received(state, ticket, event);
    }
    let token = s.token();
    if let Message::Remembered(id, ok) = message {
        if !ok
            && state.catalog.pending.as_ref().is_some_and(|p| p.id == id)
            && let Some(output) = state.catalog.output_mut()
        {
            output.notice=Some("Queue sync unavailable. Playback will continue on this device.".into());
        }
        return none();
    }
    if let Message::TextFiles(id, files) = message {
        playback::attach(state, id, files);
        return none();
    }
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
        let guard = playback::tick(state);
        return done(Task::batch([guard, dock::preload(state)]));
    }
    if let Message::Preloaded(id, slot, next) = message {
        dock::preloaded(state, id, slot, next);
        return none();
    }
    if let Message::Continue(visit, next) = message {
        return dock::continue_with(state, visit, next);
    }
    if let Message::Transport(visit, control) = message {
        return if state
            .catalog
            .output()
            .is_some_and(|s| s.token() == visit && s.current(state))
            && plays(state)
        {
            sequence::transport(state, control)
        } else {
            none()
        };
    }
    let playing = plays(state) && !minimized(state);
    let s = state.catalog.surface.as_mut().expect("checked controller");
    match message {
        Message::Insert(visit, output, next, rows) if visit == token => {
            s.busy = false;
            dock::insert(state, output, next, rows);
            none()
        }
        Message::Transfer(visit, event)
            if visit == token && s.transfer.visible =>
        {
            exchange::received(s, &event);
            none()
        }
        Message::Ordered(visit, rows) if visit == token && !playing => {
            s.busy = false;
            done(sequence::loaded(s, rows).unwrap_or_default())
        }
        Message::Scrolled(visit, viewport)
            if visit == token && s.page.is_some() =>
        {
            s.grid.scrolled(viewport);
            none()
        }
        Message::Click(visit, command) if visit == token && !playing => {
            let s = state.catalog.surface.as_ref().expect("checked controller");
            if let Action::Lists(
                next @ (ListInput::Play(None) | ListInput::Solo),
            ) = &command
                && let Some(station) = playlist_station(state, visit)
            {
                use crate::remote::party;
                if !playback::supported(state) {
                    return none();
                }
                let together = matches!(next, ListInput::Play(None));
                if !together && s.lists.picked.is_none() {
                    return none();
                }
                if minimized(state) {
                    if together && party::listening_here(state, station) {
                        if let Some(s) = state.catalog.surface.as_mut() {
                            s.lists.picked = None;
                        }
                        return dock::expand(state);
                    }
                    let Some(id) = state.catalog.pending.as_ref().map(|p| p.id)
                    else {
                        return none();
                    };
                    state.catalog.after_listening =
                        Some((visit, id, Instant::now(), next.clone()));
                    return sequence::transport(
                        state,
                        sequence::Transport::Stop,
                    );
                }
                if !playback::can_start(state) {
                    state.catalog.surface.as_mut().unwrap().notice=Some("Finish the current playback before opening this playlist.".into());
                    return none();
                }
                if together {
                    state.catalog.surface.as_mut().unwrap().lists.picked = None;
                    return done(party::listen_together(state, station, visit));
                }
            }
            if let Action::Profile(library) = command {
                if !s.profile_library(&library)
                    || s.managing
                    || s.registering
                    || !matches!(
                        state.domains.ui.state.view,
                        ViewState::Library
                    )
                    || state
                        .domains
                        .ui
                        .state
                        .scope
                        .lib_id()
                        .is_none_or(|id| id.0.to_string() != library)
                {
                    return none();
                }
                let hide = visible(state);
                let s =
                    state.catalog.surface.as_mut().expect("checked controller");
                s.reset();
                if hide {
                    return none();
                }
                s.mode =
                    state.domains.ui.state.library_surfaces.preferences.browse;
                return done(
                    s.visit(CatalogRoute::Titles { library })
                        .unwrap_or_default(),
                );
            }
            if matches!(command, Action::Downloads) {
                return done(downloads::toggle(state));
            }
            if matches!(command, Action::Download)
                && s.controls.offline_days > 0
                && !s.busy
            {
                return done(downloads::download(state));
            }
            if matches!(command, Action::Retry) {
                return done(playback::retry(state));
            }
            let allowed = match &command {
                Action::New => can_create(state),
                Action::Name(_)
                | Action::Register
                | Action::Choose(_)
                | Action::Parent(_) => can_create(state) && s.creating(),
                Action::Scan(_) => {
                    on_page(state)
                        && state.permission_checker().can_scan_libraries()
                        && s.controls.scan
                }
                Action::People(_) => on_page(state),
                Action::Find | Action::Username(_) | Action::Share(_) => {
                    on_page(state)
                        && s.managing
                        && matches!(
                            s.nav.visit().route,
                            CatalogRoute::Sharing { .. }
                        )
                }
                // The server did not name the libraries. It is asked again.
                Action::Refresh if s.session.is_none() => on_page(state),
                Action::Refresh
                | Action::Next
                | Action::Previous
                | Action::Back => {
                    visible(state)
                        || (on_page(state) && (s.managing || s.creating()))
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
            if matches!(command, Action::SaveCollection) && !s.busy {
                return member::save(state);
            }
            if let Action::Theme(index) = command {
                let Some(link) =
                    s.detail.as_ref().and_then(|d| d.themes.get(index))
                else {
                    return none();
                };
                if s.busy
                    || !s.local_video()
                    || !s.folders.iter().any(|f| {
                        f.enabled
                            && f.family == "music"
                            && f.id == link.song.target.library
                    })
                {
                    return none();
                }
                return feed::open_title(state, link.song.target.clone());
            }
            if let Action::Lists(ListInput::SaveDocked(output)) = command {
                return done(playlists::save_docked(state, output));
            }
            if let Action::Enqueue(next) = command {
                return done(
                    dock::request_insert(state, next).unwrap_or_default(),
                );
            }
            if let Action::Play(replay) = command {
                if s.busy
                    || !playback::can_start(state)
                    || !playback::supported(state)
                    || (!s.local_video()
                        && !viewing::ready(state)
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
                        let words = page::unread(HistoryFailure::Protocol);
                        s.notice = Some(words.into());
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
                    if let Some(id) = state.catalog.added.take()
                        && s.controls.owned.contains(&id)
                    {
                        let scan = Message::Click(s.token(), Action::Scan(id));
                        return update(state, scan);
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
                        && (matches!(
                            detail.summary.kind.as_str(),
                            "personal.video" | "music.recording"
                        ) || ((s.local_video() || s.video_profile())
                            && matches!(
                                detail.summary.kind.as_str(),
                                "film.movie" | "tv.episode"
                            )))
                        && detail.choices.iter().any(|choice| choice.playable);
                    let audio = detail.summary.kind == "music.recording"
                        && detail.media.as_ref().is_some_and(|m| !m.video);
                    s.detail = Some(detail);
                    let art = if state.interface_mode.is_tenfoot() {
                        s.art()
                    } else {
                        let inside = view::detail::opened(s);
                        Task::batch([s.art(), inside])
                    };
                    if start {
                        let visit = s.token();
                        let play = update(
                            state,
                            Message::Click(visit, Action::Play(audio)),
                        );
                        return done(Task::batch([art, play.task]));
                    }
                    return done(art);
                }
                CatalogData::Shelves(_) => return none(),
                CatalogData::DeviceQueue => {
                    s.notice=Some("Open Devices to move the group, or choose Resume queue for your own copy.".into());
                    return none();
                }
                CatalogData::Queue {
                    lineup,
                    position_ms,
                } => {
                    if let Some(next) = answer.next {
                        return done(s.request(next));
                    }
                    if let Some(rows) = lineup {
                        let task = sequence::loaded(s, Some(Arc::new(rows)));
                        s.sequence.seek = Some(position_ms.unwrap_or(0));
                        return done(task.unwrap_or_default());
                    }
                    s.notice =
                        Some("No unfinished queue in this library.".into());
                    return none();
                }
                CatalogData::Playlists(page) => {
                    return done(playlists::received(s, page, answer.next));
                }
                CatalogData::Managed(result) => {
                    s.next = answer.next;
                    match result {
                        CatalogManaged::Created { library } => {
                            let epoch = s.authority.authority.epoch;
                            s.unavailable();
                            state.catalog.added = Some(library);
                            state.domains.ui.state.toast_manager.push(
                                super::feedback_ui::ToastNotification::success(
                                    "The library is added.",
                                ),
                                Duration::from_secs(5),
                            );
                            return done(stale(epoch));
                        }
                        CatalogManaged::Folders { parent, entries } => {
                            s.parent = parent;
                            s.sources = entries
                        }
                        CatalogManaged::People { entries, .. } => {
                            s.people = entries;
                            s.answered = true;
                        }
                        CatalogManaged::Shared {
                            account_id, shared, ..
                        } => {
                            // The rows keep their places, and with them the
                            // keyboard, until the list comes again.
                            for person in &mut s.people {
                                if person.account_id == account_id {
                                    person.shared = shared;
                                }
                            }
                            state.domains.ui.state.toast_manager.success(
                                if shared {
                                    "They may watch now."
                                } else {
                                    "They may no longer watch."
                                },
                            );
                            return done(s.on_route().unwrap_or_default());
                        }
                        CatalogManaged::Scanned { report, .. } => {
                            let library = s.selected().map(|s| s.id.clone());
                            let people = library.and_then(|library| {
                                s.visit(CatalogRoute::Sharing { library })
                            });
                            state
                                .domains
                                .ui
                                .state
                                .toast_manager
                                .success(page::said(&report));
                            return done(people.unwrap_or_default());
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
                    let plan = if let Some(kbps) = s.audio_kbps
                        && s.detail.as_ref().is_some_and(|d| {
                            d.summary.kind == "music.recording"
                        })
                        && plan.playback(&s.grant).is_ok_and(|p| !p.video)
                    {
                        let Ok(capped) = plan.listening_at(&s.grant, kbps)
                        else {
                            s.notice = Some("That audio quality is unavailable. Select Original to retry.".into());
                            s.busy = false;
                            return none();
                        };
                        capped
                    } else {
                        plan
                    };
                    s.busy = true;
                    let connection = s.connection.clone();
                    let Ok(claim) =
                        s.sequence.lineup.claim_move(&s.grant, &plan)
                    else {
                        s.busy = false;
                        s.notice = Some(
                            "The queue changed. Try moving playback again."
                                .into(),
                        );
                        return none();
                    };
                    return done(Task::perform(
                        playback::prepare_destination(connection, plan, claim),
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
            if state.catalog.listening.is_some() {
                let s = state.catalog.surface.as_mut().unwrap();
                s.busy = false;
                s.notice =
                    Some("Stop listening before starting another item.".into());
                return none();
            }
            playback::start(state, prepared)
        }
        Message::Reviewed(visit, ok) if token == visit => {
            s.reviewing = false;
            if ok {
                return none();
            }
            let epoch = s.authority.authority.epoch;
            done(Task::batch([playback::revoke(state), stale(epoch)]))
        }
        Message::Tick
            if !s.busy
                && !s.lists.visible
                && !s.transfer.visible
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

pub(super) fn sharing_playlist(
    state: &State,
) -> Option<ferrex_player_api::sharing::SharingTarget> {
    let s = active(state)?;
    if !visible(state) || !s.lists.visible || s.busy {
        return None;
    }
    let list = s.lists.selected.as_ref()?;
    if !list.access.as_ref()?.owner {
        return None;
    }
    Some(ferrex_player_api::sharing::SharingTarget::Playlist(
        list.library.parse().ok()?,
        list.id.parse().ok()?,
        list.revision.try_into().ok()?,
    ))
}

pub(super) fn playlist_changed(
    state: &mut State,
    revision: u64,
) -> Task<DomainMessage> {
    let Some(s) = state.catalog.surface.as_mut() else {
        return Task::none();
    };
    let (Some(list), Ok(revision)) =
        (s.lists.selected.as_mut(), i64::try_from(revision))
    else {
        return Task::none();
    };
    list.revision = revision;
    let action = CatalogListAction::Read { list: list.clone() };
    let Some(call) = s
        .session()
        .and_then(|session| session.playlists(&s.selected()?.id, action).ok())
    else {
        return Task::none();
    };
    s.lists.page = None;
    s.lists.next = None;
    s.request(call)
}

pub(crate) fn playlist_station(state: &State, visit: Visit) -> Option<Uuid> {
    let s = active(state)?;
    if !visible(state) || s.busy || s.token() != visit || !s.lists.visible {
        return None;
    }
    let list = s
        .lists
        .selected
        .as_ref()
        .filter(|list| list.supports_group())?;
    list.access.as_ref()?.station.parse().ok()
}

pub(crate) fn playlist_bitrate(state: &State) -> Option<u16> {
    state.catalog.output()?.audio_kbps
}
