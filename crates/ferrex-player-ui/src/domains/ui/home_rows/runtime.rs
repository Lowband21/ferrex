//! One server Home projection shared by desktop and ten-foot presentation.
pub mod channels;
pub mod layout;
use super::{demand::RowKey, geometry};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        library_ui::LibraryUiMessage,
        shell_ui::Scope,
        tabs::{TabId, TabState},
        types::ViewState,
        views::virtual_carousel::{
            CarouselConfig, CarouselKey, OverscanPolicy,
        },
    },
    state::State,
};
use ferrex_core::api::types::home::{HomeRow, HomeRowKind, HomeRowState};
use iced::Task;
use std::{
    ops::Range,
    time::{Duration, Instant},
};

#[derive(Debug, Default)]
pub struct Controller {
    pub(super) placement: Option<super::placement::Editor>,
    pub channel_rows: channels::StateData,
    pub layout: layout::StateData,
    pub actions: super::actions::StateData,
    image_at: Option<Instant>,
    image_window: Vec<ferrex_core::player_prelude::ImageRequest>,
    pending_scroll: Option<f32>,
    row_info: Option<(uuid::Uuid, layout::SnapshotKey, String)>,
}
#[derive(Debug, Clone)]
pub enum Message {
    Placement(super::placement::Action),
    Channels(channels::Message),
    LayoutLoaded(
        layout::Read,
        Result<
            ferrex_player_api::home_layout::HomeLayoutReadResponse,
            layout::ReadFailure,
        >,
    ),
    RetryLayout,
    RetryImages {
        epoch: u64,
        due: Instant,
    },
    LayoutVisible(layout::DesktopVisibility),
    ToggleRowInfo {
        visit: uuid::Uuid,
        snapshot: layout::SnapshotKey,
        row_key: String,
    },
    OpenRow {
        visit: uuid::Uuid,
        snapshot: layout::SnapshotKey,
        row_key: String,
    },
}
#[derive(Debug, Clone)]
pub struct RowSpec {
    pub key: RowKey,
    pub title: String,
    pub kind: Option<HomeRowKind>,
    pub geometry: super::super::views::library_surface::SurfaceGeometry,
    pub state: HomeRowState,
    pub total: usize,
}
pub fn active(state: &State) -> bool {
    matches!(state.domains.ui.state.view, ViewState::Library)
        && state.domains.ui.state.scope == Scope::Home
}
pub fn controller(state: &State) -> &Controller {
    &state.domains.ui.state.home_rows
}
fn controller_mut(state: &mut State) -> &mut Controller {
    &mut state.domains.ui.state.home_rows
}
/// Selecting Home starts a new visit only when there is no accepted Home to
/// show. A current snapshot is reused exactly as Back reuses it: rows, cards
/// and channel rows stay drawn with no new read. Invalidations still refresh
/// it, and a changed authority still revokes it.
pub fn start_visit(state: &mut State) {
    if layout::snapshot(state).is_some() {
        return;
    }
    channels::start_visit(state);
    layout::revoke(state);
    let home = controller_mut(state);
    home.image_at = None;
    home.row_info = None;
    home.pending_scroll = None;
    home.actions = Default::default();
}
pub fn invalidate(state: &mut State) {
    layout::invalidate(state);
    let home = controller_mut(state);
    home.image_at = None;
    home.row_info = None;
    home.actions = Default::default();
}
pub fn row_key(key: &str) -> CarouselKey {
    CarouselKey::HomeRow(key.to_owned())
}
/// Keep measurement and rendering on the same row order. An account
/// with no film or TV library cannot fill the default Continue watching
/// prompt, which is pinned even on a fresh server. Keep channel slots,
/// user-selected collections and unavailable rows with their retry controls.
pub(super) fn service_rows<'a>(
    state: &State,
    snapshot: &'a layout::Snapshot,
) -> Vec<&'a HomeRow> {
    let only_catalog = super::super::catalog::catalog_only_home(state);
    let mut rows = snapshot
        .wire()
        .rows
        .iter()
        .filter(|r| {
            !r.hidden
                && !(only_catalog
                    && r.kind == HomeRowKind::ContinueWatching
                    && r.state == HomeRowState::Empty
                    && row_total(state, r) == 0)
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row.position);
    rows
}

