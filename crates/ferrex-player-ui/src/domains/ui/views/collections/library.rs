//! Migrated collection library composition; transport stays in the controller.
//! Cards, virtualization and poster animation remain shared native primitives.
use super::*;
use crate::domains::ui::views::components::primitives::{
    SourceCardAction, SourceControlPaint,
};
use crate::infra::shader_widgets::poster::{PosterFace, PosterInstanceKey};
use iced::widget::{column, row};

mod toolbar;

pub(super) fn collection_detail_content<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    item_state: Option<&'a CollectionItemsState>,
    refresh_state: Option<&'a CollectionRefreshState>,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    container(iced::widget::responsive(move |bounds| {
        collection_content_at(state, detail, item_state, refresh_state, bounds)
    }))
    .padding(iced::Padding {
        top: 35.0 * scale,
        right: 16.0 * scale,
        bottom: 16.0 * scale,
        left: 16.0 * scale,
    })
    .height(Length::Fill)
    .into()
}

fn collection_content_at<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    item_state: Option<&'a CollectionItemsState>,
    refresh_state: Option<&'a CollectionRefreshState>,
    bounds: iced::Size,
) -> Element<'a, UiMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let scale = state.domains.ui.state.size_provider.scale;
    let id = detail.summary.identity.id;
    let tab = collections::collections_tab(state);
    let workspace = tab.and_then(|tab| tab.workspaces.get(&id));
    let mut content = column![].spacing(12);
    let mut model =
        collection_items_view_model(item_state, detail.summary.item_count);
    if let Some(workspace) = workspace {
        if let Some(input) = workspace.library_input() {
            model.can_load_more = !input.complete && model.can_load_more;
            if input.complete || workspace.candidates.is_some() {
                model.hidden_summary = None;
                model.can_load_more = false;
            }
            model.rows = input
                .rows
                .iter()
                .map(|member| collection_member_row(member))
                .collect();
        }
        if let Some(error) = workspace
            .candidates
            .as_ref()
            .and_then(|c| c.error.as_deref())
            .or(workspace.error.as_deref())
        {
            content = content.push(error_banner(error.to_owned()));
        }
    }
    content =
        content.push(collection_items_section(model, item_state, id, state));
    if tab.is_some_and(|tab| tab.details_are_open(id)) {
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
    let bar = toolbar::with_panel(
        toolbar::bar(state, detail, workspace, bounds),
        state,
        detail,
        workspace,
        bounds,
    );
    let context = workspace.and_then(|w| w.context_text());
    let gap: Element<'a, UiMessage> = if let Some(context) = context {
        container(
            text(context)
                .font(iced::Font::with_name("Inter"))
                .size(14.0 * scale),
        )
        .height(56.0 * scale)
        .center_y(56.0 * scale)
        .into()
    } else {
        Space::new().height(56.0 * scale).into()
    };
    column![bar, gap, content].height(Length::Fill).into()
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
        let candidate = collections::collections_tab(state)
            .and_then(|t| t.workspaces.get(&collection_id))
            .and_then(|w| w.candidates.as_ref());
        section = section.push(if let Some(c) = candidate {
            center_panel(if c.searching { "Searching library titles…" } else { "No matching library titles" }, "Change the title search or return to the collection.", None, fonts)
        } else if loading {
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
    use crate::domains::ui::views::library_surface::{self, *};
    let candidate = collections::collections_tab(state)
        .and_then(|t| t.workspaces.get(&collection_id))
        .is_some_and(|w| w.candidates.is_some());
    let id = SurfaceId::Collection(collection_id);
    let mode = library_surface::retained(state).preferences.mode(id);
    let mut members = std::collections::HashMap::new();
    let cards: Vec<_> = rows
        .into_iter()
        .map(|member| {
            let key = ItemKey(format!(
                "collection:{collection_id}:{}",
                member.item_key
            ));
            let card = LibraryCard {
                key: key.clone(),
                media: None,
                title: member.title.clone(),
                metadata: member.availability.clone(),
                synopsis: None,
                backdrop: None,
            };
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
        move |mut card, geometry| {
            let member = &members[&card.key];
            let resolved = collections::member_media::resolve(
                state,
                collection_id,
                member.media_id,
            );
            let mut poster_iid = None;
            if let Some(record) = resolved {
                let (synopsis, backdrop, poster) =
                    collections::member_media::presentation(&record.media);
                card.media = Some(MediaKey {
                    library_id: record.key.library_id,
                    media_id: record.key.media_id,
                });
                card.synopsis = synopsis;
                card.backdrop = backdrop;
                poster_iid = poster;
                card.metadata = member.media_kind.clone();
            }
            if member.action.is_none() && !candidate {
                card.media = None;
            }
            if card.media.is_none() {
                card.metadata = format!(
                    "{} · {}",
                    member.media_kind,
                    collections::hydration::label(
                        state,
                        collection_id,
                        member.media_id
                    )
                );
            }

            let mut actions = row![].spacing(8);
            if card.media.is_some() && !candidate {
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
            } else if !candidate || card.media.is_none() {
                if !candidate
                    && member.action.is_some()
                    && member.availability == "Available"
                {
                    let action: UiMessage = CollectionsMessage::MemberAction {
                        collection_id,
                        item_key: member.item_key.clone(),
                        play: false,
                    }
                    .into();
                    let failed = collections::collections_tab(state)
                        .and_then(|t| t.workspaces.get(&collection_id))
                        .is_some_and(|w| {
                            w.media_hydration
                                .failures
                                .contains_key(&member.media_id)
                        });
                    actions = actions.push(
                        container(collections::view::keyboard_action(
                            paint
                                .card_button(
                                    SourceCardAction::Details,
                                    if failed {
                                        "Retry details"
                                    } else {
                                        "Details"
                                    },
                                )
                                .on_press(action.clone()),
                            action,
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
                actions = actions.push(
                    text(if candidate || member.availability == "Available" {
                        collections::hydration::label(
                            state,
                            collection_id,
                            member.media_id,
                        )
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
                    let poster = collection_member_poster(
                        state,
                        member,
                        collection_id,
                        poster_iid,
                    );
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
        move |viewport| {
            CollectionsMessage::MemberMediaScrolled(collection_id, viewport)
                .into()
        },
    )
}

fn collection_member_poster<'a>(
    state: &'a State,
    member: &CollectionItemRow,
    collection_id: ferrex_core::api::types::collections::CollectionId,
    iid: Option<Uuid>,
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
    poster = if member.action.is_none() {
        poster
    } else {
        match member.media_id {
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
        }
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
