//! Desktop Home aligns covers with the left edge of the heading. A glimpse
//! of the next cover at the right window edge shows that the row scrolls.
//! At the final stop the last cover meets that edge. If the left inset
//! would cut a cover, let that cover use as much of the margin as it needs.
//!
//! Keep the loading preview and navigation width (`runtime::rail_viewport`)
//! aligned with the heading. Revealing more of an already visible cover
//! must leave image demand and the distance moved by Next unchanged.
use super::{ChannelAction, ChannelSlot, channel_card};
use super::{
    actions::{self, Action},
    geometry,
    presentation::desktop_media_mode,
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
            library_surface::{self, SurfaceGeometry, ViewMode},
            virtual_carousel,
        },
        widgets::{
            image_for::ImageFor,
            keyboard_action::{Ring, keyboard_action_with_id},
            min_thumb_scrollable,
        },
    },
    infra::{constants::grid as grid_constants, design_tokens::SurfaceTokens},
    state::State,
};
use ferrex_core::{
    api::types::{
        discovery::DiscoveryItem,
        home::{HomeRowKind, HomeRowState},
    },
    player_prelude::{ImageSize, MediaID, Priority},
};
use ferrex_player_kit::{Icon, action, failed, word};
use iced::{
    Element, Length,
    widget::{Id, Space, button, column, container, mouse_area, row, text},
};

