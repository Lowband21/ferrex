//! The desktop host of the shared navigation controller (D17, S10).
//!
//! Rust owns the logical half of navigation: the frames above each
//! destination's root, the caller token an action was taken on, where a
//! playback layer returns, each visit's anchor, and which late open, Play or
//! playback end still counts (I2). This host keeps the visual half (I6): what
//! each frame drew and how, in a cache keyed by [`FrameId`], mapped back onto
//! Iced scroll ids, shader, carousel and ten-foot focus state when a
//! [`NavEffect::Restore`] names the frame. Anchors cross at discrete moments
//! only: when a frame is left, and when Play is pressed.

use std::collections::HashMap;

use ferrex_core::{
    api::types::collections::CollectionId,
    player_prelude::{
        EpisodeID, LibraryId, MediaID, MovieID, SeasonID, SeriesID,
    },
};
use ferrex_presentation::{
    Authority, Controller, OpId,
    collection_save::{CollectionKey, LibraryKey},
    navigation::{
        BackContext, BackSource, CallerToken, FormFactor, FrameId, ItemKey,
        ItemKind, NavDestination, NavEffect, NavEvent, NavFrame, NavResult,
        NavView, Navigation, SeriesNavigation, SeriesSelection, Surface,
        ViewportAnchor,
    },
    play_intent::MediaKey,
};
use iced::{
    Task,
    widget::{Id, operation::scroll_to, scrollable::AbsoluteOffset},
};

use super::Scope;
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        collection_save::OriginContext,
        playback_ui::origin::PlaybackOrigin,
        tabs::{TabId, TabState},
        types::ViewState,
        views::tenfoot::detail::TenFootDetailState,
    },
    state::State,
};

/// What a frame drew when it was left (I6), keyed by its [`FrameId`].
#[derive(Debug, Clone)]
pub(crate) struct FrameVisual {
    /// The host route the frame showed: a settings page, a search route, or
    /// for a search overlay the surface drawn under it.
    pub(crate) view: ViewState,
    /// Browse state the frame showed under (Phase 2 browse controls).
    pub(crate) scope: Scope,
    pub(crate) tab: TabId,
    pub(crate) current_library: Option<LibraryId>,
    /// A ten-foot detail visit's presentation.
    pub(crate) tenfoot_detail: Option<TenFootDetailState>,
    /// The whole presentation a caller left for a child that returns to it
    /// exactly: a collection child, a search result, a saved collection.
    pub(crate) origin: Option<OriginContext>,
    /// The search session a search frame showed.
    pub(crate) search: Option<u64>,
    media_focus: Option<Id>,
}

/// The most frames whose visuals are kept; the controller keeps 64 frames.
const MAX_VISUALS: usize = 64;
/// The most player attempts whose playback layer is remembered.
const MAX_ATTEMPTS: usize = 8;

/// The desktop's navigation controller, its view and the visual cache.
#[derive(Debug)]
pub struct NavigationHost {
    controller: Navigation,
    view: NavView,
    visuals: HashMap<FrameId, FrameVisual>,
    /// The frames with visuals, least recently left first.
    recency: Vec<FrameId>,
    /// The current destination root, whose visual is never evicted.
    root: FrameId,
    /// Each player attempt and the playback layer it played under, newest
    /// last; an attempt a later one replaced under the same layer is gone.
    attempts: Vec<(u64, OpId)>,
    /// The open layer and the player attempt current when it opened: the
    /// attempts begun after it play under it.
    opened: Option<(OpId, u64)>,
    /// A restore read waiting for the repository to load: answering it from
    /// an unloaded repository would report every item missing.
    pending_read: Option<(OpId, Vec<ItemKey>, Vec<CollectionKey>)>,
    /// The host route the frame being opened shows.
    opening: Option<ViewState>,
    /// The playback layer's caller presentation.
    layer: Option<(OpId, PlaybackOrigin)>,
    /// The layer being stopped, restored if its caller is restored next.
    stopping: Option<(FrameId, PlaybackOrigin)>,
    /// The next restore leaves the screen to the host (a channel exit).
    quiet: bool,
    /// The layer is being stopped by Back.
    backing: bool,
    bound: Option<Authority>,
    /// The action on the current frame. Captured with its scroll anchor.
    media_focus: Option<Id>,
    /// The open watch menu's id. It belongs only to this frame and never
    /// enters history.
    pub(crate) detail_menu: Option<String>,
    permitted: Option<Vec<LibraryKey>>,
}

impl Default for NavigationHost {
    fn default() -> Self {
        // Desktop and ten-foot share one stack, so a mode toggle keeps it;
        // their Back rules are the same (D14).
        let mut controller = Navigation::new(FormFactor::Desktop);
        let view = controller
            .step(
                NavEvent::Bind { authority: None },
                crate::domains::ui::playback_ui::intent::now(),
            )
            .view
            .expect("a first step has a view");
        Self {
            controller,
            root: view.top.id,
            view,
            visuals: HashMap::new(),
            recency: Vec::new(),
            attempts: Vec::new(),
            opened: None,
            pending_read: None,
            opening: None,
            layer: None,
            stopping: None,
            quiet: false,
            backing: false,
            bound: None,
            media_focus: None,
            detail_menu: None,
            permitted: None,
        }
    }
}

impl NavigationHost {
    /// The controller's current view.
    pub fn view(&self) -> &NavView {
        &self.view
    }

    /// The token for an action taken on the frame on top.
    pub fn caller(&self) -> CallerToken {
        self.view.caller
    }

    /// Frames from the root to the top.
    pub fn depth(&self) -> u32 {
        self.view.depth
    }

    /// A playback layer is open.
    pub fn playing(&self) -> bool {
        self.view.playback.is_some()
    }

    /// The id of the detail page's open menu.
    pub fn watch_menu(&self) -> Option<&str> {
        self.detail_menu.as_deref()
    }

    pub(crate) fn remember_media_focus(&mut self, id: Id) {
        self.media_focus = Some(id);
    }

    fn remember(&mut self, frame: FrameId, visual: FrameVisual) {
        self.visuals.insert(frame, visual);
        self.recency.retain(|kept| *kept != frame);
        self.recency.push(frame);
        while self.visuals.len() > MAX_VISUALS {
            // The frame left longest ago, never the live root.
            let Some(index) =
                self.recency.iter().position(|kept| *kept != self.root)
            else {
                break;
            };
            let oldest = self.recency.remove(index);
            self.visuals.remove(&oldest);
        }
    }

    /// A withdrawn library cannot be restored by a late playback end or Back.
    pub(crate) fn retire_library(&mut self, id: LibraryId) {
        for visual in self.visuals.values_mut() {
            if visual.scope == Scope::Library(id) {
                visual.scope = Scope::BrowseAll;
                visual.current_library = None;
                visual.media_focus = None;
            }
        }
    }

