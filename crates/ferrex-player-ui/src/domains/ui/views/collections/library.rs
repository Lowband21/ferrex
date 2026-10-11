//! Migrated collection library composition; transport stays in the controller.
//! Cards, virtualization and poster animation remain shared native primitives.
use super::*;
use crate::domains::ui::views::components::primitives::{
    SourceCardAction, SourceControlPaint,
};
use crate::infra::shader_widgets::poster::{PosterFace, PosterInstanceKey};
use iced::widget::{column, row};
use rkyv::option::ArchivedOption;

pub(super) fn collection_detail_content<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    item_state: Option<&'a CollectionItemsState>,
    refresh_state: Option<&'a CollectionRefreshState>,
) -> Element<'a, UiMessage> {
    use collections::commands::CollectionWorkspaceCommand as Command;
    let fonts = &state.domains.ui.state.size_provider.font;
    let scale = state.domains.ui.state.size_provider.scale;
    let paint = collections::view::source_control_paint(state);
    let id = detail.summary.identity.id;
    let tab = collections::collections_tab(state);
    let workspace = tab.and_then(|tab| tab.workspaces.get(&id));
    let intent = move |command| {
        CollectionsMessage::Workspace {
            collection_id: id,
            command,
        }
        .into()
    };
    use crate::domains::ui::views::library_surface::{self, SurfaceId};
    let mode = library_surface::retained(state)
        .preferences
        .mode(SurfaceId::Collection(id));
    let details_open = tab.is_some_and(|tab| tab.details_are_open(id));
    let mut toolbar = row![
        text(detail.summary.title.clone())
            .size(fonts.title)
            .width(236.0 * scale)
    ]
    .spacing(12)
    .align_y(iced::Alignment::Center);
    let mut content = column![].spacing(12);
    let mut model =
        collection_items_view_model(item_state, detail.summary.item_count);
    if let Some(workspace) = workspace {
        toolbar = toolbar
            .push(
                text_input("Filter titles", &workspace.view.title_query)
                    .id("collection-title-filter")
                    .style(paint.filter_input())
                    .padding([10.0 * scale, 12.0 * scale])
                    .size(16.0 * scale)
                    .on_input(move |value| intent(Command::Query(value)))
                    .width(260.0 * scale),
            )
            .push(collection_view_menus(workspace, id, paint))
            .push(Space::new().width(Length::Fill));
        if let Some(input) = workspace.library_input() {
            model.rows = input
                .rows
                .iter()
                .filter(|member| is_collection_member_visible(member))
                .map(|member| collection_member_row(member))
                .collect();
        }
    }
    toolbar =
        toolbar.push(library_surface::view::mode_control(mode, move |mode| {
            CollectionsMessage::ChangeViewMode {
                collection_id: id,
                mode,
            }
            .into()
        }));
    if let Some(workspace) = workspace {
        if workspace.is_editing() {
            use collections::authoring::CollectionWritePhase;
            let busy = workspace.write.as_ref().is_some_and(|write| {
                matches!(
                    write.phase,
                    CollectionWritePhase::Submitting
                        | CollectionWritePhase::Unknown
                )
            });
            let mut cancel =
                button("Cancel").style(theme::Button::Text.style());
            let mut save =
                button("Save changes").style(theme::Button::Primary.style());
            if !busy {
                cancel = cancel.on_press(intent(Command::CancelEdit));
            }
            if !busy
                && !workspace.draft_is_stale()
                && workspace.authoring_session.as_ref().is_some_and(|session| {
                    session.capabilities().atomic_edit_v1
                })
            {
                save =
                    save.on_press(CollectionsMessage::SubmitEdits(id).into());
            }
            if !busy {
                toolbar =
                    toolbar.push(collection_selection_menu(workspace, id));
            }
            toolbar = toolbar.push(cancel).push(save);
            if workspace.write.as_ref().is_some_and(|write| {
                matches!(write.phase, CollectionWritePhase::Unknown)
            }) {
                content = content.push(
                    row![
                        text("Save result unknown"),
                        button("Check result")
                            .style(theme::Button::Text.style())
                            .on_press(
                                CollectionsMessage::CheckEditsResult(id).into()
                            )
                    ]
                    .spacing(12),
                );
            }
        } else if collections::can_edit_collection(state, &detail.summary) {
            let mut edit = button(collection_control_label(
                lucide_icons::Icon::Pencil,
                if workspace.edit_loading {
                    "Loading…"
                } else {
                    "Edit"
                },
            ))
            .style(theme::Button::Text.style());
            if !workspace.edit_loading {
                edit = edit
                    .on_press(CollectionsMessage::LoadEditSnapshot(id).into());
            }
            toolbar = toolbar.push(edit);
        }
        if let Some(error) = workspace.error.as_deref() {
            content = content.push(error_banner(error.to_owned()));
        }
    }
    toolbar = toolbar
        .push(
            button(collection_control_label(
                lucide_icons::Icon::Info,
                "Details ▾",
            ))
            .style(theme::Button::Text.style())
            .on_press(CollectionsMessage::ToggleDetails(id).into()),
        )
        .push(Space::new().width(88.0 * scale));
    content =
        content.push(collection_items_section(model, item_state, id, state));
    if details_open {
        content = content.push(
            scrollable(collection_status_cards(
                collection_status_summary(detail, item_state, refresh_state),
                detail,
                id,
                refresh_state,
                fonts,
            ))
            .height(120),
        );
    }
    container(
        column![toolbar, content]
            .spacing(56.0 * scale)
            .height(Length::Fill),
    )
    .padding(iced::Padding {
        top: 35.0 * scale,
        right: 16.0 * scale,
        bottom: 16.0 * scale,
        left: 16.0 * scale,
    })
    .height(Length::Fill)
    .into()
}

