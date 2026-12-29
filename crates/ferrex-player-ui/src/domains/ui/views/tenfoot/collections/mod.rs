//! Collection browsing over the feature's retained projection and occurrence
//! actions. Complex edits use the same-app typed Desktop editor handoff.
mod layout;
pub(crate) use layout::{layout_ready, revealed, title_measured};

use super::{
    browse,
    components::{
        self, Poster, action, frame, frame_corner, label,
        navigation::{self as nav, MenuActions, Scene, Subject, Target},
    },
    content_width,
};
use crate::{
    common::{
        focus::{FocusRect, SpatialAction},
        input_focus,
        messages::DomainUpdateResult,
    },
    domains::ui::{
        collection_save::CollectionSaveMessage,
        collections::{
            self, CollectionsMessage as M,
            commands::CollectionWorkspaceCommand as Command,
            model::CollectionViewOrder, retry_items,
        },
        library_ui::LibraryUiMessage,
        menu::{MenuButton, PosterMenuMessage},
        messages::UiMessage,
        shell_ui::{Destination, UiShellMessage},
        tabs::{
            CollectionDetailLoadState, CollectionItemsLoadState,
            CollectionItemsState, CollectionsLoadState,
        },
        types::ViewState,
        views::{
            library_surface::{
                self, ItemKey, LibraryCard, MediaKey, SurfaceGeometry,
                SurfaceId, ViewMode,
                card_text::{self, Treatment},
            },
            tenfoot::EditorTarget,
        },
        widgets::keyboard_action::couch_cover,
    },
    infra::shader_widgets::poster::PosterInstanceKey,
    state::State,
};
use ferrex_core::{
    api::types::collections::{
        CollectionId, CollectionMember,
        CollectionMemberAvailabilityStatus as Availability, CollectionSummary,
    },
    player_prelude::{MediaID, Priority},
};
use ferrex_player_kit::{tone, word};
use iced::{
    Element, Length, Size,
    widget::{Space, column, container, mouse_area, row, scrollable},
};