    /// Keep the visuals of the frames `keep` accepts.
    fn forget(&mut self, keep: impl Fn(FrameId) -> bool) {
        self.visuals.retain(|frame, _| keep(*frame));
        self.recency.retain(|frame| keep(*frame));
    }

    /// After a step: track the root, and drop what frames the controller
    /// dropped drew. A new root ends every frame above the old one; a top
    /// that left as the stack shrank was popped.
    fn follow(&mut self, previous: &NavView) {
        let view = &self.view;
        if view.depth == 1 {
            self.root = view.top.id;
            let top = view.top.id;
            self.forget(|frame| frame == top);
        } else {
            if view.depth == 2
                && let Some(below) = &view.below
            {
                self.root = below.id;
            }
            if view.depth < previous.depth && view.top.id != previous.top.id {
                let gone = previous.top.id;
                self.forget(|frame| frame != gone);
            }
        }
    }
}

/// The authority the connection lifecycle bound (D6), if any. Every desktop
/// controller takes its authority from here.
pub(crate) fn authority(state: &State) -> Option<Authority> {
    state.connection.authority().cloned()
}

/// The session epoch actions are taken under: the lifecycle's.
pub(crate) fn epoch(state: &State) -> u64 {
    state.connection.epoch()
}

/// The destination a root view shows.
fn root_destination(view: &ViewState, scope: Scope) -> NavDestination {
    match view {
        ViewState::Channels => NavDestination::Channels,
        _ => match scope {
            Scope::Home => NavDestination::Home,
            Scope::Collections => NavDestination::Collections,
            Scope::BrowseAll | Scope::Library(_) => NavDestination::Libraries,
        },
    }
}

/// The logical surface a host route shows.
fn surface_of(state: &State, view: &ViewState) -> Surface {
    let accessor = &state.domains.ui.state.repo_accessor;
    let item = |kind: ItemKind,
                media: uuid::Uuid,
                series: Option<uuid::Uuid>,
                library: Option<uuid::Uuid>| {
        Surface::Detail {
            item: ItemKey {
                kind,
                media: MediaKey(media),
                series: series.map(MediaKey),
                library: library.map(LibraryKey),
            },
        }
    };
    match view {
        ViewState::MovieDetail { movie_id } => item(
            ItemKind::Movie,
            movie_id.to_uuid(),
            None,
            accessor
                .get_movie_yoke(&MediaID::Movie(*movie_id))
                .ok()
                .map(|m| m.get().library_id.as_uuid()),
        ),
        ViewState::SeriesDetail { series_id } => item(
            ItemKind::Series,
            series_id.to_uuid(),
            None,
            accessor
                .get_series_yoke(&MediaID::Series(*series_id))
                .ok()
                .map(|s| s.get().library_id.as_uuid()),
        ),
        ViewState::SeasonDetail {
            series_id,
            season_id,
        } => item(
            ItemKind::Season,
            season_id.to_uuid(),
            Some(series_id.to_uuid()),
            accessor
                .get_season_yoke(&MediaID::Season(*season_id))
                .ok()
                .map(|s| s.get().library_id.as_uuid()),
        ),
        ViewState::EpisodeDetail { episode_id } => item(
            ItemKind::Episode,
            episode_id.to_uuid(),
            None,
            accessor
                .get_episode_yoke(&MediaID::Episode(*episode_id))
                .ok()
                .map(|e| e.get().library_id.as_uuid()),
        ),
        ViewState::CollectionDetail { collection_id } => {
            Surface::CollectionMembers {
                collection: CollectionKey(collection_id.0),
            }
        }
        ViewState::Search(_) => Surface::Search,
        ViewState::UserSettings | ViewState::Console => Surface::Settings,
        ViewState::Library
        | ViewState::Channels
        | ViewState::Player
        | ViewState::LoadingVideo { .. }
        | ViewState::VideoError { .. } => Surface::Root,
    }
}

/// The host route for a frame with nothing cached: a fresh visit.
fn view_of(frame: &NavFrame) -> ViewState {
    match frame.surface {
        Surface::Detail { item } => match item.kind {
            ItemKind::Movie => ViewState::MovieDetail {
                movie_id: MovieID(item.media.0),
            },
            ItemKind::Series => ViewState::SeriesDetail {
                series_id: SeriesID(item.media.0),
            },
            ItemKind::Season => ViewState::SeasonDetail {
                series_id: SeriesID(item.series.unwrap_or(item.media).0),
                season_id: SeasonID(item.media.0),
            },
            ItemKind::Episode => ViewState::EpisodeDetail {
                episode_id: EpisodeID(item.media.0),
            },
        },
        Surface::CollectionMembers { collection } => {
            ViewState::CollectionDetail {
                collection_id: CollectionId(collection.0),
            }
        }
        Surface::Settings => ViewState::UserSettings,
        Surface::Root | Surface::Search | Surface::Editor => {
            match frame.destination {
                NavDestination::Channels => ViewState::Channels,
                _ => ViewState::Library,
            }
        }
    }
}

/// The primary scrollable of what is shown, and its offset.
pub(crate) fn primary_scroll(state: &State) -> Option<(Id, f32)> {
    use crate::domains::ui::{
        shell_ui::return_point::LibraryPresentationReturn, views,
    };
    let ui = &state.domains.ui.state;
    let library = LibraryPresentationReturn::capture(state);
    library.viewport().or_else(|| match &ui.view {
        ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. }
        | ViewState::EpisodeDetail { .. } => {
            if views::tenfoot::detail::is_tenfoot_detail_route(state) {
                Some((
                    ui.tenfoot_detail.scrollable_id.clone(),
                    ui.tenfoot_detail.scroll_y,
                ))
            } else {
                Some((
                    views::detail::desktop_detail_scrollable_id(),
                    ui.background_shader_state.scroll_offset,
                ))
            }
        }
        ViewState::Library => {
            if state.interface_mode.is_tenfoot() && ui.scope == Scope::Home {
                Some((
                    ui.tenfoot_home.scrollable_id.clone(),
                    ui.tenfoot_home.scroll_y,
                ))
            } else if let Some(TabState::Home(home)) = state
                .tab_manager
                .get_tab(TabId::Home)
                .filter(|_| ui.scope == Scope::Home)
            {
                Some((home.focus.scrollable_id.clone(), home.focus.scroll_y))
            } else if ui.scope == Scope::Collections {
                match state.tab_manager.get_tab(TabId::Collections) {
                    Some(TabState::Collections(tab)) => Some((
                        tab.scrollable_id.clone(),
                        ui.scroll_manager
                            .get_tab_scroll(&TabId::Collections)
                            .map_or(0.0, |scroll| scroll.position),
                    )),
                    _ => None,
                }
            } else {
                state
                    .tab_manager
                    .active_tab()
                    .grid_state()
                    .map(|g| (g.scrollable_id.clone(), g.scroll_position))
            }
        }
        _ => None,
    })
}

