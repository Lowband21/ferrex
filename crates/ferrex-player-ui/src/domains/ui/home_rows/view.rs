//! Existing native carousel/poster composition fed by bounded Home identities.
use super::{ChannelAction, ChannelCardStatus, ChannelSlot, channel_card};
use super::{
    actions::{self, Action},
    demand::RowKey,
    geometry::{self, Kind},
    presentation::series_caption,
    runtime::{self, Message},
};
use crate::{
    domains::ui::{
        interaction_ui::InteractionMessage,
        library_ui::LibraryUiMessage,
        messages::UiMessage,
        tabs::{TabId, TabState},
        theme,
        views::{
            grid::{cards::truncate, macros::parse_hex_color},
            library_surface::{self, SurfaceGeometry, card_summaries},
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
    widget::{
        Id, Space, button, column, container, mouse_area, row, scrollable, text,
    },
};

fn retry(key: Option<RowKey>) -> UiMessage {
    LibraryUiMessage::HomeRows(Message::Retry(key)).into()
}
fn card<'a>(
    state: &'a State,
    key: &RowKey,
    index: usize,
) -> Option<Element<'a, UiMessage>> {
    let member = runtime::member(state, key, index)?;
    let poster = member.poster_key(
        runtime::controller(state).rows.visit(),
        key.carousel.clone(),
        &key.query,
    );
    let summary = card_summaries::lookup(
        state,
        member.card.media_id,
        Some(member.card.library_id),
    )
    .and_then(|card| card.summary);
    let layout = &state.domains.ui.state.scaled_layout;
    let hovered =
        state.domains.ui.state.hovered_media_id.as_ref() == Some(&poster);
    let iid = summary.as_ref().and_then(|s| s.poster_iid);
    let mut image = image_for(*member.card.media_id.as_uuid())
        .iid(iid)
        // The bounded Home viewport planner owns image demand.
        .skip_request(true)
        .request_size(ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ))
        .display_size(layout.poster_width, layout.poster_height)
        .radius(layout.corner_radius)
        .animation_behavior(AnimationBehavior::default())
        .placeholder(if matches!(member.card.media_id, MediaID::Movie(_)) {
            lucide_icons::Icon::Film
        } else {
            lucide_icons::Icon::Tv
        })
        .priority(Priority::Visible)
        .is_hovered(hovered)
        .hover_scale_enabled(false)
        .carousel_key(key.carousel.clone())
        .item_identity(poster.item_identity.clone().unwrap())
        .on_play(actions::message(poster.clone(), Action::Play))
        .on_click(actions::message(poster.clone(), Action::Details));
    if let Some(summary) = summary {
        image = image.title(truncate(&mut summary.title.clone()));
        let meta = match member.card.media_id {
            MediaID::Series(_) => series_caption(
                summary.available_seasons,
                summary.number_of_seasons,
            ),
            _ => summary
                .year
                .map_or_else(String::new, |year| year.to_string()),
        };
        image = image.meta(meta);
        if let Some(color) = summary
            .theme_color
            .as_deref()
            .and_then(|hex| parse_hex_color(hex).ok())
        {
            image = image.theme_color(color);
            if matches!(member.card.media_id, MediaID::Movie(_)) {
                image = image.progress_color(color);
            }
        }
    } else {
        image = image.title("...");
    }
    if let Some(progress) = member.watch.and_then(|watch| watch.progress) {
        image = image.progress(progress);
    }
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
    image = image.face(face);
    if let Some(rotation) = rotation {
        image = image.rotation_y(rotation);
    }
    Some(
        mouse_area(Element::from(image))
            .on_enter(InteractionMessage::MediaHovered(poster.clone()).into())
            .on_exit(InteractionMessage::MediaUnhovered(poster).into())
            .into(),
    )
}
pub fn content(state: &State) -> Element<'_, UiMessage> {
    if runtime::layout::snapshot(state)
        .is_some_and(|s| s.wire().schema_version == 2)
    {
        return source_rows(state);
    }
    match card_summaries::home_support(state) {
        Some(true) => {}
        capability => {
            let error = card_summaries::capability_error(state);
            let label = error.unwrap_or(if capability == Some(false) {
                "Home browsing is unavailable on this server."
            } else {
                "Loading titles…"
            });
            let mut content = column![text(label)].spacing(12);
            if capability == Some(false) || error.is_some() {
                content =
                    content.push(button("Check again").on_press(retry(None)));
            }
            return container(content).padding(20).into();
        }
    }
    iced::widget::responsive(move |size| rows(state, size.width)).into()
}
fn rows(state: &State, width: f32) -> Element<'_, UiMessage> {
    let layout = &state.domains.ui.state.scaled_layout;
    let fonts = &state.domains.ui.state.size_provider.font;
    let mut content = column![]
        .spacing(30.0 * layout.scale)
        .padding([20.0 * layout.scale, 0.0])
        .width(Length::Fill);
    let vertical = runtime::vertical(state);
    let specs = runtime::specs(state);
    let sections = geometry::sections(state, &specs, width);
    let mut measured = Vec::new();
    let constructed = geometry::constructed_sections(&sections, &vertical);
    for (index, (spec, section)) in specs.into_iter().zip(&sections).enumerate()
    {
        if constructed.binary_search(&index).is_err() {
            // Preserve section geometry without constructing image widgets or
            // probing summaries for rows outside the vertical viewport.
            content = content
                .push(Space::new().height(Length::Fixed(section.height)));
            continue;
        }
        measured.push((index, section.descriptor.clone()));
        let count = runtime::controller(state).rows.count(&spec.key);
        if let Some(total) = count.total()
            && let Some(vc) = state
                .domains
                .ui
                .state
                .carousel_registry
                .get(&spec.key.carousel)
        {
            let Kind::Carousel { active } = section.descriptor.kind else {
                unreachable!()
            };
            let key = spec.key.clone();
            let carousel = virtual_carousel::virtual_carousel(
                spec.key.carousel.clone(),
                spec.title,
                total,
                vc,
                move |index| {
                    card(state, &key, index).or_else(|| {
                        Some(
                            Space::new()
                                .width(Length::Fixed(layout.container_width))
                                .height(Length::Fixed(layout.row_height))
                                .into(),
                        )
                    })
                },
                active,
                fonts,
                layout,
                grid_constants::VERTICAL_SCROLLBAR_RESERVED_WIDTH,
            );
            let section: Element<'_, UiMessage> =
                if runtime::controller(state).rows.retry_required(&spec.key) {
                    let overlay = container(
                        button("Retry row")
                            .on_press(retry(Some(spec.key.clone()))),
                    )
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(iced::alignment::Horizontal::Right)
                    .align_y(iced::alignment::Vertical::Bottom)
                    .padding(layout.min_viewport_padding());
                    iced::widget::stack![carousel, overlay].into()
                } else {
                    carousel
                };
            content = content.push(section);
        } else {
            let Kind::Status {
                label,
                retry: can_retry,
            } = section.descriptor.kind
            else {
                unreachable!()
            };
            let mut status = column![
                text(spec.title).size(fonts.title),
                text(label).color(theme::MediaServerTheme::TEXT_SECONDARY)
            ]
            .spacing(10.0 * layout.scale);
            if can_retry {
                status = status.push(
                    button("Retry").on_press(retry(Some(spec.key.clone()))),
                );
            }
            content = content.push(
                container(status).padding([0.0, layout.min_viewport_padding()]),
            );
        }
    }
    let scroll = match state.tab_manager.get_tab(TabId::Home) {
        Some(TabState::Home(tab)) => tab.focus.scrollable_id.clone(),
        _ => iced::widget::Id::unique(),
    };
    min_thumb_scrollable(
        geometry::observe(state, width, measured, content.into()),
        state
            .domains
            .settings
            .display
            .scrollbar_scroller_min_length_px,
    )
    .id(scroll)
    .on_scroll(|viewport| InteractionMessage::HomeScrolled(viewport).into())
    .scrollbar_config(
        grid_constants::VERTICAL_SCROLLBAR_WIDTH as f32,
        grid_constants::VERTICAL_SCROLLBAR_SCROLLER_WIDTH as f32,
        0.0,
    )
    .embed_scrollbar(0.0)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// The source-aware read owns every displayed row and its order. Channel UUIDs