fn collection_control_label(
    icon: lucide_icons::Icon,
    label: &'static str,
) -> iced::widget::Row<'static, UiMessage> {
    row![
        text(icon.unicode())
            .font(iced::Font::with_name("lucide"))
            .size(16),
        text(label).size(16)
    ]
    .spacing(8)
    .align_y(iced::Alignment::Center)
}

/// Same native menu widgets and quiet styles as library controls, with only
/// collection-supported view choices and feature-owned intents.
fn collection_view_menus(
    workspace: &collections::state::CollectionWorkspace,
    id: ferrex_core::api::types::collections::CollectionId,
    paint: SourceControlPaint,
) -> Element<'static, UiMessage> {
    use collections::{
        commands::CollectionWorkspaceCommand as C,
        model::CollectionViewOrder as O,
    };
    use iced_aw::menu::{Item, Menu, MenuBar};
    let intent = move |command| {
        CollectionsMessage::Workspace {
            collection_id: id,
            command,
        }
        .into()
    };
    let item = |label: &'static str, command| {
        Item::new(
            button(text(label).size(14))
                .padding([8, 12])
                .style(theme::Button::HeaderMenuSecondary.style())
                .on_press(intent(command)),
        )
    };
    let mut filters = vec![];
    if !workspace.view.title_query.is_empty() {
        filters.push(item("Clear title filter", C::Query(String::new())));
    }
    if workspace.view != Default::default() {
        filters.push(item("Reset view", C::ResetView));
    }
    if filters.is_empty() {
        filters.push(Item::new(
            text("Use Filter titles to narrow this view").size(14),
        ));
    }
    let sort_label = match workspace.view.order {
        O::Saved => "Saved order",
        O::TitleAscending => "Title A–Z",
        O::TitleDescending => "Title Z–A",
    };
    let sorts = [
        (O::Saved, "Saved order"),
        (O::TitleAscending, "Title A–Z"),
        (O::TitleDescending, "Title Z–A"),
    ]
    .into_iter()
    .map(|(order, label)| {
        Item::new(
            button(
                row![
                    text(if order == workspace.view.order {
                        "✓"
                    } else {
                        " "
                    }),
                    text(label)
                ]
                .spacing(8),
            )
            .padding([8, 12])
            .style(theme::Button::HeaderMenuSecondary.style())
            .on_press(intent(C::Order(order))),
        )
    })
    .collect();
    MenuBar::new(vec![
        Item::with_menu(
            button(collection_control_label(
                lucide_icons::Icon::ListFilter,
                "Filters",
            ))
            .style(paint.menu_heading()),
            Menu::new(filters).max_width(260.0),
        ),
        Item::with_menu(
            button(collection_control_label(
                lucide_icons::Icon::ArrowUpDown,
                sort_label,
            ))
            .style(paint.menu_heading()),
            Menu::new(sorts).max_width(200.0),
        ),
    ])
    .spacing(16.0)
    .style(|theme, status| {
        let mut style = iced_aw::style::menu_bar::primary(theme, status);
        style.bar_background = iced::Color::TRANSPARENT.into();
        style.bar_border = iced::Border::default();
        style.bar_shadow = iced::Shadow::default();
        style.menu_background = iced::Color::from_rgb8(17, 27, 35).into();
        style.menu_border = iced::Border {
            color: iced::Color::from_rgb8(41, 60, 68),
            width: 1.0,
            radius: 3.0.into(),
        };
        style.path = crate::infra::theme::accent().scale_alpha(0.08).into();
        style
    })
    .close_on_item_click(true)
    .into()
}