/// A scroll offset as a logical anchor: whole pixels.
pub(crate) fn anchor_at(y: f32) -> ViewportAnchor {
    ViewportAnchor {
        item: None,
        index: 0,
        offset: y.max(0.0).round() as u32,
    }
}

/// The frame on top as it is drawn now, and where its viewport is.
fn leave(state: &State) -> (FrameVisual, Option<ViewportAnchor>) {
    let ui = &state.domains.ui.state;
    let scroll = primary_scroll(state);
    let tenfoot_detail = (state.interface_mode.is_tenfoot()
        && crate::domains::ui::shell_ui::tenfoot::detail_scene(&ui.view)
            .is_some())
    .then(|| ui.tenfoot_detail.clone());
    let kept = ui.navigation.visuals.get(&ui.navigation.view.top.id);
    let visual = FrameVisual {
        view: ui.view.clone(),
        scope: ui.scope,
        tab: state.tab_manager.active_tab_id(),
        current_library: ui.current_library_id,
        tenfoot_detail,
        origin: kept.and_then(|kept| kept.origin.clone()),
        search: kept.and_then(|kept| kept.search),
        media_focus: ui.navigation.media_focus.clone(),
    };
    (visual, scroll.map(|(_, y)| anchor_at(y)))
}

/// Record the frame on top as it is drawn now and return its anchor.
fn leave_top(state: &mut State) -> Option<ViewportAnchor> {
    let (visual, anchor) = leave(state);
    let host = &mut state.domains.ui.state.navigation;
    let top = host.view.top.id;
    // A playback layer's caller keeps what it had when Play was pressed.
    if !host.playing() {
        host.remember(top, visual);
    }
    anchor
}

/// Step the controller and carry out its effects.
fn step(state: &mut State, event: NavEvent) -> Task<DomainMessage> {
    let now = crate::domains::ui::playback_ui::intent::now();
    let host = &mut state.domains.ui.state.navigation;
    let previous = host.view.clone();
    let step = host.controller.step(event, now);
    if let Some(view) = step.view {
        if view.top.id != previous.top.id {
            host.media_focus = None;
            host.detail_menu = None;
        }
        host.view = view;
    }
    let mut tasks = Vec::new();
    for effect in step.effects {
        tasks.push(execute(state, effect, &previous));
    }
    state.domains.ui.state.navigation.follow(&previous);
    Task::batch(tasks)
}

fn execute(
    state: &mut State,
    effect: NavEffect,
    previous: &NavView,
) -> Task<DomainMessage> {
    match effect {
        NavEffect::Restore {
            frame,
            anchor,
            focus: _,
        } => restore(state, frame, anchor, previous),
        NavEffect::StopPlayback { op } => stop_playback(state, op, previous),
        NavEffect::ResolveRestore {
            op,
            items,
            collections,
            ..
        } => {
            // Answered once the repository is loaded: an emptied one (a
            // corpus change clears it) cannot say what still exists.
            state.domains.ui.state.navigation.pending_read =
                Some((op, items, collections));
            answer_read(state)
        }
        // Desktop never delivers `Restored`, so nothing is persisted; it
        // passes no diagnostics or recovery context, so neither closes here.
        NavEffect::Persist { .. }
        | NavEffect::CloseDiagnostics
        | NavEffect::ExitApp => Task::none(),
    }
}

/// Answer the waiting restore read from the local repository and collection
/// catalog, once the repository is loaded. A collection counts as gone only
/// when the loaded catalog lacks it.
fn answer_read(state: &mut State) -> Task<DomainMessage> {
    if state.domains.ui.state.navigation.pending_read.is_none()
        || state.media_repo.read().is_none()
    {
        return Task::none();
    }
    let Some((op, items, collections)) =
        state.domains.ui.state.navigation.pending_read.take()
    else {
        return Task::none();
    };
    {
        {
            let missing_items = items
                .into_iter()
                .filter(|item| !item_exists(state, item))
                .collect();
            let tab = crate::domains::ui::collections::collections_tab(state);
            let missing_collections = collections
                .into_iter()
                .filter(|collection| {
                    tab.is_some_and(|tab| {
                        tab.summary(CollectionId(collection.0)).is_none()
                    })
                })
                .collect();
            step(
                state,
                NavEvent::Effect {
                    op,
                    result: NavResult::Resolved {
                        missing_items,
                        missing_collections,
                    },
                },
            )
        }
    }
}

fn item_exists(state: &State, item: &ItemKey) -> bool {
    let accessor = &state.domains.ui.state.repo_accessor;
    let media = item.media.0;
    match item.kind {
        ItemKind::Movie => accessor
            .get_movie_yoke(&MediaID::Movie(MovieID(media)))
            .is_ok(),
        ItemKind::Series => accessor
            .get_series_yoke(&MediaID::Series(SeriesID(media)))
            .is_ok(),
        ItemKind::Season => accessor
            .get_season_yoke(&MediaID::Season(SeasonID(media)))
            .is_ok(),
        ItemKind::Episode => accessor
            .get_episode_yoke(&MediaID::Episode(EpisodeID(media)))
            .is_ok(),
    }
}

/// Stop the layer: cancel its launch or stop the player. The frame it was
/// opened over keeps the presentation it had when Play was pressed, restored
/// if that frame is restored next.
fn stop_playback(
    state: &mut State,
    op: OpId,
    previous: &NavView,
) -> Task<DomainMessage> {
    use crate::domains::player::{
        messages::PlayerMessage, update::update_player,
    };
    let host = &mut state.domains.ui.state.navigation;
    if let Some((layer, origin)) = host.layer.take()
        && layer == op
    {
        host.stopping = Some((previous.top.id, origin));
    }
    // Navigating away abandons the launch before the player stops, as the
    // player's own Back does not; both stop without a navigation of their own.
    if !std::mem::take(&mut state.domains.ui.state.navigation.backing) {
        state.domains.player.state.begin_playback_attempt();
    }
    state.domains.media.state.pending_resume_position = None;
    // A pending play intent is abandoned with the layer; its late result is
    // dropped inside the play-intent controller (S6).
    crate::domains::ui::playback_ui::intent::back(state);
    update_player(state, PlayerMessage::StopForNavigation).task
}

