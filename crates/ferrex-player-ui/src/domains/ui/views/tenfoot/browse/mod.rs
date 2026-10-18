//! Concrete-library couch browsing. Query/index/preference/scroll and deliberate
//! reference preparation remain on their existing library owners.
use super::components::measure::{self, LayoutWitness};
use super::components::{
    self, Poster, action, frame, label,
    navigation::{self as nav, MenuActions, Scene, Subject, Target},
};
use crate::{
    common::{
        focus::{FocusRect, SpatialAction},
        input_focus,
        messages::{ContentTaskAuthority, DomainMessage, DomainUpdateResult},
    },
    domains::ui::{
        collection_save::CollectionSaveMessage,
        library_ui::{
            LibraryUiMessage,
            browse_actions::{Action, Message},
            scoped_indices,
        },
        menu::{MenuButton, PosterMenuMessage},
        messages::UiMessage,
        shell_ui::{
            Destination, Scope, UiShellMessage,
            tenfoot::Message as ShellMessage,
        },
        tabs::{TabId, TabState},
        views::library_surface::{
            self, LibraryCard, MediaKey, SurfaceGeometry, SurfaceId, ViewMode,
            index::BrowseIndex,
        },
        widgets::keyboard_action::keyboard_action_with_id,
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use ferrex_core::player_prelude::{
    LibraryId, LibraryType, MediaID, MovieID, Priority, SeriesID, SortBy,
    SortOrder, UiDecade, UiGenre, UiResolution, UiWatchStatus,
};
use iced::{
    Element, Length, Task,
    widget::{Id, Space, column, container, mouse_area, row, scrollable},
};

#[derive(Clone)]
struct Control {
    key: crate::common::focus::SemanticFocusKey,
    title: String,
    message: UiMessage,
    selected: bool,
    width: f32,
    enabled: bool,
}
fn control(
    region: &str,
    entity: impl Into<String>,
    title: impl Into<String>,
    message: UiMessage,
    selected: bool,
    scale: f32,
) -> Control {
    let title = title.into();
    Control {
        key: nav::key(region, entity, "activate"),
        width: (title.chars().count() as f32 * 12.0 + 36.0).max(96.0) * scale,
        title,
        message,
        selected,
        enabled: true,
    }
}
fn permitted(state: &State, id: LibraryId) -> bool {
    ContentTaskAuthority::capture(state)
        .filter(|a| a.is_current(state))
        .and_then(|a| a.snapshot)
        .is_some_and(|a| a.permitted_library_ids.contains(&id))
}
pub fn current_library(state: &State) -> Option<LibraryId> {
    match state.domains.ui.state.scope {
        Scope::Library(id) if permitted(state, id) => Some(id),
        _ => None,
    }
}
fn libraries(state: &State) -> Vec<Control> {
    let scale = state.domains.ui.state.size_provider.scale;
    crate::domains::ui::shell_ui::destinations::browse_libraries(state)
        .into_iter()
        .map(|library| {
            control(
                "browse-libraries",
                library.id.to_string(),
                library.name.clone(),
                UiShellMessage::SelectDestination(Destination::Browse(
                    library.id,
                ))
                .into(),
                current_library(state) == Some(library.id),
                scale,
            )
        })
        .collect()
}
fn controls(state: &State, id: LibraryId) -> Vec<Control> {
    let ui = &state.domains.ui.state;
    let scale = ui.size_provider.scale;
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Library(id));
    let sort = crate::domains::ui::widgets::library_menu::sort_summary_label(
        ui.sort_by,
        ui.sort_order,
    );
    let save_ready = crate::domains::ui::library_ui::browse_query_view(state)
        .is_some_and(|query| query.applied.is_some());
    let mut save = control(
        "browse-controls",
        "save",
        if save_ready {
            "Save as collection"
        } else {
            "Load titles to save"
        },
        LibraryUiMessage::BeginBrowseSave.into(),
        false,
        scale,
    );
    save.enabled = save_ready;
    vec![
        control(
            "browse-controls",
            "sort",
            format!("Sort: {sort}"),
            LibraryUiMessage::ToggleFilterPanel.into(),
            false,
            scale,
        ),
        control(
            "browse-controls",
            "filters",
            "Filters",
            LibraryUiMessage::ToggleFilterPanel.into(),
            ui.show_filter_panel,
            scale,
        ),
        control(
            "browse-controls",
            "posters",
            "Posters",
            LibraryUiMessage::SetViewMode(
                SurfaceId::Library(id),
                ViewMode::Posters,
            )
            .into(),
            mode == ViewMode::Posters,
            scale,
        ),
        control(
            "browse-controls",
            "wide",
            "Wide",
            LibraryUiMessage::SetViewMode(
                SurfaceId::Library(id),
                ViewMode::Wide,
            )
            .into(),
            mode == ViewMode::Wide,
            scale,
        ),
        save,
    ]
}
fn strip<'a>(
    state: &'a State,
    controls: Vec<Control>,
    id: &'static str,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    scrollable(
        row(controls.into_iter().map(|control| {
            let reveal = input_focus::reveal_id(&control.key);
            let widget = if control.enabled {
                action(
                    control.title,
                    nav::widget_id(&control.key),
                    control.message,
                    control.selected,
                    nav::focused(state, &control.key),
                    scale,
                )
            } else {
                container(
                    label(control.title, 22.0 * scale).color(components::MUTED),
                )
                .padding([10.0 * scale, 16.0 * scale])
                .into()
            };
            container(widget)
                .padding([4.0 * scale, 0.0])
                .width(control.width)
                .id(reveal)
                .into()
        }))
        .spacing(8.0 * scale),
    )
    .id(id)
    .direction(scrollable::Direction::Horizontal(
        scrollable::Scrollbar::default()
            .width(4.0 * scale)
            .scroller_width(4.0 * scale),
    ))
    .height(64.0 * scale)
    .into()
}
pub fn inset(state: &State, width: f32) -> f32 {
    (width * 0.035).clamp(
        24.0 * state.domains.ui.state.size_provider.scale,
        72.0 * state.domains.ui.state.size_provider.scale,
    )
}
pub fn content_top(state: &State) -> f32 {
    let scale = state.domains.ui.state.size_provider.scale;
    144.0 * scale
        + current_library(state)
            .map_or(0.0, |id| statuses(state, id).len() as f32 * 64.0 * scale)
}