fn collection_key(id: CollectionId) -> crate::common::focus::SemanticFocusKey {
    nav::key("collections", id.to_string(), "open")
}
fn member_key(
    id: CollectionId,
    member: &CollectionMember,
    action: &str,
) -> crate::common::focus::SemanticFocusKey {
    nav::key(
        format!("collection:{id}"),
        member.item_key.to_string(),
        action,
    )
}
fn occurrence_key(id: CollectionId, member: &CollectionMember) -> ItemKey {
    ItemKey(format!("collection:{id}:{}", member.item_key))
}
pub fn poster_key(
    id: CollectionId,
    member: &CollectionMember,
) -> PosterInstanceKey {
    PosterInstanceKey::standalone(*member.media_id.as_uuid())
        .with_item_identity(Some(occurrence_key(id, member).0))
}
fn member_action(
    id: CollectionId,
    member: &CollectionMember,
    play: bool,
) -> UiMessage {
    M::MemberAction {
        collection_id: id,
        item_key: member.item_key.clone(),
        play,
    }
    .into()
}
fn actionable(member: &CollectionMember) -> bool {
    member.availability.status == Availability::Available
        && !matches!(member.media_id, MediaID::Season(_))
}
/// Members that get a poster menu (and, in roomy Wide, a standalone Play).
fn has_menu(member: &CollectionMember) -> bool {
    actionable(member)
        && matches!(member.media_id, MediaID::Movie(_) | MediaID::Series(_))
}
fn menu(id: CollectionId, member: &CollectionMember) -> Option<MenuActions> {
    if !has_menu(member) {
        return None;
    }
    Some(MenuActions {
        media: member.media_id,
        poster: poster_key(id, member),
        play: Some(member_action(id, member, true)),
        details: member_action(id, member, false),
        save: Some(
            CollectionSaveMessage::OpenFromPoster(
                member.media_id,
                poster_key(id, member),
            )
            .into(),
        ),
    })
}
pub fn geometry(state: &State, mode: ViewMode, width: f32) -> SurfaceGeometry {
    let mut geometry = browse::base_geometry(state, mode, width);
    if layout::constrained(state) {
        let scale = state.domains.ui.state.size_provider.scale;
        geometry.columns = 1;
        geometry.card_width =
            (width - 2.0 * browse::inset(state, width)).max(1.0);
        geometry.card_height = if mode == ViewMode::Posters
            && state.domains.ui.state.poster_menu_open.is_some()
        {
            228.0 * scale
        } else {
            (96.0 * scale)
                .min((components::content_height(state) - 8.0 * scale).max(1.0))
                + if mode == ViewMode::Wide {
                    60.0 * scale
                } else {
                    0.0
                }
        };
        geometry.row_height = geometry.card_height + geometry.gap;
    }
    geometry
}
fn directory_geometry(state: &State, width: f32) -> SurfaceGeometry {
    let scale = state.domains.ui.state.size_provider.scale;
    let mut geometry = browse::base_geometry(state, ViewMode::Wide, width);
    if layout::constrained(state) {
        geometry.columns = 1;
        geometry.card_width =
            (width - 2.0 * browse::inset(state, width)).max(1.0);
        // Stable across header/content focus, so the virtual occurrence does
        // not change rows when its control pane yields the short body.
        geometry.card_height = (290.0 * scale)
            .min((components::content_height(state) - 16.0).max(1.0));
    } else {
        geometry.card_height = 290.0 * scale;
    }
    geometry.row_height = geometry.card_height + geometry.gap;
    geometry
}
fn directory_heading_height(state: &State) -> f32 {
    let sizes = &state.domains.ui.state.size_provider;
    sizes
        .scale(80.0)
        .max(sizes.scale_font(34.0) + sizes.scale(32.0))
}
pub fn directory_content_top(state: &State) -> f32 {
    if layout::constrained(state) {
        return layout::directory_toolbar_height(state);
    }
    let scale = state.domains.ui.state.size_provider.scale;
    directory_heading_height(state)
        + 10.0 * scale
        + if collections::collections_tab(state).is_some_and(|tab| {
            matches!(tab.load_state, CollectionsLoadState::Error(_))
        }) {
            62.0 * scale
        } else {
            0.0
        }
}
fn title_height(state: &State) -> f32 {
    let sizes = &state.domains.ui.state.size_provider;
    sizes
        .scale(72.0)
        .max(sizes.scale_font(34.0) + sizes.scale(20.0))
}
pub fn content_top(state: &State, id: CollectionId) -> f32 {
    if layout::constrained(state) {
        return layout::toolbar_height(state, id);
    }
    let scale = state.domains.ui.state.size_provider.scale;
    let workspace = collections::collections_tab(state)
        .and_then(|tab| tab.workspaces.get(&id));
    title_height(state)
        + 84.0 * scale
        + if workspace.is_some_and(|w| w.error.is_some()) {
            62.0 * scale
        } else {
            0.0
        }
        + if workspace.and_then(|w| w.context_text()).is_some() {
            62.0 * scale
        } else {
            0.0
        }
}
fn has_more_action(items: &CollectionItemsState) -> bool {
    items.has_more()
        && !items.load_state.is_loading()
        && !matches!(items.load_state, CollectionItemsLoadState::Error(_))
}
pub fn viewport_height(state: &State, surface: SurfaceId) -> f32 {
    let scale = state.domains.ui.state.size_provider.scale;
    let (top, bottom) = match surface {
        SurfaceId::Collections => (directory_content_top(state), 0.0),
        SurfaceId::Collection(id) => {
            let items = collections::collections_tab(state)
                .and_then(|tab| tab.item_states.get(&id));
            let bottom = items.map_or(0.0, |items| {
                if layout::constrained(state) {
                    return 0.0;
                }
                if matches!(
                    items.load_state,
                    CollectionItemsLoadState::Error(_)
                        | CollectionItemsLoadState::LoadingMore
                ) {
                    62.0 * scale
                } else if has_more_action(items) {
                    74.0 * scale
                } else {
                    0.0
                }
            });
            (content_top(state, id), bottom)
        }
        _ => (0.0, 0.0),
    };
    (components::content_height(state) - top - bottom).max(1.0)
}
fn directory_card<'a>(
    state: &'a State,
    summary: &CollectionSummary,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let key = collection_key(summary.identity.id);
    let message: UiMessage =
        UiShellMessage::ViewCollection(summary.identity.id).into();
    let presentation =
        crate::domains::ui::views::collections::collection_summary_row(summary);
    let compact = layout::constrained(state);
    let art_height = if compact {
        (72.0 * scale).min((geometry.card_height - 16.0 * scale).max(1.0))
    } else {
        192.0 * scale
    };
    // Mount only in the existing virtualized card cohort. Channel/collection
    // identity uses its authorized presentation revision/crop, independently
    // of the programme images used by member cards below.
    let cover = Size::new(art_height * 2.0 / 3.0, art_height);
    let image = crate::domains::ui::artwork::collection_cover(
        state,
        summary,
        summary.artwork.poster_iid,
        cover.width,
        cover.height,
    );
    let corner = frame_corner(cover, scale);
    let image = couch_cover(
        frame(image, nav::focused(state, &key), corner, scale),
        message.clone(),
        scale,
        nav::widget_id(&key),
        corner,
    );
    let copy = if compact {
        // The card remains the existing Open action. Full title reading is in
        // its detail; description and duplicate CTA do not displace identity.
        column![
            container(
                label(summary.title.clone(), 28.0 * scale)
                    .line_height(1.2)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                    .width(Length::Fill)
            )
            .height(
                (56.0 * 1.2 * scale)
                    .min((geometry.card_height - 16.0 * scale).max(1.0))
            )
            .clip(true)
        ]
        .width(Length::Fill)
    } else {
        // Both end with a whole line, and dots say that there is more.
        let two_lines = |words: String, size: f32, color, treatment| {
            let cache = Some(card_text::cache(state));
            card_text::styled(cache, words, size * scale, 2, color, treatment)
        };
        let description = summary.description.clone().unwrap_or_default();
        column![
            container(two_lines(
                summary.title.clone(),
                28.0,
                word::text(),
                Treatment::Label,
            ))
            .height(74.0 * scale),
            label(presentation.item_count, 22.0 * scale).color(word::soft()),
            container(two_lines(
                description,
                22.0,
                word::soft(),
                Treatment::Synopsis,
            ))
            .height(76.0 * scale),
            action(
                "Open collection",
                format!("collection-open-button-{}", summary.identity.id),
                message.clone(),
                false,
                false,
                scale
            ),
        ]
        .spacing(8.0 * scale)
        .width(Length::Fill)
    };
    let body: Element<'a, UiMessage> = container(
        row![image, copy]
            .spacing(18.0 * scale)
            .align_y(iced::Alignment::Center),
    )
    .padding(if compact { 4.0 * scale } else { 16.0 * scale })
    .width((geometry.card_width - 8.0 * scale).max(1.0))
    .height((geometry.card_height - 8.0 * scale).max(1.0))
    .style(|_| container::Style {
        background: Some(tone::canvas().into()),
        ..Default::default()
    })
    .into();
    container(mouse_area(body).on_press(message))
        .padding(4.0 * scale)
        .into()
}
pub fn view(state: &State) -> Element<'_, UiMessage> {
    super::components::input_scope::content(
        state,
        layout::observe(state, directory(state)),
    )
}

