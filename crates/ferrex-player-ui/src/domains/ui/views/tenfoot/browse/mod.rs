//! Concrete-library couch browsing. Query/index/preference/scroll and deliberate
//! reference preparation remain on their existing library owners.
use super::components::measure::{self, LayoutWitness};
use super::components::{
    self, Poster, action, label,
    navigation::{self as nav, MenuActions, Scene, Subject, Target},
};
use super::content_width;
use crate::domains::ui::catalog;
pub use crate::domains::ui::library_ui::browse_actions::poster_key;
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
        shell_ui::{Scope, UiShellMessage, tenfoot::Message as ShellMessage},
        tabs::{TabId, TabState},
        views::library_surface::{
            self, ItemKey, LibraryCard, MediaKey, SurfaceGeometry, SurfaceId,
            ViewMode, cursor, index::BrowseIndex,
        },
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use ferrex_core::player_prelude::{
    LibraryId, LibraryType, MediaID, MovieID, Priority, SeriesID, SortBy,
    UiDecade, UiGenre, UiResolution, UiWatchStatus,
};
use ferrex_player_kit::{tone, word};
use iced::{
    Element, Length, Task,
    widget::{
        Id, Space, button, column, container, mouse_area, row, scrollable,
    },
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
        .map(|library| {
            control(
                "browse-libraries",
                library.id.to_string(),
                library.name.clone(),
                ShellMessage::PickBrowseLibrary(library.id).into(),
                current_library(state) == Some(library.id),
                scale,
            )
        })
        .collect()
}
fn controls(state: &State, id: LibraryId) -> Vec<Control> {
    let ui = &state.domains.ui.state;
    let scale = ui.size_provider.scale;
    let private_mode = catalog::mode(state);
    let mode = private_mode.unwrap_or_else(|| {
        library_surface::retained(state)
            .preferences
            .mode(SurfaceId::Library(id))
    });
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
    let mut controls = vec![
        control(
            "browse-controls",
            "sort",
            "Sort & filter",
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
    ];
    let sort = controls.remove(0);
    controls.swap(0, 1);
    if private_mode.is_some() {
        controls.truncate(2);
        for (control, choice) in
            controls.iter_mut().zip([ViewMode::Wide, ViewMode::Posters])
        {
            control.message =
                catalog::layout(state, choice).unwrap_or(UiMessage::NoOp);
        }
    } else {
        controls.push(sort);
    }
    if let Some((label, message)) = catalog::profile_toggle(state) {
        controls.push(control(
            "browse-controls",
            "anime-order",
            label,
            message,
            private_mode.is_some(),
            scale,
        ));
    }
    for control in &mut controls {
        if matches!(control.key.entity.as_str(), "wide" | "posters") {
            control.width = 164.0 * scale;
            if control.selected {
                control.message = UiMessage::NoOp;
            }
        }
    }
    if content_width(state) < 1100.0 * scale {
        for control in &mut controls {
            control.width = 48.0 * scale;
        }
    }
    controls
}
const TOOLBAR: &str = "tenfoot-browse-controls";

fn toolbar_controls(state: &State) -> Vec<Control> {
    if crate::domains::ui::shell_ui::destinations::browse_libraries(state)
        .next()
        .is_none()
    {
        return Vec::new();
    }
    let scale = state.domains.ui.state.size_provider.scale;
    let title =
        crate::domains::ui::shell_ui::destinations::browse_libraries(state)
            .find(|lib| Some(lib.id) == current_library(state))
            .map(|lib| lib.name.as_str())
            .unwrap_or("Choose library");
    // Left and Right stay in one semantic row. The picker and the layout
    // buttons share that row even when the title count fills the gap.
    let mut picker = control(
        "browse-controls",
        "library",
        title,
        ShellMessage::ToggleBrowseLibraries.into(),
        false,
        scale,
    );
    picker.width =
        (super::super::header::picker_text_width(title, 22.0 * scale)
            + 60.0 * scale)
            .min(320.0 * scale)
            .min(content_width(state) * 0.25)
            .max(48.0 * scale);
    let mut choices = vec![picker];
    if let Some(id) = current_library(state) {
        choices.extend(controls(state, id));
    }
    choices
}
pub(crate) fn inline_toolbar_width(_state: &State) -> Option<f32> {
    None
}

/// One of two ways to show the same titles. Only the chosen one has a ground,
/// because a line and the brightness of a word are easily missed from the
/// couch.
fn layout_style(
    selected: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let ground = match status {
            _ if selected => Some(tone::pressed()),
            button::Status::Pressed => Some(tone::pressed()),
            button::Status::Hovered => Some(tone::hover()),
            _ => None,
        };
        button::Style {
            background: ground.map(Into::into),
            text_color: if selected { word::text() } else { word::soft() },
            border: iced::Border::default(),
            ..Default::default()
        }
    }
}