/// Read recovery stays with the shared summary/capability owner. An editable
/// Browse filter draft is not submitted by this action.
pub fn summary_retry(state: &State) -> Option<UiMessage> {
    (library_surface::card_summaries::capability_error(state).is_some()
        || library_surface::card_summaries::error(state).is_some())
    .then(|| {
        LibraryUiMessage::CardSummaries(
            library_surface::card_summaries::Message::Retry,
        )
        .into()
    })
}

fn statuses(
    state: &State,
    id: LibraryId,
) -> Vec<(&'static str, String, Option<UiMessage>)> {
    let mut statuses = Vec::new();
    if let Some(TabState::Library(tab)) =
        state.tab_manager.get_tab(TabId::Library(id))
        && let Some(error) = &tab.query.error
    {
        statuses.push((
            "query",
            error.clone(),
            Some(UiShellMessage::RetryBrowseQuery(id).into()),
        ));
    }
    if let Some(retry) = summary_retry(state) {
        let message = library_surface::card_summaries::capability_error(state)
            .or_else(|| library_surface::card_summaries::error(state))
            .expect("current read failure");
        statuses.push(("summaries", message.to_owned(), Some(retry)));
    }
    if let Some((media, error)) =
        &library_surface::retained(state).browse_actions.error
        && media.library_id == id
    {
        statuses.push(("title", error.clone(), None));
    }
    statuses
}
pub fn viewport_height(state: &State) -> f32 {
    let toolbar = toolbar_height(state);
    (components::content_height(state)
        - toolbar
        - if toolbar > 0.0 {
            8.0 * state.domains.ui.state.size_provider.scale
        } else {
            0.0
        })
    .max(1.0)
}

pub fn constrained(state: &State) -> bool {
    components::content_height(state)
        < content_top(state)
            + 128.0 * state.domains.ui.state.size_provider.scale
}

fn media_focused(state: &State) -> bool {
    state.domains.ui.state.poster_menu_open.is_some()
        || current_library(state).is_some_and(|id| {
            state
                .domains
                .ui
                .state
                .tenfoot_library
                .focus
                .focused()
                .is_some_and(|key| key.region == format!("browse:{id}"))
        })
}

fn toolbar_height(state: &State) -> f32 {
    if !constrained(state) {
        return (content_top(state)
            - 8.0 * state.domains.ui.state.size_provider.scale)
            .max(1.0);
    }
    if media_focused(state) {
        0.0
    } else {
        let available = components::content_height(state);
        (available * 0.55)
            .max(56.0 * state.domains.ui.state.size_provider.scale)
            .min(available)
    }
}