pub fn content(state: &State) -> Element<'_, UiMessage> {
    let Some(snapshot) = runtime::layout::snapshot(state) else {
        if state.domains.ui.state.home_rows.layout.error.is_none() {
            return crate::domains::ui::views::placeholders::library(state);
        }
        let kit = &state.domains.ui.state.size_provider.kit();
        let again = LibraryUiMessage::HomeRows(Message::RetryLayout);
        return failed(
            kit,
            "Home did not load",
            "Check the connection to the server and try again.",
        )
        .action(
            action(kit, "Try again")
                .id("home-retry")
                .on_press(again.into()),
        )
        .into();
    };
    let sizes = &state.domains.ui.state.size_provider;
    let inset = page_inset(state);
    let kit = &sizes.kit();
    let retry: UiMessage =
        LibraryUiMessage::HomeRows(Message::RetryLayout).into();
    let layout = &state.domains.ui.state.scaled_layout;
    let specs = runtime::specs(state);
    if specs.is_empty()
        && let Some(blank) = super::super::catalog::empty_home(state)
    {
        return container(blank)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(inset)
            .into();
    }
    let sections = geometry::sections(state, &specs);
    let viewport = runtime::vertical(state);
    let measurement = runtime::layout::desktop_measurement(state);
    let preview = runtime::layout::is_preview(state);
    let mut content = column![]
        .spacing(sizes.scale(16.0))
        .padding([sizes.scale(20.0), 0.0])
        .width(Length::Fill);
    let mut channels = Vec::new();
    let mut media = Vec::new();
    let mut rails = Vec::new();
    let rows = runtime::service_rows(state, snapshot);
    let service_count = rows.len();
    for (section, measured) in rows.into_iter().zip(&sections) {
        let geometry = section_geometry(state, section);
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
                section.displayed_len()
            };
        let display_state = runtime::display_state(state, section);
        if display_state == HomeRowState::Ready && total > 0 {
            if let Some(carousel) =
                state.domains.ui.state.carousel_registry.get(&key)
            {
                rails.push(carousel);
                channels.extend(
                    slots.iter().map(|slot| (slot.clone(), slot.widget_id())),
                );
                media.extend(occurrences.iter().map(|(key, _)| {
                    (key.clone(), runtime::layout::desktop_slot_id(key))
                }));
                // Keep the overscan slots measurable. Until the first receipt
                // (also on return from playback), only mount controls in the
                // estimated viewport. This never initiates an artwork read.
                let on_screen = measured.top < viewport.end
                    && measured.top + measured.height > viewport.start;
                let mut carousel_layout = *layout;
                carousel_layout.row_height = geometry.card_height;
                let (info, see_all, disclosure) = row_header(state, section);
                let view = virtual_carousel::view::virtual_carousel_with_header(
                    key.clone(),
                    &section.title,
                    total,
                    carousel,
                    move |index| {
                        use super::presentation::{RowMember, RowOrder};
                        let ordinal = match RowOrder::from_slot(slots.first())
                            .member(index)
                        {
                            RowMember::Media(ordinal) => ordinal,
                            RowMember::Channel(ordinal) => {
                                let slot = slots.get(ordinal)?;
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
                        };
                        use ferrex_core::api::types::home::HomeSlot;
                        let ordinal = match section.slot(ordinal)? {
                            HomeSlot::Catalog(at) => {
                                let qualified =
                                    super::super::catalog::attached_card(
                                        state,
                                        section,
                                        at,
                                        runtime::row_key(&section.row_key),
                                    );
                                return Some(
                                    container(qualified.unwrap_or_else(|| {
                                        Space::new().into()
                                    }))
                                    .width(geometry.card_width)
                                    .height(geometry.card_height)
                                    .into(),
                                );
                            }
                            HomeSlot::Video(at) => at,
                        };
                        let (occurrence, item) = occurrences.get(ordinal)?;
                        let display = if preview
                            || measurement.is_some_and(|visible| {
                                visible.contains(occurrence)
                            }) {
                            CardDisplay::Visible
                        } else if measurement.is_none() && on_screen {
                            let x = index as f32
                                * (carousel.item_width + carousel.item_spacing)
                                - carousel.scroll_x;
                            if x < carousel.viewport_width
                                && x + carousel.item_width > 0.0
                            {
                                CardDisplay::Initial
                            } else {
                                CardDisplay::Slot
                            }
                        } else {
                            CardDisplay::Slot
                        };
                        Some(
                            container(source_media_card(
                                state,
                                occurrence,
                                item,
                                display,
                                desktop_media_mode(section.kind),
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
                    virtual_carousel::view::HomeHeader {
                        sizes,
                        page_inset: inset,
                        info,
                        see_all,
                        disclosure,
                    },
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
        // The height of the row is known before it is drawn, and has no room
        // for a button below the words.
        let retry = (display_state == HomeRowState::Unavailable).then(|| {
            action(kit, "Try again")
                .bare()
                .icon(Icon::RefreshCw)
                .id(format!("home-row-retry:{}", section.row_key))
                .on_press(retry.clone())
        });
        let words = row![text(label).size(sizes.font.body).color(word::soft())];
        status = status.push(
            words
                .push(retry)
                .spacing(sizes.scale(14.0))
                .align_y(iced::Alignment::Center),
        );
        if total == 0
            && section.kind == HomeRowKind::ContinueWatching
            && let Some(destination) =
                shell_ui::destinations::browse_destination(state)
        {
            let browse = UiShellMessage::SelectDestination(destination);
            status = status.push(
                action(kit, "Browse library")
                    .lead()
                    .id("home-browse-library")
                    .on_press(browse.into()),
            );
        }
        content = content.push(
            container(status)
                .padding([0.0, inset])
                .height(measured.height),
        );
    }
    let mut appended = sections.iter().zip(&specs).skip(service_count);
    for (index, shelf) in
        super::super::catalog::home_rows(state).iter().enumerate()
    {
        if shelf.titles.is_empty() {
            continue;
        }
        let Some((measured, spec)) = appended.next() else {
            break;
        };
        let key = &spec.key.carousel;
        let Some(carousel) = state.domains.ui.state.carousel_registry.get(key)
        else {
            content = content.push(Space::new().height(measured.height));
            continue;
        };
        if measured.top + measured.height < viewport.start - measured.height
            || measured.top > viewport.end + measured.height
        {
            content = content.push(Space::new().height(measured.height));
            continue;
        }
        rails.push(carousel);
        let mut layout = *layout;
        layout.row_height = spec.geometry.card_height;
        let source = key.clone();
        let carousel = virtual_carousel::view::virtual_carousel_with_header(
            key.clone(),
            &shelf.label,
            shelf.titles.len(),
            carousel,
            move |slot| {
                super::super::catalog::home_card(
                    state,
                    index,
                    slot,
                    source.clone(),
                )
            },
            geometry::carousel_active(state, key, std::time::Instant::now()),
            &sizes.font,
            &layout,
            virtual_carousel::view::HomeHeader {
                sizes,
                page_inset: inset,
                info: None,
                see_all: super::super::catalog::home_more(state, index),
                disclosure: None,
            },
        );
        content = content.push(container(carousel).height(measured.height));
    }
    let scroll_id = match state.tab_manager.get_tab(TabId::Home) {
        Some(TabState::Home(home)) => home.focus.scrollable_id.clone(),
        _ => Id::unique(),
    };
    // Float the vertical thumb over the artwork. An embedded track would
    // shorten every horizontal viewport, even when the thumb is hidden.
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
    .width(Length::Fill)
    .height(Length::Fill)
    .into();
    geometry::observe_desktop(state, channels, media, rails, scroll)
}
pub(super) fn section_geometry(
    state: &State,
    row: &ferrex_core::api::types::home::HomeRow,
) -> SurfaceGeometry {
    let mut geometry = row_geometry(state, row.kind);
    if row.items.is_empty()
        && !row.catalog_entries().is_empty()
        && row
            .catalog_entries()
            .iter()
            .all(|item| item.summary.kind.starts_with("music."))
    {
        let layout = &state.domains.ui.state.scaled_layout;
        let delta = layout.poster_height - layout.poster_width;
        geometry.card_height -= delta;
        geometry.row_height -= delta;
    }
    geometry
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
    layout_card_geometry(state, desktop_media_mode(kind))
}
fn source_channel_card<'a>(
    state: &'a State,
    slot: &ChannelSlot,
    continue_watching: bool,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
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
        content: channel_card::Content::from_slot(state, slot),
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
        ),
        focus,
        corner: library_surface::view::corner(state),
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
        channel_card::view(
            props,
            super::channel_artwork_presentation(state, slot),
            sizes,
            SurfaceTokens::from_sizes(sizes),
        )
    }
}
pub(super) fn page_inset(state: &State) -> f32 {
    library_surface::view::content_inset(
        state.window_size.width,
        state.domains.ui.state.size_provider.scale,
    )
}

/// Existing wide/reflection and portrait geometry, independently of Channels.
pub(in crate::domains::ui) fn layout_card_geometry(
    state: &State,
    mode: ViewMode,
) -> SurfaceGeometry {
    let layout = &state.domains.ui.state.scaled_layout;
    if mode == ViewMode::Wide {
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
        // Keep the grid's stride, putting its effect padding between covers.
        // Home uses tight artwork bounds. Including padding on the ends
        // would shift the first cover and let Next scroll past the last one.
        SurfaceGeometry {
            columns: 1,
            card_width: layout.poster_width,
            card_height: layout.row_height,
            row_height: layout.row_height + 16.0 * layout.scale,
            gap: layout.poster_gap + 2. * layout.h_animation_padding,
        }
    }
}
enum CardDisplay {
    Slot,
    Initial,
    Visible,
}

fn source_media_card<'a>(
    state: &'a State,
    occurrence: &runtime::layout::OccurrenceKey,
    item: &DiscoveryItem,
    display: CardDisplay,
    mode: ViewMode,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let slot = || {
        Space::new()
            .width(geometry.card_width)
            .height(geometry.card_height)
            .into()
    };
    match mode {
        ViewMode::Wide => {
            if matches!(display, CardDisplay::Slot) {
                return slot();
            }
            continue_card(state, occurrence, item, display, geometry)
        }
        ViewMode::Posters => {
            let poster = runtime::layout::poster_key(
                runtime::layout::visit(state),
                occurrence,
            );
            if matches!(display, CardDisplay::Slot)
                && state.domains.ui.state.poster_menu_open.as_ref()
                    != Some(&poster)
            {
                return slot();
            }
            poster_card(state, occurrence, item, poster, geometry)
        }
    }
}

fn poster_card<'a>(
    state: &'a State,
    occurrence: &runtime::layout::OccurrenceKey,
    item: &DiscoveryItem,
    poster: crate::infra::shader_widgets::poster::PosterInstanceKey,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let ui = &state.domains.ui.state;
    let layout = &ui.scaled_layout;
    let command = |action| {
        actions::poster_action(
            state,
            runtime::layout::visit(state),
            occurrence,
            action,
        )
    };
    let details = command(Action::Details);
    let mut image = ImageFor::for_instance(poster.clone())
        .iid(item.poster_iid)
        .skip_request(true)
        .request_size(ImageSize::Poster(
            state.domains.settings.display.library_poster_quality,
        ))
        .display_size(layout.poster_width, layout.poster_height)
        .radius(layout.corner_radius)
        .with_animation_config(&state.runtime_config.animation_config())
        .tight_bounds()
        .placeholder(if matches!(item.media_id, MediaID::Movie(_)) {
            lucide_icons::Icon::Film
        } else {
            lucide_icons::Icon::Tv
        })
        .priority(Priority::Visible)
        .is_hovered(ui.hovered_media_id.as_ref() == Some(&poster))
        .reduce_motion(state.domains.settings.display.reduce_poster_motion);
    if let Some(message) = command(Action::Play) {
        image = image.on_play(message);
    }
    if let Some(progress) = item
        .watch
        .as_ref()
        .and_then(|w| w.progress)
        .filter(|p| p.is_finite())
    {
        image = image.progress(progress.clamp(0., 1.));
    }
    // A preview can show a turned poster without granting a library action.
    let (mut image, menu) = image.desktop_poster(state);
    if let Some(message) = &details {
        image = image.on_click(message.clone());
    }
    let target = details.map(|message| {
        let id = Id::from(format!(
            "desktop-home-details:{}",
            occurrence.presentation_id()
        ));
        // At either end of the row an outer focus ring would be clipped.
        let ring = Ring::Cover {
            height: layout.poster_height,
            corner: layout.corner_radius,
        };
        (id, message, menu, ring)
    });
    let artwork = mouse_area(image.artwork(true))
        .on_enter(InteractionMessage::MediaHovered(poster.clone()).into())
        .on_exit(InteractionMessage::MediaUnhovered(poster).into());
    let metadata = item.subtitle.clone().unwrap_or_else(|| {
        item.release_year
            .map_or_else(String::new, |year| year.to_string())
    });
    let caption = library_surface::card_text::caption(
        Some(library_surface::card_text::cache(state)),
        item.title.clone(),
        metadata,
        layout.scale,
        library_surface::card_text::Treatment::Label,
    );
    container(library_surface::card_text::poster(
        artwork,
        caption,
        layout.poster_width,
        layout.scale,
        target,
    ))
    .padding([ui.size_provider.scale(4.), 0.])
    .width(geometry.card_width)
    .height(geometry.card_height)
    .into()
}

fn continue_card<'a>(
    state: &'a State,
    occurrence: &runtime::layout::OccurrenceKey,
    item: &DiscoveryItem,
    display: CardDisplay,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let Some(authority) = runtime::layout::artwork_authority(state, occurrence)
    else {
        return Space::new().into();
    };
    let id = occurrence.presentation_id();
    let mut controls =
        row![].spacing(state.domains.ui.state.size_provider.scale(8.));
    use library_surface::WideAction;
    for (action, label) in [
        (WideAction::Play, "Play"),
        (WideAction::Details, "Details"),
        (WideAction::Save, "Save"),
    ] {
        if let Some(message) = actions::wide_action(state, occurrence, action) {
            controls = controls.push(library_surface::view::wide_action(
                state,
                format!("desktop-home-action:{id}:{action:?}"),
                label,
                action == WideAction::Play,
                message,
            ));
        }
    }
    if let Some(finish) = actions::finish_action(state, occurrence) {
        controls = controls.push(library_surface::view::wide_action(
            state,
            format!("desktop-home-action:{id}:Finish"),
            "Finish",
            false,
            finish,
        ));
    }
    let controls = controls.wrap();
    let scale = state.domains.ui.state.scaled_layout.scale;
    let mut reading = column![].spacing(8.0 * scale);
    if let Some(progress) = item
        .watch
        .as_ref()
        .and_then(|w| w.progress)
        .filter(|p| p.is_finite())
    {
        reading = reading.push(
            iced::widget::progress_bar(0.0..=1.0, progress.clamp(0.0, 1.0))
                .style(theme::Progress::style())
                .girth(4.0 * scale),
        );
    }
    library_surface::view::wide_discovery_card(
        state,
        &authority,
        &id,
        item,
        geometry,
        matches!(display, CardDisplay::Visible).then_some(Priority::Visible),
        reading.push(controls).into(),
    )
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
            .style(theme::Button::Icon.style())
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
                text(reason).size(sizes.font.body).color(word::soft()),
            ))
            .padding([sizes.scale(12.0), sizes.scale(8.0)])
            .height(sizes.scale(64.0))
            .width(Length::Fill)
            .into()
        });
    (info, see_all, disclosure)
}