/// never enter the media renderer, catalogue index or poster action actor.
fn source_rows(state: &State) -> Element<'_, UiMessage> {
    let Some(snapshot) = runtime::layout::snapshot(state) else {
        return Space::new().into();
    };
    let sizes = &state.domains.ui.state.size_provider;
    let mut content = column![]
        .spacing(sizes.scale(30.0))
        .padding([sizes.scale(20.0), sizes.scale(24.0)])
        .width(Length::Fill);
    let mut channels = Vec::new();
    let mut media = Vec::new();
    let mut sections = snapshot
        .wire()
        .rows
        .iter()
        .filter(|r| !r.hidden)
        .collect::<Vec<_>>();
    sections.sort_by_key(|r| r.position);
    for section in sections {
        let mut body =
            column![text(section.title.clone()).size(sizes.font.title)]
                .spacing(sizes.scale(12.0))
                .width(Length::Fill);
        if section.kind == HomeRowKind::Channels {
            let selected = super::configured_channels(state);
            let slots = super::configured_channel_slots(state);
            if section.state == HomeRowState::Ready
                && selected.is_some()
                && !slots.is_empty()
            {
                let mut cards = row![].spacing(sizes.scale(16.0));
                for slot in slots {
                    let id = slot.widget_id();
                    cards = cards.push(source_channel_card(state, &slot));
                    channels.push((slot, id));
                }
                let id = selected.expect("selected row").scrollable_id();
                body = body.push(scrollable(cards).id(id).direction(
                    scrollable::Direction::Horizontal(
                        scrollable::Scrollbar::new(),
                    ),
                ));
            } else {
                let label = if selected.is_none() {
                    "Loading channels…"
                } else if section.state == HomeRowState::Unavailable {
                    "Channels unavailable"
                } else {
                    "No channels selected"
                };
                body = body.push(
                    text(label).color(theme::MediaServerTheme::TEXT_SECONDARY),
                );
            }
        } else if section.state == HomeRowState::Ready
            && !section.items.is_empty()
        {
            let wide = section.kind == HomeRowKind::ContinueWatching;
            let geometry = layout_card_geometry(state, wide);
            let mut cards = row![].spacing(geometry.gap);
            for (key, item) in snapshot.occurrences(section) {
                let id = runtime::layout::desktop_slot_id(&key);
                let card = source_media_card(state, &key, item, wide, geometry);
                cards = cards.push(
                    container(card)
                        .id(id.clone())
                        .width(geometry.card_width)
                        .height(geometry.card_height),
                );
                media.push((key, id));
            }
            body = body.push(
                scrollable(cards)
                    .id(Id::from(format!(
                        "desktop-home-row:{}",
                        section.row_key
                    )))
                    .direction(scrollable::Direction::Horizontal(
                        scrollable::Scrollbar::new(),
                    )),
            );
        } else {
            let label = match section.state {
                HomeRowState::Unavailable => "This row is unavailable.",
                HomeRowState::Hidden => continue,
                _ => "Nothing here yet.",
            };
            body = body.push(
                text(label).color(theme::MediaServerTheme::TEXT_SECONDARY),
            );
        }
        content = content.push(body);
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
    let scroll: Element<'_, UiMessage> = min_thumb_scrollable(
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
fn source_channel_card<'a>(
    state: &'a State,
    slot: &ChannelSlot,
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
    channel_card::view(
        channel_card::Props {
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
        },
        sizes,
        SurfaceTokens::from_sizes(sizes),
    )
}
/// Existing wide/reflection and portrait geometry, independently of Channels.
pub(super) fn layout_card_geometry(
    state: &State,
    wide: bool,
) -> SurfaceGeometry {
    let layout = &state.domains.ui.state.scaled_layout;
    if wide {
        let scale = layout.scale;
        SurfaceGeometry {
            columns: 1,
            card_width: 424.0 * scale,
            card_height: (424.0_f32 * 0.41 + 290.0) * scale,
            row_height: (424.0_f32 * 0.41 + 306.0) * scale,
            gap: 16.0 * scale,
        }
    } else {
        SurfaceGeometry {
            columns: 1,
            card_width: layout.poster_width,
            card_height: layout.row_height,
            row_height: layout.row_height + 16.0 * layout.scale,
            gap: 16.0 * layout.scale,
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
    if !runtime::layout::desktop_visible(state).contains(occurrence)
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
            .title(item.title.clone())
            .meta(item.subtitle.clone().unwrap_or_else(|| {
                item.release_year
                    .map_or_else(String::new, |y| y.to_string())
            }))
            .placeholder(if matches!(item.media_id, MediaID::Movie(_)) {
                lucide_icons::Icon::Film
            } else {
                lucide_icons::Icon::Tv
            })
            .priority(Priority::Visible)
            .is_hovered(hovered)
            .hover_scale_enabled(false)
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
        return portrait(geometry.card_width, layout.poster_height);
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
                button(label).on_press(message.clone()),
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
    let Some(authority) = runtime::layout::authority(state, occurrence) else {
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
