//! Desktop Browse header. Query and Save owners retain authority.
pub(crate) mod native;
use super::{
    components::primitives,
    header,
    library_filter_panel::{self, Editor},
    library_surface::{self, ViewMode},
};
use crate::domains::ui::catalog;
use crate::{
    common::{
        input_focus,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        library_ui::{LibraryUiMessage, update_library_ui},
        messages::UiMessage,
        shell_ui::{
            Destination, Scope, UiShellMessage, destinations, update_shell_ui,
        },
        types::ViewState,
        widgets::{
            keyboard_action::keyboard_action_with_id, sort_option::SortOption,
        },
    },
    state::State,
};
use ferrex_player_kit::{item, menu, popup, word};
use iced::{
    Element, Length, Task,
    advanced::widget::{operate, operation::scope},
    widget::{Space, button, container, row, scrollable, text, tooltip},
};
use lucide_icons::Icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Library,
    Sort,
    Filters,
    Section,
    Tools,
}
impl Menu {
    pub(crate) fn opener(self) -> &'static str {
        match self {
            Self::Library => "browse-library-open",
            Self::Sort => "browse-sort-open",
            Self::Filters => "browse-filter-open",
            Self::Section => "browse-catalog-section",
            Self::Tools => "browse-catalog-tools",
        }
    }
}
#[derive(Debug, Default)]
pub struct BarState {
    pub height: f32,
    pub menu: Option<Menu>,
    filters: Option<Editor>,
}
#[derive(Debug, Clone)]
pub enum Message {
    Toggle(Menu),
    EditFilters(library_filter_panel::Edit),
    ApplyFilters,
    Close,
    Pick(Box<LibraryUiMessage>),
    SelectLibrary(Destination),
    Measured(f32),
}
pub(super) fn message(m: Message) -> UiMessage {
    LibraryUiMessage::BrowseControls(m).into()
}
pub fn active(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && !catalog::desktop::contextual(state)
        && matches!(state.domains.ui.state.view, ViewState::Library)
        && matches!(
            state.domains.ui.state.scope,
            Scope::BrowseAll | Scope::Library(_)
        )
}
pub fn synchronize(state: &mut State) {
    let content_start = active(state).then(|| header::actual_height(state));
    let bar = &library_surface::retained(state).browse_controls;
    let dismiss = content_start.is_none()
        || (bar.menu == Some(Menu::Filters)
            && bar.filters.is_none()
            && !catalog::desktop::active_editor(state))
        || bar.filters.as_ref().is_some_and(|editor| {
            !editor.current(state)
                || catalog::visible(state)
                || destinations::awaiting_choice(state)
        });
    if dismiss || bar.menu != Some(Menu::Filters) {
        catalog::desktop::begin_filters(state, false);
    }
    let ui = &mut state.domains.ui.state;
    let bar = &mut ui.library_surfaces.browse_controls;
    if dismiss {
        bar.menu = None;
    }
    if bar.menu != Some(Menu::Filters) {
        bar.filters = None;
    }
    ui.background_shader_state.browse_content_start = content_start;
    if content_start.is_some() {
        ui.background_shader_state.update_depth_lines(
            &ui.view,
            state.window_size.width,
            state.window_size.height,
            ui.scope.lib_id().map(|id| id.0),
        );
    }
}
pub fn update(state: &mut State, m: Message) -> DomainUpdateResult {
    if !active(state) {
        return DomainUpdateResult::task(Task::none());
    }
    let catalog_grid = catalog::desktop::toolbar(state).is_some();
    if ((catalog::visible(state) || destinations::awaiting_choice(state))
        && (matches!(
            m,
            Message::Pick(_) | Message::ApplyFilters | Message::EditFilters(_)
        ) || !catalog_grid
            && matches!(m, Message::Toggle(Menu::Filters | Menu::Sort))))
        || (!catalog_grid
            && matches!(m, Message::Toggle(Menu::Section | Menu::Tools)))
    {
        return DomainUpdateResult::task(Task::none());
    }
    match m {
        Message::Measured(height) => {
            library_surface::retained_mut(state).browse_controls.height =
                height;
            DomainUpdateResult::task(Task::none())
        }
        Message::Toggle(menu) => {
            let open = library_surface::retained(state).browse_controls.menu
                != Some(menu);
            catalog::desktop::begin_filters(
                state,
                open && catalog_grid && menu == Menu::Filters,
            );
            let filters = (open && !catalog_grid && menu == Menu::Filters)
                .then(|| Editor::new(state));
            let bar = &mut library_surface::retained_mut(state).browse_controls;
            bar.menu = open.then_some(menu);
            bar.filters = filters;
            // The popup itself owns initial focus. Its opener is in the main scene.
            DomainUpdateResult::task(if open {
                Task::none()
            } else {
                input_focus::main(menu.opener())
            })
        }
        Message::EditFilters(edit) => {
            let ui = &mut state.domains.ui.state;
            let Some(editor) = &mut ui.library_surfaces.browse_controls.filters
            else {
                return DomainUpdateResult::task(Task::none());
            };
            DomainUpdateResult::task(editor.edit(
                edit,
                &ui.size_provider.kit(),
                state.window_size,
            ))
        }
        Message::Close
        | Message::ApplyFilters
        | Message::Pick(_)
        | Message::SelectLibrary(_) => {
            let bar = &mut library_surface::retained_mut(state).browse_controls;
            if matches!(m, Message::ApplyFilters)
                && bar.menu != Some(Menu::Filters)
            {
                return DomainUpdateResult::task(Task::none());
            }
            let opener = bar.menu.take().map(Menu::opener);
            let filters = bar.filters.take();
            catalog::desktop::begin_filters(state, false);
            let mut result = match (m, filters) {
                (Message::ApplyFilters, Some(editor))
                    if editor.current(state) =>
                {
                    editor.draft.project(&mut state.domains.ui.state);
                    update_library_ui(state, LibraryUiMessage::ApplyFilters)
                }
                (Message::Pick(action), _) => update_library_ui(state, *action),
                (Message::SelectLibrary(destination), _) => update_shell_ui(
                    state,
                    UiShellMessage::SelectDestination(destination),
                ),
                _ => DomainUpdateResult::task(Task::none()),
            };
            if let Some(opener) = opener {
                result.task =
                    Task::batch([result.task, input_focus::main(opener)]);
            }
            result
        }
    }
}
pub(super) fn result_count(state: &State) -> String {
    if let Some(count) = catalog::desktop::count(state) {
        return count;
    }
    if let Some(label) = catalog::visible_library_label(state) {
        return label.to_owned();
    }
    if destinations::awaiting_choice(state) {
        return String::new();
    }
    if super::library::no_libraries(state) {
        return "No libraries".into();
    }
    match state.domains.ui.state.scope {
        Scope::BrowseAll => {
            use crate::domains::ui::library_ui::all_libraries;
            if let Some(index) = all_libraries::applied(state) {
                let counts = &index.counts;
                let noun = if counts.movies.total == 1 {
                    "Movie"
                } else {
                    "Movies"
                };
                let mut value = format!(
                    "{} {noun} · {} Series",
                    counts.movies.matched, counts.series.matched
                );
                if counts.movies.matched != counts.movies.total
                    || counts.series.matched != counts.series.total
                {
                    value = format!(
                        "{} of {} {noun} · {} of {} Series",
                        counts.movies.matched,
                        counts.movies.total,
                        counts.series.matched,
                        counts.series.total
                    );
                }
                if all_libraries::pending_request(state).is_some() {
                    value.push_str(" · Loading…");
                }
                value
            } else if all_libraries::pending_request(state).is_none()
                && all_libraries::retained(state).error.is_some()
            {
                "Unavailable".into()
            } else {
                "Loading…".into()
            }
        }
        Scope::Library(id)
            if crate::domains::ui::library_ui::scoped_indices::applied(
                state, id,
            )
            .is_some() =>
        {
            let index =
                crate::domains::ui::library_ui::scoped_indices::applied(
                    state, id,
                )
                .unwrap();
            let count = if index.counts.movies.total > 0
                || index.counts.movies.matched > 0
            {
                &index.counts.movies
            } else {
                &index.counts.series
            };
            let noun = if count.total == 1 { "title" } else { "titles" };
            if count.total == count.matched {
                format!("{} {noun}", count.matched)
            } else {
                format!("{} of {} {noun}", count.matched, count.total)
            }
        }
        Scope::Library(_)
            if super::library_surface::card_summaries::indexed_browse(
                state,
            ) =>
        {
            if let crate::domains::ui::tabs::TabState::Library(tab) =
                state.tab_manager.active_tab()
                && tab.query.error.is_some()
            {
                "Unavailable".into()
            } else {
                "Loading…".into()
            }
        }
        Scope::Library(id) => state
            .domains
            .library
            .state
            .libraries
            .iter()
            .find(|lib| lib.id == id)
            .and_then(|lib| {
                super::library_controls_bar::library_item_count(
                    state,
                    id,
                    &lib.library_type,
                )
            })
            .unwrap_or_else(|| "Loading…".into()),
        _ => String::new(),
    }
}
fn action<'a>(
    label: Element<'a, UiMessage>,
    id: impl Into<iced::advanced::widget::Id>,
    m: UiMessage,
    scale: f32,
) -> Element<'a, UiMessage> {
    header::cell_frame(
        keyboard_action_with_id(
            button(container(label).center_y(Length::Fill))
                .on_press(m.clone())
                .style(header::cell_style(false, false))
                .height(64.0 * scale)
                .padding([0, 16]),
            m,
            scale,
            id,
        ),
        false,
        false,
    )
}
pub fn view(state: &State) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let open = library_surface::retained(state).browse_controls.menu;
    let bar = iced::widget::responsive(move |bounds| {
        let compact = bounds.width < 820.0 * scale;
        let (navigation, tools) = header::desktop_primary_parts(state, compact);
        let tools: Element<'_, UiMessage> = tools;
        let strip = native::row(
            navigation,
            browse_group(
                state,
                compact
                    || catalog::desktop::toolbar(state).is_some()
                        && bounds.width < 1130.0 * scale,
            ),
            tools,
            bounds.width,
            scale,
        );
        scrollable(strip)
            .id(native::OUTER)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::default()
                    .width(6.0 * scale)
                    .scroller_width(6.0 * scale)
                    .spacing(2.0 * scale),
            ))
            .width(Length::Fill)
            .height(Length::Shrink)
            .into()
    })
    .height(Length::Shrink);
    let bar =
        native::host(bar.into(), |height| message(Message::Measured(height)));
    let kit = &state.domains.ui.state.size_provider.kit();
    let list = open.and_then(|open| lines(state, open));
    let bar = popup(kit, bar, list, message(Message::Close));
    match open {
        Some(Menu::Filters) => bar
            .below(Menu::Filters.opener())
            .initial_focus(if catalog::desktop::active_editor(state) {
                catalog::desktop::FIRST_FILTER
            } else {
                library_filter_panel::FIRST
            })
            .min_room(library_filter_panel::MIN_ROOM)
            .into(),
        Some(open) => bar.below(open.opener()).into(),
        None => bar.into(),
    }
}

