//! Migrated collection library composition; transport stays in the controller.
//! Cards, virtualization and poster animation remain shared native primitives.
use super::*;
use crate::domains::ui::views::components::primitives::{
    SourceCardAction, SourceControlPaint, hint_tooltip,
};
use crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id;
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
    iced::widget::responsive(move |bounds| {
        // Reserve useful title rows before spending height on artwork and
        // secondary status. Both dimensions are the actual available viewport.
        let compact = bounds.height < 360.0 * scale
            || (bounds.width < 600.0 * scale && bounds.height < 480.0 * scale);
        let padding = iced::Padding {
            top: if compact { 8.0 } else { 35.0 } * scale,
            right: 16.0 * scale,
            bottom: if compact { 8.0 } else { 16.0 } * scale,
            left: 16.0 * scale,
        };
        container(collection_content_at(
            state,
            detail,
            item_state,
            refresh_state,
            iced::Size::new(
                (bounds.width - padding.x()).max(0.0),
                (bounds.height - padding.y()).max(0.0),
            ),
            compact,
        ))
        .padding(padding)
        .height(Length::Fill)
        .into()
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
    compact: bool,
) -> Element<'a, UiMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let scale = state.domains.ui.state.size_provider.scale;
    let id = detail.summary.identity.id;
    let tab = collections::collections_tab(state);
    let workspace = tab.and_then(|tab| tab.workspaces.get(&id));
    let details_open = tab.is_some_and(|tab| tab.details_are_open(id));
    let mut content = column![].spacing(12.0 * scale).height(Length::Fill);
    let input = workspace.and_then(|w| w.library_input());
    let (rows, hidden_count, hidden_summary, can_load_more) =
        if let Some(input) = input {
            let hidden = input.rows.hidden_count();
            let hidden_summary = (!input.complete
                && hidden > 0
                && workspace.is_none_or(|w| w.candidates.is_none()))
            .then(|| {
                format!(
                    "{hidden} unavailable or missing title{} not shown",
                    if hidden == 1 { "" } else { "s" }
                )
            });
            let more = !input.complete
                && workspace.is_none_or(|w| w.candidates.is_none())
                && item_state.is_some_and(CollectionItemsState::has_more);
            (
                CollectionRenderRows::Retained(input.rows),
                hidden,
                hidden_summary,
                more,
            )
        } else {
            // Authoritative items install a workspace in the reducer. Until
            // admission, retain loading/error UI without a legacy N-row copy.
            (CollectionRenderRows::Empty, 0, None, false)
        };
    use crate::domains::ui::{
        library_ui::LibraryUiMessage, views::library_surface::card_summaries,
    };
    if let Some(error) = card_summaries::capability_error(state)
        .or_else(|| card_summaries::error(state))
    {
        content = content.push(
            container(
                row![
                    text(error.to_owned())
                        .color(theme::MediaServerTheme::ERROR),
                    Space::new().width(Length::Fill),
                    button("Retry title metadata")
                        .style(theme::Button::Text.style())
                        .on_press(
                            LibraryUiMessage::CardSummaries(
                                card_summaries::Message::Retry
                            )
                            .into()
                        ),
                ]
                .align_y(iced::Alignment::Center),
            )
            .padding(12)
            .style(theme::Container::HeaderAccent.style()),
        );
    }
    if let Some(workspace) = workspace {
        if let Some(error) = workspace
            .candidates
            .as_ref()
            .and_then(|c| c.error.as_deref())
            .or(workspace.error.as_deref())
        {
            content = content.push(error_banner(error.to_owned()));
        }
    }
    if !details_open {
        content = content.push(collection_items_section(
            rows,
            hidden_count,
            hidden_summary,
            can_load_more,
            item_state,
            id,
            state,
        ));
    }
    if details_open {
        let mut details = column![].spacing(12.0 * scale);
        let event: UiMessage = CollectionsMessage::ToggleDetails(id).into();
        details = details
            .push(keyboard_action_with_id(
                button(text("Back to titles").size(16.0 * scale))
                    .padding([8.0 * scale, 12.0 * scale])
                    .height(44.0 * scale)
                    .style(theme::Button::Secondary.style())
                    .on_press(event.clone()),
                event,
                scale,
                "collection-details-back",
            ))
            .push(collection_artwork_controls(state, detail, workspace, 72.0));
        if let Some(context) = workspace.and_then(|w| w.context_text()) {
            details = details.push(text(context).size(14.0 * scale));
        }
        details = details.push(collection_status_cards(
            collection_status_summary(detail, item_state, refresh_state),
            detail,
            id,
            refresh_state,
            fonts,
            bounds.width < 600.0 * scale,
        ));
        content = content.push(
            scrollable(details)
                .id("collection-workspace-details")
                .height(Length::Fill),
        );
    }
    let bar = toolbar::with_panel(
        toolbar::bar(state, detail, workspace, bounds),
        state,
        detail,
        workspace,
        bounds,
    );
    let mut header = column![bar].spacing(8.0 * scale);
    if compact {
        if !details_open
            && let Some(context) = workspace.and_then(|w| w.context_text())
        {
            // The complete status remains readable in the hint and Details.
            // This noninteractive reading plane cannot consume the title body.
            header = header.push(hint_tooltip(
                container(
                    text(context.clone())
                        .font(iced::Font::with_name("Inter"))
                        .size(14.0 * scale)
                        .wrapping(iced::widget::text::Wrapping::None),
                )
                .width(Length::Fill)
                .clip(true),
                text(context).size(14.0 * scale),
                iced::widget::tooltip::Position::Bottom,
                scale,
            ));
        }
    } else if !details_open {
        let context: Element<'a, UiMessage> =
            workspace.and_then(|w| w.context_text()).map_or_else(
                || Space::new().into(),
                |value| {
                    text(value)
                        .font(iced::Font::with_name("Inter"))
                        .size(14.0 * scale)
                        .into()
                },
            );
        let art_height = if bounds.height < 600.0 * scale {
            36.0
        } else {
            72.0
        };
        header = header.push(
            row![
                collection_artwork_controls(
                    state, detail, workspace, art_height
                ),
                context
            ]
            .spacing(12.0 * scale)
            .align_y(iced::Alignment::Center),
        );
    }
    column![header, content]
        .spacing(8.0 * scale)
        .height(Length::Fill)
        .into()
}

