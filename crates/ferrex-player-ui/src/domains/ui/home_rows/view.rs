//! Existing native carousel/poster composition fed by bounded Home identities.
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
            library_surface::card_summaries,
            virtual_carousel,
        },
        widgets::{image_for, min_thumb_scrollable},
    },
    infra::{
        constants::grid as grid_constants,
        shader_widgets::poster::{PosterFace, animation::AnimationBehavior},
    },
    state::State,
};
use ferrex_core::player_prelude::{ImageSize, MediaID, Priority};
use iced::{
    Element, Length,
    widget::{Space, button, column, container, mouse_area, text},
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