/// How many filters hold for the titles that are shown.
fn filters_in_use(state: &State) -> usize {
    let applied = match state.domains.ui.state.scope {
        Scope::BrowseAll => {
            crate::domains::ui::library_ui::all_libraries::applied(state)
                .map(|applied| &applied.filters)
        }
        Scope::Library(id) => {
            use crate::domains::ui::tabs::{TabId, TabState};
            state
                .tab_manager
                .get_tab(TabId::Library(id))
                .and_then(|tab| {
                    let TabState::Library(tab) = tab else {
                        return None;
                    };
                    tab.query
                        .applied
                        .as_ref()
                        .filter(|accepted| accepted.authority.is_current(state))
                        .map(|accepted| &accepted.filters)
                })
        }
        _ => None,
    };
    applied.map_or(0, |filters| {
        filters.genres.len()
            + filters.content_ratings.len()
            + usize::from(filters.year_range.is_some())
            + usize::from(filters.resolution_range.is_some())
            + usize::from(filters.watch_status.is_some())
    })
}

fn browse_group(state: &State, compact: bool) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let id = library_surface::current_surface(state).unwrap();
    let mode = catalog::mode(state).unwrap_or_else(|| {
        library_surface::retained(state).preferences.mode(id)
    });
    let library = catalog::desktop::toolbar(state);
    let summary =
        library
            .as_ref()
            .map(|bar| bar.sort.clone())
            .unwrap_or_else(|| {
                crate::domains::ui::widgets::sort_option::sort_summary_label(
                    state.domains.ui.state.sort_by,
                    state.domains.ui.state.sort_order,
                )
            });
    let n = library
        .as_ref()
        .map_or_else(|| filters_in_use(state), |bar| bar.filters);
    let control_label = |label, detail: String| {
        row![
            text(label).size(14.0 * scale),
            if detail.is_empty() {
                Element::from(Space::new())
            } else {
                text(detail).size(14.0 * scale).color(word::soft()).into()
            },
        ]
        .spacing(6.0 * scale)
    };
    let sort = action(
        control_label(
            "Sort",
            if compact {
                String::new()
            } else {
                summary.clone()
            },
        )
        .into(),
        Menu::Sort.opener(),
        message(Message::Toggle(Menu::Sort)),
        scale,
    );
    let sort: Element<'_, UiMessage> = if compact {
        primitives::hint_tooltip(
            sort,
            text(summary),
            tooltip::Position::Bottom,
            scale,
        )
        .into()
    } else {
        sort
    };
    let filter = action(
        control_label(
            "Filters",
            if n == 0 { String::new() } else { n.to_string() },
        )
        .into(),
        Menu::Filters.opener(),
        message(Message::Toggle(Menu::Filters)),
        scale,
    );
    let save_message =
        crate::domains::ui::library_ui::query_state::capture_browse_save(state)
            .map(|_| UiMessage::from(LibraryUiMessage::BeginBrowseSave));
    let save = header::header_icon(
        Icon::BookmarkPlus,
        "Save as collection",
        save_message,
        false,
        scale,
        48.0 * scale,
    );
    let (sign, caption) = if let Some(bar) = &library {
        (bar.icon, bar.mode)
    } else {
        (Icon::Columns2, "Posters")
    };
    let layout: [Element<'_, UiMessage>; 2] = [
        (ViewMode::Wide, Icon::Rows2, "Wide", "browse-wide"),
        (ViewMode::Posters, sign, caption, "browse-posters"),
    ]
    .map(|(choice, sign, word, control)| {
        let sign =
            crate::common::ui_utils::icon_text_with_size(sign, 20.0 * scale);
        let label: Element<'_, UiMessage> = if compact {
            sign.into()
        } else {
            row![sign, text(word).size(14.0 * scale)]
                .spacing(8.0 * scale)
                .align_y(iced::Alignment::Center)
                .into()
        };
        let m: UiMessage = if mode == choice {
            UiMessage::NoOp
        } else {
            catalog::layout(state, choice).unwrap_or_else(|| {
                LibraryUiMessage::SetViewMode(id, choice).into()
            })
        };
        let b = keyboard_action_with_id(
            button(
                container(label)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            )
            .width(if compact { 48.0 * scale } else { 120.0 * scale })
            .height(64.0 * scale)
            .padding([0, if compact { 0 } else { 16 }])
            .on_press(m.clone())
            .style(header::layout_style(mode == choice)),
            m,
            scale,
            control,
        );
        primitives::hint_tooltip(
            header::cell_frame(b, mode == choice, false),
            word,
            tooltip::Position::Bottom,
            scale,
        )
        .into()
    });
    let mut group = row![library_picker(state, compact)];
    if let Some(bar) = &library
        && let Some(section) = bar.section
    {
        let label = row![
            text(section).size(14.0 * scale),
            crate::common::ui_utils::icon_text_with_size(
                Icon::ChevronDown,
                14.0 * scale
            ),
        ]
        .align_y(iced::Alignment::Center)
        .spacing(6.0 * scale);
        group = group.push(action(
            label.into(),
            Menu::Section.opener(),
            message(Message::Toggle(Menu::Section)),
            scale,
        ));
    }
    let count = count_label(state, 14.0 * scale);
    if destinations::awaiting_choice(state) {
        group = group.push(count);
    } else {
        // Its line parts the first of the two from the room before them.
        group = group.push(header::cell_frame(count, false, false));
        let icon = |symbol, name: &'static str, id: &'static str, event| {
            let label = crate::common::ui_utils::icon_text_with_size(
                symbol,
                19.0 * scale,
            );
            let cell = action(label.into(), id, event, scale);
            Element::from(primitives::hint_tooltip(
                cell,
                name,
                tooltip::Position::Bottom,
                scale,
            ))
        };
        if let Some(bar) = &library {
            if let Some(back) = &bar.back {
                group = group.push(icon(
                    Icon::ArrowLeft,
                    "Back",
                    "catalog-back",
                    back.clone(),
                ));
            }
            if let Some(lists) = &bar.playlists {
                let label: Element<UiMessage> = if compact {
                    let symbol = if bar.music {
                        Icon::ListMusic
                    } else {
                        Icon::ListVideo
                    };
                    crate::common::ui_utils::icon_text_with_size(
                        symbol,
                        20.0 * scale,
                    )
                    .into()
                } else {
                    text("Playlists").size(14.0 * scale).into()
                };
                let lists =
                    action(label, "catalog-playlists", lists.clone(), scale);
                group = group.push(primitives::hint_tooltip(
                    lists,
                    "Playlists",
                    tooltip::Position::Bottom,
                    scale,
                ));
            }
            if let Some(find) = &bar.find {
                group = group.push(icon(
                    Icon::Search,
                    "Search this library",
                    "catalog-find",
                    find.clone(),
                ));
            }
        }
        if let Some(bar) = library.as_ref().filter(|bar| bar.music) {
            for (key, symbol, label, chosen, event) in &bar.music_tabs {
                let glyph = crate::common::ui_utils::icon_text_with_size(
                    *symbol,
                    19. * scale,
                );
                let cell: Element<'_, UiMessage> = if compact {
                    glyph.into()
                } else {
                    text(*label).size(14. * scale).into()
                };
                let control = keyboard_action_with_id(
                    button(
                        container(cell)
                            .center_x(Length::Fill)
                            .center_y(Length::Fill),
                    )
                    .width(if compact { 42. * scale } else { 80. * scale })
                    .height(64. * scale)
                    .padding(0)
                    .on_press(event.clone())
                    .style(header::layout_style(*chosen)),
                    event.clone(),
                    scale,
                    format!("catalog-music-{key}"),
                );
                group = group.push(primitives::hint_tooltip(
                    header::cell_frame(control, *chosen, false),
                    *label,
                    tooltip::Position::Bottom,
                    scale,
                ));
            }
        } else {
            group = group.push(row(layout));
        }
        if let Some((label, message)) = catalog::profile_toggle(state) {
            group = group.push(action(
                text(label).size(14.0 * scale).into(),
                "browse-anime-order",
                message,
                scale,
            ));
        }
        if let Some(bar) = library {
            if !compact && let Some(draft) = bar.draft {
                group = group.push(icon(
                    Icon::BookmarkPlus,
                    "New smart playlist",
                    "catalog-new-smart",
                    draft,
                ));
            }
            if !bar.sort.is_empty() {
                group = group.push(sort);
            }
            if bar.section.is_some() {
                group = group.push(filter);
            }
            group = group.push(icon(
                Icon::Ellipsis,
                "Library actions",
                Menu::Tools.opener(),
                message(Message::Toggle(Menu::Tools)),
            ));
        } else if !catalog::visible(state) {
            group = group.push(save).push(sort).push(filter);
        }
    }
    group
        .spacing(0)
        .align_y(iced::Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// Count metadata consumes only the flexible space between the picker and actions.
pub(super) fn count_label(
    state: &State,
    font_size: f32,
) -> Element<'_, UiMessage> {
    let count = result_count(state);
    let full = count.clone();
    let scale = state.domains.ui.state.size_provider.scale;
    let desktop = !state.interface_mode.is_tenfoot();
    let value = iced::widget::responsive(move |bounds| {
        let available = (bounds.width - 32.0 * scale).max(0.0);
        // Leave a flexible gap when only an ellipsis would fit. The
        // tooltip still carries the count without crowding the layout switch.
        if desktop && available < 3.0 * font_size {
            return Space::new().width(Length::Fill).into();
        }
        container(
            text(header::picker_elide(&count, available, font_size))
                .font(iced::Font::with_name("Inter"))
                .size(font_size)
                .wrapping(iced::widget::text::Wrapping::None)
                .color(word::soft()),
        )
        .padding([0.0, 16.0 * scale])
        .center_y(Length::Fill)
        .into()
    })
    .width(Length::Fill)
    .height(64.0 * scale);
    primitives::hint_tooltip(
        value,
        text(full),
        tooltip::Position::Bottom,
        scale,
    )
    .into()
}