fn collection_selection_menu(
    workspace: &collections::state::CollectionWorkspace,
    id: ferrex_core::api::types::collections::CollectionId,
) -> Element<'static, UiMessage> {
    use collections::commands::CollectionWorkspaceCommand as C;
    use iced_aw::menu::{Item, Menu, MenuBar};
    let item = |label: &'static str, command| {
        Item::new(
            button(text(label).size(14))
                .padding([8, 12])
                .style(theme::Button::HeaderMenuSecondary.style())
                .on_press(
                    CollectionsMessage::Workspace {
                        collection_id: id,
                        command,
                    }
                    .into(),
                ),
        )
    };
    let mut items = vec![
        item("Select visible", C::SelectVisible),
        item("Clear selection", C::ClearSelection),
    ];
    if workspace.selected_visible_count() > 0 && !workspace.draft_is_stale() {
        items.push(item("Remove selected", C::RemoveSelected));
    }
    MenuBar::new(vec![Item::with_menu(
        button("Selection").style(theme::Button::Text.style()),
        Menu::new(items).max_width(200.0),
    )])
    .close_on_item_click(true)
    .into()
}

fn collection_items_section<'a>(
    model: CollectionItemsViewModel,
    item_state: Option<&'a CollectionItemsState>,
    collection_id: ferrex_core::api::types::collections::CollectionId,
    state: &'a State,
) -> Element<'a, UiMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let mut section = column![].spacing(12);

    if let Some(hidden_summary) = model.hidden_summary.clone() {
        section = section.push(
            text(hidden_summary)
                .size(fonts.caption)
                .color(theme::MediaServerTheme::WARNING),
        );
    }

    if let Some(CollectionItemsLoadState::Error(message)) =
        item_state.map(|state| &state.load_state)
    {
        section = section.push(item_error_banner(collection_id, message));
    }

    if model.rows.is_empty() {
        let loading = item_state.is_none_or(|state| {
            matches!(
                state.load_state,
                CollectionItemsLoadState::NotLoaded
                    | CollectionItemsLoadState::Loading
            )
        });
        section = section.push(if loading {
            center_panel(
                "Loading collection items…",
                "Fetching the titles in this collection.",
                None,
                fonts,
            )
        } else if matches!(
            item_state.map(|state| &state.load_state),
            Some(CollectionItemsLoadState::Error(_))
        ) {
            center_panel(
                "Collection items unavailable",
                "Retry items to load this collection.",
                None,
                fonts,
            )
        } else if collections::collections_tab(state).and_then(|tab| tab.workspaces.get(&collection_id))
            .is_some_and(|workspace| !workspace.view.title_query.trim().is_empty()) {
            center_panel("No matching loaded titles", "Reset the view or load more members to continue browsing.", None, fonts)
        } else if model.hidden_count > 0 {
            center_panel(
                "No available items to show",
                "Unavailable, missing, or archived members are hidden from the normal detail view.",
                None,
                fonts,
            )
        } else {
            center_panel(
                "No items in this collection",
                "No available titles have been added to this collection.",
                None,
                fonts,
            )
        });
    } else {
        section = section.push(collection_item_grid(
            model.rows.clone(),
            collection_id,
            state,
        ));
    }

    if model.can_load_more {
        let label = if matches!(
            item_state.map(|state| &state.load_state),
            Some(CollectionItemsLoadState::LoadingMore)
        ) {
            "Loading more…"
        } else {
            "Load more items"
        };
        let mut load_more =
            button(label).style(theme::Button::Secondary.style());
        if !matches!(
            item_state.map(|state| &state.load_state),
            Some(CollectionItemsLoadState::LoadingMore)
        ) {
            load_more = load_more.on_press(
                CollectionsMessage::LoadMoreItems(collection_id).into(),
            );
        }
        section = section.push(load_more);
    }

    container(section.height(Length::Fill))
        .height(Length::Fill)
        .into()
}