pub fn specs(state: &State) -> Vec<RowSpec> {
    let Some(snapshot) = layout::snapshot(state) else {
        return vec![];
    };
    let mut specs: Vec<_> = service_rows(state, snapshot)
        .into_iter()
        .map(|row| RowSpec {
            key: RowKey {
                carousel: row_key(&row.row_key),
                query: row.row_key.clone(),
            },
            title: row.title.clone(),
            kind: Some(row.kind),
            geometry: super::view::section_geometry(state, row),
            state: display_state(state, row),
            total: row_total(state, row),
        })
        .collect();
    // Keep all service row positions and scroll anchors. Qualified catalog
    // rows use the same carousel registry, focus order and geometry pass.
    for shelf in super::super::catalog::home_rows(state) {
        if shelf.titles.is_empty() {
            continue;
        }
        let query = catalog_key(&shelf.key);
        let mode = super::super::catalog::home_mode(shelf);
        let mut geometry = super::view::layout_card_geometry(state, mode);
        if mode == super::super::views::library_surface::ViewMode::Posters
            && shelf.titles[0].kind.starts_with("music.")
        {
            let layout = &state.domains.ui.state.scaled_layout;
            let delta = layout.poster_height - layout.poster_width;
            geometry.card_height -= delta;
            geometry.row_height -= delta;
        }
        specs.push(RowSpec {
            key: RowKey {
                carousel: row_key(&query),
                query,
            },
            title: shelf.label.clone(),
            kind: None,
            geometry,
            state: HomeRowState::Ready,
            total: shelf.titles.len(),
        });
    }
    specs
}
pub(super) fn catalog_key(shelf: &str) -> String {
    format!("catalog/{shelf}")
}

