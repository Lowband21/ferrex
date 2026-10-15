//! Reducer-owned Home transport and viewport binding. No canonical reads.
pub mod channels;
pub mod layout;
use super::{
    demand::{
        self, CountState, Demand, Failure, Flight, LoadedWindow,
        PresentationGaps, RowKey, RowResult, RowViewport,
    },
    geometry,
    presentation::{Member, PlaybackTarget},
};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::{
        library_ui::{
            LibraryUiMessage, all_libraries, query_state::FilterDraft,
        },
        shell_ui::Scope,
        tabs::{TabId, TabState},
        types::ViewState,
        views::{
            library_surface::card_summaries,
            virtual_carousel::{CarouselConfig, CarouselKey},
        },
    },
    state::State,
};
use ferrex_core::{
    api::types::{
        catalog_indices::CatalogIndexEntry,
        collection_authoring::CollectionBrowseQuery, home_rows::*,
    },
    player_prelude::{ImageRequest, ImageSize, LibraryType, MediaID},
};
use ferrex_player_api::{
    home_rows::{HomeRowsRequest, HomeRowsResponse},
    media_cards::CardSessionFence,
};
use iced::Task;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    ops::Range,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Debug, Default)]
pub struct Controller {
    pub channel_rows: channels::StateData,
    pub layout: layout::StateData,
    pub actions: super::actions::StateData,
    pub rows: demand::State,
    authority: Option<ContentTaskAuthority>,
    fence: Option<CardSessionFence>,
    active: bool,
    image_at: Option<Instant>,
    refresh_required: bool,
    pub(super) measurements: Option<geometry::Report>,
    pending_scroll: Option<f32>,
}
#[derive(Debug, Clone)]
pub struct Read {
    flight: Flight,
    request: HomeRowsRequest,
    authority: ContentTaskAuthority,
}
#[derive(Debug, Clone)]
pub struct ReadFailure {
    status: Option<u16>,
}
impl From<ferrex_player_foundation::repository::RepositoryError>
    for ReadFailure
{
    fn from(
        error: ferrex_player_foundation::repository::RepositoryError,
    ) -> Self {
        use ferrex_player_foundation::repository::RepositoryError;
        let status = match error {
            RepositoryError::HttpStatus { status, .. } => Some(status),
            _ => None,
        };
        Self { status }
    }
}
#[derive(Debug, Clone)]
pub enum Message {
    Channels(channels::Message),
    LayoutLoaded(
        layout::Read,
        Result<ferrex_player_api::home_layout::HomeLayoutReadResponse, String>,
    ),
    RetryLayout,
    LayoutVisible(layout::DesktopVisibility),
    Loaded(Read, Result<HomeRowsResponse, ReadFailure>),
    Retry(Option<RowKey>),
    Wake(Uuid, u64),
    Measured(geometry::Report),
}
#[derive(Debug, Clone)]
pub struct RowSpec {
    pub key: RowKey,
    pub title: &'static str,
    pub wire: HomeRowKey,
    pub query: Option<CollectionBrowseQuery>,
}
pub fn active(state: &State) -> bool {
    matches!(state.domains.ui.state.view, ViewState::Library)
        && state.domains.ui.state.scope == Scope::Home
        && managed(state)
}
pub fn managed(state: &State) -> bool {
    state.design_preview.is_none()
}
pub fn controller(state: &State) -> &Controller {
    &state.domains.ui.state.home_rows
}
fn controller_mut(state: &mut State) -> &mut Controller {
    &mut state.domains.ui.state.home_rows
}
/// Explicit Home selection starts a new visit. Exact Back bypasses this entry
/// and restores the existing shell/tab owner and its retained Home visit.
pub fn start_visit(state: &mut State) {
    channels::start_visit(state);
    layout::revoke(state);
    card_summaries::release_home(state);
    let home = controller_mut(state);
    home.rows.revoke();
    home.image_at = None;
    home.refresh_required = false;
    home.pending_scroll = None;
    home.actions = Default::default();
}
pub fn invalidate(state: &mut State) {
    layout::invalidate(state);
    card_summaries::release_home(state);
    let home = controller_mut(state);
    home.rows.invalidate();
    home.image_at = None;
    home.refresh_required = false;
    home.actions = Default::default();
}
pub fn specs(state: &State) -> Vec<RowSpec> {
    let mut rows = vec![
        (
            CarouselKey::Custom("ContinueWatching"),
            "Continue Watching",
            HomeRowKey::ContinueWatching,
        ),
        (
            CarouselKey::Custom("RecentlyAddedMovies"),
            "Recently Added Movies",
            HomeRowKey::RecentlyAddedMovies,
        ),
        (
            CarouselKey::Custom("RecentlyAddedSeries"),
            "Recently Added Series",
            HomeRowKey::RecentlyAddedSeries,
        ),
        (
            CarouselKey::Custom("RecentlyReleasedMovies"),
            "Recently Released Movies",
            HomeRowKey::RecentlyReleasedMovies,
        ),
        (
            CarouselKey::Custom("RecentlyReleasedSeries"),
            "Recently Released Series",
            HomeRowKey::RecentlyReleasedSeries,
        ),
    ]
    .into_iter()
    .map(|(carousel, title, wire)| RowSpec {
        key: RowKey {
            carousel,
            query: "home-v1".into(),
        },
        title,
        wire,
        query: None,
    })
    .filter(|spec| {
        !(state.interface_mode.is_tenfoot()
            && spec.wire == HomeRowKey::ContinueWatching)
            && controller(state).rows.count(&spec.key) != CountState::Empty
    })
    .collect::<Vec<_>>();
    let Some(grant) = state
        .content_access
        .as_ref()
        .filter(|g| g.is_current_at(chrono::Utc::now()))
    else {
        return rows;
    };
    for (id, kind) in state.tab_manager.library_info() {
        if !grant.permitted_library_ids.contains(id) {
            continue;
        }
        let (carousel, title, media_kind) = match kind {
            LibraryType::Movies => (
                CarouselKey::LibraryMovies(id.0),
                "Movies",
                HomeLibraryMediaKind::Movie,
            ),
            LibraryType::Series => (
                CarouselKey::LibrarySeries(id.0),
                "TV Shows",
                HomeLibraryMediaKind::Series,
            ),
        };
        let query = match state.tab_manager.get_tab(TabId::Library(*id)) {
            Some(TabState::Library(tab)) => {
                let (sort, order) = tab.sort();
                // Draft controls belong to the library editor until Apply.
                let filters = tab
                    .query
                    .submitted
                    .clone()
                    .or_else(|| {
                        tab.query
                            .applied
                            .as_ref()
                            .filter(|applied| {
                                applied.authority.is_current(state)
                            })
                            .map(|applied| applied.filters.clone())
                    })
                    .unwrap_or_else(|| {
                        FilterDraft::default().spec(
                            tab.library_type,
                            sort,
                            order,
                        )
                    });
                Some(all_libraries::expected_query(&filters, &[*id]))
            }
            _ => None,
        };
        let Ok(bytes) = serde_json::to_vec(&query) else {
            continue;
        };
        let hash = format!("{:x}", Sha256::digest(bytes));
        rows.push(RowSpec {
            key: RowKey {
                carousel,
                query: hash,
            },
            title,
            wire: HomeRowKey::Library {
                library_id: *id,
                media_kind,
            },
            query,
        });
    }
    rows
}
pub fn section_height(state: &State) -> f32 {
    use crate::infra::constants::virtual_carousel::layout as vcl;
    let layout = &state.domains.ui.state.scaled_layout;
    layout.row_height
        + (vcl::HEADER_HEIGHT_EST + vcl::HEADER_SCROLL_SPACING) * layout.scale
}
pub fn vertical(state: &State) -> Range<f32> {
    if state.interface_mode.is_tenfoot() {
        return crate::domains::ui::views::tenfoot::home::vertical(state);
    }
    let (top, height) = match state.tab_manager.get_tab(TabId::Home) {
        Some(TabState::Home(tab)) => {
            (tab.focus.scroll_y, tab.focus.viewport_height)
        }
        _ => (0.0, 0.0),
    };
    let height = if height > 0.0 {
        height
    } else {
        state.window_size.height.max(1.0)
    };
    top..top + height
}
pub fn demand(state: &State, specs: &[RowSpec]) -> Vec<Demand> {
    if state.interface_mode.is_tenfoot() {
        return crate::domains::ui::views::tenfoot::home::demands(state, specs);
    }
    let sections = geometry::sections(state, specs, geometry::width(state));
    demand::plan(
        specs.iter().zip(sections).map(|(spec, section)| {
            let vc = state
                .domains
                .ui
                .state
                .carousel_registry
                .get(&spec.key.carousel);
            let (visible, before, after) = vc.map_or((0..0, 0, 0), |vc| {
                // Widget visible_range already contains overscan. Derive the actual
                // visible interval from horizontal geometry before planning priority.
                let stride = (vc.item_width + vc.item_spacing).max(1.0);
                let start = (vc.scroll_x / stride).floor().max(0.0) as usize;
                let end = ((vc.scroll_x + vc.viewport_width) / stride)
                    .ceil()
                    .max(0.0) as usize;
                (
                    start..end.max(start + 1),
                    vc.overscan_before,
                    vc.overscan_after,
                )
            });
            RowViewport {
                row: spec.key.clone(),
                top: section.top,
                height: section.height,
                count: controller(state).rows.count(&spec.key),
                visible,
                overscan_before: before,
                overscan_after: after,
            }
        }),
        vertical(state),
    )
}
pub fn initialize(state: &mut State) {
    if state.interface_mode.is_tenfoot() || layout::sources_supported(state) {
        // The leaf owns its logical row windows and viewport. Do not project
        // ordinary desktop carousel geometry into the ten-foot service visit.
        return;
    }
    let width = state.window_size.width.max(1.0);
    let scale = state.domains.ui.state.scaled_layout.scale;
    let specs = specs(state);
    let ordered = specs
        .iter()
        .map(|spec| spec.key.carousel.clone())
        .collect::<Vec<_>>();
    let sections = geometry::sections(state, &specs, geometry::width(state));
    let cf = &state.domains.ui.state.carousel_focus;
    let preferred = if cf.should_prefer_hover(Instant::now(), crate::infra::constants::virtual_carousel::focus::HOVER_SWITCH_WINDOW_MS) {
        cf.hovered_key.clone()
    } else { cf.keyboard_active_key.clone() };
    let mut anchor_scroll = None;
    if let Some(TabState::Home(tab)) =
        state.tab_manager.get_tab_mut(TabId::Home)
    {
        let replacement = tab
            .focus
            .active_carousel
            .as_ref()
            .and_then(|key| {
                tab.focus.ordered_keys.iter().position(|old| old == key)
            })
            .and_then(|index| {
                tab.focus
                    .ordered_keys
                    .iter()
                    .skip(index + 1)
                    .find(|old| ordered.contains(old))
                    .cloned()
            });
        tab.focus.ordered_keys = ordered;
        let height = if tab.focus.viewport_height > 0.0 {
            tab.focus.viewport_height
        } else {
            state.window_size.height
        };
        let scroll = geometry::anchored_scroll(
            &tab.focus.section_geometry,
            &sections,
            preferred.as_ref().or(tab.focus.active_carousel.as_ref()),
            tab.focus.scroll_y,
            height,
        );
        if (scroll - tab.focus.scroll_y).abs() > 0.5 {
            tab.focus.vertical_animator.cancel();
            tab.focus.scroll_y = scroll;
            anchor_scroll = Some(scroll);
        }
        tab.focus.section_geometry = sections;
        if tab
            .focus
            .active_carousel
            .as_ref()
            .is_none_or(|key| !tab.focus.ordered_keys.contains(key))
        {
            tab.focus.active_carousel =
                replacement.or_else(|| tab.focus.ordered_keys.first().cloned());
        }
    }
    if state
        .domains
        .ui
        .state
        .carousel_focus
        .keyboard_active_key
        .as_ref()
        .is_some_and(|key| !specs.iter().any(|spec| &spec.key.carousel == key))
        && let Some(TabState::Home(tab)) =
            state.tab_manager.get_tab(TabId::Home)
    {
        state
            .domains
            .ui
            .state
            .carousel_focus
            .set_keyboard_active(tab.focus.active_carousel.clone());
    }
    if let Some(scroll) = anchor_scroll {
        controller_mut(state).pending_scroll = Some(scroll);
        state
            .domains
            .ui
            .state
            .background_shader_state
            .set_vertical_scroll_px(scroll);
    }
    for spec in specs {
        // The native scroll callback owns an existing carousel's viewport.
        // Reconciliation updates data/config without replacing that width with
        // the outer window or clamping a retained end position to it.
        let width = state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&spec.key.carousel)
            .map_or(width, |vc| vc.viewport_width);
        // Unknown count readiness must not clamp the retained horizontal origin
        // to zero while exact Back waits for a fresh count at the same scroll.
        let total = controller(state)
            .rows
            .count(&spec.key)
            .total()
            .unwrap_or_else(|| {
                state
                    .domains
                    .ui
                    .state
                    .carousel_registry
                    .get(&spec.key.carousel)
                    .map_or(0, |vc| vc.total_items)
            });
        state.domains.ui.state.carousel_registry.ensure_default(
            spec.key.carousel,
            total,
            width,
            CarouselConfig::poster_defaults(),
            scale,
        );
    }
}
pub fn member<'a>(
    state: &'a State,
    key: &RowKey,
    index: usize,
) -> Option<&'a Member> {
    let home = controller(state);
    if !active(state)
        || home.authority.as_ref().is_none_or(|a| !a.is_current(state))
        || home.fence.as_ref().is_some_and(|f| !f.is_current())
    {
        return None;
    }
    let loaded = home.rows.loaded(key)?;
    loaded
        .members
        .get(index.checked_sub(loaded.window.range.start)?)
}
pub fn member_for_poster(
    state: &State,
    poster: &crate::infra::shader_widgets::poster::PosterInstanceKey,
) -> Option<(RowKey, Member)> {
    for spec in specs(state) {
        if poster.carousel_key.as_ref() != Some(&spec.key.carousel) {
            continue;
        }
        let Some(loaded) = controller(state).rows.loaded(&spec.key) else {
            continue;
        };
        for index in loaded.window.range.clone() {
            let member = member(state, &spec.key, index)?;
            if member.poster_key(
                controller(state).rows.visit(),
                spec.key.carousel.clone(),
                &spec.key.query,
            ) == *poster
            {
                return Some((spec.key, member.clone()));
            }
        }
    }
    None
}
fn missing_presentations(
    state: &State,
    demands: &[Demand],
) -> Vec<PresentationGaps> {
    let Some(stamp) = controller(state).rows.stamp() else {
        return vec![];
    };
    demands
        .iter()
        .filter_map(|demand| {
            let positions = demand
                .retained
                .range
                .clone()
                .filter(|index| {
                    member(state, &demand.retained.row, *index).is_some_and(
                        |member| {
                            !card_summaries::has_presentation(
                                state,
                                member.card.media_id,
                                member.card.library_id,
                                stamp,
                            )
                        },
                    )
                })
                .collect::<Vec<_>>();
            (!positions.is_empty()).then(|| PresentationGaps {
                row: demand.retained.row.clone(),
                positions,
            })
        })
        .collect()
}
fn active_presentations(
    state: &State,
    demands: &[Demand],
    incoming: Option<(&Flight, &HomeRowsResponse)>,
) -> HashSet<MediaID> {
    let mut keys = HashSet::new();
    for demand in demands {
        if let Some(loaded) =
            controller(state).rows.loaded(&demand.retained.row)
        {
            for position in demand.retained.range.clone() {
                if loaded.window.range.contains(&position) {
                    keys.insert(
                        loaded.members[position - loaded.window.range.start]
                            .card
                            .media_id,
                    );
                }
            }
        }
    }
    if let Some((flight, response)) = incoming {
        for (window, row) in flight.windows.iter().zip(&response.wire.windows) {
            let Some(demand) =
                demands.iter().find(|d| d.retained.row == window.row)
            else {
                continue;
            };
            for (offset, member) in row.members.iter().enumerate() {
                if demand
                    .retained
                    .range
                    .contains(&(window.range.start + offset))
                {
                    keys.insert(member.media_id);
                }
            }
        }
    }
    keys
}
pub(super) fn has_current_authority_for_layout(state: &State) -> bool {
    controller(state)
        .authority
        .as_ref()
        .is_some_and(|a| a.is_current(state))
        && controller(state)
            .fence
            .as_ref()
            .is_none_or(CardSessionFence::is_current)
}
fn take_scroll_task(state: &mut State) -> Task<DomainMessage> {
    let Some(y) = controller_mut(state).pending_scroll.take() else {
        return Task::none();
    };
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        return Task::none();
    };
    iced::widget::operation::scroll_to(
        tab.focus.scrollable_id.clone(),
        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y },
    )
}

