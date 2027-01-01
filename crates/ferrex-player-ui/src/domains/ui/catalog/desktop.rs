//! Music and Anime share the desktop Browse header, scroll surface and
//! movie card widgets. A page and its artwork stay in one signed-in visit.
use super::*;
use crate::{
    common::input_focus,
    domains::ui::views::{
        browse_controls::Menu,
        library_surface::{self, SurfaceGeometry},
    },
};
use ferrex_player_kit::{Icon, action, empty, failed, field, item, menu, word};
use iced::{
    Alignment, Element, Length, Size,
    widget::{Space, column, container, row, text},
};

mod cards;
mod controls;
mod filters;
pub use filters::Edit as Filter;
#[cfg(test)]
pub(super) use filters::example;
pub(crate) use filters::{
    FIRST as FIRST_FILTER, active_editor, begin as begin_filters,
};
pub(super) use filters::{change as edit_filters, received as terms};
mod jump;
mod music;
mod windows;
pub(super) use jump::{choose as seek, scrolled};

pub(crate) use controls::{back_label, contextual, count, lines, toolbar};
pub(super) use windows::demand;

#[derive(Default)]
pub(super) struct Browser {
    pub(super) enabled: bool,
    pub(super) legacy: bool,
    // A direct Play has an intermediate detail for authorization. Restore
    // its caller when the player stops or moves to the dock.
    pub(super) play_from_parent: bool,
    pub(super) restore_after_player: bool,
    /// Refresh a retained detail once the last checkpoint is settled.
    pub(super) refresh_after_player: bool,
    find: bool,
    sort: Sort,
    pub(super) activity: Option<&'static str>,
    filters: Vec<(&'static str, String)>,
    editor: Option<filters::Editor>,
    windows: windows::Windows,
    saved: Vec<windows::Saved>,
}

#[derive(Clone, Copy)]
struct Sort {
    key: &'static str,
    descending: bool,
}
impl Default for Sort {
    fn default() -> Self {
        Self {
            key: "title",
            descending: false,
        }
    }
}

#[derive(Clone)]
pub enum Input {
    ToggleFind,
    Find,
    Reset,
    Sort(&'static str, bool),
    Activity(&'static str),
    Remove(&'static str),
    Retry,
}

fn grid(s: &Surface) -> bool {
    s.browser.enabled
        && (s.is_collection() || s.video_profile())
        && !s.managing
        && !s.lists.visible
        && !s.transfer.visible
        && !s.room_controls
        && matches!(
            s.nav.visit().route,
            CatalogRoute::Titles { .. } | CatalogRoute::Children { .. }
        )
}

fn current(state: &State) -> Option<&Surface> {
    if state.interface_mode.is_tenfoot() || !visible(state) {
        return None;
    }
    active(state).filter(|s| grid(s))
}

impl Surface {
    fn music(&self) -> bool {
        self.selected().is_some_and(|f| f.family == "music")
    }

    fn songs(&self) -> bool {
        self.music()
            && match self.nav.visit().route {
                CatalogRoute::Titles { .. } => self.shelf == "songs",
                CatalogRoute::Children { scheme, .. } => matches!(
                    scheme.as_str(),
                    "songs" | "album" | "disc" | "tracks"
                ),
                _ => false,
            }
    }

    fn browse(&self, input: Input) -> UiMessage {
        self.click(Action::Browse(input))
    }
}

fn geometry(
    state: &State,
    s: &Surface,
    mode: ViewMode,
) -> (SurfaceGeometry, f32) {
    let layout = s.card_layout(state);
    let mode = if s.music() { ViewMode::Posters } else { mode };
    let inset = library_surface::view::content_inset(
        state.window_size.width,
        layout.scale,
    );
    let width = (state.window_size.width - inset * 2.).max(1.);
    let mut geo = SurfaceGeometry::new(
        mode,
        width,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2. * layout.v_animation_padding,
    );
    if mode == ViewMode::Posters && s.songs() {
        geo = SurfaceGeometry {
            card_width: width,
            columns: 1,
            card_height: layout.scale * 68.,
            gap: 0.,
            row_height: layout.scale * 68.,
        };
    }
    (geo, inset)
}

pub(super) fn content(state: &State) -> Option<Element<'_, UiMessage>> {
    let s = current(state)?;
    let kit = &state.domains.ui.state.size_provider.kit();
    let (geo, inset) = geometry(state, s, s.mode);
    let mut content = column![].width(Length::Fill).height(Length::Fill);
    if let Some(controls) = controls::strip(state, s, inset) {
        content = content.push(controls);
    }
    let Some(page) = &s.page else {
        let waiting: Element<UiMessage> = if s.busy {
            let skeleton = library_surface::view::surface_indexed_inset(
                geo.columns * 4,
                &s.grid,
                geo,
                inset,
                |_, geo| cards::waiting(state, s, geo),
                |_| UiMessage::NoOp,
            );
            skeleton
        } else {
            failed(
                kit,
                "Couldn’t load this view",
                "Check your connection and try again.",
            )
            .action(
                action(kit, "Try again")
                    .on_press(s.click(Action::Refresh))
                    .id("catalog-retry"),
            )
            .into()
        };
        return Some(content.push(waiting).into());
    };
    if s.browser.windows.failed() {
        let notice = row![
            text("Some titles couldn’t load").color(word::soft()),
            action(kit, "Try again")
                .id("catalog-retry-more")
                .on_press(s.browse(Input::Retry))
        ]
        .align_y(Alignment::Center)
        .spacing(kit.px(12.));
        content = content.push(container(notice).padding([kit.px(4.), inset]));
    }
    let count = s.total(page);
    if count == 0 {
        let filtered = !s.submitted.is_empty()
            || !s.browser.filters.is_empty()
            || s.browser.activity.is_some();
        let message = if filtered {
            empty(
                kit,
                Icon::Search,
                "No matching titles",
                "Try a different search or clear the current filters.",
            )
            .action(
                action(kit, "Clear search and filters")
                    .id("catalog-reset")
                    .on_press(s.browse(Input::Reset)),
            )
        } else {
            let (icon, label, note) = if !matches!(
                s.nav.visit().route,
                CatalogRoute::Titles { .. }
            ) {
                (
                    Icon::List,
                    "Nothing in this selection",
                    "Choose a different order or go back to the library.",
                )
            } else if s.music() && s.shelf == "albums" {
                (
                    Icon::Disc3,
                    "No albums yet",
                    "Try Songs or Videos for recordings without an album.",
                )
            } else if s.shelf != "library" {
                (
                    Icon::List,
                    "Nothing in this section yet",
                    "Try another section or check again after the next scan.",
                )
            } else if s.music() {
                (
                    Icon::Music,
                    "No music yet",
                    "Albums and tracks appear here as this library is scanned.",
                )
            } else {
                (
                    Icon::Tv,
                    "No anime yet",
                    "Published series and films appear here after matching and review.",
                )
            };
            empty(kit, icon, label, note)
        };
        return Some(content.push(message).into());
    }
    if s.songs() {
        content = content.push(
            container(cards::headings(state, s, geo)).center_x(Length::Fill),
        );
    }
    let surface = iced::widget::responsive(move |size| {
        jump::view(state, s, count, geo, inset, size.height)
    });
    Some(content.push(surface).into())
}

pub(crate) fn change_mode(
    state: &mut State,
    id: library_surface::SurfaceId,
    mode: ViewMode,
) -> Option<Task<DomainMessage>> {
    if library_surface::current_surface(state) != Some(id) {
        return None;
    }
    if current(state)?.music() {
        return Some(Task::none());
    }
    let s = state.catalog.surface.as_mut()?;
    s.mode = mode;
    Some(demand(state))
}

pub(super) fn intercept(
    state: &mut State,
    command: &Action,
) -> Option<DomainUpdateResult> {
    use crate::domains::ui::library_ui::{
        LibraryUiMessage, update::update_library_ui,
    };
    let s = current(state)?;
    match command {
        Action::Layout(_) if s.music() => Some(none()),
        Action::Layout(mode) => {
            let id = library_surface::current_surface(state)?;
            Some(update_library_ui(
                state,
                LibraryUiMessage::SetViewMode(id, *mode),
            ))
        }
        Action::Back
            if s.origin.as_ref().is_some_and(|o| !o.direct)
                && matches!(
                    s.nav.visit().route,
                    CatalogRoute::Titles { .. }
                ) =>
        {
            let origin = state.catalog.surface.as_mut()?.origin.take()?;
            Some(done(origin.restore(state)))
        }
        Action::Back if s.browser.find => {
            let input = Input::ToggleFind;
            let s = state.catalog.surface.as_mut()?;
            Some(done(controls::input(s, input).unwrap_or_default()))
        }
        _ => None,
    }
}

pub(super) fn can_back(s: &Surface) -> bool {
    grid(s) && (s.browser.find || s.origin.is_some())
}

pub(super) use controls::input;
pub(super) use windows::{accept, first, received, refreshed, request_failed};

pub(super) fn changed_section(s: &mut Surface) {
    if !s.browser.enabled {
        return;
    }
    if !s.sorts().iter().any(|(key, _)| *key == s.browser.sort.key) {
        s.browser.sort = Sort::default();
    }
    if !s.browser.legacy
        && matches!(s.shelf, "artists" | "genres" | "folders" | "franchises")
        && matches!(s.browser.activity, Some("resume" | "unplayed"))
    {
        s.browser.activity = None;
    }
    if !s.allows_artwork_filter() {
        s.browser.filters.retain(|(key, _)| *key != "artwork");
    }
    if s.browser.legacy {
        s.browser.filters.clear();
        s.browser.activity = None;
    }
}

pub(super) fn open_shelf(
    s: &mut Surface,
    key: &str,
    query: Option<String>,
) -> Option<Task<DomainMessage>> {
    if !grid(s) {
        return None;
    }
    match key {
        "listening" | "watching" => {
            s.shelf = if key == "listening" {
                "songs"
            } else {
                "library"
            };
            s.browser.activity = Some("resume");
            s.browser.sort = Sort {
                key: "last_play",
                descending: true,
            };
        }
        "albums" | "songs" | "videos" | "anime" => {
            s.shelf = match key {
                "albums" => "albums",
                "songs" => "songs",
                "videos" => "videos",
                _ => "library",
            };
            s.browser.sort = Sort {
                key: "added",
                descending: true,
            };
        }
        "music_matches" | "anime_matches" => {
            s.shelf = "library";
            s.search = query?;
            s.submitted = s.search.clone();
            s.browser.find = true;
        }
        _ => return None,
    }
    s.on_route()
}