fn library_picker(state: &State, compact: bool) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let scope = state.domains.ui.state.scope;
    let choosing = destinations::awaiting_choice(state);
    let label = destinations::browse_libraries(state)
        .find(|library| Some(library.id) == scope.lib_id())
        .map(|library| library.name.as_str())
        .unwrap_or(match scope {
            Scope::BrowseAll if !choosing => "All libraries",
            _ => "Choose library",
        });
    let display = if compact && !choosing && matches!(scope, Scope::BrowseAll) {
        "All"
    } else {
        label
    };
    let cap = if !compact {
        240.0
    } else if state.window_size.width >= 820.0 * scale {
        160.0
    } else {
        100.0
    };
    let cap = cap * scale;
    let chrome = 32.0 + 20.0 * scale;
    let width = (header::picker_text_width(display, 14.0 * scale) + chrome)
        .min(cap)
        .max(48.0 * scale);
    let shortened = header::picker_elide(display, width - chrome, 14.0 * scale);
    let picker = action(
        row![
            text(shortened)
                .size(14.0 * scale)
                .font(iced::Font::with_name("Inter")),
            crate::common::ui_utils::icon_text_with_size(
                Icon::ChevronDown,
                14.0 * scale
            )
        ]
        .spacing(6.0 * scale)
        .width(Length::Fill)
        .align_y(iced::Alignment::Center)
        .into(),
        Menu::Library.opener(),
        message(Message::Toggle(Menu::Library)),
        scale,
    );
    primitives::hint_tooltip(
        container(picker).width(width),
        text(format!("Choose library · {label}")),
        tooltip::Position::Bottom,
        scale,
    )
    .into()
}

