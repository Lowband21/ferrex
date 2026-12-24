//! Desktop Browse header. Query and Save owners retain authority.
pub(crate) mod native;
use super::{components::primitives, header, library_surface};
use crate::domains::ui::catalog;
use crate::{
    common::{
        input_focus,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        library_ui::LibraryUiMessage,
        messages::UiMessage,
        shell_ui::{
            Destination, Scope, UiShellMessage, destinations, update_shell_ui,
        },
        theme::FerrexTheme,
        types::ViewState,
        widgets::{
            keyboard_action::keyboard_action_with_id, sort_dropdown::SortOption,
        },
    },
    state::State,
};
use iced::{
    Element, Length, Task,
    widget::{
        Space, button, column, container, row, scrollable, text, tooltip,
    },
};
use lucide_icons::Icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Library,
    Sort,
    Filters,
}
impl Menu {
    fn opener(self) -> &'static str {
        match self {
            Self::Library => "browse-library-open",
            Self::Sort => "browse-sort-open",
            Self::Filters => "browse-filter-open",
        }
    }
    fn first(self) -> &'static str {
        match self {
            Self::Library => "browse-library-option-0",
            Self::Sort => "browse-sort-option-0",
            Self::Filters => "browse-filter-option-0",
        }
    }
}
#[derive(Debug, Default)]
pub struct BarState {
    pub height: f32,
    pub menu: Option<Menu>,
}
#[derive(Debug, Clone)]
pub enum Message {
    Toggle(Menu),
    Close,
    Pick(Box<LibraryUiMessage>),
    SelectLibrary(Destination),
    Measured(f32),
}
fn message(m: Message) -> UiMessage {
    LibraryUiMessage::BrowseControls(m).into()
}
pub fn active(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::Library)
        && matches!(
            state.domains.ui.state.scope,
            Scope::BrowseAll | Scope::Library(_)
        )
}
pub fn synchronize(state: &mut State) {
    let content_start = active(state).then(|| header::actual_height(state));
    let ui = &mut state.domains.ui.state;
    if content_start.is_none() {
        ui.library_surfaces.browse_controls.menu = None;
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
    if (catalog::visible(state) || destinations::awaiting_choice(state))
        && matches!(
            m,
            Message::Toggle(Menu::Filters | Menu::Sort) | Message::Pick(_)
        )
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
            let bar = &mut library_surface::retained_mut(state).browse_controls;
            let target = if bar.menu == Some(menu) {
                bar.menu = None;
                menu.opener()
            } else {
                bar.menu = Some(menu);
                menu.first()
            };
            DomainUpdateResult::task(input_focus::main(target))
        }
        Message::Close | Message::Pick(_) | Message::SelectLibrary(_) => {
            let opener = library_surface::retained_mut(state)
                .browse_controls
                .menu
                .take()
                .map(Menu::opener);
            let mut result = match m {
                Message::Pick(action) => {
                    crate::domains::ui::library_ui::update::update_library_ui(
                        state, *action,
                    )
                }
                Message::SelectLibrary(destination) => update_shell_ui(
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
    if catalog::visible(state) {
        return "Personal Videos".to_owned();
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
    let popup = open.map(|menu| popup(state, menu));
    let bar = iced::widget::responsive(move |bounds| {
        let compact = bounds.width < 820.0 * scale;
        let (navigation, tools) = header::desktop_primary_parts(state, compact);
        let tools: Element<'_, UiMessage> = tools;
        let strip = native::row(
            navigation,
            browse_group(state, compact),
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
    native::host(
        bar.into(),
        popup,
        open.map(Menu::opener),
        message(Message::Close),
        |height| message(Message::Measured(height)),
    )
}
fn browse_group(state: &State, compact: bool) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let id = library_surface::current_surface(state).unwrap();
    let mode = catalog::mode(state).unwrap_or_else(|| {
        library_surface::retained(state).preferences.mode(id)
    });
    let summary = crate::domains::ui::widgets::library_menu::sort_summary_label(
        state.domains.ui.state.sort_by,
        state.domains.ui.state.sort_order,
    );
    let ui = &state.domains.ui.state;
    let applied_filters = match ui.scope {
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
    let n = applied_filters.map_or(0, |filters| {
        filters.genres.len()
            + filters.content_ratings.len()
            + usize::from(filters.year_range.is_some())
            + usize::from(filters.resolution_range.is_some())
            + usize::from(filters.watch_status.is_some())
    });
    let control_label = |label, detail: String| {
        row![
            text(label).size(14.0 * scale),
            if detail.is_empty() {
                Element::from(Space::new())
            } else {
                text(detail)
                    .size(14.0 * scale)
                    .color(FerrexTheme::SubduedText.text_color())
                    .into()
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
    let layout = row([
        super::library_surface::ViewMode::Wide,
        super::library_surface::ViewMode::Posters,
    ]
    .into_iter()
    .map(|choice| {
        let label: Element<'_, UiMessage> = if compact {
            crate::common::ui_utils::icon_text_with_size(
                if choice == super::library_surface::ViewMode::Wide {
                    Icon::Rows2
                } else {
                    Icon::Columns2
                },
                20.0 * scale,
            )
            .into()
        } else {
            row![
                crate::common::ui_utils::icon_text_with_size(
                    if choice == super::library_surface::ViewMode::Wide {
                        Icon::Rows2
                    } else {
                        Icon::Columns2
                    },
                    20.0 * scale
                ),
                text(if choice == super::library_surface::ViewMode::Wide {
                    "Wide"
                } else {
                    "Posters"
                })
                .size(14.0 * scale),
                if mode == choice {
                    Element::from(crate::common::ui_utils::icon_text_with_size(
                        Icon::Check,
                        14.0 * scale,
                    ))
                } else {
                    Element::from(Space::new().width(14.0 * scale))
                }
            ]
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
            .width(if compact { 48.0 * scale } else { 144.0 * scale })
            .height(64.0 * scale)
            .padding([0, if compact { 0 } else { 16 }])
            .on_press(m.clone())
            .style(header::layout_style(mode == choice)),
            m,
            scale,
            if choice == super::library_surface::ViewMode::Wide {
                "browse-wide"
            } else {
                "browse-posters"
            },
        );
        primitives::hint_tooltip(
            header::segment_frame(
                b,
                mode == choice,
                false,
                choice == super::library_surface::ViewMode::Posters,
            ),
            if choice == super::library_surface::ViewMode::Wide {
                "Wide"
            } else {
                "Posters"
            },
            tooltip::Position::Bottom,
            scale,
        )
        .into()
    }));
    let mut group = row![
        library_picker(state, compact),
        count_label(state, 14.0 * scale)
    ];
    if !destinations::awaiting_choice(state) {
        group = group.push(layout);
        if !catalog::visible(state) {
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
                .color(FerrexTheme::SubduedText.text_color()),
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
    let cap = if compact { 100.0 } else { 240.0 } * scale;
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

fn popup(state: &State, menu: Menu) -> Element<'_, UiMessage> {
    use crate::domains::ui::widgets::dropdown_menu;
    let scale = state.domains.ui.state.size_provider.scale;
    let mut entries = column![].spacing(0).width(Length::Fill);
    match menu {
        Menu::Library => {
            for (index, library) in
                destinations::browse_libraries(state).enumerate()
            {
                let selected =
                    state.domains.ui.state.scope.lib_id() == Some(library.id);
                entries = entries.push(dropdown_menu::item(
                    library.name.clone(),
                    selected,
                    format!("browse-library-option-{index}"),
                    message(Message::SelectLibrary(Destination::Browse(
                        library.id,
                    ))),
                    scale,
                ));
            }
        }
        Menu::Sort => {
            use crate::domains::ui::widgets::library_menu::{
                direction_summary, opposite_order,
            };
            let field = state.domains.ui.state.sort_by;
            for (i, order) in
                [field.default_order(), opposite_order(field.default_order())]
                    .into_iter()
                    .enumerate()
            {
                entries = entries.push(dropdown_menu::item(
                    direction_summary(field, order),
                    state.domains.ui.state.sort_order == order,
                    format!("browse-sort-option-{i}"),
                    message(Message::Pick(Box::new(
                        LibraryUiMessage::SetSortOrder(order),
                    ))),
                    scale,
                ));
            }
            let series = matches!(state.tab_manager.active_tab(), crate::domains::ui::tabs::TabState::Library(tab)
                if tab.library_type == ferrex_core::player_prelude::LibraryType::Series);
            let options = SortOption::OPTIONS.iter().filter(|option| {
                !series
                    || !matches!(
                        option.value,
                        ferrex_core::player_prelude::SortBy::Runtime
                            | ferrex_core::player_prelude::SortBy::CreatedAt
                    )
            });
            for (i, option) in options.enumerate() {
                entries = entries.push(dropdown_menu::item(
                    option.label,
                    state.domains.ui.state.sort_by == option.value,
                    format!("browse-sort-option-{}", i + 2),
                    message(Message::Pick(Box::new(
                        LibraryUiMessage::SetSortBy(option.value),
                    ))),
                    scale,
                ));
            }
        }
        Menu::Filters => {
            for (i, label) in
                ["Open filters", "Clear filters"].into_iter().enumerate()
            {
                entries = entries.push(dropdown_menu::item(
                    label,
                    false,
                    format!("browse-filter-option-{i}"),
                    message(Message::Pick(Box::new(if i == 0 {
                        LibraryUiMessage::ToggleFilterPanel
                    } else {
                        LibraryUiMessage::ClearFilters
                    }))),
                    scale,
                ));
            }
        }
    }
    dropdown_menu::panel(
        scrollable(entries).id("browse-menu-scroll"),
        if menu == Menu::Sort { 300.0 } else { 220.0 } * scale,
        scale,
    )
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
    iced::advanced::widget::operate(iced::advanced::widget::operation::scope(
        input_focus::scope_id(window, state.focus.input_generation()),
        operation,
    ))
    .map(|()| DomainMessage::NoOp)
}