fn item_error_banner<'a>(
    collection_id: ferrex_core::api::types::collections::CollectionId,
    message: &'a str,
) -> Element<'a, UiMessage> {
    container(
        row![
            text(format!("Items failed to load: {message}"))
                .color(theme::MediaServerTheme::ERROR),
            Space::new().width(Length::Fill),
            button("Retry items")
                .on_press(
                    CollectionsMessage::RetryDetailItems(collection_id).into()
                )
                .style(theme::Button::Text.style()),
        ]
        .align_y(iced::Alignment::Center),
    )
    .padding(12)
    .style(theme::Container::HeaderAccent.style())
    .into()
}

fn collection_item_grid<'a>(
    rows: Vec<CollectionItemRow>,
    collection_id: ferrex_core::api::types::collections::CollectionId,
    state: &'a State,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::{
        library_ui::LibraryUiMessage,
        views::{
            library,
            library_surface::{self, *},
        },
    };
    let id = SurfaceId::Collection(collection_id);
    let mode = library_surface::retained(state).preferences.mode(id);
    let local: std::collections::HashMap<_, _> =
        library::catalogue_cards(state)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|card| card.media.map(|media| (media.media_id, card)))
            .collect();
    let mut members = std::collections::HashMap::new();
    let cards: Vec<_> = rows
        .into_iter()
        .map(|member| {
            let key = ItemKey(format!(
                "collection:{collection_id}:{}",
                member.item_key
            ));
            let mut card =
                local.get(&member.media_id).cloned().unwrap_or_else(|| {
                    LibraryCard {
                        key: key.clone(),
                        media: None,
                        title: member.title.clone(),
                        metadata: member.availability.clone(),
                        synopsis: None,
                        backdrop: None,
                    }
                });
            card.key = key.clone();
            card.title = member.title.clone();
            if member.action.is_none() {
                card.media = None;
            }
            if card.media.is_none() && member.availability == "Available" {
                card.metadata =
                    format!("{} · Details not loaded", member.media_kind);
            } else if member.availability != "Available" {
                card.metadata =
                    format!("{} · {}", member.media_kind, member.availability);
            }
            members.insert(key, member);
            card
        })
        .collect();
    let fallback = SurfaceState::default();
    let retained = library_surface::retained(state)
        .surfaces
        .get(&id)
        .unwrap_or(&fallback);
    let paint = collections::view::source_control_paint(state);
    let layout = &state.domains.ui.state.scaled_layout;
    let geometry = SurfaceGeometry::new(
        mode,
        state.window_size.width - 32.0,
        layout.scale,
        layout.container_width,
        layout.poster_total_height + 2.0 * layout.v_animation_padding,
    );
    view::surface(
        &cards,
        retained,
        geometry,
        move |card, geometry| {
            let member = &members[&card.key];
            let poster_iid = card.media.and_then(|media| {
                collection_member_poster_iid(state, media.media_id)
            });
            let mut actions = row![].spacing(8);
            if card.media.is_some() {
                if matches!(
                    member.media_id,
                    MediaID::Movie(_) | MediaID::Series(_)
                ) {
                    actions = actions.push(
                        container(collections::view::keyboard_action(
                            paint
                                .card_button(SourceCardAction::Play, "Play")
                                .on_press(
                                    CollectionsMessage::MemberAction {
                                        collection_id,
                                        item_key: member.item_key.clone(),
                                        play: true,
                                    }
                                    .into(),
                                ),
                            CollectionsMessage::MemberAction {
                                collection_id,
                                item_key: member.item_key.clone(),
                                play: true,
                            }
                            .into(),
                            state.domains.ui.state.size_provider.scale,
                        ))
                        .id(
                            collections::collection_action_focus_id(
                                collection_id,
                                &member.item_key,
                                true,
                            ),
                        ),
                    );
                }
                if member.action.is_some() {
                    actions = actions.push(
                        container(collections::view::keyboard_action(
                            paint
                                .card_button(
                                    SourceCardAction::Details,
                                    "Details",
                                )
                                .on_press(
                                    CollectionsMessage::MemberAction {
                                        collection_id,
                                        item_key: member.item_key.clone(),
                                        play: false,
                                    }
                                    .into(),
                                ),
                            CollectionsMessage::MemberAction {
                                collection_id,
                                item_key: member.item_key.clone(),
                                play: false,
                            }
                            .into(),
                            state.domains.ui.state.size_provider.scale,
                        ))
                        .id(
                            collections::collection_action_focus_id(
                                collection_id,
                                &member.item_key,
                                false,
                            ),
                        ),
                    );
                }
            } else {
                actions = actions.push(
                    text(if member.availability == "Available" {
                        "Details not loaded"
                    } else {
                        "Media unavailable"
                    })
                    .size(12),
                );
            }
            if let Some(workspace) = collections::collections_tab(state)
                .and_then(|tab| tab.workspaces.get(&collection_id))
                .filter(|workspace| workspace.is_editing())
            {
                use collections::commands::CollectionWorkspaceCommand as Command;
                let selected = workspace.is_selected(&member.item_key);
                actions = actions.push(
                    button(if selected { "✓ Selected" } else { "Select" })
                        .style(theme::Button::Text.style())
                        .on_press(
                            CollectionsMessage::Workspace {
                                collection_id,
                                command: Command::Select {
                                    key: member.item_key.clone(),
                                    selected: !selected,
                                },
                            }
                            .into(),
                        ),
                );
            }
            match mode {
                ViewMode::Wide => container(view::wide_card_with_poster(
                    state,
                    card,
                    geometry,
                    poster_iid,
                    actions.into(),
                ))
                .id(collections::collection_occurrence_focus_id(
                    collection_id,
                    &member.item_key,
                ))
                .into(),
                ViewMode::Posters if card.media.is_some() => {
                    let poster =
                        collection_member_poster(state, member, collection_id);
                    if let Some(workspace) = collections::collections_tab(state)
                        .and_then(|tab| tab.workspaces.get(&collection_id))
                        .filter(|workspace| workspace.is_editing())
                    {
                        let selected = workspace.is_selected(&member.item_key);
                        column![poster, button(if selected { "Deselect" } else { "Select" }).style(theme::Button::Secondary.style()).on_press(CollectionsMessage::Workspace {
                            collection_id,
                            command: collections::commands::CollectionWorkspaceCommand::Select { key: member.item_key.clone(), selected: !selected },
                        }.into())].spacing(4).into()
                    } else {
                        poster
                    }
                }
                ViewMode::Posters => {
                    let width =
                        state.domains.ui.state.scaled_layout.poster_width;
                    let height =
                        state.domains.ui.state.scaled_layout.poster_height;
                    container(
                        column![
                            container(text("Artwork unavailable").size(12))
                                .center_x(width)
                                .center_y(height)
                                .style(theme::Container::Card.style()),
                            container(
                                text(member.title.clone())
                                    .width(width)
                                    .wrapping(
                                    iced::widget::text::Wrapping::WordOrGlyph
                                )
                            )
                            .width(width)
                            .height(40)
                            .clip(true),
                            actions,
                        ]
                        .spacing(8)
                        .width(width),
                    )
                    .width(geometry.card_width)
                    .clip(true)
                    .into()
                }
            }
        },
        move |viewport| LibraryUiMessage::SurfaceScrolled(id, viewport).into(),
    )
}

