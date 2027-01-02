//! The shared picker and grid can host libraries outside the film index.
//! Title, artwork and player state stay
//! with the selected library's current grant.
mod artwork;
pub(crate) mod audioviz;
pub(crate) mod collection_covers;
pub(crate) mod order_bridge;
use super::playback_ui::orders as play_order_ui;
mod cover_editor;
#[cfg(test)]
mod desktop_tests;
mod dock;
pub(crate) mod downloads;
mod feed;
mod following;
#[cfg(all(feature = "desktop-integration", target_os = "linux"))]
pub(crate) mod media_keys;
pub(crate) mod member;
pub(crate) mod search;
mod track_menu;
pub(crate) use dock::{
    background_video, bar, minimize_audio, minimized, restore_video,
};
pub(crate) use feed::{
    attached_card, catalog_only_home, empty_home, home_card, home_mode,
    home_more, home_rows, search_results, with_shelves,
};
mod exchange;
mod lyrics;
mod page;
pub(crate) mod playback;
mod playlists;
mod poster;
pub(crate) use poster::poster_message;
mod sequence;
pub use lyrics::LyricAction;
pub(crate) mod desktop;
mod view;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
pub use view::service_trial;
mod viewing;
mod watch;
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
pub(crate) use playback::{remote_item, remote_playback};
pub use playlists::ListInput;
pub(crate) use playlists::{change_rule, playlist_field};
pub use sequence::Transport;
pub(crate) use sequence::overlay;
use std::{
    collections::HashMap,
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;
pub(crate) use view::playlist_fields;
pub(crate) use view::{browse_targets, library_content};

const WINDOW: u16 = 12;
const CHECK_EVERY: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(crate) struct Controller {
    analysis: audioviz::live::Analysis,
    downloads: downloads::Device,
    surface: Option<Surface>,
    pending: Option<playback::Session>,
    listening: Option<Surface>,
    // Consent to replace a minimized player is scoped to its exact
    // installation and this playlist visit, including the selected repeat.
    after_listening: Option<(Visit, Uuid, Instant, ListInput)>,
    after_station: Option<order_bridge::AfterStation>,
    docked: bool,
    feed: feed::Feed,
    collection_covers: collection_covers::Covers,
    // Keep the login's existing rows and image handles during Search.
    home: Option<Box<feed::Feed>>,
    find: search::Selection,
    /// A library that was just added, until the server names it as one of
    /// this account. Then the first search for its videos begins.
    added: Option<String>,
}

impl fmt::Debug for Controller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Catalog").finish_non_exhaustive()
    }
}

