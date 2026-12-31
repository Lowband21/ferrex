//! The edge picker uses counts for the authorized sort order. An absolute
//! jump changes the viewport. Ordinary demand then requests only that range.
use super::*;
use crate::domains::ui::{
    library_ui::LibraryUiMessage,
    views::library_surface::{cursor, view},
};
use ferrex_core::player_prelude::SortBy;

#[derive(Default)]
pub(super) struct Stops {
    pub(super) id: Uuid,
    groups: Vec<cursor::Group>,
    pub(super) anchor: Option<usize>,
}

impl Stops {
    pub(super) fn of(page: &CatalogPage) -> Self {
        let Some(grid) = &page.grid else {
            return Self::default();
        };
        if !grid.valid_groups() || grid.groups.is_empty() {
            return Self::default();
        }
        let mut start = 0;
        let mut groups = Vec::with_capacity(grid.groups.len());
        for (label, count) in &grid.groups {
            let count = *count as usize;
            groups.push(cursor::Group {
                label: label.clone(),
                start,
                count,
                series: false,
            });
            start += count;
        }
        Self {
            id: Uuid::new_v4(),
            groups,
            anchor: None,
        }
    }
}

fn picker<'a>(
    state: &'a State,
    s: &'a Surface,
    geo: SurfaceGeometry,
    height: f32,
) -> Option<cursor::View<'a>> {
    let stops = &s.browser.windows.stops;
    let field = match s.browser.sort.key {
        "added" => SortBy::DateAdded,
        "last_play" => SortBy::LastWatched,
        "year" => SortBy::ReleaseDate,
        "rating" => SortBy::Rating,
        "plays" => SortBy::Popularity,
        "duration" => SortBy::Runtime,
        _ => SortBy::Title,
    };
    cursor::View::paged(
        state,
        stops.id,
        &stops.groups,
        field,
        geo,
        height,
        s.grid.scroll_y,
    )
}

pub(super) fn view<'a>(
    state: &'a State,
    s: &'a Surface,
    count: usize,
    geo: SurfaceGeometry,
    inset: f32,
    height: f32,
) -> Element<'a, UiMessage> {
    let token = s.token();
    let mode = s.mode;
    let request = s.browser.windows.stops.id;
    let picker = picker(state, s, geo, height);
    let content = view::surface_indexed_window(
        count,
        &s.grid,
        geo,
        inset,
        view::GridWindow {
            height: None,
            grouped: picker.is_some(),
        },
        |n, g| {
            let card = cards::render(state, s, n, g);
            cursor::artwork(
                card,
                picker.map(|v| v.sweep(n)),
                6.0 * state.domains.ui.state.size_provider.scale,
            )
        },
        move |viewport| UiMessage::Catalog(Message::Scrolled(token, viewport)),
    );
    // The shared rail publishes a resident-index action. Bind its stop
    // to this catalog visit before it reaches the ordinary library handler.
    cursor::View::overlay(picker, content).map(move |event| match event {
        UiMessage::Library(LibraryUiMessage::Cursor(
            cursor::Message::Choose(_, stop),
        )) => UiMessage::Catalog(Message::Jump(
            token, request, mode, stop, height,
        )),
        other => other,
    })
}

pub(in crate::domains::ui::catalog) fn scrolled(
    state: &mut State,
    viewport: iced::widget::scrollable::Viewport,
) {
    let y = viewport.absolute_offset().y;
    if let Some(s) = current(state)
        && (s.grid.scroll_y - y).abs() > 0.5
        && let Some(view) = picker(
            state,
            s,
            geometry(state, s, s.mode).0,
            viewport.bounds().height,
        )
    {
        let (target, stop) = (view.target(), view.leading(y));
        cursor::follow(state, target, stop, false, false);
    }
    if let Some(s) = state.catalog.surface.as_mut() {
        if (s.grid.scroll_y - y).abs() > 0.5 {
            s.browser.windows.stops.anchor = None;
        }
        s.grid.scrolled(viewport);
    }
}

pub(in crate::domains::ui::catalog) fn choose(
    state: &mut State,
    id: Uuid,
    mode: ViewMode,
    stop: usize,
    height: f32,
) -> Task<DomainMessage> {
    let Some(s) = current(state) else {
        return Task::none();
    };
    if s.browser.windows.stops.id != id
        || s.mode != mode
        || !height.is_finite()
        || s.browser.editor.is_some()
        || s.busy
    {
        return Task::none();
    }
    let Some(view) = picker(state, s, geometry(state, s, mode).0, height)
    else {
        return Task::none();
    };
    let Some((member, y)) = view.paged_position(stop) else {
        return Task::none();
    };
    let (target, replay) =
        (view.target(), s.browser.windows.stops.groups.len() > 1);
    cursor::follow(state, target, stop, false, replay);
    let s = state.catalog.surface.as_mut().expect("active surface");
    s.browser.windows.stops.anchor = Some(member);
    s.grid.scroll_y = y;
    s.grid.viewport_height = height;
    Task::batch([s.restore_grid(), demand(state)])
}