fn directory(state: &State) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let tab = collections::collections_tab(state);
    let summaries = tab.map(|t| t.summaries.as_slice()).unwrap_or(&[]);
    let builder_key = nav::key("collections-controls", "builder", "activate");
    let (title, entry) =
        state.domains.ui.state.search_sessions.builder_entry(state);
    let builder = components::leading_action(
        title,
        nav::widget_id(&builder_key),
        UiMessage::SearchSession(entry),
        nav::focused(state, &builder_key),
        scale,
    );
    let refresh_key = nav::key("collections-controls", "refresh", "activate");
    let compact = layout::constrained(state);
    let refresh = action(
        "Refresh",
        nav::widget_id(&refresh_key),
        M::Refresh.into(),
        false,
        nav::focused(state, &refresh_key),
        scale,
    );
    let heading = if compact {
        row![Space::new().width(Length::Fill), builder, refresh]
    } else {
        row![
            label("Collections", 34.0 * scale),
            Space::new().width(Length::Fill),
            builder,
            refresh
        ]
    }
    .spacing(12.0 * scale)
    .align_y(iced::Alignment::Center);
    let mut content = column![
        container(heading)
            .padding([
                if compact { 4.0 * scale } else { 16.0 * scale },
                browse::inset(state, content_width(state))
            ])
            .height(if compact {
                64.0 * scale
            } else {
                directory_heading_height(state)
            })
    ]
    .spacing(10.0 * scale);
    if let Some(CollectionsLoadState::Error(error)) = tab.map(|t| &t.load_state)
    {
        content = content.push(
            container(label(error.clone(), 24.0 * scale))
                .height(52.0 * scale)
                .clip(true),
        );
    }
    let body: Element<'_, UiMessage> = if summaries.is_empty() {
        let loading = tab.is_none_or(|t| {
            matches!(
                t.load_state,
                CollectionsLoadState::Loading | CollectionsLoadState::NotLoaded
            )
        });
        let failed = tab.is_some_and(|t| {
            matches!(t.load_state, CollectionsLoadState::Error(_))
        });
        container(
            column![
                label(
                    if loading {
                        "Loading collections…"
                    } else if failed {
                        "Collections could not be loaded."
                    } else {
                        "No collections yet"
                    },
                    30.0 * scale
                ),
                action(
                    "Browse titles",
                    nav::widget_id(&nav::key(
                        "collections-empty",
                        "browse",
                        "activate"
                    )),
                    UiShellMessage::SelectDestination(Destination::BrowseAll)
                        .into(),
                    false,
                    false,
                    scale
                ),
                action(
                    "Retry",
                    nav::widget_id(&nav::key(
                        "collections-empty",
                        "retry",
                        "activate"
                    )),
                    M::Retry.into(),
                    false,
                    false,
                    scale
                )
            ]
            .spacing(20.0 * scale),
        )
        .padding(32.0 * scale)
        .into()
    } else {
        iced::widget::responsive(move |bounds| {
            let mut retained = library_surface::retained(state)
                .surfaces
                .get(&SurfaceId::Collections)
                .cloned()
                .unwrap_or_default();
            retained.viewport_height = bounds.height.max(1.0);
            library_surface::view::surface_indexed_inset(
                summaries.len(),
                &retained,
                directory_geometry(state, bounds.width),
                browse::inset(state, bounds.width),
                |index, geometry| {
                    directory_card(state, &summaries[index], geometry)
                },
                |viewport| {
                    LibraryUiMessage::SurfaceScrolled(
                        SurfaceId::Collections,
                        viewport,
                    )
                    .into()
                },
            )
        })
        .into()
    };
    if compact {
        if summaries.is_empty() {
            return scrollable(content.push(body))
                .id(layout::DIRECTORY_TOOLBAR)
                .height(Length::Fill)
                .width(Length::Fill)
                .into();
        }
        let height = layout::directory_toolbar_height(state);
        return column![
            container(
                scrollable(content)
                    .id(layout::DIRECTORY_TOOLBAR)
                    .height(Length::Fill)
            )
            .height(height)
            .clip(true),
            body
        ]
        .height(Length::Fill)
        .width(Length::Fill)
        .into();
    }
    content
        .push(body)
        .height(Length::Fill)
        .width(Length::Fill)
        .into()
}
fn toolbar_actions(
    state: &State,
    id: CollectionId,
) -> Vec<(
    crate::common::focus::SemanticFocusKey,
    String,
    UiMessage,
    bool,
)> {
    let tab = collections::collections_tab(state);
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let order = tab
        .and_then(|t| t.workspaces.get(&id))
        .map_or(CollectionViewOrder::Saved, |w| w.view.order);
    let mut actions = vec![
        (
            nav::key("collection-controls", id.to_string(), "back"),
            "Back".into(),
            UiShellMessage::NavigateBack.into(),
            false,
        ),
        (
            nav::key("collection-controls", id.to_string(), "connections"),
            "Connections".into(),
            crate::domains::ui::connections::Message::FromCollection(
                state.domains.ui.state.navigation.caller(),
                id.0,
            )
            .into(),
            false,
        ),
        (
            nav::key("collection-controls", id.to_string(), "posters"),
            "Posters".into(),
            M::ChangeViewMode {
                collection_id: id,
                mode: ViewMode::Posters,
            }
            .into(),
            mode == ViewMode::Posters,
        ),
        (
            nav::key("collection-controls", id.to_string(), "wide"),
            "Wide".into(),
            M::ChangeViewMode {
                collection_id: id,
                mode: ViewMode::Wide,
            }
            .into(),
            mode == ViewMode::Wide,
        ),
    ];
    if let Some(retry) = browse::summary_retry(state) {
        actions.push((
            nav::key("collection-controls", id.to_string(), "retry-title-info"),
            "Retry title info".into(),
            retry,
            false,
        ));
    }
    for (value, title) in [
        (CollectionViewOrder::Saved, "Saved order"),
        (CollectionViewOrder::TitleAscending, "Title A–Z"),
        (CollectionViewOrder::TitleDescending, "Title Z–A"),
    ] {
        actions.push((
            nav::key("collection-controls", id.to_string(), title),
            title.into(),
            M::Workspace {
                collection_id: id,
                command: Command::Order(value),
            }
            .into(),
            order == value,
        ));
    }
    if let Some(summary) = tab.and_then(|t| t.summary(id))
        && crate::domains::ui::artwork::can_edit_collection(state, summary)
        && !tab
            .and_then(|t| t.workspaces.get(&id))
            .is_some_and(|ws| ws.is_editing())
    {
        actions.push((
            nav::key("collection-controls", id.to_string(), "visibility"),
            "Visibility".into(),
            crate::domains::ui::sharing::Message::Open(
                ferrex_player_api::sharing::SharingTarget::Collection(id.0),
                summary.title.clone(),
            )
            .into(),
            false,
        ));
    }
    if tab
        .and_then(|t| t.summary(id))
        .is_some_and(|summary| collections::can_edit_collection(state, summary))
    {
        actions.push((
            nav::key("collection-controls", id.to_string(), "edit"),
            "Edit in Desktop mode".into(),
            UiShellMessage::OpenDesktopEditor(EditorTarget::Collection(id))
                .into(),
            false,
        ));
    }
    actions
}
fn member_card<'a>(
    state: &'a State,
    id: CollectionId,
    member: &CollectionMember,
    mut geometry: SurfaceGeometry,
    mode: ViewMode,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    geometry.card_width = (geometry.card_width - 8.0 * scale).max(1.0);
    geometry.card_height = (geometry.card_height - 8.0 * scale).max(1.0);
    let primary_key = member_key(id, member, "details");
    let menu_key = member_key(id, member, "menu");
    let focused = state
        .domains
        .ui
        .state
        .tenfoot_library
        .focus
        .focused()
        .is_some_and(|key| {
            key.region == primary_key.region && key.entity == primary_key.entity
        })
        && state.domains.ui.state.tenfoot_shell.header_focus.is_none();
    let resolved = library_surface::card_summaries::lookup(
        state,
        member.media_id,
        collections::member_media::expected_library(state, id),
    );
    let qualified =
        resolved.and_then(|record| record.library_id.zip(record.summary));
    let media = qualified.as_ref().map(|(library, _)| MediaKey {
        library_id: *library,
        media_id: member.media_id,
    });
    let iid = qualified.as_ref().and_then(|(_, s)| s.poster_iid);
    let backdrop = qualified.as_ref().and_then(|(_, s)| s.backdrop_iid);
    let details = member_action(id, member, false);
    let play = member_action(id, member, true);
    let key = poster_key(id, member);
    let make_poster = |width, height| {
        components::poster_with_play_and_art_focus(
            state,
            Poster {
                media: member.media_id,
                iid,
                title: member.title.clone(),
                metadata: member.subtitle.clone().unwrap_or_default(),
                progress: None,
                key: key.clone(),
                width,
                height,
                skip_request: false,
                primary: if actionable(member) {
                    details.clone()
                } else {
                    UiMessage::NoOp
                },
                play: if !actionable(member) {
                    UiMessage::NoOp
                } else if matches!(
                    member.media_id,
                    MediaID::Movie(_) | MediaID::Series(_)
                ) {
                    play.clone()
                } else {
                    details.clone()
                },
                selected_menu: Some(
                    state.domains.ui.state.tenfoot_library.selected_menu,
                ),
                context_menu: menu(id, member).is_some(),
                native_caption: mode == ViewMode::Posters
                    && !layout::constrained(state),
            },
            menu(id, member).is_some(),
            (actionable(member)
                && (mode == ViewMode::Posters || layout::constrained(state)))
            .then(|| (nav::widget_id(&primary_key), focused)),
        )
    };
    if layout::constrained(state) && actionable(member) {
        if mode == ViewMode::Posters
            && state.domains.ui.state.poster_menu_open.as_ref() == Some(&key)
        {
            return container(make_poster(152.0 * scale, 228.0 * scale))
                .center_x(geometry.card_width)
                .height(geometry.card_height)
                .into();
        }
        let primary_height = (96.0 * scale)
            .min((components::content_height(state) - 8.0 * scale).max(1.0));
        let inner_height = (primary_height - 16.0 * scale).max(1.0);
        let art_height =
            (72.0 * scale).min((inner_height - 8.0 * scale).max(1.0));
        let primary = container(
            row![
                make_poster(art_height * 2.0 / 3.0, art_height),
                container(
                    label(member.title.clone(), 22.0 * scale)
                        .line_height(1.2)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                        .width(Length::Fill)
                )
                .height(52.8 * scale)
                .clip(true)
                .width(Length::Fill)
            ]
            .spacing(12.0 * scale)
            .align_y(iced::Alignment::Center),
        )
        .padding(4.0 * scale)
        .height(inner_height)
        .width(Length::Fill);
        let primary = mouse_area(primary).on_press(details.clone());
        if mode == ViewMode::Posters {
            return container(primary)
                .padding([4.0 * scale, 0.0])
                .height(geometry.card_height)
                .into();
        }
        let secondary: Element<'a, UiMessage> = menu(id, member).map_or_else(
            || Space::new().height(56.0 * scale).into(),
            |menu| {
                container(action(
                    "Title actions",
                    nav::widget_id(&menu_key),
                    UiMessage::PosterMenu(PosterMenuMessage::Open(menu.poster)),
                    false,
                    nav::focused(state, &menu_key),
                    scale,
                ))
                .padding([4.0 * scale, 0.0])
                .height(56.0 * scale)
                .into()
            },
        );
        return column![
            container(primary).padding([4.0 * scale, 0.0]),
            secondary
        ]
        .spacing(4.0 * scale)
        .width(geometry.card_width)
        .height(geometry.card_height)
        .into();
    }
    let actions: Element<'a, UiMessage> = if let Some(menu) = menu(id, member) {
        row![
            action(
                "Play",
                nav::widget_id(&member_key(id, member, "play")),
                play.clone(),
                false,
                nav::focused(state, &member_key(id, member, "play")),
                scale
            ),
            action(
                "Title actions",
                nav::widget_id(&menu_key),
                UiMessage::PosterMenu(PosterMenuMessage::Open(menu.poster)),
                false,
                nav::focused(state, &menu_key),
                scale
            )
        ]
        .spacing(6.0 * scale)
        .into()
    } else if actionable(member) {
        action(
            "Details",
            nav::widget_id(&primary_key),
            details.clone(),
            false,
            nav::focused(state, &primary_key),
            scale,
        )
    } else {
        label(
            if member.availability.status == Availability::Pending {
                "Checking availability…"
            } else {
                "Media unavailable"
            },
            22.0 * scale,
        )
        .color(word::soft())
        .into()
    };
    let body = if mode == ViewMode::Wide {
        let card = LibraryCard {
            key: occurrence_key(id, member),
            media: media.filter(|_| actionable(member)),
            title: member.title.clone(),
            metadata: member.subtitle.clone().unwrap_or_default(),
            synopsis: None,
            backdrop,
        };
        let wide = library_surface::view::wide_card_with_poster_priority(
            state,
            card,
            geometry,
            iid,
            Priority::Visible,
            actions,
            None,
        );
        let wide: Element<'a, UiMessage> = if actionable(member) {
            mouse_area(wide).on_press(details.clone()).into()
        } else {
            wide
        };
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
        // X/Menu reveals the existing native poster backface in place.
        container(make_poster(geometry.card_width, geometry.card_width * 1.5))
            .height(geometry.card_height + 8.0 * scale)
            .into()
    };
    if !actionable(member) {
        container(body).padding(4.0 * scale).into()
    } else if mode == ViewMode::Posters {
        body
    } else {
        let art_height =
            (geometry.card_width * 0.41).clamp(130.0 * scale, 220.0 * scale);
        components::artwork_action_overlay(
            body,
            Size::new(geometry.card_width, art_height),
            library_surface::view::corner(state),
            details,
            nav::widget_id(&primary_key),
            focused,
            scale,
        )
    }
}
pub fn detail(state: &State, id: CollectionId) -> Element<'_, UiMessage> {
    super::components::input_scope::content_with_keyboard(
        state,
        layout::observe(state, detail_content(state, id)),
        layout::reading(state, id).is_none(),
    )
}