fn compact_primary_height(state: &State) -> f32 {
    let scale = state.domains.ui.state.size_provider.scale;
    (96.0 * scale)
        .min((components::content_height(state) - 8.0 * scale).max(1.0))
}
pub fn geometry(state: &State, mode: ViewMode, width: f32) -> SurfaceGeometry {
    let scale = state.domains.ui.state.size_provider.scale;
    let gap = 20.0 * scale;
    let available = (width - 2.0 * inset(state, width)).max(1.0);
    let minimum = if mode == ViewMode::Wide { 440.0 } else { 200.0 } * scale;
    let columns = if constrained(state) {
        1
    } else {
        ((available + gap) / (minimum + gap)).floor().max(1.0) as usize
    };
    let card_width = ((available - columns.saturating_sub(1) as f32 * gap)
        / columns as f32)
        .max(1.0);
    let card_height = if constrained(state) {
        compact_primary_height(state) + 60.0 * scale
    } else if mode == ViewMode::Wide {
        (card_width * 0.41).clamp(130.0 * scale, 220.0 * scale) + 236.0 * scale
    } else {
        components::portrait_card_height(card_width, scale)
    };
    SurfaceGeometry {
        columns,
        card_width,
        card_height,
        row_height: card_height + gap,
        gap,
    }
}
pub fn count(state: &State, id: LibraryId) -> Option<usize> {
    if !permitted(state, id) {
        return None;
    }
    scoped_indices::keys(state, id).map(<[_]>::len).or_else(|| {
        let TabState::Library(tab) =
            state.tab_manager.get_tab(TabId::Library(id))?
        else {
            return None;
        };
        tab.query
            .applied
            .as_ref()
            .filter(|query| query.authority.is_current(state))
            .map(|_| tab.cached_index_ids.len())
    })
}
pub fn media_at(
    state: &State,
    id: LibraryId,
    index: usize,
) -> Option<MediaKey> {
    if !permitted(state, id) {
        return None;
    }
    if let Some(keys) = scoped_indices::keys(state, id) {
        return keys.get(index).copied();
    }
    let TabState::Library(tab) =
        state.tab_manager.get_tab(TabId::Library(id))?
    else {
        return None;
    };
    tab.query
        .applied
        .as_ref()
        .filter(|query| query.authority.is_current(state))?;
    let uuid = *tab.cached_index_ids.get(index)?;
    Some(MediaKey {
        library_id: id,
        media_id: match tab.library_type {
            LibraryType::Movies => MediaID::Movie(MovieID(uuid)),
            LibraryType::Series => MediaID::Series(SeriesID(uuid)),
        },
    })
}
pub fn poster_key(media: MediaKey) -> PosterInstanceKey {
    PosterInstanceKey::standalone(*media.media_id.as_uuid()).with_item_identity(
        Some(format!("browse:{}:{:?}", media.library_id, media.media_id)),
    )
}
fn media_focus(
    media: MediaKey,
    action: &str,
) -> crate::common::focus::SemanticFocusKey {
    nav::key(
        format!("browse:{}", media.library_id),
        BrowseIndex::key(media).0,
        action,
    )
}
fn media_action(media: MediaKey, action: Action) -> UiMessage {
    LibraryUiMessage::BrowseAction(Message::Start(media, action)).into()
}
fn menu(media: MediaKey) -> MenuActions {
    MenuActions {
        poster: poster_key(media),
        play: Some(media_action(media, Action::Play)),
        details: media_action(media, Action::Details),
        save: Some(
            CollectionSaveMessage::OpenFromPoster(
                media.media_id,
                poster_key(media),
            )
            .into(),
        ),
    }
}
fn media_card<'a>(
    state: &'a State,
    media: MediaKey,
    mut geometry: SurfaceGeometry,
    mode: ViewMode,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    geometry.card_width = (geometry.card_width - 8.0 * scale).max(1.0);
    geometry.card_height = (geometry.card_height - 8.0 * scale).max(1.0);
    let resolved = library_surface::card_summaries::lookup(
        state,
        media.media_id,
        Some(media.library_id),
    );
    let missing = resolved.as_ref().is_some_and(|r| r.summary.is_none());
    let summary = resolved.and_then(|r| {
        r.summary.filter(|_| r.library_id == Some(media.library_id))
    });
    let title = summary.as_ref().map_or_else(
        || {
            if missing {
                "Title unavailable"
            } else {
                "Loading title…"
            }
            .into()
        },
        |s| s.title.clone(),
    );
    let metadata = summary.as_ref().map_or_else(String::new, |s| {
        if matches!(media.media_id, MediaID::Series(_)) {
            crate::domains::ui::home_rows::presentation::series_caption(
                s.available_seasons,
                s.number_of_seasons,
            )
        } else {
            s.year.map_or_else(String::new, |y| y.to_string())
        }
    });
    let iid = summary.as_ref().and_then(|s| s.poster_iid);
    let key = poster_key(media);
    let primary_key = media_focus(media, "details");
    let menu_key = media_focus(media, "menu");
    let focused = state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .is_some_and(|focus| {
            focus.region == primary_key.region
                && focus.entity == primary_key.entity
        })
        && state.domains.ui.state.tenfoot_shell.header_focus.is_none();
    let details = media_action(media, Action::Details);
    let play = media_action(media, Action::Play);
    let make_poster = |width, height| {
        components::poster(
            state,
            Poster {
                media: media.media_id,
                iid,
                title: title.clone(),
                metadata: metadata.clone(),
                progress: None,
                key: key.clone(),
                width,
                height,
                skip_request: false,
                primary: details.clone(),
                play: play.clone(),
                selected_menu: Some(
                    state.domains.ui.state.tenfoot_library.selected_menu,
                ),
                context_menu: true,
                native_caption: mode == ViewMode::Posters,
            },
        )
    };
    let title_actions = action(
        "Title actions",
        nav::widget_id(&menu_key),
        UiMessage::PosterMenu(PosterMenuMessage::Open(key.clone())),
        false,
        nav::focused(state, &menu_key),
        scale,
    );
    if constrained(state) {
        // Keep the actual media occurrence and poster; the two existing actions
        // have separate native bounds that each fit the short viewport.
        let primary_height =
            (compact_primary_height(state) - 16.0 * scale).max(1.0);
        let title = container(
            label(title.clone(), 22.0 * scale)
                .line_height(1.2)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        )
        .height(52.8 * scale)
        .clip(true)
        .width(Length::Fill);
        let primary = container(
            row![
                make_poster(
                    48.0 * scale,
                    (72.0 * scale).min((primary_height - 8.0 * scale).max(1.0))
                ),
                title,
            ]
            .spacing(12.0 * scale)
            .align_y(iced::Alignment::Center),
        )
        .padding(4.0 * scale)
        .height(primary_height)
        .width(Length::Fill);
        let primary = keyboard_action_with_id(
            mouse_area(frame(
                primary.into(),
                nav::focused(state, &primary_key),
                scale,
            ))
            .on_press(details.clone()),
            details,
            scale,
            nav::widget_id(&primary_key),
        );
        return column![
            container(primary)
                .padding([4.0 * scale, 0.0])
                .id(input_focus::reveal_id(&primary_key)),
            container(title_actions)
                .padding([4.0 * scale, 0.0])
                .height(56.0 * scale)
                .id(input_focus::reveal_id(&menu_key)),
        ]
        .spacing(4.0 * scale)
        .width(geometry.card_width)
        .height(compact_primary_height(state) + 60.0 * scale)
        .into();
    }
    let content = if mode == ViewMode::Wide {
        let actions = row![
            action(
                "Play",
                nav::widget_id(&media_focus(media, "play")),
                play.clone(),
                false,
                nav::focused(state, &media_focus(media, "play")),
                scale
            ),
            title_actions
        ]
        .spacing(8.0 * scale);
        let card = LibraryCard {
            key: BrowseIndex::key(media),
            media: Some(media),
            title: title.clone(),
            metadata: metadata.clone(),
            synopsis: None,
            backdrop: summary.as_ref().and_then(|s| s.backdrop_iid),
        };
        let wide = library_surface::view::wide_card_with_poster_priority(
            state,
            card,
            geometry,
            iid,
            Priority::Visible,
            actions.into(),
        );
        let wide: Element<'a, UiMessage> =
            mouse_area(wide).on_press(details.clone()).into();
        if state.domains.ui.state.poster_menu_open.as_ref() == Some(&key) {
            iced::widget::stack![
                wide,
                container(make_poster(152.0 * scale, 228.0 * scale))
                    .center_x(geometry.card_width)
                    .center_y(geometry.card_height)
            ]
            .into()
        } else {
            wide
        }
    } else {
        column![
            make_poster(geometry.card_width, geometry.card_width * 1.5),
            container(title_actions)
                .height(components::poster_actions_height(scale))
        ]
        .spacing(4.0 * scale)
        .height(geometry.card_height)
        .into()
    };
    keyboard_action_with_id(
        frame(content, focused, scale),
        details,
        scale,
        nav::widget_id(&primary_key),
    )
}
fn filter_groups(state: &State) -> Vec<(&'static str, Vec<Control>)> {
    let ui = &state.domains.ui.state;
    let scale = ui.size_provider.scale;
    let series = matches!(state.tab_manager.active_tab(), TabState::Library(tab) if tab.library_type == LibraryType::Series);
    let sort = crate::domains::ui::widgets::sort_dropdown::SortOption::OPTIONS
        .iter()
        .filter(|option| {
            !series
                || !matches!(option.value, SortBy::Runtime | SortBy::CreatedAt)
        })
        .map(|option| {
            control(
                "browse-filter-sort",
                format!("{:?}", option.value),
                option.label,
                LibraryUiMessage::SetSortBy(option.value).into(),
                ui.sort_by == option.value,
                scale,
            )
        })
        .collect();
    let mut order = vec![control(
        "browse-filter-order",
        "order",
        if ui.sort_order == SortOrder::Ascending {
            "Ascending"
        } else {
            "Descending"
        },
        LibraryUiMessage::ToggleSortOrder.into(),
        true,
        scale,
    )];
    order.push(control(
        "browse-filter-order",
        "close",
        "Done",
        LibraryUiMessage::ToggleFilterPanel.into(),
        false,
        scale,
    ));
    let watch = UiWatchStatus::all()
        .iter()
        .map(|value| {
            control(
                "browse-filter-watch",
                format!("{value:?}"),
                value.label(),
                LibraryUiMessage::SetFilterWatchStatus(*value).into(),
                ui.selected_watch_status == *value,
                scale,
            )
        })
        .collect();
    let mut decade = vec![control(
        "browse-filter-decade",
        "any",
        "Any decade",
        LibraryUiMessage::ClearFilterDecade.into(),
        ui.selected_decade.is_none(),
        scale,
    )];
    decade.extend(UiDecade::all().iter().map(|value| {
        control(
            "browse-filter-decade",
            format!("{value:?}"),
            value.label(),
            LibraryUiMessage::SetFilterDecade(*value).into(),
            ui.selected_decade == Some(*value),
            scale,
        )
    }));
    let resolution = UiResolution::all()
        .iter()
        .map(|value| {
            control(
                "browse-filter-resolution",
                format!("{value:?}"),
                value.label(),
                LibraryUiMessage::SetFilterResolution(*value).into(),
                ui.selected_resolution == *value,
                scale,
            )
        })
        .collect();
    let kind = match state.tab_manager.active_tab() {
        TabState::Library(tab) => tab.library_type,
        _ => LibraryType::Movies,
    };
    let genres = UiGenre::for_library_type(kind)
        .iter()
        .map(|value| {
            control(
                "browse-filter-genre",
                value.to_string(),
                value.to_string(),
                LibraryUiMessage::ToggleFilterGenre(*value).into(),
                ui.selected_genres.contains(value),
                scale,
            )
        })
        .collect();
    let apply = vec![
        control(
            "browse-filter-apply",
            "apply",
            "Apply filters",
            LibraryUiMessage::ApplyFilters.into(),
            false,
            scale,
        ),
        control(
            "browse-filter-apply",
            "clear",
            "Clear filters",
            LibraryUiMessage::ClearFilters.into(),
            false,
            scale,
        ),
    ];
    vec![
        ("Sort", sort),
        ("Order", order),
        ("Watch status", watch),
        ("Decade", decade),
        ("Resolution", resolution),
        ("Genres", genres),
        ("", apply),
    ]
}
fn filters(state: &State) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let mut content = column![
        container(label("Sort and filters", 34.0 * scale)).height(64.0 * scale)
    ]
    .spacing(0);
    for (title, controls) in filter_groups(state) {
        let mut rows =
            column![container(label(title, 26.0 * scale)).height(40.0 * scale)]
                .spacing(0);
        // Explicit wrapped rows keep every control reachable without a pointer.
        let max_width = (state.window_size.width
            - 2.0 * inset(state, state.window_size.width))
        .max(1.0);
        let mut line = row![].spacing(8.0 * scale);
        let mut width = 0.0;
        for control in controls {
            if width > 0.0 && width + control.width > max_width {
                rows = rows.push(container(line).height(64.0 * scale));
                line = row![].spacing(8.0 * scale);
                width = 0.0;
            }
            width += control.width + 8.0 * scale;
            line = line.push(
                container(action(
                    control.title,
                    nav::widget_id(&control.key),
                    control.message,
                    control.selected,
                    nav::focused(state, &control.key),
                    scale,
                ))
                .width(control.width),
            );
        }
        content = content
            .push(rows.push(container(line).height(64.0 * scale)))
            .push(Space::new().height(16.0 * scale));
    }
    scrollable(content)
        .id("tenfoot-browse-filters")
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
fn content(state: &State) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    if state.domains.ui.state.show_filter_panel {
        return container(filters(state))
            .padding([24.0 * scale, inset(state, state.window_size.width)])
            .height(Length::Fill)
            .into();
    }
    let choices = libraries(state);
    let Some(id) = current_library(state) else {
        if choices.is_empty() {
            return container(label("No libraries available", 28.0 * scale))
                .padding(24.0 * scale)
                .into();
        }
        return container(strip(state, choices, "tenfoot-browse-libraries"))
            .padding(24.0 * scale)
            .into();
    };
    let surface_id = SurfaceId::Library(id);
    let mode = library_surface::retained(state)
        .preferences
        .mode(surface_id);
    let mut body = column![
        strip(state, choices, "tenfoot-browse-libraries"),
        strip(state, controls(state, id), "tenfoot-browse-controls")
    ]
    .spacing(8.0 * scale);
    for (kind, message, retry) in statuses(state, id) {
        if constrained(state) {
            let mut status =
                column![label(message, 22.0 * scale).width(Length::Fill)]
                    .spacing(8.0 * scale);
            if let Some(retry) = retry {
                let key = nav::key("browse-status", kind, "retry");
                status = status.push(
                    container(action(
                        if kind == "query" {
                            "Retry"
                        } else {
                            "Retry title info"
                        },
                        nav::widget_id(&key),
                        retry,
                        false,
                        nav::focused(state, &key),
                        scale,
                    ))
                    .padding([4.0 * scale, 0.0])
                    .id(input_focus::reveal_id(&key)),
                );
            }
            body = body.push(status);
            continue;
        }
        let mut status = row![
            container(label(message, 22.0 * scale))
                .width(Length::Fill)
                .clip(true)
        ]
        .align_y(iced::Alignment::Center);
        if let Some(retry) = retry {
            let key = nav::key("browse-status", kind, "retry");
            status = status.push(
                container(action(
                    if kind == "query" {
                        "Retry"
                    } else {
                        "Retry title info"
                    },
                    nav::widget_id(&key),
                    retry,
                    false,
                    nav::focused(state, &key),
                    scale,
                ))
                .padding([4.0 * scale, 0.0])
                .width(240.0 * scale)
                .id(input_focus::reveal_id(&key)),
            );
        }
        body = body.push(container(status).height(56.0 * scale));
    }
    let content: Element<'_, UiMessage> = match count(state, id) {
        None => container(label(
            if statuses(state, id).is_empty() {
                "Loading library…"
            } else {
                "Library titles are unavailable right now."
            },
            26.0 * scale,
        ))
        .padding(24.0 * scale)
        .into(),
        Some(0) => container(column![
            label("No titles match this view.", 28.0 * scale),
            action(
                "Filters",
                "tenfoot-empty-browse-filters",
                LibraryUiMessage::ToggleFilterPanel.into(),
                false,
                false,
                scale
            )
        ])
        .padding(24.0 * scale)
        .into(),
        Some(count) => iced::widget::responsive(move |bounds| {
            let mut retained = library_surface::retained(state)
                .surfaces
                .get(&surface_id)
                .cloned()
                .unwrap_or_default();
            retained.viewport_height = bounds.height.max(1.0);
            library_surface::view::surface_indexed_inset(
                count,
                &retained,
                geometry(state, mode, bounds.width),
                inset(state, bounds.width),
                |index, geometry| {
                    media_at(state, id, index).map_or_else(
                        || Space::new().into(),
                        |media| media_card(state, media, geometry, mode),
                    )
                },
                move |viewport| {
                    LibraryUiMessage::SurfaceScrolled(surface_id, viewport)
                        .into()
                },
            )
        })
        .into(),
    };
    let height = toolbar_height(state);
    let toolbar = container(
        scrollable(body)
            .id("tenfoot-browse-toolbar")
            .height(Length::Fill)
            .width(Length::Fill),
    )
    .height(height)
    .width(Length::Fill)
    .clip(true);
    column![
        toolbar,
        container(content).height(Length::Fill).width(Length::Fill)
    ]
    .spacing(if height > 0.0 { 8.0 * scale } else { 0.0 })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