/// Show `frame` and map its anchor onto the host's own scroll state.
fn restore(
    state: &mut State,
    frame: FrameId,
    anchor: Option<ViewportAnchor>,
    previous: &NavView,
) -> Task<DomainMessage> {
    let host = &mut state.domains.ui.state.navigation;
    let top = host.view.top.clone();
    let opening = host.opening.take();
    let playback = host
        .stopping
        .take()
        .filter(|(caller, _)| *caller == frame)
        .map(|(_, origin)| origin);
    if top.id != frame || std::mem::take(&mut host.quiet) {
        return Task::none();
    }
    // A kept presentation is used once; a search frame keeps its session.
    let visual = host.visuals.get(&frame).cloned();
    if let Some(kept) = host.visuals.get_mut(&frame) {
        kept.origin = None;
    }
    let y = anchor.as_ref().map(|anchor| anchor.offset as f32);
    let Some(visual) = visual else {
        if let Some(origin) = playback {
            state.domains.ui.state.view = view_of(&top);
            return crate::domains::ui::playback_ui::origin::apply(
                state, origin, y,
            );
        }
        // A fresh visit: the opener prepares the surface it opened.
        let view = opening.unwrap_or_else(|| view_of(&top));
        let task = fresh(state, view, &top);
        crate::domains::ui::update_handlers::navigation_updates::prepare_series_selection(state, &top);
        return task;
    };
    let ui = &mut state.domains.ui.state;
    ui.view = visual.view.clone();
    ui.navigation.media_focus.clone_from(&visual.media_focus);
    ui.scope = visual.scope;
    ui.current_library_id = visual.current_library;
    if let Some(origin) = playback {
        state.tab_manager.set_active_tab(visual.tab);
        let task =
            crate::domains::ui::playback_ui::origin::apply(state, origin, y);
        return restore_media_focus(state, task);
    }
    if let Some(origin) = &visual.origin {
        let directory = match previous.top.surface {
            Surface::CollectionMembers { collection } => Some(collection),
            _ => None,
        };
        let task = restore_origin(state, &visual, origin, y, directory);
        return restore_media_focus(state, task);
    }
    // Leaving a search overlay reveals the frame drawn under it.
    if previous.top.surface == Surface::Search
        && !matches!(visual.view, ViewState::Search(_))
        && state.tab_manager.active_tab_id() == visual.tab
    {
        return Task::none();
    }
    let task = redraw(state, &visual, y);
    crate::domains::ui::update_handlers::navigation_updates::prepare_series_selection(state, &top);
    restore_media_focus(state, task)
}

/// Restore the native target after its viewport. The window-scoped focus
/// operation first locates it, so a removed or disabled target cannot blur
/// the fallback action or a text input.
pub(crate) fn restore_media_focus(
    state: &State,
    task: Task<DomainMessage>,
) -> Task<DomainMessage> {
    if !state.interface_mode.is_tenfoot()
        && let Some(id) = &state.domains.ui.state.navigation.media_focus
    {
        return task.chain(crate::common::input_focus::main(id.clone()));
    }
    task
}

/// A new visit of a frame: show the route its opener asked for. A new root
/// is drawn by the host's destination switch.
fn fresh(
    state: &mut State,
    view: ViewState,
    top: &NavFrame,
) -> Task<DomainMessage> {
    let ui = &mut state.domains.ui.state;
    if matches!(top.surface, Surface::Root) {
        ui.view = view_of(top);
        return Task::none();
    }
    let detail =
        crate::domains::ui::shell_ui::tenfoot::detail_scene(&view).is_some();
    ui.view = view;
    if detail && state.interface_mode.is_tenfoot() {
        ui.tenfoot_detail = Default::default();
        return scroll_to(
            ui.tenfoot_detail.scrollable_id.clone(),
            AbsoluteOffset { x: 0.0, y: 0.0 },
        );
    }
    Task::none()
}

/// Return to a frame left for an ordinary child.
fn redraw(
    state: &mut State,
    visual: &FrameVisual,
    y: Option<f32>,
) -> Task<DomainMessage> {
    use crate::domains::ui::{collections, views};
    let library = visual.scope.lib_id().map(|id| id.to_uuid());
    let reset = |state: &mut State| {
        let ui = &mut state.domains.ui.state;
        ui.background_shader_state.reset_to_view_colors(&ui.view);
        ui.background_shader_state.update_depth_lines(
            &ui.view,
            state.window_size.width,
            state.window_size.height,
            library,
        );
    };
    match &visual.view {
        ViewState::Library => {
            let ui = &mut state.domains.ui.state;
            let tab = visual.tab;
            state.tab_manager.set_active_tab_with_scroll(
                tab,
                &mut ui.scroll_manager,
                state.window_size.width,
                &ui.scaled_layout,
            );
            state.tab_manager.set_active_sort(ui.sort_by, ui.sort_order);
            state.tab_manager.refresh_active_tab();
            let scroll = if tab == TabId::Collections {
                collections::restore_collections_scroll(state)
            } else if let Some(grid) = state
                .tab_manager
                .get_tab_mut(tab)
                .and_then(|tab| tab.grid_state_mut())
            {
                // The anchor decides where the grid returns to.
                if let Some(y) = y {
                    grid.scroll_position = y;
                    grid.calculate_visible_range();
                }
                scroll_to::<DomainMessage>(
                    grid.scrollable_id.clone(),
                    AbsoluteOffset {
                        x: 0.0,
                        y: grid.scroll_position,
                    },
                )
            } else {
                Task::none()
            };
            reset(state);
            Task::batch([
                scroll,
                views::library_surface::restore_scroll(state),
                views::tenfoot::prepare_library(state),
            ])
        }
        ViewState::CollectionDetail { collection_id } => {
            reset(state);
            let id = *collection_id;
            collections::restore_collection_detail_scroll(state, id)
                .chain(collections::restore_collection_member_focus(state, id))
        }
        ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. }
        | ViewState::EpisodeDetail { .. } => {
            reset(state);
            let y = y.unwrap_or(0.0);
            if state.interface_mode.is_tenfoot() {
                let ui = &mut state.domains.ui.state;
                ui.tenfoot_detail =
                    visual.tenfoot_detail.clone().unwrap_or_default();
                ui.tenfoot_detail.scroll_y = y;
                return scroll_to(
                    ui.tenfoot_detail.scrollable_id.clone(),
                    AbsoluteOffset { x: 0.0, y },
                );
            }
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_vertical_scroll_px(y);
            scroll_to(
                views::detail::desktop_detail_scrollable_id(),
                AbsoluteOffset { x: 0.0, y },
            )
        }
        _ => {
            reset(state);
            Task::none()
        }
    }
}

/// Return to a frame whose whole presentation was kept.
fn restore_origin(
    state: &mut State,
    visual: &FrameVisual,
    origin: &OriginContext,
    y: Option<f32>,
    directory: Option<CollectionKey>,
) -> Task<DomainMessage> {
    let restored = crate::domains::ui::collection_save::restore_origin(
        state, origin, visual.tab, y,
    );
    let scroll =
        crate::domains::ui::views::library_surface::restore_scroll(state);
    let restore = Task::batch([restored, scroll]);
    match directory {
        Some(collection)
            if matches!(visual.view, ViewState::Library)
                && visual.scope == Scope::Collections
                && visual.tab == TabId::Collections =>
        {
            restore.chain(iced::widget::operation::focus(Id::from(format!(
                "collection-directory:{}",
                CollectionId(collection.0)
            ))))
        }
        _ => restore,
    }
}