/// Ordinary song selections restart at the beginning. A card on a Resume
/// shelf requests the bookmark returned by opening this exact rendition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenPlayback {
    Play,
    Resume,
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
    track_menu: Option<track_menu::Anchor>,
    covers: HashMap<String, image::Handle>,
    pictures: artwork::Loader,
    mode: ViewMode,
    grid: super::views::library_surface::SurfaceState,
    grid_pages: Vec<CatalogCall>,
    browser: desktop::Browser,
    origin: Option<Box<feed::Origin>>,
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
    play_on_open: Option<OpenPlayback>,
    sequence: sequence::Program,
    audio_kbps: Option<u16>,
    playlist_output: bool,
    room_key: Option<String>,
    room_controls: bool,
    room_replacement: Option<(MusicRoom, Option<MusicRoom>)>,
    lists: playlists::Panel,
    transfer: exchange::Panel,
    editor: cover_editor::Panel,
    watch: watch::Panel,
    shortcut: Option<poster::Shortcut>,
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
            track_menu: None,
            covers: HashMap::new(),
            pictures: Default::default(),
            mode: ViewMode::Posters,
            grid: view::fresh_grid(),
            grid_pages: vec![],
            browser: Default::default(),
            origin: None,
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
            play_on_open: None,
            sequence: Default::default(),
            audio_kbps: None,
            playlist_output: false,
            room_key: None,
            room_controls: false,
            room_replacement: None,
            lists: Default::default(),
            transfer: Default::default(),
            editor: Default::default(),
            watch: Default::default(),
            shortcut: None,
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
    /// Music and Anime have their own results. Keep the original desktop
    /// sections for any other enabled public family in this directory.
    fn has_indexed_libraries(&self) -> bool {
        self.folders.iter().any(|folder| {
            folder.enabled
                && !folder.is_private
                && !matches!(folder.family.as_str(), "music" | "mixed_video")
        })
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
        Self::family_filters(self.selected().map(|f| f.family.as_str()))
    }
    fn family_filters(
        family: Option<&str>,
    ) -> &'static [(&'static str, &'static str)] {
        match family {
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
        self.track_menu = None;
        self.forget_windows();
        self.refining = false;
        self.room_controls = false;
        self.room_replacement = None;
        self.lists = Default::default();
        self.transfer = Default::default();
        self.editor = Default::default();
        self.watch = Default::default();
        self.shortcut = None;
        self.page = None;
        self.play_on_open = None;
        self.browser.refresh_after_player = false;
        if !self.is_collection() && !self.video_profile() {
            self.covers.clear();
            self.pictures = Default::default();
        }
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
        self.browser = Default::default();
        self.origin = None;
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
    // Passive reads never disable a control or move focus. A user
    // request changes the visit, immediately retiring the old reply.
    fn review(&mut self, call: CatalogCall) -> Task<DomainMessage> {
        let token = self.token();
        let connection = self.connection.clone();
        self.reviewing = true;
        self.last_check = Instant::now();
        Task::perform(
            async move { connection.exchange(&call).await },
            move |result| msg(Message::Review(token, Box::new(result))),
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
                if let Some(call) = desktop::first(self) {
                    call
                } else if self.is_collection() {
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
        let caller = self.nav.visit();
        let from = caller.route;
        let opens = matches!(route, CatalogRoute::Detail { .. });
        self.nav.push(caller.serial, route)?;
        if opens && self.browser.enabled {
            self.save_range(from.clone());
        }
        if opens
            && !self.browser.enabled
            && matches!(from, CatalogRoute::Titles { .. })
        {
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
            Name(_)
            | Username(_)
            | Back
            | Search(_)
            | Mark(watch::Input::Close) => true,
            Inline(ref input) => input.stays() || !self.occupied(),
            Browse(_) | Shelf(_) if self.browser.enabled => !self.occupied(),
            // Whoever goes on need not wait for what is only being read.
            New | People(_) | Find => !self.occupied(),
            _ => !self.busy,
        };
        if self.registering || !free {
            return Some(Task::none());
        }
        if self.watch.visible() && !matches!(command, Mark(_) | Back) {
            return Some(Task::none());
        }
        if self.editor.visible && !matches!(command, EditCover(_) | Back) {
            return Some(Task::none());
        }
        let share_editor = matches!(command, People(_));
        let launch = match command {
            ResumeTitle(_) => Some(OpenPlayback::Resume),
            PlayTitle(_)
                if self.browser.activity == Some("resume")
                    || self.shelf == "resume" =>
            {
                Some(OpenPlayback::Resume)
            }
            PlayTitle(_) => Some(OpenPlayback::Play),
            _ => None,
        };
        let call = match command {
            Theme(_) | SaveCollection => return None,
            Inline(input) => return Some(view::detail::act(self, input)),
            Browse(input) => return desktop::input(self, input),
            Transfer(input) => return exchange::act(self, input),
            EditCover(input) => return Some(cover_editor::act(self, input)),
            Mark(input) => return Some(watch::act(self, input)),
            Back if self.watch.visible() => {
                return Some(watch::act(self, watch::Input::Close));
            }
            Shortcut(item, next) => {
                let task = self.action(Detail(item))?;
                self.shortcut = Some(next);
                return Some(task);
            }
            Back if self.editor.visible => {
                return Some(cover_editor::act(
                    self,
                    cover_editor::Input::Cancel,
                ));
            }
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
                self.browser.play_from_parent = false;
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
                if let Some(task) = self.restore_range() {
                    return Some(task);
                }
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
                desktop::changed_section(self);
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
            PlaySuggested if self.local_video() => {
                let detail = self.detail.as_ref()?;
                let focus = detail.overview.as_ref()?.following.clone()?;
                let call = self.session()?.episode_window(detail).ok()?;
                return sequence::start_at(
                    self,
                    call,
                    Some(sequence::Focus::Episode(focus)),
                );
            }
            ResumeAlbum
                if self.browser.enabled
                    && self.selected()?.family == "music" =>
            {
                let detail = self.detail.as_ref()?;
                if sequence::displayed(self, detail)?.0 != "album" {
                    return None;
                }
                let track = detail.overview.as_ref()?.listening.clone()?;
                let call = self.session()?.album_window(detail).ok()?;
                return sequence::start_at(
                    self,
                    call,
                    Some(sequence::Focus::Recording(track)),
                );
            }
            ShuffleOrder(scheme) if self.is_collection() => {
                return sequence::load_order(
                    self,
                    scheme,
                    sequence::Order::Shuffle,
                );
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
            Detail(item) | PlayTitle(item) | ResumeTitle(item) => {
                self.sequence.reset_order();
                self.page_with(&item)?;
                if self.is_collection() {
                    let mut sequence = std::mem::take(&mut self.sequence);
                    let page = self.page_with(&item)?;
                    sequence.start_at(page, &item, &self.nav.visit().route);
                    if sequence.lineup.current().is_some() {
                        sequence.following = self.following(page);
                    }
                    self.sequence = sequence;
                }
                let library = self.selected()?.id.clone();
                let title = self
                    .page_with(&item)?
                    .titles
                    .iter()
                    .find(|t| t.target.item == item)?;
                if self.browser.enabled
                    && let Some(launch) = launch
                    && title.kind == "music.recording"
                {
                    let target = title.target.clone();
                    return dock::listen(self, target, launch);
                }
                let seed = view::detail::Seed::of(self, title);
                let task =
                    self.visit(CatalogRoute::Detail { library, item })?;
                seed.sow(self);
                self.browser.play_from_parent = launch.is_some();
                self.play_on_open = launch;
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
            Enqueue(_) | GroupNext(_) => return None,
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
                    .preferred_playback()
                    .filter(|c| c.content == "audio")?;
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Visit(Uuid, u64);

#[derive(Clone)]
pub enum Action {
    Profile(String),
    Transfer(exchange::Input),
    EditCover(cover_editor::Input),
    Mark(watch::Input),
    Shortcut(String, poster::Shortcut),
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
    Browse(desktop::Input),
    Refine,
    ChooseTerm(usize),
    Lists(ListInput),
    Ordered(&'static str),
    PlayOrder(&'static str),
    ShuffleOrder(&'static str),
    PlaySuggested,
    ResumeAlbum,
    ResumeQueue,
    MoveQueue,
    SelectRoom,
    OpenRoom,
    ChooseDestination,
    ConfirmRoom,
    Room(MusicRoom, RoomAction),
    Enqueue(bool),
    GroupNext((Uuid, u64)),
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
    ResumeTitle(String),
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
    EditCover(Visit, Arc<cover_editor::Event>),
    Marked(Visit, Box<Result<WatchChange, HistoryError>>),
    Feed(Uuid, feed::Event),
    SearchTab(Uuid, Uuid, search::Tab),
    SearchScroll(Uuid, Uuid, search::Tab, Uuid, bool, f32),
    SearchCursor(Uuid, Uuid, search::Tab, Uuid, Option<usize>),
    Member(Box<member::Lookup>),
    Scrolled(Visit, iced::widget::scrollable::Viewport),
    Jump(Visit, Uuid, ViewMode, usize, f32),
    Click(Visit, Action),
    Window(Visit, Uuid, usize, Box<Result<CatalogAnswer, HistoryError>>),
    Following(Uuid, Box<Result<CatalogAnswer, HistoryError>>),
    Filter(Visit, Uuid, desktop::Filter),
    Terms(Visit, Uuid, Box<Result<CatalogAnswer, HistoryError>>),
    Collected(Visit, Box<playlists::group::Outcome>),
    Ordered(Visit, Option<Arc<CatalogLineup>>),
    StartWindow(Visit, Option<Arc<sequence::FirstPage>>),
    EpisodeOrder(Visit, bool, Option<Arc<sequence::FirstPage>>),
    Insert(Visit, Visit, bool, Option<Arc<CatalogLineup>>),
    Track(track_menu::Event),
    QueueTrack(Visit, Visit, usize, String, bool),
    Transport(Visit, Transport),
    TimingSaved(Visit, Uuid, Box<Result<CatalogAnswer, HistoryError>>),
    Reply(Visit, Box<Result<CatalogAnswer, HistoryError>>),
    Cover(Visit, String, Result<image::Handle, HistoryError>),
    Inline(view::detail::Ticket, view::detail::Event),
    Viewing(Visit, Box<viewing::Answer>),
    Ready(Visit, Option<Arc<playback::Prepared>>),
    Listen(Visit, bool, Option<Arc<dock::Continuation>>),
    Continue(Visit, Option<Arc<dock::Continuation>>, Option<u64>),
    OrderPrepared(Uuid, Option<Arc<dock::Continuation>>),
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

impl fmt::Debug for sequence::FirstPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogFirstPage").finish_non_exhaustive()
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
    let music = folder.family == "music";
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
    s.browser.enabled = !state.interface_mode.is_tenfoot() && remember;
    if music && s.browser.enabled {
        // Music owns the shelf choice. Keep the shared grid in card mode
        // without reading or writing the account's video preference.
        s.mode = ViewMode::Posters;
        s.shelf = "albums";
    } else {
        s.mode = ui
            .library_surfaces
            .preferences
            .mode(super::views::library_surface::SurfaceId::Library(id));
    }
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
            (s.is_collection() || s.video_profile() && s.browser.enabled)
                && (s.detail.is_some()
                    || s.lists.visible
                    || s.room_controls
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
            (s.video_profile() || whole_page(state) || desktop::can_back(s))
                && visible(state)
        }
        CatalogRoute::Sharing { .. } => on_page(state),
        CatalogRoute::Create => on_page(state) && !s.registering,
        _ => false,
    })
}

pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    audioviz::live::sync(state, false);
    Task::batch([
        downloads::synchronize(state),
        synchronize_online(state),
        desktop::demand(state),
        collection_covers::synchronize(state),
        following::prepare(state),
    ])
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
    if plays(state)
        && !minimized(state)
        && matches!(state.domains.ui.state.view, ViewState::Player)
        && let Some(s) = &mut state.catalog.surface
        && s.browser.enabled
    {
        s.browser.restore_after_player = true;
    }
    let status = playback::synchronize(state);
    let play = Task::batch([
        status,
        dock::advance(state),
        feed::sync(state),
        order_bridge::left_station(state),
    ]);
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
            // Read the saved bookmark as soon as the server acknowledges it.
            // The server also computes cut and watch status.
            let play = if s.browser.refresh_after_player
                && state.catalog.pending.is_none()
                && s.sequence.next.is_none()
                && !s.busy
                && !s.reviewing
                && !s.lists.visible
                && !s.room_controls
                && !s.transfer.visible
                && !s.watch.visible()
                && !s.editor.visible
                && let CatalogRoute::Detail { library, item } =
                    s.nav.visit().route
                && let Some(read) = s.session().and_then(|v| {
                    v.detail(&CatalogTarget { library, item }).ok()
                }) {
                s.browser.refresh_after_player = false;
                s.inline.revalidate = true;
                Task::batch([play, s.review(read)])
            } else {
                play
            };
            if s.sequence.next.is_none()
                && !s.busy
                && std::mem::take(&mut s.browser.restore_after_player)
            {
                let restore = if matches!(
                    s.nav.visit().route,
                    CatalogRoute::Detail { .. }
                ) {
                    if std::mem::take(&mut s.browser.play_from_parent)
                        && !s.lists.visible
                        && !s.transfer.visible
                        && !s.room_controls
                    {
                        // Run the same token-checked Back as the header.
                        Task::done(msg(Message::Click(s.token(), Action::Back)))
                    } else {
                        Task::batch([s.inline.restore_offset(), s.art()])
                    }
                } else if s.page.is_some() {
                    Task::batch([
                        s.restore_grid(),
                        s.refresh_cards().unwrap_or_default(),
                    ])
                } else {
                    Task::none()
                };
                return Task::batch([play, restore]);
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
    s.play_on_open = None;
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

pub(crate) fn collapse_visualizer(state: &mut State) -> bool {
    audioviz::live::collapse(state)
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
    if super::playback_ui::orders::admit_catalog(state, &message) {
        return none();
    }
    if matches!(message, Message::ListeningFrame) {
        if let Some(display) = sequence::display(state)
            && let Some(player) = state.domains.player.state.video_opt.as_mut()
        {
            player.request_position_sample();
            if display == sequence::Display::Spectrum {
                if state.interface_mode.is_tenfoot() {
                    player.request_spectrum();
                } else {
                    audioviz::live::sync(state, true);
                }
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
    if let Message::Following(id, result) = message {
        return following::received(state, id, *result);
    }
    if let Message::TimingSaved(visit, id, result) = message {
        return lyrics::saved(state, visit, id, *result);
    }
    if let Message::Saved(id, operation, ack) = message {
        return done(playback::saved(state, id, operation, ack));
    }
    if state
        .catalog
        .surface
        .as_ref()
        .is_some_and(|s| !s.current(state))
    {
        return done(playback::revoke(state));
    }
    if let Message::Cover(visit, path, result) = &message
        && let Some(result) =
            collection_covers::received(state, *visit, path, result)
    {
        return result;
    }
    let Some(s) = state.catalog.surface.as_ref() else {
        return none();
    };
    if let Message::Cover(visit, path, result) = &message
        && let Some(output) = state.catalog.listening.as_ref()
        && output.token() == *visit
    {
        if !output.current(state) {
            return done(playback::revoke(state));
        }
        match result {
            Ok(handle) if output.pictures.waiting_for(path) => {
                if let Some(output) = state.catalog.listening.as_mut() {
                    output.pictures.finished(path);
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
            Err(_) => {
                if let Some(output) = state.catalog.listening.as_mut() {
                    output.pictures.failed(path);
                }
            }
            _ => {}
        }
        return none();
    }
    if let Message::Member(answer) = message {
        return member::complete(state, *answer);
    }
    if let Message::SearchCursor(id, session, tab, feed, index) = message {
        return search::cursor(state, id, session, tab, feed, index);
    }
    if let Message::SearchTab(id, session, tab) = message {
        return search::choose(state, id, session, tab);
    }
    if let Message::SearchScroll(id, session, tab, feed, detached, y) = message
    {
        return search::scrolled(state, id, session, tab, feed, detached, y);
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
    if let Message::OrderPrepared(id, song) = message {
        playback::order_prepared(state, id, song);
        return none();
    }
    if let Message::Preloaded(id, slot, next) = message {
        dock::preloaded(state, id, slot, next);
        return none();
    }
    if let Message::Continue(visit, next, confirmed) = message {
        return dock::continue_with(state, visit, next, confirmed);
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
    // A successful viewer edit returns the new detail. Refresh any saved
    // Home or Search row on return, even within its normal one-minute lease.
    if s.occupied()
        && let Message::Reply(visit, answer) = &message
        && *visit == token
        && matches!(
            answer.as_ref(),
            Ok(CatalogAnswer {
                data: CatalogData::Detail(_),
                ..
            })
        )
    {
        feed::invalidate(&mut state.catalog);
    }
    let playing = plays(state) && !minimized(state);
    let s = state.catalog.surface.as_mut().expect("checked controller");
    match message {
        Message::Track(event) if !playing => track_menu::input(state, event),
        Message::QueueTrack(visit, output, slot, item, next)
            if visit == token && !playing =>
        {
            dock::queue_track(state, output, slot, &item, next);
            none()
        }
        Message::Insert(visit, output, next, rows) if visit == token => {
            s.busy = false;
            dock::insert(state, output, next, rows);
            none()
        }
        Message::Marked(visit, reply)
            if visit == token && s.watch.visible() && s.busy =>
        {
            watch::received(state, *reply)
        }
        Message::EditCover(visit, event)
            if visit == token && s.editor.visible && s.busy =>
        {
            cover_editor::received(state, &event)
        }
        Message::Transfer(visit, event)
            if visit == token && s.transfer.visible =>
        {
            exchange::received(s, &event);
            none()
        }
        Message::EpisodeOrder(visit, replay, rows)
            if visit == token && !playing && s.busy =>
        {
            s.busy = false;
            if !sequence::episode::attach(s, rows) {
                return none();
            }
            // Re-enter ordinary admission using the same exact visit and
            // replay flag, including any intervening renderer changes.
            update(state, Message::Click(visit, Action::Play(replay)))
        }
        Message::StartWindow(visit, rows) if visit == token && !playing => {
            s.busy = false;
            done(sequence::started(s, rows))
        }
        Message::Collected(visit, result)
            if visit == token && !playing && s.busy =>
        {
            playlists::group::received(state, *result)
        }
        Message::Ordered(visit, rows) if visit == token && !playing => {
            s.busy = false;
            done(
                sequence::selection(s, rows, OpenPlayback::Play)
                    .unwrap_or_default(),
            )
        }
        Message::Window(visit, id, offset, result)
            if visit == token && !playing =>
        {
            desktop::received(state, id, offset, *result)
        }
        Message::Filter(visit, id, change) if visit == token && !playing => {
            desktop::edit_filters(state, id, change)
        }
        Message::Terms(visit, id, result) if visit == token && !playing => {
            desktop::terms(state, id, *result)
        }
        Message::Scrolled(visit, viewport)
            if visit == token && s.page.is_some() =>
        {
            desktop::scrolled(state, viewport);
            none()
        }
        Message::Jump(visit, id, mode, stop, height)
            if visit == token && !playing =>
        {
            done(desktop::seek(state, id, mode, stop, height))
        }
        Message::Click(visit, command) if visit == token && !playing => {
            if s.track_menu.take().is_some() && matches!(command, Action::Back)
            {
                return none();
            }
            if s.watch.visible()
                && !matches!(command, Action::Mark(_) | Action::Back)
            {
                return none();
            }
            let menu = state
                .domains
                .ui
                .state
                .library_surfaces
                .browse_controls
                .menu
                .take();
            if let Some(result) = desktop::intercept(state, &command) {
                return result;
            }
            let s = state.catalog.surface.as_ref().expect("checked controller");
            if let Action::Lists(
                next @ (ListInput::Play(None)
                | ListInput::Solo
                | ListInput::SoloFromStart),
            ) = &command
                && let Some(station) = playlist_station(state, visit)
            {
                use crate::remote::party;
                if !playback::source_ready(state, !s.local_video()) {
                    return none();
                }
                let together = matches!(next, ListInput::Play(None));
                if matches!(next, ListInput::Solo) && s.lists.picked.is_none()
                    || matches!(next, ListInput::SoloFromStart)
                        && !s.lists.can_play_alone()
                {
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
                s.browser.enabled = !state.interface_mode.is_tenfoot();
                let ui = &state.domains.ui.state;
                s.mode = ui.scope.lib_id().map_or(
                    ui.library_surfaces.preferences.browse,
                    |id| {
                        ui.library_surfaces.preferences.mode(
                            super::views::library_surface::SurfaceId::Library(
                                id,
                            ),
                        )
                    },
                );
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
            if matches!(command, Action::Lists(ListInput::Index))
                && !s.busy
                && !s.lists.visible
                && s.is_collection()
                && play_order_ui::offered(state)
            {
                if let Some(detail) = s.detail.as_ref()
                    && detail.summary.available
                    && !detail.choices.is_empty()
                    && let Some(target) =
                        order_bridge::reference(&detail.summary.target)
                {
                    return done(play_order_ui::add_to_playlist(
                        None,
                        vec![target],
                        false,
                    ));
                }
                return done(Task::done(DomainMessage::Ui(
                    play_order_ui::playlists(),
                )));
            }
            if matches!(command, Action::SaveCollection) && !s.busy {
                if play_order_ui::offered(state)
                    && let Some(detail) = &s.detail
                    && let Some(target) =
                        order_bridge::reference(&detail.summary.target)
                {
                    let order = match detail.summary.kind.as_str() {
                        "music.release" => Some("album"),
                        "music.artist" => Some("songs"),
                        "tv.season" => sequence::preferred(detail).map(|v| v.0),
                        _ => None,
                    };
                    let season = detail.summary.kind == "tv.season";
                    return done(play_order_ui::save_catalog(
                        state, target, order, season,
                    ));
                }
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
            if let Action::GroupNext(scope) = command {
                let Some(detail) = s.detail.as_ref().filter(|d| {
                    !s.busy
                        && d.summary.available
                        && d.choices
                            .iter()
                            .any(|choice| choice.playable && choice.available)
                }) else {
                    return none();
                };
                let Some(item) =
                    order_bridge::reference(&detail.summary.target)
                else {
                    return none();
                };
                let target =
                    ferrex_core::api::types::catalog::PlayTarget::catalog(item);
                return done(play_order_ui::offer_item(state, target, scope));
            }
            if let Action::Enqueue(next) = command {
                if play_order_ui::offered(state)
                    && !s.busy
                    && let Some(target) = s.detail.as_ref().and_then(|d| {
                        order_bridge::reference(&d.summary.target)
                    })
                {
                    let place = if next {
                        play_order_ui::Place::Next
                    } else {
                        play_order_ui::Place::Append
                    };
                    return play_order_ui::apply(
                        state,
                        play_order_ui::Action::AddCatalog(target, place),
                    );
                }
                return done(
                    dock::request_insert(state, next).unwrap_or_default(),
                );
            }
            if matches!(command, Action::ShuffleOrder(_) | Action::ResumeAlbum)
                && (!playback::can_start(state) || !playback::ready(state, s))
            {
                return none();
            }
            if let Action::Play(replay) = command {
                if s.busy
                    || !playback::can_start(state)
                    || !playback::ready(state, s)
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
                if state.domains.settings.playback.auto_play_next
                    && play_order_ui::offered(state)
                    && let Some(task) = sequence::episode::prepare(
                        state.catalog.surface.as_mut().unwrap(),
                        replay,
                    )
                {
                    return done(task);
                }
                state.catalog.surface.as_mut().unwrap().replay = replay;
            }
            let s = state.catalog.surface.as_mut().unwrap();
            let returning = matches!(command, Action::Back)
                && matches!(s.nav.visit().route, CatalogRoute::Detail { .. });
            let focus_opener = matches!(
                command,
                Action::Shelf(_)
                    | Action::Browse(
                        desktop::Input::Sort(..) | desktop::Input::Activity(_)
                    )
            );
            if let Some(task) = s.action(command) {
                if returning
                    && s.origin.as_ref().is_some_and(|o| o.direct)
                    && matches!(
                        s.nav.visit().route,
                        CatalogRoute::Titles { .. }
                    )
                    && let Some(origin) = s.origin.take()
                {
                    return done(origin.restore(state));
                }
                if focus_opener && let Some(menu) = menu {
                    return done(Task::batch([
                        task,
                        crate::common::input_focus::main(menu.opener()),
                    ]));
                }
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
            let shortcut = s.shortcut.take();
            s.reviewing = false;
            s.busy = false;
            let answer = match *result {
                Ok(answer) => answer,
                Err(error) => return desktop::request_failed(state, error),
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
                    return done(desktop::accept(s, page, answer.next));
                }
                CatalogData::Page(page) if checking && page.grid.is_some() => {
                    return done(desktop::refreshed(s, page));
                }
                CatalogData::Page(page) => {
                    return done(desktop::accept(s, page, answer.next));
                }
                CatalogData::Changes(changes) => {
                    if changes.reset
                        || s.page
                            .as_ref()
                            .is_none_or(|p| p.revision != changes.head)
                    {
                        if s.page.as_ref().is_some_and(|p| p.grid.is_some()) {
                            return done(s.refresh_cards().unwrap_or_default());
                        }
                        return done(s.on_route().unwrap_or_default());
                    }
                }
                CatalogData::Detail(detail) => {
                    if checking {
                        if s.detail.as_ref() == Some(&detail) {
                            return if s.inline.revalidate {
                                done(view::detail::opened(s))
                            } else {
                                none()
                            };
                        }
                        if s.local_video()
                            && s.detail.as_ref().is_some_and(|d| {
                                watch::status_changed(d, &detail)
                            })
                        {
                            s.inline.revalidate = true;
                        }
                        s.nav.refresh();
                    }
                    let launch = s.play_on_open.take();
                    let requested =
                        launch.is_some() && detail.summary.available;
                    if requested
                        && s.is_collection()
                        && detail.choices.is_empty()
                        && let Some((scheme, _)) = sequence::preferred(&detail)
                    {
                        s.detail = Some(detail);
                        let queue = if s.browser.enabled
                            && scheme == "album"
                            && launch == Some(OpenPlayback::Resume)
                            && s.detail
                                .as_ref()
                                .and_then(|d| {
                                    d.overview.as_ref()?.listening.as_ref()
                                })
                                .is_some()
                        {
                            s.action(Action::ResumeAlbum)
                        } else if s.browser.enabled
                            && s.local_video()
                            && s.detail
                                .as_ref()
                                .and_then(|d| {
                                    d.overview.as_ref()?.following.as_ref()
                                })
                                .is_some_and(|n| n.scheme == scheme)
                        {
                            s.action(Action::PlaySuggested)
                        } else {
                            sequence::begin(s, scheme)
                        }
                        .unwrap_or_default();
                        return done(Task::batch([queue, s.art()]));
                    }
                    let start = requested
                        && (matches!(
                            detail.summary.kind.as_str(),
                            "personal.video" | "music.recording"
                        ) || ((s.local_video() || s.video_profile())
                            && matches!(
                                detail.summary.kind.as_str(),
                                "film.movie" | "tv.episode"
                            )))
                        && detail.choices.iter().any(|choice| choice.playable);
                    let restart_song = launch == Some(OpenPlayback::Play)
                        && detail.summary.kind == "music.recording"
                        && detail.media.as_ref().is_some_and(|m| !m.video);
                    s.detail = Some(detail);
                    let art = if state.interface_mode.is_tenfoot() {
                        s.art()
                    } else {
                        let inside = view::detail::opened(s);
                        Task::batch([s.art(), inside])
                    };
                    if let Some(action) = shortcut.and_then(|op| op.action(s)) {
                        let visit = s.token();
                        let follow =
                            update(state, Message::Click(visit, action));
                        return done(Task::batch([art, follow.task]));
                    }
                    if start {
                        let visit = s.token();
                        let play = update(
                            state,
                            Message::Click(visit, Action::Play(restart_song)),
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
        Message::Cover(visit, path, Ok(handle))
            if visit == token && s.pictures.waiting_for(&path) =>
        {
            s.pictures.finished(&path);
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
        Message::Cover(visit, path, Err(_)) if visit == token => {
            s.pictures.failed(&path);
            none()
        }
        Message::Viewing(visit, answer) if visit == token && s.busy => {
            viewing::finish(state, *answer)
        }
        Message::Listen(visit, replay, input)
            if visit == token && s.busy && !playing =>
        {
            dock::admit(state, replay, input)
        }
        Message::Ready(visit, prepared) if visit == token && s.busy => {
            if state.catalog.listening.is_some() {
                let s = state.catalog.surface.as_mut().unwrap();
                s.busy = false;
                s.notice =
                    Some("Stop listening before starting another item.".into());
                return none();
            }
            if !state.interface_mode.is_tenfoot()
                && let Some(prepared) = &prepared
                && !prepared.playback.video
                && let Some(detail) = s.detail.as_ref()
                && detail.summary.kind == "music.recording"
            {
                let input = dock::Continuation {
                    detail: detail.clone(),
                    prepared: prepared.clone(),
                };
                let replay = s.replay;
                return dock::admit(state, replay, Some(Arc::new(input)));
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
                && !s.editor.visible
                && !s.watch.visible()
                && !s.reviewing
                && !s.refreshing_grid()
                && s.last_check.elapsed() >= CHECK_EVERY =>
        {
            if s.retry_grid()
                && let Some(read) = s.refresh_cards()
            {
                return done(read);
            }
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
                        session
                            .page_changes(
                                &library,
                                page.revision,
                                page.grid
                                    .as_ref()
                                    .and_then(|g| g.viewer_revision),
                            )
                            .ok()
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
            done(s.review(call))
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
    if !visible(state) || !s.lists.visible || s.busy || s.lists.moving.is_some()
    {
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
    if let Some(station) =
        super::collections::ordered::station(state, visit.0, visit.1)
    {
        return Some(station);
    }
    let s = active(state)?;
    if !visible(state)
        || s.busy
        || s.token() != visit
        || !s.lists.visible
        || s.lists.moving.is_some()
    {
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