pub fn view(state: &State) -> Element<'_, UiMessage> {
    let library = current_library(state);
    let mode = library.map(|id| {
        library_surface::retained(state)
            .preferences
            .mode(SurfaceId::Library(id))
    });
    let count = library.and_then(|id| count(state, id));
    let focus = state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .cloned();
    let receipt = focus.zip(LayoutWitness::capture(state)).filter(|_| {
        presentation_active(state)
            && (constrained(state) || !media_focused(state))
    });
    let observed = receipt.as_ref().map_or_else(
        || "browse-layout:inactive".into(),
        |(key, witness)| {
            format!(
                "browse-layout:{library:?}:{mode:?}:{count:?}:{}:{}:{key:?}:{}",
                state.domains.ui.state.show_filter_panel,
                content_top(state),
                witness.key()
            )
        },
    );
    let content =
        measure::observe_height(content(state), observed, 0.0, move |_| {
            receipt.as_ref().map(|(key, witness)| {
                ShellMessage::BrowseLayoutReady {
                    key: key.clone(),
                    witness: witness.clone(),
                }
                .into()
            })
        });
    super::components::input_scope::content(state, content)
}

fn presentation_active(state: &State) -> bool {
    matches!(super::route(state), Some(super::Route::Browse(_)))
        && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
        && state.domains.ui.state.poster_menu_open.is_none()
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.search.state.presentation.is_open()
        && !crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
}