// ------------------------------------------------------------- host events

/// Bind the lifecycle's authority now, for the same session restored (D6
/// `AuthorityRestored`): an equal authority is a no-op by contract, so the
/// user's page stays; a new corpus revision is read back.
pub(crate) fn bind(state: &mut State) -> Task<DomainMessage> {
    let authority = authority(state);
    state.domains.ui.state.navigation.bound = authority.clone();
    step(state, NavEvent::Bind { authority })
}

// A logout can arrive while Search is still the caller of a details read.
// Retire its navigation frame in the same update that revokes its results.
pub(crate) fn signed_out(state: &mut State) -> Task<DomainMessage> {
    update_authority(state, None)
}

fn update_authority(
    state: &mut State,
    authority: Option<Authority>,
) -> Task<DomainMessage> {
    let previous = state.domains.ui.state.navigation.bound.clone();
    if previous != authority {
        state.domains.ui.state.navigation.bound = authority.clone();
        let task = step(
            state,
            NavEvent::Bind {
                authority: authority.clone(),
            },
        );
        let identity = |a: &Option<Authority>| {
            a.as_ref().map(|a| (a.account.clone(), a.server.clone()))
        };
        if identity(&previous) != identity(&authority) {
            let host = &mut state.domains.ui.state.navigation;
            host.forget(|_| false);
            host.layer = None;
            host.stopping = None;
            host.permitted = None;
            host.attempts.clear();
        } else if previous.as_ref().map(|a| a.epoch)
            != authority.as_ref().map(|a| a.epoch)
        {
            // A new session leaves no layer whose end could land.
            state.domains.ui.state.navigation.layer = None;
        }
        task
    } else {
        Task::none()
    }
}

/// Bind the current authority and permitted libraries; expire search frames
/// whose session was replaced. Runs after every update.
pub(crate) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let authority = authority(state);
    let mut tasks = Vec::new();
    tasks.push(update_authority(state, authority.clone()));
    // A restore read waits for the repository; answer it once loaded.
    tasks.push(answer_read(state));
    // An attempt begun after the open layer opened plays under it, so its
    // end names that layer; an attempt it replaced under the same layer
    // names none.
    let attempt = state.domains.player.state.playback_attempt;
    let host = &mut state.domains.ui.state.navigation;
    if let Some(op) = host.view.playback
        && host
            .opened
            .is_some_and(|(opened, at)| opened == op && attempt > at)
        && !host.attempts.contains(&(attempt, op))
    {
        host.attempts.retain(|(_, layer)| *layer != op);
        host.attempts.push((attempt, op));
        if host.attempts.len() > MAX_ATTEMPTS {
            host.attempts.remove(0);
        }
    }
    let permitted = state
        .content_access
        .as_ref()
        .filter(|_| authority.is_some())
        .map(|access| {
            access
                .permitted_library_ids
                .iter()
                .map(|id| LibraryKey(id.to_uuid()))
                .collect::<Vec<_>>()
        });
    if let Some(libraries) = permitted
        && state.domains.ui.state.navigation.permitted.as_ref()
            != Some(&libraries)
    {
        state.domains.ui.state.navigation.permitted = Some(libraries.clone());
        tasks.push(step(state, NavEvent::Permitted { libraries }));
    }
    let generation = state.domains.search.state.generation;
    let top = state.domains.ui.state.navigation.view.top.id;
    let expired: Vec<FrameId> = state
        .domains
        .ui
        .state
        .navigation
        .visuals
        .iter()
        .filter(|(frame, visual)| {
            **frame != top && visual.search.is_some_and(|g| g != generation)
        })
        .map(|(frame, _)| *frame)
        .collect();
    for frame in expired {
        state.domains.ui.state.navigation.visuals.remove(&frame);
        tasks.push(step(state, NavEvent::Expire { frame }));
    }
    Task::batch(tasks)
}

/// Open `view` above the frame on top.
pub fn open(
    state: &mut State,
    view: ViewState,
    destination: Option<NavDestination>,
) -> Option<Task<DomainMessage>> {
    let caller = state.domains.ui.state.navigation.caller();
    open_from(state, caller, view, destination)
}

/// Open `view` above the frame `caller` names, if it is still on top (I2).
/// Returns `None` when the controller dropped the open.
pub(crate) fn open_from(
    state: &mut State,
    caller: CallerToken,
    view: ViewState,
    destination: Option<NavDestination>,
) -> Option<Task<DomainMessage>> {
    if state.domains.ui.state.navigation.caller() != caller {
        return None;
    }
    match view {
        ViewState::SeasonDetail {
            series_id,
            season_id,
        } => {
            let episode = current_episode(state)
                .filter(|episode| episode.series_id == series_id)
                .map(|episode| MediaKey(episode.id.to_uuid()));
            return Some(navigate_series(
                state,
                series_id,
                SeriesSelection {
                    season: MediaKey(season_id.to_uuid()),
                    episode,
                },
                if episode.is_some() {
                    SeriesNavigation::Parent
                } else {
                    SeriesNavigation::Open
                },
            ));
        }
        ViewState::SeriesDetail { series_id } => {
            if let Surface::Detail { item } =
                state.domains.ui.state.navigation.view.top.surface
                && item.kind == ItemKind::Season
                && item.series == Some(MediaKey(series_id.to_uuid()))
            {
                return Some(navigate_series(
                    state,
                    series_id,
                    SeriesSelection {
                        season: item.media,
                        episode: None,
                    },
                    SeriesNavigation::Parent,
                ));
            }
            if let Some(episode) = current_episode(state)
                .filter(|episode| episode.series_id == series_id)
            {
                return Some(navigate_series(
                    state,
                    series_id,
                    SeriesSelection {
                        season: MediaKey(episode.season_id.to_uuid()),
                        episode: Some(MediaKey(episode.id.to_uuid())),
                    },
                    SeriesNavigation::Parent,
                ));
            }
            if let Some(season) = selected_season(state, series_id) {
                let episode = crate::domains::media::selectors::select_next_episode_for_series(state, series_id).map(|id| MediaKey(id.to_uuid()));
                return Some(navigate_series(
                    state,
                    series_id,
                    SeriesSelection {
                        season: MediaKey(season.to_uuid()),
                        episode,
                    },
                    SeriesNavigation::Open,
                ));
            }
        }
        ViewState::EpisodeDetail { episode_id } => {
            if let Ok(ferrex_model::Media::Episode(episode)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Episode(episode_id))
            {
                let selection = SeriesSelection {
                    season: MediaKey(episode.season_id.to_uuid()),
                    episode: Some(MediaKey(episode_id.to_uuid())),
                };
                if current_episode(state).is_some_and(|current| {
                    current.series_id == episode.series_id
                }) {
                    return Some(navigate_series(
                        state,
                        episode.series_id,
                        selection,
                        SeriesNavigation::Sibling,
                    ));
                }
                if matches!(state.domains.ui.state.navigation.view.top.surface, Surface::Detail { item } if item.kind == ItemKind::Series && item.media.0 == episode.series_id.to_uuid())
                {
                    drop(navigate_series(
                        state,
                        episode.series_id,
                        selection,
                        SeriesNavigation::Open,
                    ));
                }
            }
        }
        _ => {}
    }
    let surface = surface_of(state, &view);
    let caller = state.domains.ui.state.navigation.caller();
    open_surface(state, caller, surface, view, destination)
}