fn collection_artwork_controls<'a>(
    state: &'a State,
    detail: &'a CollectionDetail,
    workspace: Option<&'a collections::state::CollectionWorkspace>,
    art_height: f32,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let id = detail.summary.identity.id;
    use crate::domains::ui::artwork::{self, Entity, Variant};
    let identity = Entity::Collection(id.0);
    // Keep a live artwork editor accessible, even with no custom cover.
    // A current empty presentation takes precedence over the legacy ID.
    let poster = detail.summary.artwork.poster_iid;
    let has_cover = state
        .domains
        .ui
        .state
        .artwork
        .presentations
        .get(&identity)
        .map_or(poster.is_some(), |art| art.poster.is_some());
    let mut controls = row![]
        .spacing(12.0 * scale)
        .align_y(iced::Alignment::Center);
    if has_cover {
        controls = controls.push(artwork::entity_image(
            state,
            identity,
            Variant::Poster,
            poster,
            art_height * 2.0 / 3.0 * scale,
            art_height * scale,
        ));
    }
    let owner = artwork::can_edit_collection(state, &detail.summary);
    let enabled = owner && workspace.is_none_or(|w| !w.is_editing());
    if owner && !state.interface_mode.is_tenfoot() {
        controls =
            controls.push(crate::domains::ui::sharing::collection_entry(
                state,
                id.0,
                &detail.summary.title,
                detail.summary.visibility,
                enabled,
            ));
    }
    if !owner
        && detail.summary.owner.owner_type
            == ferrex_core::api::types::collections::CollectionOwnerType::User
        && matches!(
            detail.summary.visibility,
            CollectionVisibility::Shared | CollectionVisibility::Public
        )
    {
        controls = controls.push(
            text(format!(
                "{} · View only",
                visibility_label(detail.summary.visibility)
            ))
            .size(state.domains.ui.state.size_provider.font.caption)
            .color(theme::MediaServerTheme::TEXT_SECONDARY),
        );
    }
    controls
        .push(artwork::entry(
            state,
            identity,
            &detail.summary.title,
            enabled,
        ))
        .wrap()
        .into()
}