fn strip<'a>(
    state: &'a State,
    controls: Vec<Control>,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let picker = controls.first().is_some_and(|c| {
        c.key == nav::key("browse-controls", "library", "activate")
    });
    let total: f32 = controls.iter().map(|c| c.width).sum();
    let gap = if picker {
        (content_width(state) - total).max(0.0)
    } else {
        0.0
    };
    let mut cells = row![];
    for (index, control) in controls.into_iter().enumerate() {
        let focused = nav::focused(state, &control.key);
        let layout_choice =
            picker && matches!(control.key.entity.as_str(), "wide" | "posters");
        let text: Element<'_, UiMessage> = if picker
            && index > 0
            && content_width(state) < 1100.0 * scale
        {
            let icon = match control.key.entity.as_str() {
                "wide" => lucide_icons::Icon::Rows2,
                "posters" => lucide_icons::Icon::Columns2,
                "save" => lucide_icons::Icon::BookmarkPlus,
                _ => lucide_icons::Icon::SlidersHorizontal,
            };
            crate::common::ui_utils::icon_text_with_size(icon, 24.0 * scale)
                .into()
        } else if index == 0 && picker {
            row![
                label(
                    super::super::header::picker_elide(
                        &control.title,
                        control.width - 60.0 * scale,
                        22.0 * scale,
                    ),
                    22.0 * scale
                )
                .font(iced::Font::with_name("Inter"))
                .wrapping(iced::widget::text::Wrapping::None),
                crate::common::ui_utils::icon_text_with_size(
                    lucide_icons::Icon::ChevronDown,
                    20.0 * scale
                )
            ]
            .spacing(8.0 * scale)
            .align_y(iced::Alignment::Center)
            .into()
        } else if layout_choice {
            row![
                label(control.title.clone(), 22.0 * scale),
                if control.selected {
                    Element::from(crate::common::ui_utils::icon_text_with_size(
                        lucide_icons::Icon::Check,
                        18.0 * scale,
                    ))
                } else {
                    Element::from(Space::new().width(18.0 * scale))
                }
            ]
            .spacing(8.0 * scale)
            .align_y(iced::Alignment::Center)
            .into()
        } else {
            label(control.title.clone(), 22.0 * scale).into()
        };
        let button =
            iced::widget::button(container(text).center_y(Length::Fill))
                .width(Length::Fill)
                .height(64.0 * scale)
                .padding([0.0, 16.0 * scale])
                .style(move |theme, status| {
                    if layout_choice {
                        layout_style(control.selected)(theme, status)
                    } else {
                        super::super::header::cell_style(
                            control.selected,
                            focused,
                        )(theme, status)
                    }
                })
                .on_press_maybe(
                    control.enabled.then_some(control.message.clone()),
                );
        let widget: Element<'_, UiMessage> = if control.enabled {
            crate::domains::ui::widgets::keyboard_action::couch_action(
                button,
                control.message,
                scale,
                nav::widget_id(&control.key),
            )
        } else {
            button.into()
        };
        cells = cells.push(
            container(super::super::components::primitives::hint_tooltip(
                super::super::header::segment_frame(
                    widget,
                    control.selected,
                    focused,
                    !layout_choice || control.key.entity == "posters",
                ),
                label(control.title, 16.0 * scale),
                iced::widget::tooltip::Position::Bottom,
                scale,
            ))
            .width(control.width)
            .id(input_focus::reveal_id(&control.key)),
        );
        if index == 0 && picker {
            cells = cells.push(
                container(super::super::browse_controls::count_label(
                    state,
                    18.0 * scale,
                ))
                .width(gap),
            );
        }
    }
    container(super::super::header::cell_frame(
        scrollable(cells)
            .id(TOOLBAR)
            .horizontal()
            .height(64.0 * scale)
            .width(Length::Fill),
        false,
        false,
    ))
    .style(|_| container::Style {
        background: Some(ferrex_player_kit::tone::track().into()),
        ..Default::default()
    })
    .into()
}
pub fn inset(state: &State, width: f32) -> f32 {
    (width * 0.035).clamp(
        24.0 * state.domains.ui.state.size_provider.scale,
        72.0 * state.domains.ui.state.size_provider.scale,
    )
}
pub fn content_top(state: &State) -> f32 {
    if inline_toolbar_width(state).is_some() {
        0.0
    } else {
        state.domains.ui.state.size_provider.scale(72.0)
    }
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

pub(crate) fn statuses(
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
    let content_top = content_top(state);
    if content_top == 0.0 {
        return 0.0;
    }
    if !constrained(state) {
        return (content_top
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
pub(super) fn base_geometry(
    state: &State,
    mode: ViewMode,
    width: f32,
) -> SurfaceGeometry {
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
        if mode == ViewMode::Posters {
            if state.domains.ui.state.poster_menu_open.is_some() {
                228.0 * scale
            } else {
                compact_primary_height(state)
            }
        } else {
            compact_primary_height(state) + 60.0 * scale
        }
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
pub fn geometry(state: &State, mode: ViewMode, width: f32) -> SurfaceGeometry {
    fit_geometry(state, mode, width, viewport_height(state))
}

fn fit_geometry(
    state: &State,
    mode: ViewMode,
    width: f32,
    height: f32,
) -> SurfaceGeometry {
    let mut grid = base_geometry(state, mode, width);
    if constrained(state) {
        return grid;
    }
    let scale = state.domains.ui.state.size_provider.scale;
    let minimum = match mode {
        ViewMode::Wide => 306.0 * scale,
        ViewMode::Posters => {
            components::portrait_card_height(76.0 * scale, scale)
        }
    };
    let rows = if height >= 2.0 * (minimum + grid.gap) {
        2.0
    } else {
        1.0
    };
    grid.card_height = grid
        .card_height
        .min(((height / rows).floor() - grid.gap.ceil()).max(1.0))
        .floor()
        .max(1.0);
    grid.row_height = (grid.card_height + grid.gap).ceil();
    grid
}

pub(crate) fn grid_window_height(height: f32, row_height: f32) -> f32 {
    ((height / row_height).floor().max(1.0) * row_height).min(height)
}

pub(super) fn follow_row(state: &State, top: f32, offset: f32) -> f32 {
    let Some(id) = current_library(state) else {
        return offset;
    };
    let surface = SurfaceId::Library(id);
    let mode = library_surface::retained(state).preferences.mode(surface);
    let grid = geometry(state, mode, content_width(state));
    let rows = count(state, id).unwrap_or_default().div_ceil(grid.columns);
    let capacity = (viewport_height(state) / grid.row_height).floor().max(1.0);
    let row = (top / grid.row_height).round();
    let first = (offset / grid.row_height).floor();
    let first = first.clamp((row + 1.0 - capacity).max(0.0), row);
    first.min((rows as f32 - capacity).max(0.0)) * grid.row_height
}

/// The current concrete-library title order: the server-owned scoped index
/// when one is applied, otherwise the tab's accepted query projection. One
/// authority capture serves every title of a scene instead of one per title.
enum Titles<'a> {
    Keys(&'a [MediaKey]),
    Cached(&'a [uuid::Uuid], LibraryType),
}
impl Titles<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Keys(keys) => keys.len(),
            Self::Cached(ids, _) => ids.len(),
        }
    }
    fn get(&self, id: LibraryId, index: usize) -> Option<MediaKey> {
        match self {
            Self::Keys(keys) => keys.get(index).copied(),
            Self::Cached(ids, library_type) => {
                let uuid = *ids.get(index)?;
                Some(MediaKey {
                    library_id: id,
                    media_id: match library_type {
                        LibraryType::Movies => MediaID::Movie(MovieID(uuid)),
                        LibraryType::Series => MediaID::Series(SeriesID(uuid)),
                    },
                })
            }
        }
    }
}
fn titles(state: &State, id: LibraryId) -> Option<Titles<'_>> {
    if !permitted(state, id) {
        return None;
    }
    if let Some(keys) = scoped_indices::keys(state, id) {
        return Some(Titles::Keys(keys));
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
    Some(Titles::Cached(&tab.cached_index_ids, tab.library_type))
}
pub fn count(state: &State, id: LibraryId) -> Option<usize> {
    titles(state, id).map(|titles| titles.len())
}
pub fn media_at(
    state: &State,
    id: LibraryId,
    index: usize,
) -> Option<MediaKey> {
    titles(state, id)?.get(id, index)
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
        media: media.media_id,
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
    position: library_surface::captions::Position,
    rail_focused: bool,
) -> Element<'a, UiMessage> {
    let sweep = position.sweep;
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
    let caption = summary
        .as_ref()
        .map(|s| position.caption(media.media_id, s, mode))
        .unwrap_or_default();
    let metadata = caption.primary;
    let iid = summary.as_ref().and_then(|s| s.poster_iid);
    let key = poster_key(media);
    let primary_key = media_focus(media, "details");
    let menu_key = media_focus(media, "menu");
    let focused = !rail_focused
        && state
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
        components::poster_with_play_and_art_focus(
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
                native_caption: mode == ViewMode::Posters
                    && !constrained(state),
            },
            true,
            (mode == ViewMode::Posters || constrained(state))
                .then(|| (nav::widget_id(&primary_key), focused)),
        )
    };
    let title_actions = action(
        "Title actions",
        nav::widget_id(&menu_key),
        UiMessage::PosterMenu(PosterMenuMessage::Open(key.clone())),
        false,
        !rail_focused && nav::focused(state, &menu_key),
        scale,
    );
    if constrained(state) {
        if mode == ViewMode::Posters
            && state.domains.ui.state.poster_menu_open.as_ref() == Some(&key)
        {
            return container(make_poster(152.0 * scale, 228.0 * scale))
                .center_x(geometry.card_width)
                .height(geometry.card_height)
                .into();
        }
        // Keep the actual media occurrence and poster; the two existing actions
        // have separate native bounds that each fit the short viewport.
        let primary_height =
            (compact_primary_height(state) - 16.0 * scale).max(1.0);
        let with_facts = !metadata.is_empty() && primary_height >= 58.0 * scale;
        // The usual 72px inner slot can still hold two title lines and a
        // complete fact line. Reserve one title line only on shorter screens.
        let two = with_facts && primary_height >= 79. * scale;
        let cache = Some(library_surface::card_text::cache(state));
        let title = library_surface::card_text::bounded_text(
            cache,
            title.clone(),
            if two { 20. } else { 22. } * scale,
            if with_facts && !two { 1 } else { 2 },
            word::text(),
        );
        let mut lines = column![cursor::title(
            title,
            sweep.filter(|_| mode == ViewMode::Wide)
        )]
        .spacing(2. * scale);
        if with_facts {
            lines = lines.push(library_surface::card_text::facts(
                cache,
                metadata.clone(),
                17. * scale,
                word::soft(),
            ));
        }
        let primary = container(
            row![
                cursor::artwork(
                    make_poster(
                        48.0 * scale,
                        (72.0 * scale)
                            .min((primary_height - 8.0 * scale).max(1.0))
                    ),
                    sweep,
                    library_surface::view::corner(state)
                ),
                lines,
            ]
            .spacing(12.0 * scale)
            .align_y(iced::Alignment::Center),
        )
        .padding(4.0 * scale)
        .height(primary_height)
        .width(Length::Fill);
        let primary = mouse_area(primary).on_press(details.clone());
        if mode == ViewMode::Posters {
            return container(primary)
                .padding([4.0 * scale, 0.0])
                .id(input_focus::reveal_id(&primary_key))
                .height(geometry.card_height)
                .into();
        }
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
                !rail_focused
                    && nav::focused(state, &media_focus(media, "play")),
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
            technical: caption.technical,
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
            sweep,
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
        {
            let art_height = (geometry.card_height
                - components::portrait_card_height(1.0, scale)
                - 8.0 * scale)
                .max(1.0);
            let art_width = geometry.card_width.min(art_height / 1.5);
            container(cursor::artwork(
                make_poster(art_width, art_width * 1.5),
                sweep,
                library_surface::view::corner(state),
            ))
            .center_x(geometry.card_width)
            .height(geometry.card_height)
        }
        .into()
    };
    if mode == ViewMode::Posters {
        content
    } else {
        let art_height =
            library_surface::view::wide_art_height(geometry, scale);
        components::artwork_action_overlay(
            content,
            iced::Size::new(geometry.card_width, art_height),
            library_surface::view::corner(state),
            details,
            nav::widget_id(&primary_key),
            focused,
            scale,
        )
    }
}
fn filter_groups(state: &State) -> Vec<(&'static str, Vec<Control>)> {
    let ui = &state.domains.ui.state;
    let scale = ui.size_provider.scale;
    let series = matches!(state.tab_manager.active_tab(), TabState::Library(tab) if tab.library_type == LibraryType::Series);
    let sort = crate::domains::ui::widgets::sort_option::SortOption::OPTIONS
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
    use crate::domains::ui::widgets::sort_option::{
        direction_summary, opposite_order,
    };
    let mut order: Vec<_> = [
        ui.sort_by.default_order(),
        opposite_order(ui.sort_by.default_order()),
    ]
    .into_iter()
    .map(|direction| {
        control(
            "browse-filter-order",
            format!("{direction:?}"),
            direction_summary(ui.sort_by, direction),
            LibraryUiMessage::SetSortOrder(direction).into(),
            ui.sort_order == direction,
            scale,
        )
    })
    .collect();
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
    let ratings = ferrex_core::api::types::filters::PARENTAL_RATINGS
        .iter()
        .copied()
        .chain(["OTHER", "UNRATED"])
        .map(|label| {
            control(
                "browse-filter-parental",
                label,
                label,
                LibraryUiMessage::ToggleFilterContentRating(label).into(),
                ui.selected_content_ratings.iter().any(|r| r == label),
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
        ("Parental rating", ratings),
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
        let max_width = (content_width(state)
            - 2.0 * inset(state, content_width(state)))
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
    if state.domains.ui.state.tenfoot_shell.browse_library_picker {
        let choices = libraries(state);
        let list = column(choices.into_iter().map(|c| {
            let selected = c.selected;
            let focused = nav::focused(state, &c.key);
            let button = iced::widget::button(
                container(label(c.title, 22.0 * scale)).center_y(Length::Fill),
            )
            .width(Length::Fill)
            .height(64.0 * scale)
            .style(super::super::header::cell_style(selected, focused))
            .on_press(c.message.clone());
            super::super::header::cell_frame(
                crate::domains::ui::widgets::keyboard_action::couch_action(
                    button,
                    c.message,
                    scale,
                    nav::widget_id(&c.key),
                ),
                selected,
                focused,
            )
        }));
        return column![
            strip(state, toolbar_controls(state)),
            scrollable(list)
                .id("tenfoot-library-picker")
                .height(Length::Fill)
        ]
        .into();
    }
    if catalog::visible(state) {
        let mut body = column![].spacing(8.0 * scale);
        if inline_toolbar_width(state).is_none() {
            body = body.push(strip(state, toolbar_controls(state)));
        }
        return body.push(catalog::library_content(state)).into();
    }
    if state.domains.ui.state.show_filter_panel {
        return container(filters(state))
            .padding([24.0 * scale, inset(state, content_width(state))])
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
        return if inline_toolbar_width(state).is_some() {
            Space::new().into()
        } else {
            container(strip(state, toolbar_controls(state))).into()
        };
    };
    let surface_id = SurfaceId::Library(id);
    let mode = library_surface::retained(state)
        .preferences
        .mode(surface_id);
    let mut body = column![].spacing(8.0 * scale);
    if inline_toolbar_width(state).is_none() {
        body = body.push(strip(state, toolbar_controls(state)));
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
            let grid = fit_geometry(state, mode, bounds.width, bounds.height);
            let inset = inset(state, bounds.width);
            retained.viewport_height = if constrained(state) {
                bounds.height
            } else {
                grid_window_height(bounds.height, grid.row_height)
            }
            .max(1.0);
            let whole_rows = !constrained(state);
            let cursor = cursor::View::new(
                state,
                surface_id,
                grid,
                retained.viewport_height,
                whole_rows,
            );
            let order = scoped_indices::applied(state, id).map(AsRef::as_ref);
            let content = library_surface::view::surface_indexed_window(
                count,
                &retained,
                grid,
                inset,
                library_surface::view::GridWindow {
                    height: whole_rows.then_some(retained.viewport_height),
                    grouped: cursor.is_some(),
                },
                |index, geometry| {
                    media_at(state, id, index).map_or_else(
                        || Space::new().into(),
                        |media| {
                            media_card(
                                state,
                                media,
                                geometry,
                                mode,
                                library_surface::captions::Position::new(
                                    order, cursor, index,
                                ),
                                cursor.is_some_and(|c| c.remote()),
                            )
                        },
                    )
                },
                cursor::View::listener(cursor, surface_id),
            );
            cursor::View::overlay(cursor, content)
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
    // Keep the return target mounted. While the rail owns the remote,
    // Enter/Space must reach the shell instead of activating that card.
    super::components::input_scope::content_with_keyboard(
        state,
        content,
        remote_cursor(state).is_none(),
    )
}

fn remote_cursor(state: &State) -> Option<(LibraryId, cursor::View<'_>)> {
    let ui = &state.domains.ui.state;
    if !cursor::remote_active(state)
        || ui.show_filter_panel
        || ui.tenfoot_shell.browse_library_picker
        || ui.poster_menu_open.is_some()
        || catalog::visible(state)
    {
        return None;
    }
    let id = current_library(state)?;
    let view = cursor_view(state, id)?;
    view.remote().then_some((id, view))
}

fn presentation_active(state: &State) -> bool {
    matches!(super::route(state), Some(super::Route::Browse(_)))
        && remote_cursor(state).is_none()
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
    } else if inline_toolbar_width(state).is_some() && content_top(state) == 0.0
    {
        None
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
        return DomainUpdateResult::task(input_focus::main(nav::widget_id(
            &key,
        )));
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
        let moved = (retained.scroll_y - measurement.y).abs() > 0.5;
        retained.scroll_y = measurement.y;
        retained.viewport_height = measurement.viewport_height;
        // At constrained heights the measured control owns the scroll.
        if moved && let Some(view) = cursor_view(state, id) {
            let stop = view.leading(measurement.y);
            let target = view.target();
            cursor::follow(state, target, stop, false, false);
        }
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
    if state.domains.ui.state.tenfoot_shell.browse_library_picker {
        let targets = libraries(state)
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let mut target = Target::new(
                    c.key,
                    FocusRect::new(
                        0.0,
                        (64.0 + i as f32 * 64.0) * scale,
                        content_width(state),
                        64.0 * scale,
                    ),
                    c.message,
                );
                target.reveal = Some((
                    "tenfoot-library-picker",
                    false,
                    i as f32 * 64.0 * scale,
                ));
                target
            })
            .collect();
        return Scene {
            id: "browse:library-picker".into(),
            targets,
            surface: None,
            modal_close: Some(ShellMessage::ToggleBrowseLibraries.into()),
        };
    }

    if catalog::visible(state) {
        let mut targets = toolbar_targets(state);
        targets.extend(catalog::browse_targets(state));
        return Scene {
            id: "browse:personal".into(),
            targets,
            surface: None,
            modal_close: None,
        };
    }
    let Some(id) = current_library(state) else {
        return Scene {
            id: "browse:choose".into(),
            targets: toolbar_targets(state),
            surface: None,
            modal_close: None,
        };
    };
    if state.domains.ui.state.show_filter_panel {
        let mut targets: Vec<Target> = Vec::new();
        let mut y = 64.0 * scale;
        let available =
            content_width(state) - 2.0 * inset(state, content_width(state));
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
    let mut targets = toolbar_targets(state);
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Library(id));
    let geometry = geometry(state, mode, content_width(state));
    let titles = titles(state, id);
    let count = titles.as_ref().map_or(0, Titles::len);
    // Resolve the viewport geometry once for all titles in the scene.
    let card_top = content_top(state) + 8.0;
    let constrained = constrained(state);
    let details_height = if constrained {
        compact_primary_height(state)
    } else if mode == ViewMode::Posters {
        geometry.card_height
    } else {
        (geometry.card_height - 64.0 * scale).max(1.0)
    };
    let wide_play = mode == ViewMode::Wide && !constrained;
    let region = format!("browse:{id}");
    // Same key as `media_focus`; reuses the scene's region string when the
    // title belongs to this library (always true for validated indices).
    let focus_key = |media: MediaKey, item: &ItemKey, action: &str| {
        if media.library_id == id {
            nav::key(region.clone(), item.0.clone(), action)
        } else {
            media_focus(media, action)
        }
    };
    targets.reserve(count * if wide_play { 3 } else { 2 });
    for index in 0..count {
        let Some(media) = titles.as_ref().and_then(|t| t.get(id, index)) else {
            continue;
        };
        let item = BrowseIndex::key(media);
        let details = focus_key(media, &item, "details");
        let x = (index % geometry.columns) as f32
            * (geometry.card_width + geometry.gap);
        let top = (index / geometry.columns) as f32 * geometry.row_height;
        let row_end = index % geometry.columns + 1 == geometry.columns
            || index + 1 == count;
        let mut target = Target::new(
            details.clone(),
            FocusRect::new(
                x,
                card_top + top,
                geometry.card_width,
                details_height,
            ),
            media_action(media, Action::Details),
        );
        target.browse_position = Some(index);
        target.subject = Some(Subject::Browse(media));
        target.menu = Some(menu(media));
        target.scroll = Some((top, geometry.card_height));
        target.horizontal_ends = Some((index % geometry.columns == 0, row_end));
        target.item = Some(item.clone());
        targets.push(target.clone());
        if mode == ViewMode::Posters {
            continue;
        }
        target.node.id = focus_key(media, &item, "menu");
        target.parent = Some(details);
        target.node.rect = FocusRect::new(
            x,
            card_top + top + geometry.card_height - 56.0 * scale,
            geometry.card_width,
            48.0 * scale,
        );
        target.action =
            UiMessage::PosterMenu(PosterMenuMessage::Open(poster_key(media)));
        if wide_play {
            let mut menu_target = target.clone();
            menu_target.horizontal_ends = Some((false, row_end));
            targets.push(menu_target);
            target.node.id = focus_key(media, &item, "play");
            target.node.rect.width = 120.0 * scale;
            target.node.rect.x += 8.0 * scale;
            target.action = media_action(media, Action::Play);
            target.horizontal_ends =
                Some((index % geometry.columns == 0, false));
        }
        targets.push(target);
    }
    Scene {
        id: format!("browse:{id}"),
        targets,
        surface: Some(SurfaceId::Library(id)),
        modal_close: None,
    }
}
fn toolbar_targets(state: &State) -> Vec<Target> {
    let scale = state.domains.ui.state.size_provider.scale;
    let controls = toolbar_controls(state);
    let total: f32 = controls.iter().map(|c| c.width).sum();
    let gap = (content_width(state) - total).max(0.0);
    let mut targets = control_targets(controls, 0.0, scale, TOOLBAR);
    for (index, target) in targets.iter_mut().enumerate() {
        target.node.rect.x -= index as f32 * 8.0 * scale;
        if index > 0 {
            target.node.rect.x += gap;
        }
    }
    targets
}

fn cursor_view(state: &State, id: LibraryId) -> Option<cursor::View<'_>> {
    let surface = SurfaceId::Library(id);
    let mode = library_surface::retained(state).preferences.mode(surface);
    let grid = geometry(state, mode, content_width(state));
    let mut height = viewport_height(state);
    let whole_rows = !constrained(state);
    if whole_rows {
        height = grid_window_height(height, grid.row_height);
    }
    cursor::View::new(state, surface, grid, height, whole_rows)
}

pub(super) fn cursor_follow(state: &mut State, id: LibraryId, position: usize) {
    let Some(view) = cursor_view(state, id) else {
        return;
    };
    let ordinal = view.at(position);
    let target = view.target();
    cursor::follow(state, target, ordinal, false, false);
}

/// Keep the semantic card as a return address. Only a group step changes it.
/// Transferring focus in either direction must never scroll or activate it.
pub(super) fn enter_cursor(
    state: &mut State,
    id: LibraryId,
    current: &Target,
) -> Option<Task<DomainMessage>> {
    let position = current.browse_position?;
    let view = cursor_view(state, id)?;
    let (target, stop) = (view.target(), view.at(position));
    cursor::follow(state, target, stop, true, true);
    Some(input_focus::release(
        crate::domains::ui::windows::WindowKind::Main,
        nav::widget_id(&current.node.id),
    ))
}

// The grid registered its focus targets on entry. While stepping, use the
// current sorted index directly instead of rebuilding every card and action.
fn cursor_input(
    state: &mut State,
    action: SpatialAction,
) -> Option<Task<DomainMessage>> {
    use crate::common::focus::SpatialDirection::*;
    let (id, view) = remote_cursor(state)?;
    let ordinal = match action {
        SpatialAction::Move(Up) => view.nudge(false),
        SpatialAction::Move(Down) => view.nudge(true),
        SpatialAction::Move(Right) => return Some(Task::none()),
        SpatialAction::Move(Left)
        | SpatialAction::Activate
        | SpatialAction::Back => {
            cursor::dismiss_remote(state);
            let focus = &state.domains.ui.state.tenfoot_library.focus;
            return Some(focus.focused().map_or_else(Task::none, |key| {
                input_focus::main(nav::widget_id(key))
            }));
        }
        SpatialAction::Search | SpatialAction::Menu => {
            cursor::dismiss_remote(state);
            return None;
        }
    };
    if ordinal == view.stop {
        return Some(Task::none());
    }
    let target = view.target();
    let (media, scroll) = cursor::jump(state, target, ordinal, true)?;
    let key = media_focus(media, "details");
    state.domains.ui.state.tenfoot_library.focus.focus(key);
    library_surface::retained_mut(state)
        .surface_mut(SurfaceId::Library(id))
        .focused = Some(BrowseIndex::key(media));
    Some(scroll)
}

pub fn input(state: &mut State, action: SpatialAction) -> DomainUpdateResult {
    if let Some(task) = cursor_input(state, action) {
        return DomainUpdateResult::task(task);
    }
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
        .message(state, button)
}

#[cfg(test)]
pub(crate) mod scene_tests {
    //! The hoisted scene must register exactly the targets of the b5e41c90
    //! per-title construction. The golden values below (per-layout target
    //! counts and signature hashes, a verbatim target sample, `count` /
    //! `media_at` results and the Down focus walk) were captured once from
    //! the b5e41c90 implementation on these fixtures; the captured values
    //! were identical in two separate test processes.
    use super::*;
    use crate::{
        domains::ui::library_ui::{
            all_libraries::{self, AppliedIndex},
            query_state::AcceptedQuery,
        },
        infra::{
            constants::layout::{calculations::ScaledLayout, grid},
            design_tokens::{ScalingContext, SizeProvider},
        },
        state::InterfaceMode,
    };
    use ferrex_core::{
        api::types::catalog_indices::*, player_prelude::Library,
    };
    use std::sync::Arc;

    pub(crate) async fn fixture() -> (State, LibraryId) {
        use ferrex_model::LibraryLikeMut;
        let mut state =
            crate::domains::ui::home_rows::runtime::layout::tests::fixture()
                .await;
        let id =
            state.content_access.as_ref().unwrap().permitted_library_ids[0];
        let mut library =
            Library::new("Movies".into(), LibraryType::Movies, vec![]);
        library.id = id;
        state.domains.library.state.libraries = vec![library];
        state
            .tab_manager
            .set_libraries(&state.domains.library.state.libraries);
        state.tab_manager.get_or_create_tab(TabId::Library(id));
        state.tab_manager.set_active_tab(TabId::Library(id));
        state.domains.ui.state.scope = Scope::Library(id);
        state.interface_mode = InterfaceMode::TenFoot;
        state.domains.ui.state.tenfoot_shell.header_focus = None;
        (state, id)
    }
    fn movie(library_id: LibraryId, i: usize) -> MediaKey {
        MediaKey {
            library_id,
            media_id: MediaID::Movie(MovieID(uuid::Uuid::from_u128(
                700 + i as u128,
            ))),
        }
    }
    fn install_scoped(state: &mut State, id: LibraryId, keys: Vec<MediaKey>) {
        let authority = ContentTaskAuthority::capture(state).unwrap();
        let grant = authority.snapshot.clone().unwrap();
        let count = keys.len();
        let applied = AppliedIndex {
            sort_groups: vec![],
            sort_values: vec![],
            authority,
            request: uuid::Uuid::new_v4(),
            filters: all_libraries::draft_spec(state),
            stamp: AllLibraryIndexStamp {
                account_id: grant.account_id,
                server_id: grant.server_id,
                policy_revision: grant.policy_revision,
                corpus_revision: grant.corpus_revision,
                catalog_sequence: 7,
                watch_sequence: 8,
            },
            counts: CatalogPartitionCounts {
                movies: CatalogPartitionCount {
                    total: count,
                    matched: count,
                },
                series: CatalogPartitionCount {
                    total: 0,
                    matched: 0,
                },
            },
            normalized_query: None,
            observation: None,
            index: BrowseIndex {
                movies: keys,
                series: vec![],
            },
        };
        library_surface::retained_mut(state)
            .scoped_indices
            .insert(id, Arc::new(applied));
    }
    pub(crate) fn install_groups(
        state: &mut State,
        id: LibraryId,
        mode: ViewMode,
        count: usize,
        starts: &[usize],
    ) {
        install_scoped(state, id, (0..count).map(|i| movie(id, i)).collect());
        let retained = library_surface::retained_mut(state);
        let surface = SurfaceId::Library(id);
        // A native layout tick would otherwise load default preferences
        // over the fixture before we could exercise the Wide controls.
        retained.preference_load = library_surface::PreferenceLoadState::Ready;
        retained.preferences.set(surface, mode);
        retained.surface_mut(surface).scroll_y = 0.;
        retained.cursor = None;
        let index = Arc::get_mut(retained.scoped_indices.get_mut(&id).unwrap())
            .unwrap();
        index.sort_groups = starts
            .iter()
            .enumerate()
            .map(|(i, &start)| cursor::Group {
                start,
                count: starts.get(i + 1).copied().unwrap_or(count) - start,
                label: start.to_string(),
                series: false,
            })
            .collect();
    }

    fn install_cached(state: &mut State, id: LibraryId, count: usize) {
        library_surface::retained_mut(state).scoped_indices.clear();
        let authority = ContentTaskAuthority::capture(state).unwrap();
        let filters = all_libraries::draft_spec(state);
        let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab_mut(TabId::Library(id))
        else {
            panic!("library tab fixture");
        };
        tab.query.applied = Some(AcceptedQuery {
            request: uuid::Uuid::new_v4(),
            filters,
            authority,
        });
        tab.cached_index_ids = (0..count)
            .map(|i| *movie(id, i).media_id.as_uuid())
            .collect();
    }
    fn resize(state: &mut State, width: f32, height: f32, scale: f32) {
        state.window_size = iced::Size::new(width, height);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        state.domains.ui.state.scaled_layout =
            ScaledLayout::new(scale, grid::EFFECTIVE_SPACING);
    }
    fn assert_matrix(
        state: &mut State,
        id: LibraryId,
        expected_count: Option<usize>,
        expected_media: [Option<MediaKey>; 5],
    ) {
        for mode in [ViewMode::Posters, ViewMode::Wide] {
            library_surface::retained_mut(state)
                .preferences
                .libraries
                .insert(id, mode);
            for (width, height, scale) in [
                (1920.0, 1080.0, 1.0),
                (1440.0, 900.0, 1.0),
                (1280.0, 720.0, 1.5),
                (960.0, 540.0, 3.0),
                (700.0, 260.0, 1.0),
            ] {
                resize(state, width, height, scale);
                let scene = scene(state);
                assert_eq!(scene.surface, Some(SurfaceId::Library(id)));
                assert!(scene.modal_close.is_none());
                let library = scene
                    .targets
                    .iter()
                    .find(|target| {
                        target.node.id
                            == nav::key(
                                "browse-controls",
                                "library",
                                "activate",
                            )
                    })
                    .expect("the library picker is reachable");
                for action in ["sort", "wide", "posters"] {
                    let target = scene
                        .targets
                        .iter()
                        .find(|target| {
                            target.node.id
                                == nav::key(
                                    "browse-controls",
                                    action,
                                    "activate",
                                )
                        })
                        .expect("the Browse action is reachable");
                    assert!(target.node.enabled);
                    assert_eq!(
                        target.node.rect.y, library.node.rect.y,
                        "one Browse control row"
                    );
                }
                assert!(
                    !super::super::header_wraps(state),
                    "room for the Browse row"
                );
                assert_eq!(
                    library.node.rect.y, 0.0,
                    "Browse has its own second row at every width"
                );
                assert_eq!(count(state, id), expected_count);
                assert_eq!(
                    scene
                        .targets
                        .iter()
                        .filter(|target| {
                            target.subject.is_some()
                                && target.node.id.action == "details"
                        })
                        .count(),
                    expected_count.unwrap_or(0),
                    "one details entry per media occurrence"
                );
                for (index, expected) in
                    [0, 1, 6, 40, 41].into_iter().zip(expected_media)
                {
                    assert_eq!(media_at(state, id, index), expected);
                }
            }
        }
    }

    #[tokio::test]
    async fn browse_keeps_direct_controls_and_exact_media_across_viewports() {
        let (mut state, id) = fixture().await;
        assert_matrix(&mut state, id, None, [None; 5]);
        for titles in [0, 1, 7, 41] {
            let media =
                [0, 1, 6, 40, 41].map(|i| (i < titles).then(|| movie(id, i)));
            install_scoped(
                &mut state,
                id,
                (0..titles).map(|i| movie(id, i)).collect(),
            );
            assert_matrix(&mut state, id, Some(titles), media);
            install_cached(&mut state, id, titles);
            assert_matrix(&mut state, id, Some(titles), media);
        }
        let other = LibraryId(uuid::Uuid::from_u128(99));
        install_scoped(
            &mut state,
            id,
            vec![movie(id, 0), movie(other, 1), movie(id, 2)],
        );
        library_surface::retained_mut(&mut state)
            .browse_actions
            .error = Some((movie(id, 0), "Title could not be opened".into()));
        assert_matrix(
            &mut state,
            id,
            Some(3),
            [Some(movie(id, 0)), Some(movie(other, 1)), None, None, None],
        );
    }

    #[tokio::test]
    async fn dpad_enters_and_closes_library_picker_without_changing_query() {
        use crate::common::focus::SpatialDirection;
        use crate::domains::ui::shell_ui::tenfoot::{HeaderTarget, update};
        let (mut state, id) = fixture().await;
        resize(&mut state, 1280.0, 720.0, 1.0);
        state.domains.ui.state.tenfoot_shell.header_focus =
            Some(HeaderTarget::Browse);
        drop(update(
            &mut state,
            ShellMessage::Input(SpatialAction::Move(SpatialDirection::Right)),
        ));
        assert!(state.domains.ui.state.tenfoot_shell.header_focus.is_none());
        let picker = nav::key("browse-controls", "library", "activate");
        state
            .domains
            .ui
            .state
            .tenfoot_library
            .focus
            .focus(picker.clone());
        for (direction, expected) in [
            (SpatialDirection::Left, Some(HeaderTarget::Home)),
            (SpatialDirection::Down, Some(HeaderTarget::Browse)),
            (SpatialDirection::Right, None),
        ] {
            drop(update(
                &mut state,
                ShellMessage::Input(SpatialAction::Move(direction)),
            ));
            assert_eq!(
                state.domains.ui.state.tenfoot_shell.header_focus,
                expected
            );
            assert_eq!(
                state.domains.ui.state.tenfoot_library.focus.focused(),
                Some(&picker)
            );
        }
        drop(update(
            &mut state,
            ShellMessage::Input(SpatialAction::Activate),
        ));
        assert!(state.domains.ui.state.tenfoot_shell.browse_library_picker);
        let modal = scene(&state);
        assert!(modal.modal_close.is_some());
        assert_eq!(modal.targets.len(), 1);
        assert_eq!(
            modal.targets[0].node.id,
            nav::key("browse-libraries", id.to_string(), "activate")
        );
        drop(update(&mut state, ShellMessage::Input(SpatialAction::Back)));
        assert!(!state.domains.ui.state.tenfoot_shell.browse_library_picker);
        assert_eq!(current_library(&state), Some(id));
        assert_eq!(
            state.domains.ui.state.tenfoot_library.focus.focused(),
            Some(&picker)
        );
        for (direction, expected) in [
            (SpatialDirection::Right, "wide"),
            (SpatialDirection::Left, "library"),
        ] {
            drop(update(
                &mut state,
                ShellMessage::Input(SpatialAction::Move(direction)),
            ));
            assert_eq!(
                state.domains.ui.state.tenfoot_library.focus.focused(),
                Some(&nav::key("browse-controls", expected, "activate"))
            );
        }
    }

    #[tokio::test]
    async fn cursor_waits_for_a_row_to_scroll_and_tracks_the_focused_group() {
        use crate::common::focus::SpatialDirection::*;
        let (mut state, id) = fixture().await;
        resize(&mut state, 1920., 1080., 1.);
        let surface = SurfaceId::Library(id);
        // Crossing a group on every card makes spurious updates visible.
        install_groups(
            &mut state,
            id,
            ViewMode::Posters,
            100,
            &(0..100).collect::<Vec<_>>(),
        );
        let grid = geometry(&state, ViewMode::Posters, content_width(&state));
        let rows = (viewport_height(&state) / grid.row_height).floor() as usize;
        assert!(rows >= 2 && grid.columns >= 3);
        drop(nav::prepare(&mut state));
        let start = media_focus(movie(id, 0), "details");
        assert!(state.domains.ui.state.tenfoot_library.focus.focus(start));
        let press = |state: &mut State, direction| {
            drop(crate::domains::ui::shell_ui::tenfoot::update(
                state,
                ShellMessage::Input(SpatialAction::Move(direction)),
            ));
        };
        press(&mut state, Right);
        for _ in 1..rows {
            press(&mut state, Down);
        }
        let surfaces = library_surface::retained(&state);
        assert_eq!(surfaces.surfaces[&surface].scroll_y, 0.);
        assert!(surfaces.cursor.is_none());
        press(&mut state, Down);
        let position = rows * grid.columns + 1;
        let view = cursor_view(&state, id).unwrap();
        assert_eq!(view.active, position);
        assert!(view.pulse(position).is_some());
        assert!(!view.remote());
        assert_eq!(
            library_surface::retained(&state).surfaces[&surface].scroll_y,
            grid.row_height
        );
        press(&mut state, Right);
        press(&mut state, Up);
        assert_eq!(cursor_view(&state, id).unwrap().active, position);
        for _ in 1..rows {
            press(&mut state, Up);
        }
        assert_eq!(
            library_surface::retained(&state).surfaces[&surface].scroll_y,
            0.
        );
        assert_eq!(cursor_view(&state, id).unwrap().active, 2);
    }

    #[tokio::test]
    async fn cursor_steps_between_groups_on_one_row_and_back_from_a_short_row()
    {
        use crate::common::focus::SpatialDirection::*;
        let (mut state, id) = fixture().await;
        resize(&mut state, 1920., 1080., 1.);
        let surface = SurfaceId::Library(id);
        for mode in [ViewMode::Posters, ViewMode::Wide] {
            let columns = geometry(&state, mode, content_width(&state)).columns;
            assert!(columns > 1);
            let mid = 8 * columns;
            let last = 12 * columns;
            install_groups(
                &mut state,
                id,
                mode,
                last + 1,
                &[0, mid, mid + 1, last],
            );
            drop(nav::prepare(&mut state));
            let edge = movie(id, columns - 1);
            let action = if mode == ViewMode::Wide {
                "play"
            } else {
                "details"
            };
            assert!(
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_library
                    .focus
                    .focus(media_focus(edge, action))
            );
            if mode == ViewMode::Wide {
                drop(input(&mut state, SpatialAction::Move(Right)));
                assert!(nav::focused(&state, &media_focus(edge, "menu")));
                assert!(library_surface::retained(&state).cursor.is_none());
            }
            let entry = state
                .domains
                .ui
                .state
                .tenfoot_library
                .focus
                .focused()
                .cloned()
                .unwrap();
            drop(input(&mut state, SpatialAction::Move(Right)));
            assert!(remote_cursor(&state).is_some());
            drop(input(&mut state, SpatialAction::Move(Up)));
            drop(input(&mut state, SpatialAction::Move(Left)));
            assert!(nav::focused(&state, &entry));
            assert_eq!(
                library_surface::retained(&state).surfaces[&surface].scroll_y,
                0.
            );
            assert!(remote_cursor(&state).is_none());
            assert!(cursor_view(&state, id).unwrap().pulse(0).is_none());

            drop(input(&mut state, SpatialAction::Move(Right)));
            drop(input(&mut state, SpatialAction::Move(Down)));
            assert_eq!(cursor_view(&state, id).unwrap().active, 1);
            let y =
                library_surface::retained(&state).surfaces[&surface].scroll_y;
            assert!(y > 0.);
            drop(input(&mut state, SpatialAction::Move(Down)));
            assert_eq!(cursor_view(&state, id).unwrap().active, 2);
            assert_eq!(
                library_surface::retained(&state).surfaces[&surface].scroll_y,
                y
            );
            drop(input(&mut state, SpatialAction::Move(Down)));
            drop(input(&mut state, SpatialAction::Move(Down)));
            assert_eq!(cursor_view(&state, id).unwrap().active, 3);
            assert!(remote_cursor(&state).is_some());
            drop(input(&mut state, SpatialAction::Activate));
            assert!(remote_cursor(&state).is_none());
            assert!(nav::focused(
                &state,
                &media_focus(movie(id, last), "details")
            ));
            drop(input(&mut state, SpatialAction::Move(Right)));
            assert!(remote_cursor(&state).is_some());
            drop(input(&mut state, SpatialAction::Move(Up)));
            drop(input(&mut state, SpatialAction::Back));
            assert!(remote_cursor(&state).is_none());
            assert!(nav::focused(
                &state,
                &media_focus(movie(id, mid + 1), "details")
            ));
            assert!(state.domains.ui.state.poster_menu_open.is_none());
        }
    }

    #[tokio::test]
    async fn cursor_on_one_long_run_seeks_members_and_steps_by_row() {
        let (mut state, id) = fixture().await;
        resize(&mut state, 1440., 900., 1.);
        let mode = ViewMode::Posters;
        install_groups(&mut state, id, mode, 100, &[0]);
        let target = cursor_view(&state, id).unwrap().target();
        let (title, task) =
            cursor::jump(&mut state, target, 50, false).unwrap();
        drop(task);
        assert_eq!(title, movie(id, 50));
        let view = cursor_view(&state, id).unwrap();
        assert_eq!((view.active, view.stop, view.last()), (0, 50, 99));
        let columns = geometry(&state, mode, content_width(&state)).columns;
        assert_eq!(view.nudge(true), 50 + columns);
        assert!(cursor::jump(&mut state, target, 100, false).is_none());
        cursor::follow(&mut state, target, columns - 1, true, true);
        let view = cursor_view(&state, id).unwrap();
        assert_eq!(view.nudge(false), columns - 1);
        assert_eq!(view.nudge(true), 2 * columns - 1);
        let last_row = 99 / columns * columns;
        cursor::follow(&mut state, target, last_row, true, true);
        assert_eq!(cursor_view(&state, id).unwrap().nudge(true), last_row);
    }

    #[tokio::test]
    async fn cursor_jumps_over_unloaded_rows_and_returns_to_a_real_card() {
        use crate::common::focus::SpatialDirection::*;
        let (mut state, id) = fixture().await;
        resize(&mut state, 1440., 900., 1.);
        let surface = SurfaceId::Library(id);
        for mode in [ViewMode::Posters, ViewMode::Wide] {
            install_groups(&mut state, id, mode, 100, &[0, 56, 99]);
            let columns = geometry(&state, mode, content_width(&state)).columns;
            drop(input(&mut state, SpatialAction::Move(Down)));
            let edge = media_focus(movie(id, columns - 1), "details");
            assert!(state.domains.ui.state.tenfoot_library.focus.focus(edge));
            drop(input(&mut state, SpatialAction::Move(Right)));
            assert!(cursor_view(&state, id).unwrap().remote());
            drop(input(&mut state, SpatialAction::Move(Down)));
            let view = cursor_view(&state, id).unwrap();
            assert_eq!(view.active, 1);
            assert!(view.pulse(55).is_none());
            assert!(view.pulse(56).is_some());
            assert!(view.pulse(99).is_none());
            let stale = view.target();
            assert!(
                library_surface::retained(&state).surfaces[&surface].scroll_y
                    > 0.
            );
            drop(input(&mut state, SpatialAction::Move(Down)));
            drop(input(&mut state, SpatialAction::Activate));
            let cursor = cursor_view(&state, id).unwrap();
            assert_eq!(cursor.active, 2);
            assert!(!cursor.remote());
            assert_eq!(
                state.domains.ui.state.tenfoot_library.focus.focused(),
                Some(&media_focus(movie(id, 99), "details"))
            );
            let next = if mode == ViewMode::Wide {
                ViewMode::Posters
            } else {
                ViewMode::Wide
            };
            drop(library_surface::change_browse_mode(
                &mut state, surface, next,
            ));
            assert_eq!(
                library_surface::retained(&state).surfaces[&surface].anchor,
                Some(BrowseIndex::key(movie(id, 99)))
            );
            assert_eq!(cursor_view(&state, id).unwrap().active, 2);
            drop(library_surface::change_browse_mode(
                &mut state, surface, mode,
            ));
            let before =
                library_surface::retained(&state).surfaces[&surface].scroll_y;
            install_scoped(
                &mut state,
                id,
                (0..10).map(|i| movie(id, i)).collect(),
            );
            assert!(cursor::jump(&mut state, stale, 0, false).is_none());
            assert_eq!(
                library_surface::retained(&state).surfaces[&surface].scroll_y,
                before
            );
            assert!(cursor_view(&state, id).is_none());
        }
    }

    #[tokio::test]
    async fn moving_focus_uses_the_same_targets_without_cloning_the_scene() {
        let (mut state, id) = fixture().await;
        install_scoped(&mut state, id, (0..12).map(|i| movie(id, i)).collect());
        library_surface::retained_mut(&mut state)
            .preferences
            .libraries
            .insert(id, ViewMode::Wide);
        resize(&mut state, 1440.0, 900.0, 1.0);
        let ids = scene(&state)
            .targets
            .into_iter()
            .map(|t| t.node.id)
            .collect::<Vec<_>>();
        let mut visited = vec![];
        for _ in 0..12 {
            let down = SpatialAction::Move(
                crate::common::focus::SpatialDirection::Down,
            );
            drop(input(&mut state, down));
            let focused = state
                .domains
                .ui
                .state
                .tenfoot_library
                .focus
                .focused()
                .cloned()
                .expect("registered focus");
            assert!(ids.contains(&focused), "focus stays on a scene target");
            visited.push(focused);
        }
        assert!(
            visited
                .iter()
                .any(|key| key.region == format!("browse:{id}")),
            "Down reaches the title grid"
        );
    }

    /// One press leads one row further, past the title and the other command
    /// of the card in between.
    #[tokio::test]
    async fn down_from_play_is_play_on_the_wide_card_below() {
        use crate::common::focus::SpatialDirection;

        let (mut state, id) = fixture().await;
        let movies = (0..12).map(|n| movie(id, n)).collect::<Vec<_>>();
        install_scoped(&mut state, id, movies.clone());
        library_surface::retained_mut(&mut state)
            .preferences
            .libraries
            .insert(id, ViewMode::Wide);
        resize(&mut state, 1440.0, 900.0, 1.0);
        let columns =
            geometry(&state, ViewMode::Wide, content_width(&state)).columns;
        let nodes = scene(&state).targets.into_iter().map(|t| t.node).collect();
        let nav = &mut state.domains.ui.state.tenfoot_library.focus;
        nav.register(format!("browse:{id}"), nodes);
        nav.focus(media_focus(movies[0], "play"));
        for row in 1..4 {
            let down = SpatialAction::Move(SpatialDirection::Down);
            drop(input(&mut state, down));
            assert_eq!(
                state.domains.ui.state.tenfoot_library.focus.focused(),
                Some(&media_focus(movies[row * columns], "play"))
            );
        }
    }

    #[tokio::test]
    async fn back_to_top_replaces_the_retained_grid_anchor_and_focus() {
        let (mut state, id) = fixture().await;
        let surface = SurfaceId::Library(id);
        install_scoped(&mut state, id, (0..64).map(|n| movie(id, n)).collect());
        resize(&mut state, 1280.0, 720.0, 1.0);
        let first = scene(&state)
            .targets
            .into_iter()
            .find(|t| t.item.is_some())
            .unwrap();
        let page =
            library_surface::retained_mut(&mut state).surface_mut(surface);
        page.scroll_y = 1420.0;
        page.anchor = Some(ItemKey("old".into()));
        drop(nav::back_to_top(&mut state));
        let page = &library_surface::retained(&state).surfaces[&surface];
        assert_eq!(page.scroll_y, 0.0);
        assert_eq!(page.focused, first.item);
        assert_eq!(page.anchor, first.item);
        assert!(nav::focused(&state, &first.node.id));
    }

    #[tokio::test]
    async fn browse_dpad_keeps_whole_rows_and_returns_to_the_grid_start() {
        use crate::common::focus::SpatialDirection;

        let (mut state, id) = fixture().await;
        let surface = SurfaceId::Library(id);
        install_scoped(&mut state, id, (0..64).map(|n| movie(id, n)).collect());
        resize(&mut state, 1920.0, 1080.0, 1.25);
        let geometry =
            geometry(&state, ViewMode::Posters, content_width(&state));
        let height =
            grid_window_height(viewport_height(&state), geometry.row_height);
        assert!(height >= 2.0 * geometry.row_height);
        let first = scene(&state)
            .targets
            .into_iter()
            .find(|t| t.item.is_some())
            .unwrap()
            .node
            .id;
        let nodes = scene(&state).targets.into_iter().map(|t| t.node).collect();
        let nav = &mut state.domains.ui.state.tenfoot_library.focus;
        nav.register(format!("browse:{id}"), nodes);
        nav.focus(first);
        let scroll = |state: &State| {
            library_surface::retained(state)
                .surfaces
                .get(&surface)
                .map_or(0.0, |grid| grid.scroll_y)
        };
        for _ in 0..5 {
            drop(input(
                &mut state,
                SpatialAction::Move(SpatialDirection::Down),
            ));
            let y = scroll(&state);
            assert_eq!(y % geometry.row_height, 0.0);
            let focus = state.domains.ui.state.tenfoot_library.focus.focused();
            let focused = scene(&state)
                .targets
                .into_iter()
                .find(|t| Some(&t.node.id) == focus)
                .unwrap();
            let (top, card_height) = focused.scroll.unwrap();
            assert!(top >= y && top + card_height <= y + height);
        }
        assert!(scroll(&state) > 0.0);
        let return_point = (
            state
                .domains
                .ui
                .state
                .tenfoot_library
                .focus
                .focused()
                .cloned(),
            scroll(&state),
        );
        drop(input(
            &mut state,
            SpatialAction::Move(SpatialDirection::Left),
        ));
        assert!(state.domains.ui.state.tenfoot_shell.header_focus.is_some());
        drop(crate::domains::ui::shell_ui::tenfoot::update(
            &mut state,
            ShellMessage::Input(SpatialAction::Move(SpatialDirection::Right)),
        ));
        assert!(state.domains.ui.state.tenfoot_shell.header_focus.is_none());
        assert_eq!(
            (
                state
                    .domains
                    .ui
                    .state
                    .tenfoot_library
                    .focus
                    .focused()
                    .cloned(),
                scroll(&state)
            ),
            return_point,
        );

        for _ in 0..5 {
            drop(input(&mut state, SpatialAction::Move(SpatialDirection::Up)));
        }
        assert_eq!(scroll(&state), 0.0);
    }
}