fn lines(state: &State, open: Menu) -> Option<Element<'_, UiMessage>> {
    if open != Menu::Library && catalog::desktop::toolbar(state).is_some() {
        return catalog::desktop::lines(state, open);
    }
    let kit = &state.domains.ui.state.size_provider.kit();
    let ui = &state.domains.ui.state;
    let pick = |pick| message(Message::Pick(Box::new(pick)));
    let list = match open {
        Menu::Section | Menu::Tools => return None,
        Menu::Library => {
            let libraries = destinations::browse_libraries(state).enumerate();
            menu(
                kit,
                libraries.map(|(index, library)| {
                    let go = Destination::Browse(library.id);
                    item(kit, library.name.clone())
                        .selected(ui.scope.lib_id() == Some(library.id))
                        .id(format!("browse-library-option-{index}"))
                        .on_press(message(Message::SelectLibrary(go)))
                }),
            )
        }
        Menu::Sort => {
            use crate::domains::ui::widgets::sort_option::{
                direction_summary, opposite_order,
            };
            use ferrex_core::player_prelude::{LibraryType, SortBy};
            let field = ui.sort_by;
            let usual = field.default_order();
            let orders = [usual, opposite_order(usual)].into_iter();
            let orders = orders.enumerate().map(|(index, order)| {
                item(kit, direction_summary(field, order))
                    .selected(ui.sort_order == order)
                    .id(format!("browse-sort-option-{index}"))
                    .on_press(pick(LibraryUiMessage::SetSortOrder(order)))
            });
            let series = matches!(
                state.tab_manager.active_tab(),
                crate::domains::ui::tabs::TabState::Library(tab)
                    if tab.library_type == LibraryType::Series
            );
            let fields = SortOption::OPTIONS.iter().filter(|option| {
                !series
                    || !matches!(
                        option.value,
                        SortBy::Runtime | SortBy::CreatedAt
                    )
            });
            let fields = fields.enumerate().map(|(index, option)| {
                item(kit, option.label)
                    .selected(field == option.value)
                    .id(format!("browse-sort-option-{}", index + 2))
                    .on_press(pick(LibraryUiMessage::SetSortBy(option.value)))
            });
            menu(kit, orders).then(fields).width(280.0)
        }
        Menu::Filters => {
            let bar = &library_surface::retained(state).browse_controls;
            return Some(library_filter_panel::view(
                state,
                bar.filters.as_ref()?,
            ));
        }
    };
    Some(list.id("browse-menu-scroll").into())
}

/// Ordinary Browse controls participate in the existing whole-window focus order.
pub fn traverse_task(state: &State, backwards: bool) -> Task<DomainMessage> {
    let Some(window) = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
    else {
        return Task::none();
    };
    let operation: Box<dyn iced::advanced::widget::Operation<()>> =
        if crate::domains::ui::channels::finite_review_tab_active(state) {
            crate::domains::ui::channels::review_tab(backwards)
        } else if backwards {
            Box::new(
                iced::advanced::widget::operation::focusable::focus_previous(),
            )
        } else {
            Box::new(iced::advanced::widget::operation::focusable::focus_next())
        };
    let scene = input_focus::scope_id(window, state.focus.input_generation());
    operate(scope(scene, operation)).map(|()| DomainMessage::NoOp)
}