/// Selected season on the series frame, or the next-up season on its first visit.
pub fn selected_season(state: &State, series_id: SeriesID) -> Option<SeasonID> {
    let top = &state.domains.ui.state.navigation.view.top;
    if matches!(top.surface, Surface::Detail { item } if item.kind == ItemKind::Series && item.media.0 == series_id.to_uuid())
        && let Some(selection) =
            ferrex_presentation::navigation::series_selection(top)
    {
        let season = SeasonID(selection.season.0);
        if matches!(state.domains.ui.state.repo_accessor.get(&MediaID::Season(season)), Ok(ferrex_model::Media::Season(row)) if row.series_id == series_id)
        {
            return Some(season);
        }
    }
    let accessor = &state.domains.ui.state.repo_accessor;
    if let Some(id) =
        crate::domains::media::selectors::select_next_episode_for_series(
            state, series_id,
        )
        && let Ok(ferrex_model::Media::Episode(episode)) =
            accessor.get(&MediaID::Episode(id))
    {
        return Some(episode.season_id);
    }
    let mut seasons = accessor.get_series_seasons(&series_id).ok()?;
    seasons.sort_by_key(|season| {
        ferrex_presentation::detail_page::season_order(u32::from(
            season.season_number.value(),
        ))
    });
    seasons.first().map(|season| season.id)
}

fn current_episode(
    state: &State,
) -> Option<Box<ferrex_model::EpisodeReference>> {
    let Surface::Detail { item } =
        state.domains.ui.state.navigation.view.top.surface
    else {
        return None;
    };
    if item.kind != ItemKind::Episode {
        return None;
    }
    match state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Episode(EpisodeID(item.media.0)))
        .ok()?
    {
        ferrex_model::Media::Episode(episode) => Some(episode),
        _ => None,
    }
}

fn navigate_series(
    state: &mut State,
    series_id: SeriesID,
    selection: SeriesSelection,
    action: SeriesNavigation,
) -> Task<DomainMessage> {
    // Selecting another season can keep the same frame, but never its popup.
    state.domains.ui.state.navigation.detail_menu = None;
    let caller = state.domains.ui.state.navigation.caller();
    let anchor = leave_top(state);
    // Selection changes restore the same series frame immediately. Record
    // its current viewport before that restore, just as an ordinary Open
    // does. A playing caller keeps the anchor captured when Play began.
    if !state.domains.ui.state.navigation.playing() {
        let focus = state.domains.ui.state.navigation.view.top.focus.clone();
        drop(step(
            state,
            NavEvent::Observe {
                caller,
                anchor,
                focus,
            },
        ));
    }
    let Surface::Detail { item: series } =
        surface_of(state, &ViewState::SeriesDetail { series_id })
    else {
        return Task::none();
    };
    state.domains.ui.state.navigation.opening =
        Some(if action == SeriesNavigation::Sibling {
            ViewState::EpisodeDetail {
                episode_id: EpisodeID(selection.episode.unwrap().0),
            }
        } else {
            ViewState::SeriesDetail { series_id }
        });
    let task = step(
        state,
        NavEvent::SeriesNavigate {
            caller,
            series,
            selection,
            action,
        },
    );
    state.domains.ui.state.navigation.opening = None;
    task
}

/// C's ordinary queue return hook, after closing its player layer.
pub fn return_to_series(
    state: &mut State,
    episode_id: EpisodeID,
) -> Task<DomainMessage> {
    let Ok(ferrex_model::Media::Episode(episode)) = state
        .domains
        .ui
        .state
        .repo_accessor
        .get(&MediaID::Episode(episode_id))
    else {
        return Task::none();
    };
    navigate_series(
        state,
        episode.series_id,
        SeriesSelection {
            season: MediaKey(episode.season_id.to_uuid()),
            episode: Some(MediaKey(episode_id.to_uuid())),
        },
        SeriesNavigation::Parent,
    )
}

/// Fenced queue exit: the captured caller and player layer must still be active.
pub fn return_to_series_from(
    state: &mut State,
    episode_id: EpisodeID,
    caller: CallerToken,
    layer: Option<OpId>,
) -> Task<DomainMessage> {
    let view = state.domains.ui.state.navigation.view();
    if view.caller != caller || view.playback != layer {
        return Task::none();
    }
    return_to_series(state, episode_id)
}

/// Names the actual frame Back reveals, including direct Home/search entry.
pub fn back_label(state: &State) -> String {
    if crate::domains::ui::connections::credits::back_to_cover(state).is_some()
    {
        return "Back to poster".into();
    }
    if crate::domains::ui::connections::back_returns_here(state) {
        return "Back to Connections".into();
    }
    let below = state.domains.ui.state.navigation.view.below.as_ref();
    let title = below
        .map(|frame| match frame.surface {
            Surface::Detail { item } => {
                let media = match item.kind {
                    ItemKind::Movie => MediaID::Movie(MovieID(item.media.0)),
                    ItemKind::Series => MediaID::Series(SeriesID(item.media.0)),
                    ItemKind::Season => MediaID::Season(SeasonID(item.media.0)),
                    ItemKind::Episode => {
                        MediaID::Episode(EpisodeID(item.media.0))
                    }
                };
                state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&media)
                    .ok()
                    .map(|media| match media {
                        ferrex_model::Media::Movie(movie) => {
                            movie.title.to_string()
                        }
                        ferrex_model::Media::Series(series) => {
                            series.title.to_string()
                        }
                        ferrex_model::Media::Season(season) => {
                            season.details.name.clone()
                        }
                        ferrex_model::Media::Episode(episode) => {
                            episode.details.name.clone()
                        }
                    })
                    .unwrap_or_else(|| "details".into())
            }
            Surface::Search => state
                .domains
                .ui
                .state
                .search_sessions
                .workspace
                .title()
                .into(),
            Surface::CollectionMembers { collection } => {
                crate::domains::ui::collections::collections_tab(state)
                    .and_then(|tab| tab.summary(CollectionId(collection.0)))
                    .map(|summary| summary.title.clone())
                    .unwrap_or_else(|| "collection".into())
            }
            _ => match frame.destination {
                NavDestination::Home => "Home",
                NavDestination::Libraries => "library",
                NavDestination::Collections => "Collections",
                NavDestination::Search => "Search",
                NavDestination::Channels => "Channels",
                NavDestination::Account => "Account",
            }
            .into(),
        })
        .unwrap_or_else(|| "Home".into());
    format!("Back to {title}")
}