/// Resolve artwork by the member's typed identity. Unlike generic grid fallback,
/// a missing Movie must never silently become a Series with the same UUID.
fn collection_member_poster_iid(
    state: &State,
    media_id: MediaID,
) -> Option<Uuid> {
    let accessor = &state.domains.ui.state.repo_accessor;
    match media_id {
        MediaID::Movie(_) => {
            accessor
                .get_movie_yoke(&media_id)
                .ok()
                .and_then(|yoke| match yoke.get().details.primary_poster_iid {
                    ArchivedOption::Some(iid) => Some(iid),
                    ArchivedOption::None => None,
                })
        }
        MediaID::Series(_) => accessor
            .get_series_yoke(&media_id)
            .ok()
            .and_then(|yoke| match yoke.get().details.primary_poster_iid {
                ArchivedOption::Some(iid) => Some(iid),
                ArchivedOption::None => None,
            }),
        _ => None,
    }
}

fn collection_member_poster<'a>(
    state: &'a State,
    member: &CollectionItemRow,
    collection_id: ferrex_core::api::types::collections::CollectionId,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let layout = &state.domains.ui.state.scaled_layout;
    let uuid = *member.media_id.as_uuid();
    let item_identity =
        format!("collection:{collection_id}:{}", member.item_key);
    let instance = PosterInstanceKey::standalone(uuid)
        .with_item_identity(Some(item_identity.clone()));
    let hovered =
        state.domains.ui.state.hovered_media_id.as_ref() == Some(&instance);
    let iid = collection_member_poster_iid(state, member.media_id);
    // This is the production shader/image-service component used by library
    // and detail views. Native captions keep collection title overrides and
    // long/unknown titles intact, independently of shader atlas limits.
    let mut poster = image_for(uuid)
        .iid(iid)
        .skip_request(iid.is_none())
        .request_size(ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ))
        .display_size(layout.poster_width, layout.poster_height)
        .radius(layout.corner_radius)
        .item_identity(item_identity)
        .tight_bounds()
        .priority(ferrex_core::player_prelude::Priority::Visible)
        .hover_scale_enabled(false)
        .is_hovered(hovered);
    let mut front = true;
    if let Some(menu) = state.domains.ui.state.poster_menu_states.get(&instance)
    {
        let face = menu.face_from_angle();
        front = face == PosterFace::Front;
        poster = poster.face(face).rotation_y(menu.angle);
    } else if state.domains.ui.state.poster_menu_open.as_ref()
        == Some(&instance)
    {
        front = false;
        poster = poster
            .face(PosterFace::Back)
            .rotation_y(std::f32::consts::PI);
    }
    poster = match member.media_id {
        MediaID::Movie(_) => poster.on_play(
            CollectionsMessage::MemberAction {
                collection_id,
                item_key: member.item_key.clone(),
                play: true,
            }
            .into(),
        ),
        MediaID::Series(_) => poster.on_play(
            CollectionsMessage::MemberAction {
                collection_id,
                item_key: member.item_key.clone(),
                play: true,
            }
            .into(),
        ),
        _ => poster,
    };
    let mut body = column![
        poster,
        container(
            text(member.title.clone())
                .size(sizes.font.body)
                .width(layout.poster_width)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .color(theme::MediaServerTheme::TEXT_PRIMARY)
        )
        .width(layout.poster_width)
        .height(sizes.font.body * 2.4)
        .clip(true),
    ]
    .spacing(sizes.spacing.xs)
    .width(Length::Fixed(layout.poster_width));
    if !member.subtitle.trim().is_empty()
        && !member
            .subtitle
            .trim()
            .eq_ignore_ascii_case(member.media_kind.trim())
    {
        body = body.push(
            text(member.subtitle.clone())
                .size(sizes.font.caption)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
        );
    }
    body = body.push(
        text(format!("{} · {}", member.media_kind, member.availability))
            .size(sizes.font.caption)
            .color(theme::MediaServerTheme::TEXT_SECONDARY),
    );
    let card: Element<'a, UiMessage> = if member.action.is_some() && front {
        // Wrapping the shader also keeps missing/loading artwork and captions
        // inspectable and supplies the ordinary native keyboard button target.
        container(collections::view::keyboard_action(
            button(body)
                .padding(0)
                .on_press(
                    CollectionsMessage::MemberAction {
                        collection_id,
                        item_key: member.item_key.clone(),
                        play: false,
                    }
                    .into(),
                )
                .style(theme::Button::MediaCard.style()),
            CollectionsMessage::MemberAction {
                collection_id,
                item_key: member.item_key.clone(),
                play: false,
            }
            .into(),
            state.domains.ui.state.size_provider.scale,
        ))
        .id(collections::collection_action_focus_id(
            collection_id,
            &member.item_key,
            false,
        ))
        .into()
    } else {
        body.into()
    };
    iced::widget::mouse_area(card)
        .on_enter(crate::domains::ui::interaction_ui::InteractionMessage::MediaHovered(instance.clone()).into())
        .on_exit(crate::domains::ui::interaction_ui::InteractionMessage::MediaUnhovered(instance).into())
        .into()
}
