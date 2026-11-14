//! Existing native carousel/poster composition fed by bounded Home identities.
use super::{ChannelAction, ChannelCardStatus, ChannelSlot, channel_card};
use super::{
    actions::{self, Action},
    geometry,
    runtime::{self, Message},
};
use crate::{
    domains::ui::{
        interaction_ui::InteractionMessage,
        library_ui::LibraryUiMessage,
        messages::UiMessage,
        shell_ui::{self, UiShellMessage},
        tabs::{TabId, TabState},
        theme,
        views::{
            library_surface::{self, SurfaceGeometry},
            virtual_carousel,
        },
        widgets::{
            image_for, keyboard_action::keyboard_action_with_id,
            min_thumb_scrollable,
        },
    },
    infra::{
        constants::grid as grid_constants,
        design_tokens::SurfaceTokens,
        shader_widgets::poster::{PosterFace, animation::AnimationBehavior},
    },
    state::State,
};
use ferrex_core::{
    api::types::{
        discovery::DiscoveryItem,
        home::{HomeRowKind, HomeRowState},
    },
    player_prelude::{ImageSize, MediaID, Priority},
};
use iced::{
    Element, Length,
    widget::{Id, Space, button, column, container, mouse_area, row, text},
};

pub fn content(state: &State) -> Element<'_, UiMessage> {
    let Some(snapshot) = runtime::layout::snapshot(state) else {
        let error = state.domains.ui.state.home_rows.layout.error.as_deref();
        let mut status =
            column![text(error.unwrap_or("Loading Home…"))].spacing(12);
        if error.is_some() {
            status = status.push(button("Retry").on_press(
                LibraryUiMessage::HomeRows(Message::RetryLayout).into(),
            ));
        }
        return container(status).padding(20).into();
    };
    let sizes = &state.domains.ui.state.size_provider;
    let layout = &state.domains.ui.state.scaled_layout;
    let specs = runtime::specs(state);
    let sections = geometry::sections(state, &specs);
    let viewport = runtime::vertical(state);
    let mut content = column![]
        .spacing(sizes.scale(16.0))
        .padding([sizes.scale(20.0), 0.0])
        .width(Length::Fill);
    let mut channels = Vec::new();
    let mut media = Vec::new();
    let mut rows = snapshot
        .wire()
        .rows
        .iter()
        .filter(|row| !row.hidden)
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row.position);
    for (section, measured) in rows.into_iter().zip(sections) {
        let geometry = row_geometry(state, section.kind);
        if measured.top + measured.height < viewport.start - measured.height
            || measured.top > viewport.end + measured.height
        {
            content = content.push(Space::new().height(measured.height));
            continue;
        }
        let key = runtime::row_key(&section.row_key);
        let slots = super::channel_slots_for_row(state, &section.row_key);
        let occurrences = snapshot.occurrences(section).collect::<Vec<_>>();
        let total = slots.len()
            + if section.kind == HomeRowKind::Channels {
                0
            } else {
                occurrences.len()
            };
        let display_state = runtime::display_state(state, section);
        if display_state == HomeRowState::Ready && total > 0 {
            if let Some(carousel) =
                state.domains.ui.state.carousel_registry.get(&key)
            {
                channels.extend(
                    slots.iter().map(|slot| (slot.clone(), slot.widget_id())),
                );
                media.extend(occurrences.iter().map(|(key, _)| {
                    (key.clone(), runtime::layout::desktop_slot_id(key))
                }));
                let mut carousel_layout = *layout;
                carousel_layout.row_height = geometry.card_height;
                let (info, see_all, disclosure) = row_header(state, section);
                let view = virtual_carousel::view::virtual_carousel_with_header(
                    key.clone(),
                    &section.title,
                    total,
                    carousel,
                    move |index| {
                        if let Some(slot) = slots.get(index) {
                            return Some(
                                container(source_channel_card(
                                    state,
                                    slot,
                                    section.kind
                                        == HomeRowKind::ContinueWatching,
                                    geometry,
                                ))
                                .width(geometry.card_width)
                                .height(geometry.card_height)
                                .into(),
                            );
                        }
                        let (occurrence, item) =
                            occurrences.get(index - slots.len())?;
                        Some(
                            container(source_media_card(
                                state,
                                occurrence,
                                item,
                                section.kind == HomeRowKind::ContinueWatching,
                                geometry,
                            ))
                            .id(runtime::layout::desktop_slot_id(occurrence))
                            .width(geometry.card_width)
                            .height(geometry.card_height)
                            .into(),
                        )
                    },
                    geometry::carousel_active(
                        state,
                        &key,
                        std::time::Instant::now(),
                    ),
                    &sizes.font,
                    &carousel_layout,
                    grid_constants::VERTICAL_SCROLLBAR_RESERVED_WIDTH,
                    info,
                    see_all,
                    disclosure,
                );
                content = content.push(container(view).height(measured.height));
                continue;
            }
        }
        let label = if display_state == HomeRowState::Unavailable {
            "This row is unavailable."
        } else if total > 0 {
            "Loading titles…"
        } else if section.kind == HomeRowKind::ContinueWatching {
            "Start a movie or episode. You can pick up where you left off here."
        } else {
            "Nothing here yet."
        };
        let (info, see_all, disclosure) = row_header(state, section);
        let mut heading = row![]
            .spacing(sizes.scale(8.0))
            .align_y(iced::Alignment::Center);
        if let Some(info) = info {
            heading = heading.push(info);
        }
        heading = heading
            .push(text(section.title.clone()).size(sizes.font.title))
            .push(Space::new().width(Length::Fill));
        if let Some(see_all) = see_all {
            heading = heading.push(see_all);
        }
        let mut status = column![heading].spacing(sizes.scale(12.0));
        if let Some(disclosure) = disclosure {
            status = status.push(disclosure);
        }
        status = status.push(
            text(label)
                .size(sizes.font.body)
                .color(theme::MediaServerTheme::TEXT_SECONDARY),
        );
        if total == 0 && section.kind == HomeRowKind::ContinueWatching {
            if let Some(destination) =
                shell_ui::destinations::browse_destination(state)
            {
                status = status.push(
                    button(text("Browse library").size(sizes.font.body))
                        .on_press(
                            UiShellMessage::SelectDestination(destination)
                                .into(),
                        )
                        .padding([sizes.spacing.sm, sizes.spacing.md])
                        .style(theme::Button::Primary.style()),
                );
            }
        }
        if display_state == HomeRowState::Unavailable {
            status = status.push(button("Retry").on_press(
                LibraryUiMessage::HomeRows(Message::RetryLayout).into(),
            ));
        }
        content = content.push(
            container(status)
                .padding([
                    0.0,
                    library_surface::view::content_inset(
                        state.window_size.width,
                        sizes.scale,
                    ),
                ])
                .height(measured.height),
        );
    }
    if let Some(error) = &state.domains.ui.state.home_rows.layout.error {
        content = content.push(
            row![
                text(error.clone()),
                button("Retry").on_press(
                    LibraryUiMessage::HomeRows(Message::RetryLayout).into()
                )
            ]
            .spacing(sizes.scale(12.0)),
        );
    }
    let scroll_id = match state.tab_manager.get_tab(TabId::Home) {
        Some(TabState::Home(home)) => home.focus.scrollable_id.clone(),
        _ => Id::unique(),
    };
    let scroll = min_thumb_scrollable(
        content,
        state
            .domains
            .settings
            .display
            .scrollbar_scroller_min_length_px,
    )
    .id(scroll_id)
    .on_scroll(|viewport| InteractionMessage::HomeScrolled(viewport).into())
    .scrollbar_config(
        grid_constants::VERTICAL_SCROLLBAR_WIDTH as f32,
        grid_constants::VERTICAL_SCROLLBAR_SCROLLER_WIDTH as f32,
        0.0,
    )
    .embed_scrollbar(0.0)
    .width(Length::Fill)
    .height(Length::Fill)
    .into();
    geometry::observe_desktop(state, channels, media, scroll)
}
pub(super) fn row_geometry(
    state: &State,
    kind: HomeRowKind,
) -> SurfaceGeometry {
    if kind == HomeRowKind::Channels {
        let size = channel_card::Layout::Desktop
            .size(&state.domains.ui.state.size_provider);
        return SurfaceGeometry {
            columns: 1,
            card_width: size.width,
            card_height: size.height,
            row_height: size.height,
            gap: 16.0 * state.domains.ui.state.scaled_layout.scale,
        };
    }
    layout_card_geometry(state, kind == HomeRowKind::ContinueWatching)
}
fn source_channel_card<'a>(
    state: &'a State,
    slot: &ChannelSlot,
    continue_watching: bool,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let card = super::channel_slot_card(state, slot);
    let status = super::channel_slot_status(state, slot);
    let unavailable = status == Some(ChannelCardStatus::Unavailable);
    let programme = |item: Option<
        &'a ferrex_player_api::channels::ChannelSummaryItemV1,
    >,
                     empty: &'static str| {
        if let Some(item) = item {
            let metadata = super::channel_programme_metadata(state, slot, item);
            if metadata.unavailable {
                channel_card::Programme::Status("Unavailable")
            } else {
                channel_card::Programme::Item(channel_card::Item {
                    title: &item.title,
                    series: metadata.series,
                    episode_code: metadata.episode_code,
                })
            }
        } else {
            channel_card::Programme::Status(empty)
        }
    };
    let (current, next) = if let Some(card) = card {
        let next_empty = if card.preview_stale {
            "Preview unavailable"
        } else if card.source_count == 0 {
            "No sources"
        } else if card.future_empty {
            "Nothing queued"
        } else {
            "No next item"
        };
        (
            programme(card.current, "No current item"),
            programme(card.next, next_empty),
        )
    } else {
        let label = if unavailable {
            "Unavailable"
        } else {
            "Loading…"
        };
        (
            channel_card::Programme::Status(label),
            channel_card::Programme::Status(label),
        )
    };
    let native_id = |action| {
        slot.action_id(action).unwrap_or_else(|| {
            Id::from(format!(
                "home-channel-unresolved:{}:{}:{action:?}",
                slot.row_key(),
                slot.channel_id()
            ))
        })
    };
    let focused = super::channel_focus(state).filter(|f| f.slot() == slot);
    let focus = match focused.map(|f| f.action) {
        Some(ChannelAction::Open) => channel_card::Focus::Body,
        Some(ChannelAction::PlayOrResume) => channel_card::Focus::Playback,
        None => channel_card::Focus::None,
    };
    let props = channel_card::Props {
        layout: channel_card::Layout::Desktop,
        title: card.map_or(
            if unavailable {
                "Channel unavailable"
            } else {
                "Channel"
            },
            |c| c.title,
        ),
        current,
        next,
        artwork: super::channel_artwork_presentation(state, slot),
        ids: channel_card::Ids {
            slot: slot.widget_id(),
            body: native_id(ChannelAction::Open),
            playback: native_id(ChannelAction::PlayOrResume),
        },
        open: super::channel_slot_action(state, slot, ChannelAction::Open),
        playback: super::channel_slot_action(
            state,
            slot,
            ChannelAction::PlayOrResume,
        )
        .map(|on_press| channel_card::Playback {
            label: if card.is_some_and(|c| c.current.is_some()) {
                channel_card::PlaybackLabel::Resume
            } else {
                channel_card::PlaybackLabel::Play
            },
            on_press,
        }),
        focus,
    };
    if continue_watching {
        channel_card::view_continue(
            props,
            runtime::channels::collage_artwork(state, slot),
            iced::Size::new(geometry.card_width, geometry.card_height),
            sizes,
            SurfaceTokens::from_sizes(sizes),
        )
    } else {
        channel_card::view(props, sizes, SurfaceTokens::from_sizes(sizes))
    }
}
/// Existing wide/reflection and portrait geometry, independently of Channels.
pub(super) fn layout_card_geometry(
    state: &State,
    wide: bool,
) -> SurfaceGeometry {
    let layout = &state.domains.ui.state.scaled_layout;
    if wide {
        let scale = layout.scale;
        // Continue cards have a two-line heading, progress and compact actions;
        // unlike discovery cards they do not need a reserved synopsis region.
        // Keep reflection behind those controls without an empty body pushing
        // subsequent Home rows below the viewport at larger interface scales.
        let card_height = (424.0_f32 * 0.41 + 192.0) * scale;
        SurfaceGeometry {
            columns: 1,
            card_width: 424.0 * scale,
            card_height,
            row_height: card_height + 16.0 * scale,
            gap: 16.0 * scale,
        }
    } else {
        SurfaceGeometry {
            columns: 1,
            card_width: layout.container_width,
            card_height: layout.row_height,
            row_height: layout.row_height + 16.0 * layout.scale,
            gap: layout.poster_gap,
        }
    }
}
fn source_media_card<'a>(
    state: &'a State,
    occurrence: &runtime::layout::OccurrenceKey,
    item: &DiscoveryItem,
    wide: bool,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let visit = runtime::layout::visit(state);
    let poster = runtime::layout::poster_key(visit, occurrence);
    if !runtime::layout::is_preview(state)
        && !runtime::layout::desktop_visible(state).contains(occurrence)
        && state.domains.ui.state.poster_menu_open.as_ref() != Some(&poster)
    {
        return Space::new()
            .width(geometry.card_width)
            .height(geometry.card_height)
            .into();
    }
    let command = |action| {
        actions::layout_message(
            state,
            visit,
            occurrence.clone(),
            poster.clone(),
            action,
        )
    };
    let details = command(Action::Details);
    let play = command(Action::Play);
    let layout = &state.domains.ui.state.scaled_layout;
    let hovered =
        state.domains.ui.state.hovered_media_id.as_ref() == Some(&poster);
    let (face, rotation) = if let Some(menu) =
        state.domains.ui.state.poster_menu_states.get(&poster)
    {
        (menu.face_from_angle(), Some(menu.angle))
    } else if state.domains.ui.state.poster_menu_open.as_ref() == Some(&poster)
    {
        (PosterFace::Back, Some(std::f32::consts::PI))
    } else {
        (PosterFace::Front, None)
    };
    let portrait = |width, height| {
        let mut image = image_for(*item.media_id.as_uuid())
            .iid(item.poster_iid)
            .skip_request(true)
            .request_size(ImageSize::Poster(if wide {
                library_surface::wide_images::poster_size(
                    state,
                    item.poster_iid,
                    layout.scale,
                )
            } else {
                state.domains.settings.display.library_poster_quality
            }))
            .display_size(width, height)
            .radius(layout.corner_radius)
            .animation_behavior(AnimationBehavior::default())
            .tight_bounds()
            .placeholder(if matches!(item.media_id, MediaID::Movie(_)) {
                lucide_icons::Icon::Film
            } else {
                lucide_icons::Icon::Tv
            })
            .priority(Priority::Visible)
            .is_hovered(hovered)
            .hover_scale_enabled(true)
            .carousel_key(runtime::row_key(&occurrence.row_key))
            .item_identity(
                poster
                    .item_identity
                    .clone()
                    .expect("layout occurrence identity"),
            )
            .face(face);
        if let Some(message) = &details {
            image = image.on_click(message.clone());
        }
        if let Some(message) = &play {
            image = image.on_play(message.clone());
        }
        if let Some(rotation) = rotation {
            image = image.rotation_y(rotation);
        }
        if let Some(progress) = item
            .watch
            .as_ref()
            .and_then(|w| w.progress)
            .filter(|p| p.is_finite())
        {
            image = image.progress(progress.clamp(0.0, 1.0));
        }
        let card: Element<'a, UiMessage> = mouse_area(Element::from(image))
            .on_enter(InteractionMessage::MediaHovered(poster.clone()).into())
            .on_exit(InteractionMessage::MediaUnhovered(poster.clone()).into())
            .into();
        if let Some(message) = &details {
            keyboard_action_with_id(
                card,
                message.clone(),
                layout.scale,
                Id::from(format!(
                    "desktop-home-details:{}",
                    occurrence.presentation_id()
                )),
            )
        } else {
            card
        }
    };
    if !wide {
        // Focus belongs to the artwork. Native captions stay outside that
        // action's bounds, just as in the TV presentation.
        let sizes = &state.domains.ui.state.size_provider;
        let metadata = item.subtitle.clone().unwrap_or_else(|| {
            item.release_year
                .map_or_else(String::new, |year| year.to_string())
        });
        return container(
            column![
                portrait(layout.poster_width, layout.poster_height),
                container(
                    text(item.title.clone())
                        .size(sizes.font.body)
                        .line_height(1.2)
                        .color(theme::MediaServerTheme::TEXT_PRIMARY)
                )
                .width(layout.poster_width)
                .height(sizes.font.body * 2.4)
                .clip(true),
                container(
                    text(metadata)
                        .size(sizes.font.caption)
                        .color(theme::MediaServerTheme::TEXT_SECONDARY)
                )
                .width(layout.poster_width)
                .height(sizes.font.caption * 1.3)
                .clip(true),
            ]
            .spacing(sizes.scale(4.0)),
        )
        .padding([sizes.scale(4.0), sizes.scale(4.0)])
        .width(geometry.card_width)
        .height(geometry.card_height)
        .into();
    }
    // The native shell is always measurable; the wide helper's eager artwork
    // lookup is constructed only after a real intersecting viewport receipt.
    let mut controls = row![].spacing(8.0 * layout.scale);
    for (label, action, message) in [
        ("Play", Action::Play, play.clone()),
        ("Details", Action::Details, details.clone()),
        ("Save", Action::Save, command(Action::Save)),
    ] {
        if let Some(message) = message {
            controls = controls.push(keyboard_action_with_id(
                button(text(label).size(14.0 * layout.scale))
                    .padding([6.0 * layout.scale, 10.0 * layout.scale])
                    .on_press(message.clone())
                    .style(
                        crate::domains::ui::views::components::primitives::ControlStyle::new(
                            &state.domains.ui.state.size_provider,
                        )
                        .contextual()
                        .button(
                            if matches!(action, Action::Play) {
                                crate::domains::ui::views::components::primitives::ControlRole::Primary
                            } else {
                                crate::domains::ui::views::components::primitives::ControlRole::Secondary
                            },
                            Default::default(),
                        ),
                    ),
                message,
                layout.scale,
                Id::from(format!(
                    "desktop-home-action:{}:{action:?}",
                    occurrence.presentation_id()
                )),
            ));
        }
    }
    let mut reading = column![].spacing(8.0 * layout.scale);
    if let Some(progress) = item
        .watch
        .as_ref()
        .and_then(|w| w.progress)
        .filter(|p| p.is_finite())
    {
        reading = reading.push(
            iced::widget::progress_bar(0.0..=1.0, progress.clamp(0.0, 1.0))
                .girth(4.0 * layout.scale),
        );
    }
    reading = reading.push(controls);
    let Some(authority) = runtime::layout::artwork_authority(state, occurrence)
    else {
        return Space::new().into();
    };
    let wide = library_surface::view::wide_discovery_card(
        state,
        &authority,
        &poster
            .item_identity
            .clone()
            .expect("layout occurrence identity"),
        item,
        geometry,
        Priority::Visible,
        reading.into(),
    );
    if matches!(face, PosterFace::Back) {
        iced::widget::stack![
            wide,
            container(portrait(152.0 * layout.scale, 228.0 * layout.scale))
                .center_x(geometry.card_width)
                .center_y(geometry.card_height)
        ]
        .into()
    } else {
        wide
    }
}