fn open_surface(
    state: &mut State,
    caller: CallerToken,
    surface: Surface,
    view: ViewState,
    destination: Option<NavDestination>,
) -> Option<Task<DomainMessage>> {
    let current = state.domains.ui.state.navigation.caller() == caller;
    let anchor = if current { leave_top(state) } else { None };
    let before = state.domains.ui.state.navigation.view.top.id;
    state.domains.ui.state.navigation.opening = Some(view);
    let task = step(
        state,
        NavEvent::Open {
            caller,
            surface,
            destination,
            anchor,
            focus: None,
        },
    );
    state.domains.ui.state.navigation.opening = None;
    (state.domains.ui.state.navigation.view.top.id != before).then_some(task)
}

/// Open a search frame for the overlay that is showing, or keep the one on
/// top, so a result's child returns to it; `origin` is the whole
/// presentation the overlay is drawn with. Returns the frame's token.
pub(crate) fn open_search_frame(
    state: &mut State,
    caller: CallerToken,
    origin: OriginContext,
) -> Option<CallerToken> {
    let on_top = state.domains.ui.state.navigation.view.top.surface
        == Surface::Search
        && state.domains.ui.state.navigation.caller() == caller;
    if !on_top {
        let view = state.domains.ui.state.view.clone();
        drop(open_surface(state, caller, Surface::Search, view, None)?);
    }
    let (mut visual, _) = leave(state);
    visual.origin = Some(origin);
    visual.search = Some(state.domains.search.state.generation);
    let host = &mut state.domains.ui.state.navigation;
    let top = host.view.top.id;
    host.remember(top, visual);
    Some(host.caller())
}

/// Keep `origin` as the presentation the frame just left returns with.
pub(crate) fn keep_origin_below(state: &mut State, origin: OriginContext) {
    let host = &mut state.domains.ui.state.navigation;
    if let Some(below) = host.view.below.as_ref().map(|frame| frame.id)
        && let Some(visual) = host.visuals.get_mut(&below)
    {
        visual.origin = Some(origin);
    }
}

/// A destination was chosen. The host's destination switch has drawn it.
pub(crate) fn select_destination(
    state: &mut State,
    destination: NavDestination,
    anchor: Option<ViewportAnchor>,
) -> Task<DomainMessage> {
    step(
        state,
        NavEvent::SelectDestination {
            destination,
            anchor,
            focus: None,
        },
    )
}

/// The anchor of the frame on top, recorded before the host leaves it.
pub(crate) fn leaving(state: &mut State) -> Option<ViewportAnchor> {
    leave_top(state)
}

/// The destination the current root view shows.
pub(crate) fn current_root(state: &State) -> NavDestination {
    root_destination(&state.domains.ui.state.view, state.domains.ui.state.scope)
}

/// Home was pressed, or the player asked for Home after it stopped.
pub(crate) fn home(state: &mut State) -> Task<DomainMessage> {
    let anchor = leave_top(state);
    step(
        state,
        NavEvent::Home {
            anchor,
            focus: None,
        },
    )
}

/// Back was pressed, after the host closed its own modal layers.
pub(crate) fn back(
    state: &mut State,
    source: BackSource,
) -> Task<DomainMessage> {
    if let Some(task) =
        crate::domains::ui::playback_ui::background::back(state, false)
    {
        return task;
    }
    if let Some(action) = crate::domains::ui::channels::broadcast::back(state) {
        return action.task;
    }
    let anchor = leave_top(state);
    state.domains.ui.state.navigation.backing = true;
    let task = step(
        state,
        NavEvent::Back {
            source,
            context: BackContext::default(),
            anchor,
            focus: None,
        },
    );
    state.domains.ui.state.navigation.backing = false;
    task
}

/// The host surface `frame` showed has ended on its own.
pub(crate) fn expire(state: &mut State, frame: FrameId) -> Task<DomainMessage> {
    state.domains.ui.state.navigation.visuals.remove(&frame);
    step(state, NavEvent::Expire { frame })
}

/// Playback was admitted from the frame `caller` names (D15). `origin` is
/// that frame's presentation, restored when the layer ends.
pub(crate) fn play_started(
    state: &mut State,
    caller: CallerToken,
    origin: PlaybackOrigin,
    anchor: Option<ViewportAnchor>,
) {
    if state.domains.ui.state.navigation.playing() {
        return;
    }
    if state.domains.ui.state.navigation.caller() == caller {
        leave_top(state);
    }
    drop(step(
        state,
        NavEvent::PlayStarted {
            caller,
            anchor,
            focus: None,
        },
    ));
    let attempt = state.domains.player.state.playback_attempt;
    let host = &mut state.domains.ui.state.navigation;
    if let Some(op) = host.view.playback {
        host.layer = Some((op, origin));
        host.opened = Some((op, attempt));
    }
}

/// The playback layer player attempt `attempt` played under: the one
/// recorded while it played, or, for the attempt that just finished with no
/// later one begun, the layer open now. `None` when the attempt had none (a
/// refused or late Play) or a later attempt replaced it under its layer.
pub(crate) fn layer_of(state: &State, attempt: u64) -> Option<OpId> {
    let host = &state.domains.ui.state.navigation;
    host.attempts
        .iter()
        .find(|(recorded, _)| *recorded == attempt)
        .map(|(_, op)| *op)
        .or_else(|| {
            (state.domains.player.state.last_finished_attempt == Some(attempt))
                .then_some(host.view.playback)
                .flatten()
        })
}

/// The layer of the playback that just stopped: the finished attempt's, or
/// the running one's.
pub(crate) fn stopped_layer(state: &State) -> Option<OpId> {
    let player = &state.domains.player.state;
    player
        .last_finished_attempt
        .and_then(|attempt| layer_of(state, attempt))
        .or_else(|| layer_of(state, player.playback_attempt))
}

/// The playback layer `layer` ended (Stop, end of file, an exit). Rust
/// drops the end of a layer that is no longer open (I2); `None` is the end
/// of a playback that had no layer.
pub(crate) fn playback_ended(
    state: &mut State,
    layer: Option<OpId>,
) -> Task<DomainMessage> {
    let host = &mut state.domains.ui.state.navigation;
    let Some(op) = layer else {
        // No layer was opened (Play was refused or dropped as late): show
        // the frame on top again in place of the player.
        if matches!(
            state.domains.ui.state.view,
            ViewState::Player
                | ViewState::LoadingVideo { .. }
                | ViewState::VideoError { .. }
        ) {
            let host = &state.domains.ui.state.navigation;
            let top = host.view.top.clone();
            let anchor = top.anchor.clone();
            let previous = host.view.clone();
            return restore(state, top.id, anchor, &previous);
        }
        return Task::none();
    };
    let caller = host.view.top.id;
    if host.view.playback == Some(op)
        && let Some((layer, origin)) = host.layer.take()
    {
        if layer == op {
            host.stopping = Some((caller, origin));
        } else {
            host.layer = Some((layer, origin));
        }
    }
    step(state, NavEvent::PlaybackEnded { op })
}