#[cfg(test)]
pub(crate) fn has_current_authority(state: &State) -> bool {
    controller(state)
        .authority
        .as_ref()
        .is_some_and(|authority| authority.is_current(state))
}

pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let catalog = reconcile_catalog_rows(state);
    let personalized = layout::reconcile(state);
    let channels = channels::reconcile(state);
    Task::batch([catalog, personalized, channels])
}
fn reset_media(state: &mut State) {
    // The independent channel projection owns its own scope/return invalidation.
    // A media-card session rollover must not erase a still-current Home caller.
    let channels = std::mem::take(&mut controller_mut(state).channel_rows);
    *controller_mut(state) = Controller::default();
    controller_mut(state).channel_rows = channels;
}
fn reconcile_catalog_rows(state: &mut State) -> Task<DomainMessage> {
    if active(state)
        && !state.interface_mode.is_tenfoot()
        && layout::sources_supported(state)
    {
        card_summaries::release_home(state);
        if controller(state).active {
            controller_mut(state).rows.suspend();
        }
        controller_mut(state).active = false;
        controller_mut(state).pending_scroll = None;
        return Task::none();
    }
    let Some(authority) = ContentTaskAuthority::capture(state)
        .filter(|a| a.is_current(state) && a.snapshot.is_some())
    else {
        card_summaries::release_home(state);
        reset_media(state);
        return Task::none();
    };
    if controller(state)
        .authority
        .as_ref()
        .is_some_and(|a| !a.is_current(state))
        || controller(state)
            .fence
            .as_ref()
            .is_some_and(|f| !f.is_current())
    {
        card_summaries::release_home(state);
        reset_media(state);
    }
    if !active(state) {
        card_summaries::release_home(state);
        if controller(state).active {
            controller_mut(state).rows.suspend();
        }
        controller_mut(state).actions = Default::default();
        controller_mut(state).active = false;
        controller_mut(state).pending_scroll = None;
        return Task::none();
    }
    if card_summaries::home_support(state) != Some(true) {
        return Task::none();
    }
    if controller(state)
        .rows
        .stamp()
        .zip(card_summaries::observed_stamp(state))
        .is_some_and(|(home, observed)| home != observed)
    {
        invalidate(state);
    }
    let visit = if controller(state).rows.visit().is_nil() {
        Uuid::new_v4()
    } else {
        controller(state).rows.visit()
    };
    let fence = card_summaries::session_fence(state);
    let home = controller_mut(state);
    home.rows.bind(visit, authority.snapshot.clone().unwrap());
    home.authority = Some(authority.clone());
    home.fence = fence;
    home.active = true;
    initialize(state);
    let scroll = take_scroll_task(state);
    let specs = specs(state);
    let demand = demand(state, &specs);
    let protected = active_presentations(state, &demand, None);
    card_summaries::protect_home(state, &protected);
    prefetch(state);
    let missing = missing_presentations(state, &demand);
    let Some(flight) = controller_mut(state).rows.begin_with_summary_refresh(
        &demand,
        &missing,
        Instant::now(),
    ) else {
        return scroll;
    };
    let windows = flight
        .windows
        .iter()
        .map(|w| {
            let spec = specs.iter().find(|s| s.key == w.row)?;
            Some(HomeRowWindowRequest {
                row_key: spec.wire,
                query: spec.query.clone(),
                start: w.range.start.try_into().ok()?,
                limit: w.range.len().try_into().ok()?,
            })
        })
        .collect::<Option<Vec<_>>>();
    let Some(windows) = windows else {
        let keys = flight
            .windows
            .iter()
            .map(|w| w.row.clone())
            .collect::<Vec<_>>();
        controller_mut(state).rows.fail(
            &flight,
            &keys,
            Failure::Failed("This row cannot be loaded.".into()),
        );
        return scroll;
    };
    let request = HomeRowsRequest {
        authority: authority.snapshot.clone().unwrap(),
        wire: ReadHomeRowsRequest {
            schema_version: HOME_ROWS_VERSION,
            request_id: flight.request,
            expected: flight.expected.clone(),
            windows,
        },
    };
    let read = state.api_service.read_home_rows(request.clone());
    let captured = Read {
        flight,
        request,
        authority,
    };
    Task::batch([
        scroll,
        Task::perform(
            async move { read.await.map_err(ReadFailure::from) },
            move |result| message(Message::Loaded(captured.clone(), result)),
        ),
    ])
}
pub fn message(value: Message) -> DomainMessage {
    DomainMessage::Ui(LibraryUiMessage::HomeRows(value).into())
}
pub fn update(state: &mut State, value: Message) -> Task<DomainMessage> {
    match value {
        Message::Channels(message) => return channels::update(state, message),
        Message::LayoutVisible(report) => {
            layout::install_desktop_visibility(state, report);
            return Task::none();
        }
        Message::LayoutLoaded(read, result) => {
            layout::install(state, read, result);
            return Task::none();
        }
        Message::RetryLayout => {
            return if active(state)
                && controller(state).layout.error.is_some()
                && !layout::loading(state)
            {
                layout::invalidate(state);
                layout::reconcile(state)
            } else {
                Task::none()
            };
        }
        Message::Measured(report) => {
            if !geometry::valid(state, &report) {
                return Task::none();
            }
            let previous = controller_mut(state).measurements.take();
            controller_mut(state).measurements =
                Some(geometry::merge(previous, report));
            initialize(state);
            return take_scroll_task(state);
        }
        Message::Retry(Some(key)) => {
            if controller(state).refresh_required {
                invalidate(state);
            } else {
                controller_mut(state).rows.retry(&key);
            }
        }
        Message::Retry(None) => {
            return card_summaries::retry_home_capability(state);
        }
        Message::Wake(visit, generation) => {
            if controller(state).rows.visit() != visit
                || controller(state).rows.generation() != generation
            {
                return Task::none();
            }
        }
        Message::Loaded(read, result) => {
            if !active(state)
                || !controller(state).rows.current(&read.flight)
                || !read.authority.is_current(state)
                || controller(state)
                    .fence
                    .as_ref()
                    .is_some_and(|f| !f.is_current())
            {
                return Task::none();
            }
            let specs = specs(state);
            if read
                .flight
                .windows
                .iter()
                .any(|w| !specs.iter().any(|s| s.key == w.row))
            {
                invalidate(state);
                return Task::none();
            }
            if result
                .as_ref()
                .is_err_and(|error| error.status == Some(409))
            {
                // Both changed-stamp and upgrade conflicts stop automatic work.
                // An explicit Retry starts a fresh observation rather than
                // resubmitting the stale expected stamp forever.
                controller_mut(state).refresh_required = true;
            }
            let result = result
                .map_err(|_| "Home read failed".to_owned())
                .and_then(|response| {
                    read.request
                        .validate_response(&response)
                        .map_err(|e| e.to_string())?;
                    for (window, wire) in
                        read.flight.windows.iter().zip(&response.wire.windows)
                    {
                        if controller(state)
                            .rows
                            .ordering_hash(&window.row)
                            .is_some_and(|hash| hash != wire.query_hash)
                        {
                            return Err(
                                "Home row ordering changed. Retry this row."
                                    .into(),
                            );
                        }
                    }
                    Ok(response)
                });
            match result {
                Ok(response) => {
                    let current_demands = demand(state, &specs);
                    controller_mut(state).rows.retain_demand(&current_demands);
                    let protected = active_presentations(
                        state,
                        &current_demands,
                        Some((&read.flight, &response)),
                    );
                    if !card_summaries::home_fits(state, &response, &protected)
                    {
                        controller_mut(state)
                            .rows
                            .refuse_presentation(&read.flight);
                        return Task::none();
                    }
                    let preparing =
                        response.wire.windows.iter().any(|row| {
                            row.state == HomeRowWindowState::Preparing
                        });
                    let results = read
                        .flight
                        .windows
                        .iter()
                        .zip(&response.wire.windows)
                        .map(|(window, row)| row_result(window, row))
                        .collect();
                    if controller_mut(state).rows.admit(
                        &read.flight,
                        response.wire.stamp.clone(),
                        results,
                    ) {
                        for (window, row) in read
                            .flight
                            .windows
                            .iter()
                            .zip(&response.wire.windows)
                        {
                            controller_mut(state).rows.bind_ordering_hash(
                                &window.row,
                                row.query_hash.clone(),
                            );
                        }
                        card_summaries::install_home(
                            state, &response, &protected,
                        );
                        initialize(state);
                        if preparing {
                            let visit = controller(state).rows.visit();
                            let generation =
                                controller(state).rows.generation();
                            return Task::batch([
                                take_scroll_task(state),
                                Task::perform(
                                    async {
                                        tokio::time::sleep(Duration::from_secs(
                                            HOME_ROW_RETRY_AFTER_SECONDS,
                                        ))
                                        .await
                                    },
                                    move |_| {
                                        message(Message::Wake(
                                            visit, generation,
                                        ))
                                    },
                                ),
                            ]);
                        }
                    } else {
                        let keys = read
                            .flight
                            .windows
                            .iter()
                            .map(|w| w.row.clone())
                            .collect::<Vec<_>>();
                        controller_mut(state).rows.fail(
                            &read.flight,
                            &keys,
                            Failure::Failed(
                                "Home rows could not be verified.".into(),
                            ),
                        );
                    }
                }
                Err(_) => {
                    let keys = read
                        .flight
                        .windows
                        .iter()
                        .map(|w| w.row.clone())
                        .collect::<Vec<_>>();
                    controller_mut(state).rows.fail(
                        &read.flight,
                        &keys,
                        Failure::Failed(
                            "This row could not be loaded. Retry this row."
                                .into(),
                        ),
                    );
                }
            }
        }
    }
    take_scroll_task(state)
}
fn row_result(
    window: &demand::Window,
    row: &HomeRowWindowResponse,
) -> RowResult {
    match row.state {
        HomeRowWindowState::Ready | HomeRowWindowState::Empty => {
            let total = row.total.unwrap() as usize;
            let end = window.range.end.min(total).max(window.range.start);
            let members = row
                .members
                .iter()
                .map(|member| Member {
                    card: CatalogIndexEntry {
                        media_id: member.media_id,
                        library_id: member.library_id,
                    },
                    watch: member.watch,
                    playback: member.playback.as_ref().map(|target| {
                        PlaybackTarget {
                            identity: CatalogIndexEntry {
                                media_id: target.media_id,
                                library_id: target.library_id,
                            },
                            parent_series_id: target.parent_series_id,
                            hint: target.hint,
                            position_seconds: target.resume_position_seconds,
                        }
                    }),
                })
                .collect();
            RowResult::Ready(LoadedWindow {
                window: demand::Window {
                    row: window.row.clone(),
                    range: window.range.start..end,
                },
                total,
                members,
            })
        }
        state => RowResult::Failed {
            window: window.clone(),
            failure: match state {
                HomeRowWindowState::Preparing => Failure::Preparing {
                    retry_at: Instant::now()
                        + Duration::from_secs(HOME_ROW_RETRY_AFTER_SECONDS),
                },
                HomeRowWindowState::Unsupported => Failure::Unsupported,
                _ => Failure::Failed("This row could not be loaded.".into()),
            },
        },
    }
}
pub fn prefetch(state: &mut State) {
    if !active(state) {
        return;
    }
    let now = Instant::now();
    if controller(state).image_at.is_some_and(|last| {
        now.duration_since(last) < Duration::from_millis(33)
    }) {
        return;
    }
    if state.interface_mode.is_tenfoot() || layout::sources_supported(state) {
        for request in layout::image_demands(state) {
            state.image_service.request_image(request);
        }
        controller_mut(state).image_at = Some(now);
        if !state.interface_mode.is_tenfoot() {
            return;
        }
    }
    if card_summaries::home_support(state) != Some(true) {
        return;
    }
    let Some(handle) = state.domains.metadata.state.planner_handle.as_ref()
    else {
        return;
    };
    let mut visible_ids = Vec::new();
    let mut prefetch_ids = Vec::new();
    let demands = demand(state, &specs(state));
    for visible in [true, false] {
        for demand in &demands {
            for i in demand.retained.range.clone() {
                if demand.visible.contains(&i) != visible {
                    continue;
                }
                if visible_ids.len() + prefetch_ids.len()
                    >= demand::MAX_MEMBERS_PER_READ
                {
                    break;
                }
                let Some(member) = member(state, &demand.retained.row, i)
                else {
                    continue;
                };
                let Some(iid) = card_summaries::lookup(
                    state,
                    member.card.media_id,
                    Some(member.card.library_id),
                )
                .and_then(|c| c.summary)
                .and_then(|s| s.poster_iid) else {
                    continue;
                };
                let request = ImageRequest::new(
                    iid,
                    ImageSize::Poster(
                        state.domains.settings.display.library_poster_quality,
                    ),
                );
                if state.image_service.is_loaded(&request) {
                    continue;
                }
                let ids = if demand.visible.contains(&i) {
                    &mut visible_ids
                } else {
                    &mut prefetch_ids
                };
                if !ids.contains(&iid) {
                    ids.push(iid);
                }
            }
        }
    }
    handle.send(crate::domains::metadata::demand_planner::DemandSnapshot {
        visible_ids,
        prefetch_ids,
        background_ids: vec![],
        timestamp: now,
        context: None,
        poster_size: state.domains.settings.display.library_poster_quality,
    });
    controller_mut(state).image_at = Some(now);
}