fn reveal_scroll_id(state: &State) -> Option<Id> {
    if state.domains.ui.state.show_filter_panel {
        Some(Id::from("tenfoot-browse-filters"))
    } else if media_focused(state) {
        library_surface::retained(state)
            .surfaces
            .get(&SurfaceId::Library(current_library(state)?))
            .map(|surface| surface.scroll_id.clone())
    } else {
        Some(Id::from("tenfoot-browse-toolbar"))
    }
}

pub fn layout_ready(
    state: &mut State,
    key: crate::common::focus::SemanticFocusKey,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    if !presentation_active(state)
        || !witness.is_current(state)
        || state.domains.ui.state.tenfoot_library.focus.focused() != Some(&key)
    {
        return DomainUpdateResult::task(Task::none());
    }
    if constrained(state) && media_focused(state) && key.action == "play" {
        // A narrow card keeps playback in Title actions. A removed standalone
        // Play control falls back within the same existing media occurrence.
        let mut details = key;
        details.action = "details".into();
        if state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(details.clone())
        {
            return DomainUpdateResult::task(input_focus::main(
                nav::widget_id(&details),
            ));
        }
        return DomainUpdateResult::task(Task::none());
    }
    let Some(scroll) = reveal_scroll_id(state) else {
        return DomainUpdateResult::task(Task::none());
    };
    let target = if state.domains.ui.state.show_filter_panel
        || (media_focused(state) && !constrained(state))
    {
        Id::from(nav::widget_id(&key))
    } else {
        input_focus::reveal_id(&key)
    };
    DomainUpdateResult::task(Task::batch([
        input_focus::main(nav::widget_id(&key)),
        input_focus::measure_reveal(state, target, scroll.clone()).map(
            move |measurement| {
                DomainMessage::Ui(
                    ShellMessage::BrowseRevealed {
                        key: key.clone(),
                        witness: witness.clone(),
                        scroll: scroll.clone(),
                        measurement,
                    }
                    .into(),
                )
            },
        ),
    ]))
}