/// A channel exit, or a player that stopped itself before Home, closed the
/// layer `layer` and draws its own surface: the layer ends without
/// restoring its caller's presentation. Returns whether it ended; Rust
/// drops the end of a layer that is no longer open (I2).
pub(crate) fn abandon_playback(state: &mut State, layer: Option<OpId>) -> bool {
    let host = &mut state.domains.ui.state.navigation;
    let Some(op) = layer else {
        return true;
    };
    if host.view.playback != Some(op) {
        return false;
    }
    host.layer = None;
    host.quiet = true;
    drop(step(state, NavEvent::PlaybackEnded { op }));
    state.domains.ui.state.navigation.quiet = false;
    true
}

/// Open the ten-foot shell's desktop editor as a frame over the frame on top.
pub(crate) fn open_editor(state: &mut State) -> Task<DomainMessage> {
    let caller = state.domains.ui.state.navigation.caller();
    let view = state.domains.ui.state.view.clone();
    open_surface(state, caller, Surface::Editor, view, None)
        .unwrap_or_else(Task::none)
}

/// Return to `frame`, dropping the frames above it; `None` when the frame is
/// gone (the controller started over after an account or server change).
pub(crate) fn return_to(
    state: &mut State,
    frame: FrameId,
) -> Option<Task<DomainMessage>> {
    if !state
        .domains
        .ui
        .state
        .navigation
        .visuals
        .contains_key(&frame)
    {
        return None;
    }
    let mut tasks = Vec::new();
    for _ in 0..ferrex_presentation::navigation::MAX_FRAMES {
        let view = state.domains.ui.state.navigation.view.clone();
        if view.top.id == frame || view.depth <= 1 {
            break;
        }
        if view.below.as_ref().is_some_and(|below| below.id == frame) {
            tasks.push(back(state, BackSource::Explicit));
            break;
        }
        // Frames opened above the caller since end with it.
        state.domains.ui.state.navigation.quiet = true;
        drop(step(state, NavEvent::Expire { frame: view.top.id }));
        state.domains.ui.state.navigation.quiet = false;
    }
    Some(Task::batch(tasks))
}

/// Open a personal channel board as a frame over the frame on top, shown
/// under Channels; the host's Channels switch draws it.
pub(crate) fn open_channel_board(state: &mut State) -> Task<DomainMessage> {
    let caller = state.domains.ui.state.navigation.caller();
    let Some(opened) = open_surface(
        state,
        caller,
        Surface::Editor,
        ViewState::Channels,
        Some(NavDestination::Channels),
    ) else {
        return Task::none();
    };
    let drawn =
        super::destinations::select(state, super::Destination::Channels);
    Task::batch([opened, drawn.task])
}

/// Open settings as a frame over the frame on top; inside the ten-foot
/// shell's editor frame (or settings already on top) the route changes in
/// place.
pub(crate) fn open_settings(state: &mut State) -> Task<DomainMessage> {
    let top = state.domains.ui.state.navigation.view.top.surface;
    if matches!(top, Surface::Editor | Surface::Settings) {
        state.domains.ui.state.view = ViewState::UserSettings;
        return Task::none();
    }
    open(state, ViewState::UserSettings, None).unwrap_or_else(|| {
        state.domains.ui.state.view = ViewState::UserSettings;
        Task::none()
    })
}

/// Open the server console, which stands where the settings do.
pub(crate) fn open_console(state: &mut State) -> Task<DomainMessage> {
    let opened = open_settings(state);
    state.domains.ui.state.view = ViewState::Console;
    opened
}

/// Draw `views[0]` on the root and open each later view above the one
/// before it, as the host's openers do.
#[doc(hidden)]
pub fn stack(state: &mut State, views: &[ViewState]) {
    // Bind first, as the top-level update does after every message.
    drop(synchronize(state));
    if let Some((root, rest)) = views.split_first() {
        state.domains.ui.state.view = root.clone();
        for view in rest {
            // A root route above a frame is a channel child of it.
            if surface_of(state, view) == Surface::Root {
                let caller = state.domains.ui.state.navigation.caller();
                drop(open_surface(
                    state,
                    caller,
                    Surface::Editor,
                    view.clone(),
                    Some(root_destination(view, state.domains.ui.state.scope)),
                ));
            } else {
                drop(open(state, view.clone(), None));
            }
        }
    }
}

/// The host route of the frame Back returns to.
#[doc(hidden)]
pub fn below_view(state: &State) -> Option<ViewState> {
    let host = &state.domains.ui.state.navigation;
    let below = host.view.below.as_ref()?;
    host.visuals
        .get(&below.id)
        .map(|visual| visual.view.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// S10 after many detail visits: the live root keeps what it drew, so
    /// Back to it still maps its anchor; a popped frame's visual goes with it.
    #[tokio::test]
    async fn the_live_root_keeps_its_visual_through_many_detail_visits() {
        let mut state = State::new("http://127.0.0.1:9".into());
        stack(&mut state, &[ViewState::Library]);
        let root = state.domains.ui.state.navigation.view.top.id;
        for n in 0..(MAX_VISUALS as u128 + 2) {
            let movie = MovieID(Uuid::from_u128(n + 1));
            drop(open(
                &mut state,
                ViewState::MovieDetail { movie_id: movie },
                None,
            ));
            drop(back(&mut state, BackSource::System));
            assert_eq!(state.domains.ui.state.navigation.view.top.id, root);
        }
        let host = &state.domains.ui.state.navigation;
        assert!(
            host.visuals.contains_key(&root),
            "the live root's visual is never evicted"
        );
        assert!(
            host.visuals.len() <= 2,
            "popped frames' visuals are dropped: {}",
            host.visuals.len()
        );
    }
}

/// Close only the presentation layer while the current music attempt plays.
pub(crate) fn hide_listening(state: &mut State) -> Task<DomainMessage> {
    let layer = state.domains.ui.state.navigation.view.playback;
    playback_ended(state, layer)
}

/// Reopening a music player reuses the decoder attempt. Associate this
/// attempt with the new caller, including when it was previously minimized.
pub(crate) fn show_listening(state: &mut State) {
    super::super::playback_ui::origin::capture(state);
    let attempt = state.domains.player.state.playback_attempt;
    let host = &mut state.domains.ui.state.navigation;
    if let Some(op) = host.view.playback {
        host.attempts.retain(|(at, _)| *at != attempt);
        host.attempts.push((attempt, op));
        if host.attempts.len() > MAX_ATTEMPTS {
            host.attempts.remove(0);
        }
    }
    state.domains.ui.state.view = ViewState::Player;
}