fn detail_content(state: &State, id: CollectionId) -> Element<'_, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let tab = collections::collections_tab(state);
    let definition =
        tab.and_then(|t| t.detail_states.get(&id))
            .and_then(|state| {
                if let CollectionDetailLoadState::Loaded(detail) = state {
                    Some(detail)
                } else {
                    None
                }
            });
    let Some(definition) = definition else {
        let error =
            tab.and_then(|t| t.detail_states.get(&id))
                .and_then(|state| {
                    if let CollectionDetailLoadState::Error(error) = state {
                        Some(error)
                    } else {
                        None
                    }
                });
        let content = container(
            column![
                label(
                    error
                        .cloned()
                        .unwrap_or_else(|| "Loading collection…".into()),
                    28.0 * scale
                ),
                action(
                    "Retry",
                    nav::widget_id(&nav::key(
                        "collection-controls",
                        id.to_string(),
                        "retry"
                    )),
                    UiShellMessage::RetryCollectionDefinition(id).into(),
                    false,
                    false,
                    scale
                ),
                action(
                    "Back",
                    nav::widget_id(&nav::key(
                        "collection-controls",
                        id.to_string(),
                        "back"
                    )),
                    UiShellMessage::NavigateBack.into(),
                    false,
                    false,
                    scale
                )
            ]
            .spacing(20.0 * scale),
        )
        .padding(32.0 * scale);
        return if layout::constrained(state) {
            scrollable(content)
                .id(layout::DETAIL_TOOLBAR)
                .height(Length::Fill)
                .width(Length::Fill)
                .into()
        } else {
            content.into()
        };
    };
    let controls = row(toolbar_actions(state, id).into_iter().map(
        |(key, title, message, selected)| {
            let width = layout::action_width(&title, scale);
            container(action(
                title,
                nav::widget_id(&key),
                message,
                selected,
                nav::focused(state, &key),
                scale,
            ))
            // Reveal the same native control with room for its painted focus
            // frame, including at the strip's first/last scroll positions.
            .id(input_focus::reveal_id(&key))
            .padding(layout::ACTION_PADDING * scale)
            .width(width)
            .into()
        },
    ))
    .spacing(8.0 * scale);
    let compact = layout::constrained(state);
    let title: Element<'_, UiMessage> = if compact {
        layout::title(state, id, definition.summary.title.clone())
    } else {
        container(label(
            definition.summary.title.clone(),
            state.domains.ui.state.size_provider.scale_font(34.0),
        ))
        .padding([10.0 * scale, browse::inset(state, content_width(state))])
        .height(title_height(state))
        .clip(true)
        .into()
    };
    let mut heading = column![title].spacing(10.0 * scale);
    if compact {
        heading = heading.push(container(label(
            crate::domains::ui::views::collections::collection_summary_row(&definition.summary).item_count,
            22.0 * scale).color(word::soft()))
            .padding([0.0,browse::inset(state,content_width(state))]));
    }
    heading = heading.push(
        scrollable(controls)
            .id(layout::ACTIONS)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::default()
                    .width(4.0 * scale)
                    .scroller_width(4.0 * scale),
            ))
            .height(64.0 * scale),
    );
    let workspace = tab.and_then(|t| t.workspaces.get(&id));
    if let Some(error) = workspace.and_then(|w| w.error.as_ref()) {
        heading = heading.push(
            container(label(error.clone(), 22.0 * scale))
                .height(52.0 * scale)
                .clip(true),
        );
    }
    if let Some(context) = workspace.and_then(|w| w.context_text()) {
        heading = heading.push(
            container(label(context, 22.0 * scale).color(word::soft()))
                .height(52.0 * scale)
                .clip(true),
        );
    }
    if compact {
        heading = heading.push(page_controls(
            state,
            id,
            tab.and_then(|t| t.item_states.get(&id)),
        ));
    }
    let toolbar_height = layout::toolbar_height(state, id);
    let toolbar: Element<'_, UiMessage> = if compact {
        container(
            scrollable(heading)
                .id(layout::DETAIL_TOOLBAR)
                .height(Length::Fill)
                .width(Length::Fill),
        )
        .height(toolbar_height)
        .clip(true)
        .into()
    } else {
        heading.into()
    };
    if compact && toolbar_height > 0.0 {
        return container(toolbar)
            .height(Length::Fill)
            .width(Length::Fill)
            .into();
    }
    let mut body =
        column![toolbar].spacing(if compact { 0.0 } else { 10.0 * scale });
    let input = workspace.and_then(|w| w.library_input());
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let grid: Element<'_, UiMessage> =
        if let Some(input) = input.filter(|input| !input.rows.is_empty()) {
            iced::widget::responsive(move |bounds| {
                let mut retained = library_surface::retained(state)
                    .surfaces
                    .get(&SurfaceId::Collection(id))
                    .cloned()
                    .unwrap_or_default();
                retained.viewport_height = bounds.height.max(1.0);
                library_surface::view::surface_indexed_inset(
                    input.rows.len(),
                    &retained,
                    geometry(state, mode, bounds.width),
                    browse::inset(state, bounds.width),
                    |index, geometry| {
                        member_card(
                            state,
                            id,
                            input
                                .rows
                                .get(index)
                                .expect("current collection projection"),
                            geometry,
                            mode,
                        )
                    },
                    move |viewport| M::MemberMediaScrolled(id, viewport).into(),
                )
            })
            .into()
        } else {
            let loading =
                tab.and_then(|t| t.item_states.get(&id))
                    .is_none_or(|items| {
                        matches!(
                            items.load_state,
                            CollectionItemsLoadState::NotLoaded
                                | CollectionItemsLoadState::Loading
                        )
                    });
            let failed =
                tab.and_then(|t| t.item_states.get(&id))
                    .is_some_and(|items| {
                        matches!(
                            items.load_state,
                            CollectionItemsLoadState::Error(_)
                        )
                    });
            container(label(
                if loading {
                    "Loading titles…"
                } else if failed {
                    "Titles could not be loaded."
                } else {
                    "No available titles match this view."
                },
                28.0 * scale,
            ))
            .padding(32.0 * scale)
            .height(Length::Fill)
            .into()
        };
    body = body.push(grid);
    if !compact {
        body = body.push(page_controls(
            state,
            id,
            tab.and_then(|t| t.item_states.get(&id)),
        ));
    }
    body.width(Length::Fill).height(Length::Fill).into()
}
fn page_controls<'a>(
    state: &'a State,
    id: CollectionId,
    items: Option<&'a CollectionItemsState>,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let mut body = column![].spacing(10.0 * scale);
    if let Some(items) = items {
        if let CollectionItemsLoadState::Error(error) = &items.load_state {
            let key = nav::key("collection-pages", id.to_string(), "retry");
            let retry = action(
                "Retry items",
                nav::widget_id(&key),
                retry_items(id, items),
                false,
                nav::focused(state, &key),
                scale,
            );
            let error: Element<'_, UiMessage> = if layout::constrained(state) {
                column![
                    label(error.clone(), 22.0 * scale).width(Length::Fill),
                    retry
                ]
                .spacing(8.0 * scale)
                .width(Length::Fill)
                .into()
            } else {
                row![label(error.clone(), 22.0 * scale), retry]
                    .spacing(16.0 * scale)
                    .height(52.0 * scale)
                    .into()
            };
            body = body.push(error);
        }
        if has_more_action(items) {
            let key = nav::key("collection-pages", id.to_string(), "more");
            body = body.push(
                container(action(
                    "Load more titles",
                    nav::widget_id(&key),
                    M::LoadMoreItems(id).into(),
                    false,
                    nav::focused(state, &key),
                    scale,
                ))
                .height(64.0 * scale),
            );
        }
        if matches!(items.load_state, CollectionItemsLoadState::LoadingMore) {
            body = body.push(
                container(label("Loading more titles…", 22.0 * scale))
                    .height(52.0 * scale),
            );
        }
    }
    body.width(Length::Fill).into()
}