fn collection_items_section<'a>(
    rows: CollectionRenderRows<'a>,
    hidden_count: usize,
    hidden_summary: Option<String>,
    can_load_more: bool,
    item_state: Option<&'a CollectionItemsState>,
    collection_id: ferrex_core::api::types::collections::CollectionId,
    state: &'a State,
) -> Element<'a, UiMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let mut section = column![].spacing(12);

    if let Some(hidden_summary) = hidden_summary {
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

    if rows.len() == 0 {
        let loading = (matches!(rows, CollectionRenderRows::Empty)
            && !matches!(
                item_state.map(|s| &s.load_state),
                Some(CollectionItemsLoadState::Error(_))
            ))
            || item_state.is_none_or(|state| {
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
        } else if hidden_count > 0 {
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
        section =
            section.push(collection_item_grid(rows, collection_id, state));
    }

    if can_load_more {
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

enum CollectionRenderRows<'a> {
    Retained(collections::projection::CollectionRows<'a>),
    Empty,
}
impl CollectionRenderRows<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Retained(rows) => rows.len(),
            Self::Empty => 0,
        }
    }
    fn get(&self, index: usize) -> CollectionItemRow {
        match self {
            Self::Retained(rows) => collection_member_row(
                rows.get(index).expect("rendered collection position"),
            ),
            Self::Empty => unreachable!("no admitted collection rows"),
        }
    }
}

fn collection_item_grid<'a>(
    rows: CollectionRenderRows<'a>,
    collection_id: ferrex_core::api::types::collections::CollectionId,
    state: &'a State,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::views::library_surface::{self, *};
    let candidate = collections::collections_tab(state)
        .and_then(|t| t.workspaces.get(&collection_id))
        .is_some_and(|w| w.candidates.is_some());
    let id = SurfaceId::Collection(collection_id);
    let mode = library_surface::retained(state).preferences.mode(id);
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
    view::surface_indexed_inset(
        rows.len(),
        retained,
        geometry,
        0.0,
        move |index, geometry| {
            let member = rows.get(index);
            let mut card = LibraryCard {
                key: ItemKey(format!(
                    "collection:{collection_id}:{}",
                    member.item_key
                )),
                media: None,
                title: member.title.clone(),
                metadata: member.availability.clone(),
                synopsis: None,
                backdrop: None,
            };
            let priority = wide_images::row_priority(
                retained,
                geometry,
                index / geometry.columns,
                0.0,
            );
            let resolved = card_summaries::lookup(
                state,
                member.media_id,
                collections::member_media::expected_library(
                    state,
                    collection_id,
                ),
            );
            let missing_summary =
                resolved.as_ref().is_some_and(|card| card.summary.is_none());
            let mut poster_iid = None;
            if let Some((library_id, summary)) = resolved
                .and_then(|record| record.library_id.zip(record.summary))
            {
                card.media = Some(MediaKey {
                    library_id,
                    media_id: member.media_id,
                });
                card.synopsis = summary.synopsis;
                card.backdrop = summary.backdrop_iid;
                poster_iid = summary.poster_iid;
                card.metadata = member.media_kind.clone();
            }
            if member.action.is_none() && !candidate {
                card.media = None;
            }
            if card.media.is_none() {
                card.metadata = format!(
                    "{} · {}",
                    member.media_kind,
                    presentation_label(
                        state,
                        collection_id,
                        member.media_id,
                        missing_summary
                    )
                );
            }

            let mut actions = row![].spacing(8);
            // Availability and occurrence identity authorize the action button.
            // Canonical readiness is checked by MemberAction, never by artwork
            // or a presentation summary supplied to this card.
            let failed = collections::collections_tab(state)
                .and_then(|t| t.workspaces.get(&collection_id))
                .is_some_and(|w| {
                    w.media_hydration.failures.contains_key(&member.media_id)
                });
            if !candidate
                && member.action.is_some()
                && member.availability == "Available"
            {
                if matches!(
                    member.media_id,
                    MediaID::Movie(_) | MediaID::Series(_)
                ) {
                    let message: UiMessage = CollectionsMessage::MemberAction {
                        collection_id,
                        item_key: member.item_key.clone(),
                        play: true,
                    }
                    .into();
                    let target = collections::collection_action_focus_id(
                        collection_id,
                        &member.item_key,
                        true,
                    );
                    let play = paint
                        .card_button(SourceCardAction::Play, "Play")
                        .on_press(message.clone());
                    actions=actions.push(container(
                        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id_and_focus_ring(
                            play,message,paint.scale,target.clone(),
                            crate::domains::ui::views::components::primitives::control::action_foreground(paint.card_primary_fill)
                        )
                    ).id(target));
                }
                if member.action.is_some() {
                    actions = actions.push(
                        container(collections::view::keyboard_action(
                            paint
                                .card_button(
                                    SourceCardAction::Details,
                                    if failed { "Retry" } else { "Details" },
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
                actions = actions.push(
                    text(if candidate || member.availability == "Available" {
                        presentation_label(
                            state,
                            collection_id,
                            member.media_id,
                            missing_summary,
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
                ViewMode::Wide => {
                    container(view::wide_card_with_poster_priority(
                        state,
                        card,
                        geometry,
                        poster_iid,
                        priority,
                        actions.into(),
                    ))
                    .id(collections::collection_occurrence_focus_id(
                        collection_id,
                        &member.item_key,
                    ))
                    .into()
                }
                ViewMode::Posters if card.media.is_some() => {
                    let poster = collection_member_poster(
                        state,
                        &member,
                        collection_id,
                        poster_iid,
                        priority,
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
                    let sizes = &state.domains.ui.state.size_provider;
                    // Keep the cover and title aligned with loaded neighbours.
                    // Availability and retry still come from the member action.
                    let mut placeholder = column![
                        crate::common::ui_utils::icon_text_with_size(
                            member_icon(member.media_id),
                            (width * 0.22).clamp(14., 44.)
                        )
                        .color(theme::MediaServerTheme::TEXT_SECONDARY)
                    ]
                    .spacing(sizes.spacing.sm)
                    .align_x(iced::Alignment::Center);
                    if !candidate
                        && member.action.is_some()
                        && member.availability == "Available"
                    {
                        placeholder = placeholder.push(
                            text(if failed {
                                "Couldn’t load details"
                            } else {
                                presentation_label(
                                    state,
                                    collection_id,
                                    member.media_id,
                                    missing_summary,
                                )
                            })
                            .size(sizes.font.caption)
                            .align_x(iced::alignment::Horizontal::Center)
                            .color(theme::MediaServerTheme::TEXT_SECONDARY),
                        );
                    }
                    container(
                        column![
                            container(placeholder).padding(sizes.spacing.sm)
                                .center_x(width)
                                .center_y(height)
                                .style(theme::Container::Card.style()),
                            container(crate::domains::ui::views::library_surface::card_text::bounded_text(
                                None,member.title.clone(),15.*sizes.scale,2,
                                theme::MediaServerTheme::TEXT_PRIMARY
                            ))
                            .width(width)
                            .height(36. * sizes.scale)
                            .clip(true),
                            actions,
                        ]
                        .spacing(sizes.spacing.sm)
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

fn presentation_label(
    state: &State,
    id: ferrex_core::api::types::collections::CollectionId,
    media: MediaID,
    negative: bool,
) -> &'static str {
    use crate::domains::ui::views::library_surface::card_summaries as cards;
    if negative
        || cards::capability_error(state).is_some()
        || cards::error(state).is_some()
    {
        return "Preview unavailable";
    }
    match cards::support(state) {
        Some(false) => collections::hydration::label(state, id, media),
        Some(true) => "Waiting for details",
        None => "Details not loaded",
    }
}

fn member_icon(id: MediaID) -> lucide_icons::Icon {
    if matches!(id, MediaID::Movie(_)) {
        lucide_icons::Icon::Film
    } else {
        lucide_icons::Icon::Tv
    }
}

fn collection_member_poster<'a>(
    state: &'a State,
    member: &CollectionItemRow,
    collection_id: ferrex_core::api::types::collections::CollectionId,
    iid: Option<Uuid>,
    priority: ferrex_core::player_prelude::Priority,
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
    // Only a playable movie or series has an actionable flip menu.
    // Keep the same identity on both faces, even for a duplicate title.
    let menu = (member.action.is_some()
        && matches!(member.media_id, MediaID::Movie(_) | MediaID::Series(_)))
    .then(|| {
        crate::domains::ui::menu::DesktopMenu::new(state, instance.clone())
    });
    let mut poster = image_for(uuid)
        .placeholder(member_icon(member.media_id))
        .iid(iid)
        .context_menu(menu.is_some())
        .desktop_menu(menu.as_ref().and_then(|m| m.selected))
        .skip_request(iid.is_none())
        .request_size(ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ))
        .display_size(layout.poster_width, layout.poster_height)
        .radius(layout.corner_radius)
        .item_identity(item_identity)
        .tight_bounds()
        .priority(priority)
        .hover_scale_enabled(false)
        .with_animation_config(&state.runtime_config.animation_config())
        .reduce_motion(state.domains.settings.display.reduce_poster_motion)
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
    use crate::domains::ui::views::library_surface::card_text::bounded_text;
    let mut body = column![
        poster.artwork(!state.interface_mode.is_tenfoot()),
        container(bounded_text(
            None,
            member.title.clone(),
            15.0 * sizes.scale,
            2,
            theme::MediaServerTheme::TEXT_PRIMARY
        ))
        .width(layout.poster_width)
        .height(36. * sizes.scale)
        .clip(true),
    ]
    .spacing(sizes.spacing.sm)
    .width(Length::Fixed(layout.poster_width));
    if !member.subtitle.trim().is_empty()
        && !member
            .subtitle
            .trim()
            .eq_ignore_ascii_case(member.media_kind.trim())
    {
        body = body.push(bounded_text(
            None,
            member.subtitle.clone(),
            sizes.font.caption,
            1,
            theme::MediaServerTheme::TEXT_SECONDARY,
        ));
    }
    body = body.push(
        text(format!("{} · {}", member.media_kind, member.availability))
            .size(sizes.font.caption)
            .color(theme::MediaServerTheme::TEXT_SECONDARY),
    );
    let card: Element<'a, UiMessage> = if member.action.is_some() {
        let details: UiMessage = CollectionsMessage::MemberAction {
            collection_id,
            item_key: member.item_key.clone(),
            play: false,
        }
        .into();
        // Keep keyboard focus when the artwork turns over. On the back
        // only the shader's own commands should accept a pointer press.
        let button = button(body)
            .padding(0)
            .on_press_maybe(front.then(|| details.clone()))
            .style(theme::Button::MediaCard.style());
        let target = collections::collection_occurrence_focus_id(
            collection_id,
            &member.item_key,
        );
        container(crate::domains::ui::widgets::keyboard_action::media_action_with_menu(
            button,details,sizes.scale,target,None,menu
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

#[cfg(test)]
mod projection_tests {
    use super::*;
    #[tokio::test]
    async fn production_composition_renders_only_far_window_of_fifty_thousand_members()
     {
        let (mut state, id, _) =
            collections::hydration::tests::fixture(1).await;
        let crate::domains::ui::tabs::TabState::Collections(tab) = state
            .tab_manager
            .get_or_create_tab(crate::domains::ui::tabs::TabId::Collections)
        else {
            panic!("collection tab");
        };
        let w = tab.workspaces.get_mut(&id).unwrap();
        let mut published = w.published().unwrap().clone();
        let seed = published.members[0].clone();
        published.members = (0..50_000)
            .map(|i| {
                let mut member = seed.clone();
                member.item_key = format!("occurrence:{i}").into();
                member.media_id =
                    MediaID::Movie(MovieID(Uuid::from_u128(10_000 + i)));
                member.position = i as u32;
                member
            })
            .collect();
        let detail = published.detail.clone();
        w.observe(published).unwrap();
        assert_eq!(w.library_input().unwrap().rows.len(), 50_000);
        let initial = w.projection_work();
        let surface = crate::domains::ui::views::library_surface::retained_mut(
            &mut state,
        )
        .surface_mut(
            crate::domains::ui::views::library_surface::SurfaceId::Collection(
                id,
            ),
        );
        surface.scroll_y = 5_000_000.0;
        surface.viewport_height = 900.0;
        for _ in 0..10 {
            drop(collection_content_at(
                &state,
                &detail,
                None,
                None,
                iced::Size::new(1280.0, 900.0),
                false,
            ));
        }
        let work = collections::collections_tab(&state).unwrap().workspaces
            [&id]
            .projection_work();
        eprintln!(
            "collection production composition: 50_000 unique members, 10 far-window redraws, counters={work:?}, initial={initial:?}"
        );
        assert_eq!(work.0, initial.0);
        assert_eq!(work.1, initial.1);
        assert!(
            work.2 > initial.2 && work.2 - initial.2 <= 500,
            "bounded rendered card reads: {work:?}"
        );
    }
}
