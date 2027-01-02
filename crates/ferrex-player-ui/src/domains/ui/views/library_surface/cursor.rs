//! Transient selection for the current authorized, ordered library surface.
//! Runs come from the applied index or the first page of a catalog order.
//! Picking a position never changes membership or resolves a title.
mod groups;
mod rail;
mod sweep;
use super::{
    MediaKey, SurfaceGeometry, SurfaceId, ViewMode, index::BrowseIndex,
};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        library_ui::{
            LibraryUiMessage,
            all_libraries::{self, AppliedIndex},
            scoped_indices,
        },
        messages::UiMessage,
        types::ViewState,
    },
    infra::{shader_widgets::wallpaper::Swatch, wallpaper},
    state::State,
};
use ferrex_core::player_prelude::SortBy;
pub use groups::{Group, project};
use groups::{Layout, group_for};
use iced::{
    Color, Element, Task,
    widget::{
        operation::scroll_to,
        scrollable::{AbsoluteOffset, Viewport},
    },
};
use std::time::{Duration, Instant};
pub(crate) use sweep::{Sweep, artwork, title};
use uuid::Uuid;

const IDLE: Duration = Duration::from_millis(1250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Order {
    surface: SurfaceId,
    request: Uuid,
    mode: ViewMode,
    tenfoot: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Target {
    order: Order,
    layout: Layout,
    single: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Scrolled(Target, Viewport),
    Choose(Target, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Display {
    Transient,
    Remote,
    Closed,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Selection {
    order: Order,
    stop: usize,
    entered: Instant,
    last_motion: Instant,
    landing: Option<f32>,
    display: Display,
}

fn applied(state: &State, surface: SurfaceId) -> Option<&AppliedIndex> {
    match surface {
        SurfaceId::BrowseAll => all_libraries::applied(state),
        SurfaceId::Library(id) => {
            scoped_indices::applied(state, id).map(AsRef::as_ref)
        }
        _ => None,
    }
}

impl Target {
    fn current(self, state: &State) -> Option<&AppliedIndex> {
        let surface = self.order.surface;
        let current = if self.order.tenfoot {
            super::super::tenfoot::library_surface_id(state)
        } else {
            super::current_surface(state)
        };
        if !matches!(state.domains.ui.state.view, ViewState::Library)
            || current != Some(surface)
            || self.order.tenfoot != state.interface_mode.is_tenfoot()
            || self.order.mode
                != super::retained(state).preferences.mode(surface)
        {
            return None;
        }
        applied(state, surface).filter(|a| a.request == self.order.request)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    target: Target,
    groups: &'a [Group],
    field: SortBy,
    pub active: usize,
    pub stop: usize,
    selection: Option<Selection>,
    scale: f32,
    accent: Color,
    paper: Option<Swatch<'a>>,
    reduced: bool,
}

impl<'a> View<'a> {
    pub fn new(
        state: &'a State,
        surface: SurfaceId,
        grid: SurfaceGeometry,
        height: f32,
        whole_rows: bool,
    ) -> Option<Self> {
        let index = applied(state, surface)?;
        let groups = &index.sort_groups;
        if groups.is_empty() || grid.columns == 0 || height <= 0. {
            return None;
        }
        let retained = super::retained(state);
        let layout = Layout::new(
            surface,
            grid,
            index.index.movies.len(),
            index.index.series.len(),
            height,
            whole_rows,
        );
        if layout.max_y() <= 0.5 {
            return None;
        }
        let order = Order {
            surface,
            request: index.request,
            mode: retained.preferences.mode(surface),
            tenfoot: state.interface_mode.is_tenfoot(),
        };
        let y = retained.surfaces.get(&surface).map_or(0., |s| s.scroll_y);
        Some(Self::ordered(
            state,
            order,
            layout,
            groups,
            index.filters.sort.unwrap_or(SortBy::Title),
            y,
        ))
    }

    /// Reuse the same picker for a revisioned page of a single library. Only
    /// the group counts are resident. The catalog holds its own scroll state.
    pub(crate) fn paged(
        state: &'a State,
        request: Uuid,
        groups: &'a [Group],
        field: SortBy,
        grid: SurfaceGeometry,
        height: f32,
        y: f32,
    ) -> Option<Self> {
        let surface @ SurfaceId::Library(_) = super::current_surface(state)?
        else {
            return None;
        };
        let last = groups.last()?;
        let count = last.start.checked_add(last.count)?;
        if grid.columns == 0 || height <= 0. || count == 0 || request.is_nil() {
            return None;
        }
        let layout = Layout::new(surface, grid, count, 0, height, false);
        if layout.max_y() <= 0.5 {
            return None;
        }
        let order = Order {
            surface,
            request,
            mode: super::retained(state).preferences.mode(surface),
            tenfoot: false,
        };
        Some(Self::ordered(state, order, layout, groups, field, y))
    }

    fn ordered(
        state: &'a State,
        order: Order,
        layout: Layout,
        groups: &'a [Group],
        field: SortBy,
        y: f32,
    ) -> Self {
        let retained = super::retained(state);
        // One long group still needs a working scrollbar. Its stops are
        // individual members but the badge and the pulse stay on one unit.
        let single = groups.len() == 1;
        let selection = retained
            .cursor
            .filter(|s| s.order == order && s.stop < stops(groups));
        let stop = selection
            .map_or_else(|| stop_for(groups, layout.leading(y)), |s| s.stop);
        let active = if single { 0 } else { stop };
        let sizes = &state.domains.ui.state.size_provider;
        Self {
            target: Target {
                order,
                layout,
                single,
            },
            groups,
            active,
            stop,
            // A dismissed remote selection keeps its exact member for the
            // grip and reflow, without reopening the panel or card sweep.
            selection: selection.filter(|s| s.display != Display::Closed),
            field,
            scale: sizes.scale,
            accent: sizes.kit().mark(),
            paper: state.wallpapers.behind().and_then(|paper| {
                let shows = wallpaper::share(state);
                (!order.tenfoot && shows > 0.).then_some(Swatch {
                    wallpaper: paper,
                    shows,
                })
            }),
            reduced: state.domains.settings.display.reduce_poster_motion,
        }
    }

    /// A jump starts on the row containing the first member. A single group
    /// scrolls by member. This is the same offset used by the resident index.
    pub(crate) fn paged_position(self, stop: usize) -> Option<(usize, f32)> {
        let (ordinal, within) = if self.target.single {
            (0, stop)
        } else {
            (stop, 0)
        };
        let group = self.groups.get(ordinal)?;
        let member = group.start.checked_add(within)?;
        (within < group.count)
            .then(|| (member, self.target.layout.offset(false, member)))
    }

    pub(crate) fn leading(self, y: f32) -> usize {
        self.at(self.target.layout.leading(y))
    }

    pub fn sweep(self, position: usize) -> Sweep {
        Sweep(self.pulse(position))
    }

    pub fn pulse(self, position: usize) -> Option<sweep::Pulse> {
        let s = self.selection?;
        let group = &self.groups[self.active];
        (position >= group.start
            && position < group.start + group.count
            && s.entered.elapsed() < sweep::DURATION)
            .then_some(sweep::Pulse {
                start: s.entered,
                accent: self.accent,
                scale: self.scale,
                reduced: self.reduced,
            })
    }

    pub fn remote(self) -> bool {
        self.selection.is_some_and(|s| s.display == Display::Remote)
    }

    pub fn at(self, item: usize) -> usize {
        stop_for(self.groups, item)
    }

    pub fn last(self) -> usize {
        stops(self.groups) - 1
    }

    pub fn nudge(self, forward: bool) -> usize {
        let step = if self.target.single {
            self.target.layout.grid.columns
        } else {
            1
        };
        let next = if forward {
            (self.stop + step).min(self.last())
        } else {
            self.stop.saturating_sub(step)
        };
        // The remote steps by row within a single group. At either end,
        // clamping to another member of the same row would move sideways.
        if self.remote() && next / step == self.stop / step {
            self.stop
        } else {
            next
        }
    }
    pub fn target(self) -> Target {
        self.target
    }

    pub fn overlay(
        view: Option<Self>,
        content: Element<'a, UiMessage>,
    ) -> Element<'a, UiMessage> {
        // Keep the scroller at the same tree path across a resize or query change.
        let mut layers = iced::widget::Stack::new().push(content);
        if let Some(view) = view {
            layers = layers.push(Element::new(rail::Track(view)));
        }
        layers.into()
    }

    pub fn listener(
        view: Option<Self>,
        id: SurfaceId,
    ) -> impl Fn(Viewport) -> UiMessage + use<> {
        let target = view.map(Self::target);
        move |viewport| match target {
            Some(target) => {
                LibraryUiMessage::Cursor(Message::Scrolled(target, viewport))
                    .into()
            }
            None => LibraryUiMessage::SurfaceScrolled(id, viewport).into(),
        }
    }
}

fn stops(groups: &[Group]) -> usize {
    if let [group] = groups {
        group.count
    } else {
        groups.len()
    }
}

fn stop_for(groups: &[Group], position: usize) -> usize {
    if groups.len() == 1 {
        position
    } else {
        group_for(groups, position)
    }
}

/// Ordinary movement never snaps. Entering a new group (or starting after
/// idle) pulses once. Repeated wheel deltas inside it only extend the label.
pub(crate) fn follow(
    state: &mut State,
    target: Target,
    stop: usize,
    remote: bool,
    replay: bool,
) {
    let now = Instant::now();
    let cursor = &mut super::retained_mut(state).cursor;
    let entered = cursor
        .filter(|s| {
            !replay
                && s.display != Display::Closed
                && s.order == target.order
                && (target.single || s.stop == stop)
                && now.duration_since(s.last_motion) < IDLE
        })
        .map_or(now, |s| s.entered);
    *cursor = Some(Selection {
        order: target.order,
        stop,
        entered,
        last_motion: now,
        landing: None,
        display: if remote {
            Display::Remote
        } else {
            Display::Transient
        },
    });
}

pub(crate) fn remote_active(state: &State) -> bool {
    super::retained(state)
        .cursor
        .is_some_and(|s| s.display == Display::Remote)
}

pub(crate) fn dismiss_remote(state: &mut State) {
    if let Some(cursor) = &mut super::retained_mut(state).cursor
        && cursor.display == Display::Remote
    {
        cursor.display = Display::Closed;
    }
}

/// Retain the exact first member, even when its group starts halfway across a
/// row or the last page cannot scroll far enough to put that member on top.
pub(crate) fn jump(
    state: &mut State,
    target: Target,
    stop: usize,
    remote: bool,
) -> Option<(MediaKey, Task<DomainMessage>)> {
    let index = target.current(state)?;
    let (ordinal, within) = if target.single { (0, stop) } else { (stop, 0) };
    let group = index.sort_groups.get(ordinal)?;
    if within >= group.count {
        return None;
    }
    let members = if group.series {
        &index.index.series
    } else {
        &index.index.movies
    };
    let member = target.layout.local_start(group) + within;
    let media = *members.get(member)?;
    let y = target.layout.offset(group.series, member);
    follow(state, target, stop, remote, !target.single);
    if let Some(cursor) = super::retained_mut(state).cursor.as_mut() {
        cursor.landing = Some(y);
    }
    let retained = super::retained_mut(state).surface_mut(target.order.surface);
    retained.scroll_y = y;
    retained.viewport_height = target.layout.height;
    retained.anchor = Some(BrowseIndex::key(media));
    Some((
        media,
        scroll_to(retained.scroll_id.clone(), AbsoluteOffset { x: 0., y }),
    ))
}

/// A row can straddle a boundary. Reflow an explicit jump from its actual
/// member, not the earlier group that happens to occupy the first column.
pub(super) fn reflow(
    state: &mut State,
    surface: SurfaceId,
    mode: ViewMode,
) -> Option<Task<DomainMessage>> {
    use super::super::{library, tenfoot};
    let surfaces = super::retained(state);
    let selected = surfaces.cursor.filter(|s| s.order.surface == surface)?;
    let (y, height) = surfaces
        .surfaces
        .get(&surface)
        .map(|s| (s.scroll_y, s.viewport_height))?;
    super::retained_mut(state).cursor = None;
    if (selected.landing? - y).abs() > 0.5 {
        return None;
    }
    let (grid, height, whole_rows) = if selected.order.tenfoot {
        let grid = tenfoot::browse::geometry(
            state,
            mode,
            tenfoot::content_width(state),
        );
        let whole = !tenfoot::browse::constrained(state);
        let window = tenfoot::browse::viewport_height(state);
        let height = if whole {
            tenfoot::browse::grid_window_height(window, grid.row_height)
        } else {
            window
        };
        (grid, height, whole)
    } else {
        (
            library::geometry(state, mode, state.window_size.width),
            height,
            false,
        )
    };
    let index = applied(state, surface)?;
    let target = Target {
        order: selected.order,
        layout: Layout::new(
            surface,
            grid,
            index.index.movies.len(),
            index.index.series.len(),
            height,
            whole_rows,
        ),
        single: index.sort_groups.len() == 1,
    };
    let (_, scroll) = jump(state, target, selected.stop, false)?;
    let surfaces = super::retained_mut(state);
    surfaces.preferences.set(surface, mode);
    if let Some(cursor) = surfaces.cursor.as_mut() {
        cursor.order.mode = mode;
    }
    Some(scroll)
}

pub(crate) fn update(
    state: &mut State,
    message: Message,
) -> Task<DomainMessage> {
    match message {
        Message::Choose(target, stop) => jump(state, target, stop, false)
            .map_or_else(Task::none, |(_, task)| task),
        Message::Scrolled(target, viewport) => {
            let Some(index) = target.current(state) else {
                return Task::none();
            };
            let y = viewport.absolute_offset().y;
            let stop = stop_for(&index.sort_groups, target.layout.leading(y));
            let retained =
                super::retained_mut(state).surface_mut(target.order.surface);
            let moved = (retained.scroll_y - y).abs() > 0.5;
            retained.scrolled(viewport);
            if moved {
                follow(state, target, stop, false, false);
            }
            Task::none()
        }
    }
}