pub fn scene(state: &State) -> Scene {
    let scale = state.domains.ui.state.size_provider.scale;
    let tab = collections::collections_tab(state);
    if let ViewState::CollectionDetail { collection_id: id } =
        state.domains.ui.state.view
    {
        if !tab
            .and_then(|t| t.detail_states.get(&id))
            .is_some_and(|detail| {
                matches!(detail, CollectionDetailLoadState::Loaded(_))
            })
        {
            return Scene {
                id: format!("collection:{id}:loading"),
                targets: vec![
                    Target::new(
                        nav::key(
                            "collection-controls",
                            id.to_string(),
                            "retry",
                        ),
                        FocusRect::new(
                            0.0,
                            64.0 * scale,
                            180.0 * scale,
                            56.0 * scale,
                        ),
                        UiShellMessage::RetryCollectionDefinition(id).into(),
                    ),
                    Target::new(
                        nav::key("collection-controls", id.to_string(), "back"),
                        FocusRect::new(
                            0.0,
                            136.0 * scale,
                            180.0 * scale,
                            56.0 * scale,
                        ),
                        UiShellMessage::NavigateBack.into(),
                    ),
                ],
                surface: None,
                modal_close: None,
            };
        }
        let mut targets = layout::title_targets(state, id);
        let mut x = 0.0;
        for (key, title, message, _) in toolbar_actions(state, id) {
            let width = layout::action_width(&title, scale);
            let mut target = Target::new(
                key,
                FocusRect::new(
                    x,
                    if layout::constrained(state) {
                        0.0
                    } else {
                        title_height(state) + 10.0 * scale
                    },
                    width,
                    56.0 * scale,
                ),
                message,
            );
            if layout::constrained(state) {
                target.parent =
                    Some(layout::parent(state, id, &target.node.id.action));
            }
            targets.push(target);
            x += width + 8.0 * scale;
        }
        let mode = library_surface::retained(state)
            .preferences
            .mode(SurfaceId::Collection(id));
        let geometry = geometry(state, mode, content_width(state));
        if let Some(input) = tab
            .and_then(|t| t.workspaces.get(&id))
            .and_then(|w| w.library_input())
        {
            for (index, member) in input.rows.iter().enumerate() {
                if !actionable(member) {
                    continue;
                }
                let x = (index % geometry.columns) as f32
                    * (geometry.card_width + geometry.gap);
                let top =
                    (index / geometry.columns) as f32 * geometry.row_height;
                let mut target = Target::new(
                    member_key(id, member, "details"),
                    FocusRect::new(
                        x,
                        if layout::constrained(state) {
                            74.0 * scale
                        } else {
                            content_top(state, id)
                        } + 8.0
                            + top,
                        geometry.card_width,
                        if mode == ViewMode::Posters {
                            geometry.card_height
                        } else {
                            (geometry.card_height - 64.0 * scale).max(1.0)
                        },
                    ),
                    member_action(id, member, false),
                );
                target.subject =
                    Some(Subject::Member(id, member.item_key.clone()));
                target.item = Some(occurrence_key(id, member));
                target.menu = menu(id, member);
                target.scroll = Some((top, geometry.card_height));
                target.horizontal_ends = Some((
                    index % geometry.columns == 0,
                    index % geometry.columns + 1 == geometry.columns
                        || index + 1 == input.rows.len(),
                ));
                targets.push(target.clone());
                if target.menu.is_some() && mode == ViewMode::Wide {
                    target.node.id = member_key(id, member, "menu");
                    target.parent = Some(member_key(id, member, "details"));
                    target.node.rect = FocusRect::new(
                        x,
                        if layout::constrained(state) {
                            74.0 * scale
                        } else {
                            content_top(state, id)
                        } + 8.0
                            + top
                            + geometry.card_height
                            - 56.0 * scale,
                        geometry.card_width,
                        48.0 * scale,
                    );
                    target.action = UiMessage::PosterMenu(
                        PosterMenuMessage::Open(poster_key(id, member)),
                    );
                    targets.push(target.clone());
                    if mode == ViewMode::Wide && !layout::constrained(state) {
                        targets.last_mut().unwrap().horizontal_ends = Some((
                            false,
                            index % geometry.columns + 1 == geometry.columns
                                || index + 1 == input.rows.len(),
                        ));
                        target.node.id = member_key(id, member, "play");
                        target.node.rect.width = 120.0 * scale;
                        target.action = member_action(id, member, true);
                        target.horizontal_ends =
                            Some((index % geometry.columns == 0, false));
                        targets.push(target);
                    }
                }
            }
            if tab
                .and_then(|t| t.item_states.get(&id))
                .is_some_and(|items| has_more_action(items))
            {
                targets.push(Target::new(
                    nav::key("collection-pages", id.to_string(), "more"),
                    FocusRect::new(
                        0.0,
                        if layout::constrained(state) {
                            74.0 * scale
                        } else {
                            content_top(state, id)
                        } + 8.0
                            + input.rows.len().div_ceil(geometry.columns)
                                as f32
                                * geometry.row_height,
                        300.0 * scale,
                        56.0 * scale,
                    ),
                    M::LoadMoreItems(id).into(),
                ));
            }
        }
        if tab
            .and_then(|t| t.item_states.get(&id))
            .is_some_and(|items| {
                matches!(items.load_state, CollectionItemsLoadState::Error(_))
            })
        {
            let count = tab
                .and_then(|t| t.workspaces.get(&id))
                .and_then(|w| w.library_input())
                .map_or(0, |input| input.rows.len());
            targets.push(Target::new(
                nav::key("collection-pages", id.to_string(), "retry"),
                FocusRect::new(
                    0.0,
                    if layout::constrained(state) {
                        74.0 * scale
                    } else {
                        content_top(state, id)
                    } + 8.0
                        + count.div_ceil(geometry.columns) as f32
                            * geometry.row_height,
                    260.0 * scale,
                    56.0 * scale,
                ),
                retry_items(
                    id,
                    tab.and_then(|tab| tab.item_states.get(&id))
                        .expect("current item error"),
                ),
            ));
        }
        return Scene {
            id: format!("collection:{id}"),
            targets,
            surface: Some(SurfaceId::Collection(id)),
            modal_close: None,
        };
    }
    let (_, builder) =
        state.domains.ui.state.search_sessions.builder_entry(state);
    let mut targets = vec![
        Target::new(
            nav::key("collections-controls", "builder", "activate"),
            FocusRect::new(0.0, 0.0, 272.0 * scale, 56.0 * scale),
            UiMessage::SearchSession(builder),
        ),
        Target::new(
            nav::key("collections-controls", "refresh", "activate"),
            FocusRect::new(284.0 * scale, 0.0, 160.0 * scale, 56.0 * scale),
            M::Refresh.into(),
        ),
    ];
    let geometry = directory_geometry(state, content_width(state));
    if tab.is_none_or(|tab| tab.summaries.is_empty()) {
        targets.push(Target::new(
            nav::key("collections-empty", "browse", "activate"),
            FocusRect::new(0.0, 128.0 * scale, 280.0 * scale, 56.0 * scale),
            UiShellMessage::SelectDestination(Destination::BrowseAll).into(),
        ));
        targets.push(Target::new(
            nav::key("collections-empty", "retry", "activate"),
            FocusRect::new(0.0, 200.0 * scale, 160.0 * scale, 56.0 * scale),
            M::Retry.into(),
        ));
    }
    if let Some(tab) = tab {
        for (index, summary) in tab.summaries.iter().enumerate() {
            let top = (index / geometry.columns) as f32 * geometry.row_height;
            let mut target = Target::new(
                collection_key(summary.identity.id),
                FocusRect::new(
                    (index % geometry.columns) as f32
                        * (geometry.card_width + geometry.gap),
                    (if layout::constrained(state) {
                        74.0 * scale
                    } else {
                        directory_content_top(state)
                    }) + 8.0
                        + top,
                    geometry.card_width,
                    geometry.card_height,
                ),
                UiShellMessage::ViewCollection(summary.identity.id).into(),
            );
            target.subject = Some(Subject::Collection(summary.identity.id));
            target.item =
                Some(ItemKey(format!("collection:{}", summary.identity.id)));
            target.scroll = Some((top, geometry.card_height));
            target.horizontal_ends = Some((
                index % geometry.columns == 0,
                index % geometry.columns + 1 == geometry.columns
                    || index + 1 == tab.summaries.len(),
            ));
            targets.push(target);
        }
    }
    Scene {
        id: "collections".into(),
        targets,
        surface: Some(SurfaceId::Collections),
        modal_close: None,
    }
}
/// `scene(state).targets.len()` without building any target, key or message.
/// Mirrors every branch of `scene` above and shares its member predicates, so
/// the layout observer can key on the focus graph size cheaply.
fn scene_target_count(state: &State) -> usize {
    let tab = collections::collections_tab(state);
    if let ViewState::CollectionDetail { collection_id: id } =
        state.domains.ui.state.view
    {
        if !tab
            .and_then(|t| t.detail_states.get(&id))
            .is_some_and(|detail| {
                matches!(detail, CollectionDetailLoadState::Loaded(_))
            })
        {
            // Retry and Back.
            return 2;
        }
        let constrained = layout::constrained(state);
        // `layout::title_targets`: one reading page each when constrained.
        let mut count = if constrained {
            layout::pages(state, id)
        } else {
            0
        } + toolbar_actions(state, id).len();
        let mode = library_surface::retained(state)
            .preferences
            .mode(SurfaceId::Collection(id));
        if let Some(input) = tab
            .and_then(|t| t.workspaces.get(&id))
            .and_then(|w| w.library_input())
        {
            let play = usize::from(mode == ViewMode::Wide && !constrained);
            for member in input.rows.iter().filter(|m| actionable(m)) {
                count += 1 + if has_menu(member) && mode == ViewMode::Wide {
                    1 + play
                } else {
                    0
                };
            }
            if tab
                .and_then(|t| t.item_states.get(&id))
                .is_some_and(|items| has_more_action(items))
            {
                count += 1;
            }
        }
        if tab
            .and_then(|t| t.item_states.get(&id))
            .is_some_and(|items| {
                matches!(items.load_state, CollectionItemsLoadState::Error(_))
            })
        {
            count += 1;
        }
        return count;
    }
    let summaries = tab.map_or(0, |tab| tab.summaries.len());
    // The builder and Refresh stay available with or without saved lists.
    2 + if summaries == 0 { 2 } else { 0 } + summaries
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
        .message(state, button)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::{
        api::types::collections::CollectionMemberKey,
        player_prelude::{EpisodeID, MovieID},
    };
    use uuid::Uuid;

    async fn page_output(
        task: iced::Task<crate::common::messages::DomainMessage>,
    ) -> M {
        use crate::common::messages::DomainMessage;
        use futures::StreamExt;
        let mut outputs = iced_runtime::task::into_stream(task)
            .expect("collection read task");
        while let Some(action) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            outputs.next(),
        )
        .await
        .expect("bounded fixture read")
        {
            if let iced_runtime::Action::Output(DomainMessage::Ui(
                UiMessage::Collections(message),
            )) = action
            {
                return message;
            }
        }
        panic!("collection read produced no reducer output");
    }

    fn page_result(
        message: &M,
    ) -> (bool, &Result<collections::CollectionItemsPayload, String>) {
        match message {
            M::RequestCompleted { completion, .. } => page_result(completion),
            M::ItemsLoaded { append, result, .. } => (*append, result),
            _ => panic!("expected a fenced collection page completion"),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn appended_page_retry_preserves_prefix_cursor_and_origin_then_recovers_first_page()
     {
        use ferrex_core::api::types::collections::{
            DEFAULT_COLLECTION_PAGE_LIMIT, GetCollectionDetailRequest,
            ListCollectionsRequest, MAX_COLLECTION_PAGE_LIMIT,
        };
        use ferrex_player_api::{
            services::api::ApiService, testing::TestApiService,
        };
        use std::sync::Arc;

        let page_size = DEFAULT_COLLECTION_PAGE_LIMIT
            .min(MAX_COLLECTION_PAGE_LIMIT) as usize;
        let (mut state, id, _) =
            collections::hydration::tests::fixture(page_size + 2).await;
        let source = collections::collections_tab(&state).unwrap().workspaces
            [&id]
            .published()
            .unwrap()
            .clone();
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        api.upsert_collection(source.detail.clone(), source.members.clone());
        let listing = api
            .list_collections(ListCollectionsRequest::default())
            .await
            .unwrap();
        let detail = api
            .get_collection_detail(
                id,
                GetCollectionDetailRequest {
                    include_rule: true,
                    include_items_preview: true,
                    include_shelf_placements: true,
                },
            )
            .await
            .unwrap()
            .collection;
        // Reuse the authenticated fixture and its media, while installing the
        // same in-memory API as the actual paginated read/failed-read owner.
        state.api_service = api.clone();
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        drop(collections::update_collections_ui(
            &mut state,
            M::Loaded(Ok(collections::CollectionListPayload {
                summaries: listing.collections,
                page: listing.page,
            })),
        ));
        drop(collections::update_collections_ui(
            &mut state,
            M::DetailLoaded {
                collection_id: id,
                result: Ok(detail),
            },
        ));

        let initial = collections::update_collections_ui(
            &mut state,
            M::RetryDetailItems(id),
        );
        let message = page_output(initial.task).await;
        let (append, result) = page_result(&message);
        assert!(!append);
        assert_eq!(result.as_ref().unwrap().items, source.members[..page_size]);
        drop(collections::update_collections_ui(&mut state, message));
        let prefix = collections::collections_tab(&state).unwrap().item_states
            [&id]
            .clone();
        let cursor = prefix.next_cursor().expect("fixture crosses one page");
        let origin = occurrence_key(id, &source.members[page_size - 1]);
        let surface = library_surface::retained_mut(&mut state)
            .surface_mut(SurfaceId::Collection(id));
        surface.scroll_y = 417.0;
        surface.anchor = Some(origin.clone());
        surface.focused = Some(origin.clone());

        api.fail_next_collection_query("appended page temporarily unavailable");
        let failed_read = collections::update_collections_ui(
            &mut state,
            M::LoadMoreItems(id),
        );
        let pending =
            &collections::collections_tab(&state).unwrap().item_states[&id];
        assert_eq!(pending.items, prefix.items);
        assert_eq!(pending.next_cursor().as_deref(), Some(cursor.as_str()));
        let message = page_output(failed_read.task).await;
        let (append, result) = page_result(&message);
        assert!(append);
        assert!(result.is_err());
        drop(collections::update_collections_ui(&mut state, message));
        let failed = collections::collections_tab(&state).unwrap().item_states
            [&id]
            .clone();
        assert!(matches!(
            failed.load_state,
            CollectionItemsLoadState::Error(_)
        ));
        assert_eq!(failed.items, prefix.items);
        assert_eq!(failed.next_cursor().as_deref(), Some(cursor.as_str()));

        // This is the leaf's real Retry message through the production UI and
        // collection reducer, not a helper-only command-variant assertion.
        let retry = crate::domains::ui::update::update_ui(
            &mut state,
            retry_items(id, &failed),
        );
        let pending =
            &collections::collections_tab(&state).unwrap().item_states[&id];
        assert!(matches!(
            pending.load_state,
            CollectionItemsLoadState::LoadingMore
        ));
        assert_eq!(pending.items, prefix.items);
        assert_eq!(pending.next_cursor().as_deref(), Some(cursor.as_str()));
        let message = page_output(retry.task).await;
        let (append, result) = page_result(&message);
        assert!(append);
        // The actual returned suffix proves the retained next cursor was read;
        // starting at zero would duplicate the prefix and fail these checks.
        assert_eq!(result.as_ref().unwrap().items, source.members[page_size..]);
        drop(collections::update_collections_ui(&mut state, message));
        let recovered =
            &collections::collections_tab(&state).unwrap().item_states[&id];
        assert_eq!(recovered.items, source.members);
        assert_eq!(recovered.next_cursor(), None);
        let surface = &library_surface::retained(&state).surfaces
            [&SurfaceId::Collection(id)];
        assert_eq!(surface.scroll_y, 417.0);
        assert_eq!(surface.anchor.as_ref(), Some(&origin));
        assert_eq!(surface.focused.as_ref(), Some(&origin));

        // An initial-page failure still recovers from page zero, rather than
        // applying the appended-page path without a retained next cursor.
        api.fail_next_collection_query("initial page temporarily unavailable");
        let first_read = collections::update_collections_ui(
            &mut state,
            M::RetryDetailItems(id),
        );
        let message = page_output(first_read.task).await;
        assert!(!page_result(&message).0);
        assert!(page_result(&message).1.is_err());
        drop(collections::update_collections_ui(&mut state, message));
        let failed = collections::collections_tab(&state).unwrap().item_states
            [&id]
            .clone();
        assert!(failed.items.is_empty());
        assert_eq!(failed.next_cursor(), None);
        let retry = crate::domains::ui::update::update_ui(
            &mut state,
            retry_items(id, &failed),
        );
        let message = page_output(retry.task).await;
        let (append, result) = page_result(&message);
        assert!(!append);
        assert_eq!(result.as_ref().unwrap().items, source.members[..page_size]);
        drop(collections::update_collections_ui(&mut state, message));
        let recovered =
            &collections::collections_tab(&state).unwrap().item_states[&id];
        assert_eq!(recovered.items, prefix.items);
        assert_eq!(recovered.next_cursor().as_deref(), Some(cursor.as_str()));
    }

    #[tokio::test]
    async fn duplicate_occurrences_keep_distinct_flip_and_member_action_identity()
     {
        let id = CollectionId(Uuid::from_u128(1));
        let mut first = CollectionMember::new(
            MediaID::Movie(MovieID(Uuid::from_u128(2))),
            "A title",
            0,
        );
        first.availability.status = Availability::Available;
        let mut second = first.clone();
        second.item_key = CollectionMemberKey::new("second-occurrence");
        assert_ne!(poster_key(id, &first), poster_key(id, &second));
        assert_ne!(
            member_key(id, &first, "details"),
            member_key(id, &second, "details")
        );
        match menu(id, &second)
            .unwrap()
            .message(&State::default(), MenuButton::Play)
            .unwrap()
        {
            UiMessage::Collections(M::MemberAction {
                collection_id,
                item_key,
                play,
            }) => {
                assert_eq!(collection_id, id);
                assert_eq!(item_key, second.item_key);
                assert!(play);
            }
            _ => panic!("expected current occurrence action"),
        }
        second.availability.status = Availability::Unavailable;
        assert!(menu(id, &second).is_none());
        let mut episode = CollectionMember::new(
            MediaID::Episode(EpisodeID(Uuid::from_u128(3))),
            "An episode",
            1,
        );
        episode.availability.status = Availability::Available;
        assert!(actionable(&episode));
        assert!(
            menu(id, &episode).is_none(),
            "do not invent generic episode Play/Save menu commands"
        );
    }
}