fn row_header<'a>(
    state: &'a State,
    section: &'a ferrex_core::api::types::home::HomeRow,
) -> (
    Option<Element<'a, UiMessage>>,
    Option<Element<'a, UiMessage>>,
    Option<Element<'a, UiMessage>>,
) {
    use crate::common::ui_utils::icon_text_with_size;
    use crate::domains::ui::views::components::primitives::hint_tooltip;
    use iced::widget::{scrollable, tooltip};
    let sizes = &state.domains.ui.state.size_provider;
    let Some(snapshot) = runtime::layout::snapshot(state) else {
        return (None, None, None);
    };
    let visit = runtime::layout::visit(state);
    let icon = |symbol, name: String, message: Message, id: String| {
        let message: UiMessage = LibraryUiMessage::HomeRows(message).into();
        let control = button(icon_text_with_size(symbol, sizes.scale(20.0)))
            .padding(sizes.scale(8.0))
            .style(theme::Button::HeaderIcon.style())
            .on_press(message.clone());
        hint_tooltip(
            keyboard_action_with_id(
                control,
                message,
                sizes.scale,
                Id::from(id),
            ),
            text(name).size(sizes.font.body),
            tooltip::Position::Bottom,
            sizes.scale,
        )
        .into()
    };
    let reason = section
        .reason
        .as_deref()
        .filter(|reason| !reason.trim().is_empty());
    let info = reason.map(|_| {
        icon(
            lucide_icons::Icon::Info,
            format!("About {}", section.title),
            Message::ToggleRowInfo {
                visit,
                snapshot: snapshot.key.clone(),
                row_key: section.row_key.clone(),
            },
            format!("home-row-info:{}", section.row_key),
        )
    });
    let see_all = (section.collection_id.is_some()
        && matches!(section.state, HomeRowState::Ready | HomeRowState::Empty))
    .then(|| {
        icon(
            lucide_icons::Icon::ArrowRight,
            format!("See all {}", section.title),
            Message::OpenRow {
                visit,
                snapshot: snapshot.key.clone(),
                row_key: section.row_key.clone(),
            },
            format!("home-row-all:{}", section.row_key),
        )
    });
    let disclosure = reason
        .filter(|_| runtime::row_info_open(state, &section.row_key))
        .map(|reason| {
            container(scrollable(
                text(reason)
                    .size(sizes.font.body)
                    .color(theme::MediaServerTheme::TEXT_SECONDARY),
            ))
            .padding([sizes.scale(12.0), sizes.scale(8.0)])
            .height(sizes.scale(64.0))
            .width(Length::Fill)
            .into()
        });
    (info, see_all, disclosure)
}