pub(super) fn row_total(state: &State, row: &HomeRow) -> usize {
    channels::slot_count(state, &row.row_key)
        + if row.kind == HomeRowKind::Channels {
            0
        } else {
            row.displayed_len()
        }
}
pub(super) fn display_state(state: &State, row: &HomeRow) -> HomeRowState {
    if row.kind == HomeRowKind::ContinueWatching
        && row.state != HomeRowState::Unavailable
        && channels::slot_count(state, &row.row_key) > 0
    {
        HomeRowState::Ready
    } else {
        row.state
    }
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

/// Iced may send no scroll event after a resize or scale change, especially
/// for a row that used to fit. Measure navigation from the heading's
/// left inset to the right edge even if a cover extends into the inset.
pub(crate) fn rail_viewport(state: &State) -> f32 {
    let width = state.window_size.width;
    if state.interface_mode.is_tenfoot() {
        return width.max(1.);
    }
    (width - super::view::page_inset(state)).max(1.)
}

pub fn initialize(state: &mut State) {
    if state.interface_mode.is_tenfoot() {
        // The leaf owns its logical row windows and viewport. Do not project
        // ordinary desktop carousel geometry into the ten-foot service visit.
        return;
    }
    let scale = state.domains.ui.state.scaled_layout.scale;
    let specs = specs(state);
    let ordered = specs
        .iter()
        .map(|spec| spec.key.carousel.clone())
        .collect::<Vec<_>>();
    let sections = geometry::sections(state, &specs);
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
            .map_or_else(|| rail_viewport(state), |vc| vc.viewport_width);
        let total = spec.total;
        let metrics = spec.geometry;
        let channel_scrollable = (channels::slot_count(state, &spec.key.query)
            > 0
            || spec.kind == Some(HomeRowKind::Channels))
        .then(|| super::presentation::channel_scrollable_id(&spec.key.query));
        let carousel = state.domains.ui.state.carousel_registry.ensure_default(
            spec.key.carousel,
            total,
            width,
            CarouselConfig {
                overscan_policy: OverscanPolicy::Fixed,
                overscan_items_before: 2,
                ..CarouselConfig::detail_rail(metrics.card_width, metrics.gap)
            },
            scale,
        );
        if let Some(scrollable) = channel_scrollable {
            carousel.scrollable_id = scrollable;
        }
    }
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

pub fn reconcile(state: &mut State) -> Task<DomainMessage> {
    let home = layout::reconcile(state);
    let channels = channels::reconcile(state);
    if active(state) {
        initialize(state);
        prefetch(state);
    }
    Task::batch([home, channels, take_scroll_task(state)])
}
pub fn message(value: Message) -> DomainMessage {
    DomainMessage::Ui(LibraryUiMessage::HomeRows(value).into())
}
pub fn update(state: &mut State, value: Message) -> Task<DomainMessage> {
    match value {
        Message::Placement(action) => super::placement::update(state, action),
        Message::ToggleRowInfo {
            visit,
            snapshot,
            row_key,
        } => {
            if !active(state) || visit != layout::visit(state) {
                return Task::none();
            }
            let admitted = layout::snapshot(state).is_some_and(|current| {
                current.key == snapshot
                    && current.wire().rows.iter().any(|row| {
                        row.row_key == row_key
                            && !row.hidden
                            && row
                                .reason
                                .as_deref()
                                .is_some_and(|reason| !reason.trim().is_empty())
                    })
            });
            if !admitted {
                return Task::none();
            }
            let key = (visit, snapshot, row_key);
            let home = controller_mut(state);
            home.row_info = if home.row_info.as_ref() == Some(&key) {
                None
            } else {
                Some(key)
            };
            initialize(state);
            take_scroll_task(state)
        }
        Message::OpenRow {
            visit,
            snapshot,
            row_key,
        } => {
            if !active(state) || visit != layout::visit(state) {
                return Task::none();
            }
            let id = layout::snapshot(state)
                .filter(|current| current.key == snapshot)
                .and_then(|current| {
                    current.wire().rows.iter().find(|row| {
                        row.row_key == row_key
                            && !row.hidden
                            && matches!(
                                row.state,
                                HomeRowState::Ready | HomeRowState::Empty
                            )
                    })
                })
                .and_then(|row| row.collection_id);
            id.map_or_else(Task::none, |id| Task::done(DomainMessage::Ui(
                crate::domains::ui::shell_ui::UiShellMessage::ViewCollection(id).into())))
        }
        Message::Channels(message) => channels::update(state, message),
        Message::LayoutVisible(report) => {
            layout::install_desktop_visibility(state, report);
            prefetch(state);
            Task::none()
        }
        Message::LayoutLoaded(read, result) => {
            layout::install(state, read, result);
            initialize(state);
            take_scroll_task(state)
        }
        Message::RetryImages { epoch, due } => {
            // Even a wake already queued before navigation must remeasure
            // current demand and pass the current authority fence.
            if image_wake(state) == Some((epoch, due)) && due <= Instant::now()
            {
                controller_mut(state).image_at = None;
                prefetch(state);
            }
            Task::none()
        }
        Message::RetryLayout => {
            if active(state) && !layout::loading(state) {
                layout::invalidate(state);
                layout::reconcile(state)
            } else {
                Task::none()
            }
        }
    }
}
fn image_wake(state: &State) -> Option<(u64, Instant)> {
    if !active(state) {
        return None;
    }
    let service = &state.image_service;
    service
        .next_retry(&controller(state).image_window)
        .map(|at| (service.authority_epoch(), at))
}

fn image_timer(
    (epoch, due): (u64, Instant),
) -> impl futures::Stream<Item = DomainMessage> {
    futures::stream::once(async move {
        tokio::time::sleep_until(due.into()).await;
        message(Message::RetryImages { epoch, due })
    })
}

/// One cancellable wake for the earliest retry in the measured window.
pub(crate) fn image_subscription(
    state: &State,
) -> iced::Subscription<DomainMessage> {
    match image_wake(state) {
        Some(key) => iced::Subscription::run_with(key, |key| image_timer(*key)),
        None => iced::Subscription::none(),
    }
}

pub(crate) fn images_restored(state: &mut State) {
    state.image_service.authority_restored();
    controller_mut(state).image_at = None;
}

pub fn prefetch(state: &mut State) {
    if !active(state) || matches!(state.connection.state(), Some(ferrex_presentation::connection_lifecycle::ConnectionState::Unavailable { .. })) {
        let home = controller_mut(state);
        home.image_window.clear();
        home.image_at = None;
        return;
    }
    let now = Instant::now();
    if controller(state).image_at.is_some_and(|last| {
        now.duration_since(last) < Duration::from_millis(33)
    }) {
        return;
    }
    let window = layout::image_demands(state);
    state.image_service.request_images(window.clone());
    let home = controller_mut(state);
    home.image_window = window;
    home.image_at = Some(now);
}

pub fn row_info_open(state: &State, row_key: &str) -> bool {
    controller(state)
        .row_info
        .as_ref()
        .is_some_and(|(visit, snapshot, key)| {
            *visit == layout::visit(state)
                && key == row_key
                && layout::snapshot(state)
                    .is_some_and(|current| current.key == *snapshot)
        })
}
pub fn dismiss_row_info(state: &mut State) -> Option<Task<DomainMessage>> {
    if !active(state) || state.interface_mode.is_tenfoot() {
        return None;
    }
    if !row_info_visible(state) {
        controller_mut(state).row_info = None;
        return None;
    }
    let (_, _, key) = controller_mut(state).row_info.take()?;
    initialize(state);
    Some(Task::batch([
        take_scroll_task(state),
        iced::widget::operation::focus(iced::widget::Id::from(format!(
            "home-row-info:{key}"
        ))),
    ]))
}

pub fn row_info_visible(state: &State) -> bool {
    active(state)
        && controller(state)
            .row_info
            .as_ref()
            .is_some_and(|(_, _, key)| row_info_open(state, key))
}
