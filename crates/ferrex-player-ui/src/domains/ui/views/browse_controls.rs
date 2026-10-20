//! The single normal-desktop Browse row. Query/Save owners retain authority.
pub(crate) mod native;
use super::{components::primitives, header, library, library_surface};
use crate::{
    common::{
        input_focus,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        library_ui::LibraryUiMessage,
        messages::UiMessage,
        shell_ui::Scope,
        theme::{self, FerrexTheme},
        types::ViewState,
        widgets::{
            keyboard_action::keyboard_action_with_id, sort_dropdown::SortOption,
        },
    },
    state::State,
};
use iced::{
    Element, Length, Task,
    widget::{button, column, container, row, scrollable, text},
};
use lucide_icons::Icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Sort,
    Filters,
}
impl Menu {
    fn opener(self) -> &'static str {
        match self {
            Self::Sort => "browse-sort-open",
            Self::Filters => "browse-filter-open",
        }
    }
    fn first(self) -> &'static str {
        match self {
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
    let content_start = active(state).then(|| {
        header::actual_height(state)
            + library_surface::retained(state)
                .browse_controls
                .height
                .max(50.0 * state.domains.ui.state.size_provider.scale)
    });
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
        Message::Close | Message::Pick(_) => {
            let opener = library_surface::retained_mut(state)
                .browse_controls
                .menu
                .take()
                .map(Menu::opener);
            let mut result = if let Message::Pick(action) = m {
                crate::domains::ui::library_ui::update::update_library_ui(
                    state, *action,
                )
            } else {
                DomainUpdateResult::task(Task::none())
            };
            if let Some(opener) = opener {
                result.task =
                    Task::batch([result.task, input_focus::main(opener)]);
            }
            result
        }
    }
}
fn count(state: &State) -> String {
    match state.domains.ui.state.scope {
        Scope::BrowseAll => {
            use crate::domains::ui::library_ui::all_libraries;
            if let Some(index) = all_libraries::applied(state) {
                let counts = &index.counts;
                let mut value = format!(
                    "{} Movies · {} Series",
                    counts.movies.matched, counts.series.matched
                );
                if counts.movies.matched != counts.movies.total
                    || counts.series.matched != counts.series.total
                {
                    value = format!(
                        "{} of {} Movies · {} of {} Series",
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
            } else if all_libraries::pending_request(state).is_some() {
                "Loading…".into()
            } else {
                "— Movies · — Series".into()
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
            if count.total == count.matched {
                format!("{} titles", count.matched)
            } else {
                format!("{} of {} titles", count.matched, count.total)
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
    keyboard_action_with_id(
        button(label)
            .on_press(m.clone())
            .style(
                primitives::SourceControlPaint {
                    scale,
                    focus_accent: crate::infra::theme::accent(),
                    card_primary_fill: iced::Color::from_rgb8(183, 122, 83),
                }
                .menu_heading(),
            )
            .padding([8, 12]),
        m,
        scale,
        id,
    )
}
pub fn view(state: &State) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let open = library_surface::retained(state).browse_controls.menu;
    let popup = open.map(|menu| popup(state, menu));
    let bar = iced::widget::responsive(move |bounds| {
        let strip = native::row(
            library::browse_selector(state),
            right_view(state),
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
    // Construct controls inside the responsive closure so native intrinsic width
    // is measured against the actual content viewport, including long counts.
    native::host(
        bar.into(),
        popup,
        open.map(Menu::opener),
        message(Message::Close),
        |height| message(Message::Measured(height)),
    )
}
fn right_view(state: &State) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let id = library_surface::current_surface(state).unwrap();
    let mode = library_surface::retained(state).preferences.mode(id);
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
            + usize::from(filters.year_range.is_some())
            + usize::from(filters.resolution_range.is_some())
            + usize::from(filters.watch_status.is_some())
    });
    let sort = action(
        row![
            text("Sort").size(14.0 * scale),
            text(summary)
                .size(14.0 * scale)
                .color(FerrexTheme::SubduedText.text_color())
        ]
        .spacing(6.0 * scale)
        .into(),
        Menu::Sort.opener(),
        message(Message::Toggle(Menu::Sort)),
        scale,
    );
    let filter = action(
        row![
            text("Filters").size(14.0 * scale),
            text(if n > 0 {
                format!("{n} active")
            } else {
                "All".into()
            })
            .size(14.0 * scale)
            .color(FerrexTheme::SubduedText.text_color())
        ]
        .spacing(6.0 * scale)
        .into(),
        Menu::Filters.opener(),
        message(Message::Toggle(Menu::Filters)),
        scale,
    );
    let save_message =
        crate::domains::ui::library_ui::query_state::capture_browse_save(state)
            .map(|_| UiMessage::from(LibraryUiMessage::BeginBrowseSave));
    let save = primitives::icon_action(
        Icon::BookmarkPlus,
        "Save as collection",
        "browse-save-as-collection",
        save_message.clone(),
        primitives::ControlState::default(),
        &ui.size_provider,
    );
    let save = if let Some(message) = save_message {
        keyboard_action_with_id(
            save,
            message,
            scale,
            "browse-save-as-collection",
        )
    } else {
        save
    };
    row![
        text(count(state)).size(14.0 * scale),
        sort,
        filter,
        library_surface::view::mode_control_named(
            mode,
            move |mode| LibraryUiMessage::SetViewMode(id, mode).into(),
            scale
        ),
        save
    ]
    .spacing(8.0 * scale)
    .align_y(iced::Alignment::Center)
    .width(Length::Shrink)
    .into()
}
fn popup(state: &State, menu: Menu) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let mut entries = column![].spacing(0);
    match menu {
        Menu::Sort => {
            entries = entries.push(action(
                text("Toggle sort order").size(14.0 * scale).into(),
                "browse-sort-option-0",
                message(Message::Pick(Box::new(
                    LibraryUiMessage::ToggleSortOrder,
                ))),
                scale,
            ));
            let series = matches!(
                state.tab_manager.active_tab(),
                crate::domains::ui::tabs::TabState::Library(tab)
                    if tab.library_type == ferrex_core::player_prelude::LibraryType::Series
            );
            let options = SortOption::OPTIONS.iter().filter(|option| {
                // The Series index has no runtime, and its created_at is a
                // series record timestamp rather than a file creation time.
                !series
                    || !matches!(
                        option.value,
                        ferrex_core::player_prelude::SortBy::Runtime
                            | ferrex_core::player_prelude::SortBy::CreatedAt
                    )
            });
            for (i, option) in options.enumerate() {
                let selected = state.domains.ui.state.sort_by == option.value;
                let label = row![
                    text(if selected { "✓" } else { " " }).size(14.0 * scale),
                    text(option.label).size(14.0 * scale)
                ]
                .spacing(8.0 * scale);
                entries = entries.push(action(
                    label.into(),
                    format!("browse-sort-option-{}", i + 1),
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
                // Use the existing filter-panel reducers and presentation.
                entries = entries.push(action(
                    text(label).size(14.0 * scale).into(),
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
    container(scrollable(entries))
        .width(220.0 * scale)
        .max_height(520.0 * scale)
        .style(theme::Container::HeaderAccent.style())
        .into()
}

/// Ordinary Browse controls participate in the existing whole-window focus order.
pub fn traverse_task(state: &State, backwards: bool) -> Task<DomainMessage> {
    let Some(window) = state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
    else {
        return Task::none();
    };
    let operation: Box<dyn iced::advanced::widget::Operation<()>> = if backwards
    {
        Box::new(iced::advanced::widget::operation::focusable::focus_previous())
    } else {
        Box::new(iced::advanced::widget::operation::focusable::focus_next())
    };
    iced::advanced::widget::operate(iced::advanced::widget::operation::scope(
        input_focus::scope_id(window, state.focus.input_generation()),
        operation,
    ))
    .map(|()| DomainMessage::NoOp)
}