pub fn revealed(
    state: &mut State,
    key: crate::common::focus::SemanticFocusKey,
    witness: LayoutWitness,
    scroll: Id,
    measurement: input_focus::RevealMeasurement,
) -> DomainUpdateResult {
    if !presentation_active(state)
        || !witness.is_current(state)
        || !measurement.is_current(state)
        || state.domains.ui.state.tenfoot_library.focus.focused() != Some(&key)
        || reveal_scroll_id(state).as_ref() != Some(&scroll)
    {
        return DomainUpdateResult::task(Task::none());
    }
    if media_focused(state) {
        let id = current_library(state).expect("current media library");
        let retained = library_surface::retained_mut(state)
            .surface_mut(SurfaceId::Library(id));
        retained.scroll_y = measurement.y;
        retained.viewport_height = measurement.viewport_height;
    }
    DomainUpdateResult::task(measurement.apply(state, scroll))
}
fn control_targets(
    controls: Vec<Control>,
    y: f32,
    scale: f32,
    scroller: &'static str,
) -> Vec<Target> {
    let count = controls.len();
    let mut x = 0.0;
    controls
        .into_iter()
        .enumerate()
        .map(|(index, control)| {
            let mut target = Target::new(
                control.key,
                FocusRect::new(x, y, control.width, 56.0 * scale),
                control.message,
            );
            target.node.enabled = control.enabled;
            target.horizontal_ends = Some((index == 0, index + 1 == count));
            target.reveal = Some((scroller, true, x));
            x += control.width + 8.0 * scale;
            target
        })
        .collect()
}
pub fn scene(state: &State) -> Scene {
    let scale = state.domains.ui.state.size_provider.scale;
    let Some(id) = current_library(state) else {
        return Scene {
            id: "browse:choose".into(),
            targets: control_targets(
                libraries(state),
                0.0,
                scale,
                "tenfoot-browse-libraries",
            ),
            surface: None,
            modal_close: None,
        };
    };
    if state.domains.ui.state.show_filter_panel {
        let mut targets: Vec<Target> = Vec::new();
        let mut y = 64.0 * scale;
        let available = state.window_size.width
            - 2.0 * inset(state, state.window_size.width);
        for (_, controls) in filter_groups(state) {
            y += 40.0 * scale;
            let mut x = 0.0;
            for control in controls {
                if x > 0.0 && x + control.width > available {
                    if let Some(previous) = targets.last_mut() {
                        if let Some((left, _)) = previous.horizontal_ends {
                            previous.horizontal_ends = Some((left, true));
                        }
                    }
                    x = 0.0;
                    y += 64.0 * scale;
                }
                let mut target = Target::new(
                    control.key,
                    FocusRect::new(x, y, control.width, 56.0 * scale),
                    control.message,
                );
                target.reveal = Some((
                    "tenfoot-browse-filters",
                    false,
                    (y - 80.0 * scale).max(0.0),
                ));
                target.horizontal_ends = Some((x == 0.0, false));
                targets.push(target);
                x += control.width + 8.0 * scale;
            }
            if let Some(previous) = targets.last_mut() {
                if let Some((left, _)) = previous.horizontal_ends {
                    previous.horizontal_ends = Some((left, true));
                }
            }
            y += 80.0 * scale;
        }
        return Scene {
            id: format!("browse:{id}:filters"),
            targets,
            surface: None,
            modal_close: Some(LibraryUiMessage::ToggleFilterPanel.into()),
        };
    }
    let mut targets = control_targets(
        libraries(state),
        0.0,
        scale,
        "tenfoot-browse-libraries",
    );
    targets.extend(control_targets(
        controls(state, id),
        72.0 * scale,
        scale,
        "tenfoot-browse-controls",
    ));
    for (index, (kind, _, retry)) in statuses(state, id).into_iter().enumerate()
    {
        if let Some(retry) = retry {
            targets.push(Target::new(
                nav::key("browse-status", kind, "retry"),
                FocusRect::new(
                    (state.window_size.width - 240.0 * scale).max(0.0),
                    (144.0 + index as f32 * 64.0) * scale,
                    240.0 * scale,
                    56.0 * scale,
                ),
                retry,
            ));
        }
    }
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Library(id));
    let geometry = geometry(state, mode, state.window_size.width);
    let count = count(state, id).unwrap_or(0);
    for index in 0..count {
        let Some(media) = media_at(state, id, index) else {
            continue;
        };
        let x = (index % geometry.columns) as f32
            * (geometry.card_width + geometry.gap);
        let top = (index / geometry.columns) as f32 * geometry.row_height;
        let mut target = Target::new(
            media_focus(media, "details"),
            FocusRect::new(
                x,
                content_top(state) + 8.0 + top,
                geometry.card_width,
                if constrained(state) {
                    compact_primary_height(state)
                } else {
                    (geometry.card_height - 64.0 * scale).max(1.0)
                },
            ),
            media_action(media, Action::Details),
        );
        target.subject = Some(Subject::Browse(media));
        target.item = Some(BrowseIndex::key(media));
        target.menu = Some(menu(media));
        target.scroll = Some((top, geometry.card_height));
        target.horizontal_ends = Some((
            index % geometry.columns == 0,
            index % geometry.columns + 1 == geometry.columns
                || index + 1 == count,
        ));
        targets.push(target.clone());
        target.node.id = media_focus(media, "menu");
        target.parent = Some(media_focus(media, "details"));
        target.node.rect = FocusRect::new(
            x,
            content_top(state) + 8.0 + top + geometry.card_height
                - 56.0 * scale,
            geometry.card_width,
            48.0 * scale,
        );
        target.action =
            UiMessage::PosterMenu(PosterMenuMessage::Open(poster_key(media)));
        targets.push(target.clone());
        if mode == ViewMode::Wide && !constrained(state) {
            targets.last_mut().unwrap().horizontal_ends = Some((
                false,
                index % geometry.columns + 1 == geometry.columns
                    || index + 1 == count,
            ));
            target.node.id = media_focus(media, "play");
            target.node.rect.width = 120.0 * scale;
            target.node.rect.x += 8.0 * scale;
            target.action = media_action(media, Action::Play);
            target.horizontal_ends =
                Some((index % geometry.columns == 0, false));
            targets.push(target);
        }
    }
    Scene {
        id: format!("browse:{id}"),
        targets,
        surface: Some(SurfaceId::Library(id)),
        modal_close: None,
    }
}
pub fn input(state: &mut State, action: SpatialAction) -> DomainUpdateResult {
    let scene = scene(state);
    nav::input(state, action, scene)
}
pub fn menu_message(
    state: &State,
    poster: &PosterInstanceKey,
    button: MenuButton,
) -> Option<UiMessage> {
    scene(state)
        .targets
        .into_iter()
        .filter_map(|target| target.menu)
        .find(|menu| menu.poster == *poster)?
        .message(button)
}
