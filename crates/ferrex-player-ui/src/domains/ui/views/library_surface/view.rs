use super::model::*;
use crate::{
    common::messages::ContentTaskAuthority,
    domains::ui::{messages::UiMessage, theme},
    state::State,
};
use ferrex_core::{
    api::types::discovery::DiscoveryItem,
    player_prelude::{MediaID, Priority},
};
use iced::{
    Element, Length,
    widget::{Space, Stack, button, column, container, row, scrollable},
};

/// Home and Browse share hierarchy, spacing and keyboard targets. Each
/// surface still supplies its qualified action and presentation identity.
pub(crate) fn wide_action<'a>(
    state: &'a State,
    id: String,
    label: &'static str,
    primary: bool,
    message: UiMessage,
) -> Element<'a, UiMessage> {
    use crate::domains::ui::{
        views::components::primitives::{ControlRole, ControlStyle},
        widgets::keyboard_action::media_action,
    };
    let sizes = &state.domains.ui.state.size_provider;
    let role = if primary {
        ControlRole::Primary
    } else {
        ControlRole::Secondary
    };
    let text = iced::widget::text(label)
        .size(sizes.scale(14.))
        .font(iced::Font {
            weight: iced::font::Weight::Medium,
            ..iced::Font::with_name("Inter")
        })
        .wrapping(iced::widget::text::Wrapping::None);
    let mut content = row![]
        .spacing(sizes.scale(6.))
        .align_y(iced::Alignment::Center);
    if primary {
        content = content.push(crate::common::ui_utils::icon_text_with_size(
            lucide_icons::Icon::Play,
            sizes.scale(15.),
        ));
    }
    let control = button(content.push(text))
        .padding([sizes.scale(9.), sizes.scale(12.)])
        .on_press(message.clone())
        .style(ControlStyle::desktop(sizes).button(role, Default::default()));
    media_action(
        control,
        message,
        sizes.scale,
        id,
        primary.then(|| {
            use super::super::components::primitives::control;
            control::action_foreground(control::desktop_primary(sizes))
        }),
    )
}

/// A landscape card keeps its playback controls and row height. The corner
/// lifts a portrait out of the card to display the same menu as the grid.
pub(crate) fn turnable_wide<'a>(
    state: &'a State,
    content: Element<'a, UiMessage>,
    key: crate::infra::shader_widgets::poster::PosterInstanceKey,
    poster_iid: Option<uuid::Uuid>,
    geometry: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    use crate::{
        common::ui_utils::icon_text_with_size,
        domains::ui::{
            menu::{DesktopMenu, PosterMenuMessage},
            views::components::primitives::hint_tooltip,
            widgets::{image_for, keyboard_action::media_action_with_menu},
        },
        infra::shader_widgets::poster::PosterFace,
    };
    use ferrex_core::player_prelude::ImageSize;
    use iced::widget::{mouse_area, text, tooltip};
    use lucide_icons::Icon;
    if state.interface_mode.is_tenfoot() {
        return content;
    }
    let ui = &state.domains.ui.state;
    let scale = ui.size_provider.scale;
    let open = ui.poster_menu_open.as_ref() == Some(&key);
    let menu = DesktopMenu::new(state, key.clone());
    let mut stack = Stack::new().push(content);
    if open {
        let (face, angle) = ui
            .poster_menu_states
            .get(&key)
            .map_or((PosterFace::Back, std::f32::consts::PI), |menu| {
                (menu.face_from_angle(), menu.angle)
            });
        let height =
            (geometry.card_height - 22. * scale).clamp(1., 248. * scale);
        let mut art = image_for(key.media_id)
            .iid(poster_iid)
            .skip_request(true)
            .request_size(ImageSize::Poster(super::wide_images::poster_size(
                state, poster_iid, scale,
            )))
            .display_size(height / 1.5, height)
            .with_animation_config(&state.runtime_config.animation_config())
            .reduce_motion(state.domains.settings.display.reduce_poster_motion)
            .desktop_menu(menu.selected)
            .unavailable(ui.home_rows.actions.unavailable(&key))
            .hover_scale_enabled(false)
            .tight_bounds()
            .face(face)
            .rotation_y(angle);
        if let Some(identity) = &key.item_identity {
            art = art.item_identity(identity.clone());
        }
        if let Some(carousel) = key.carousel_key.clone() {
            art = art.carousel_key(carousel);
        }
        let scrim = container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(iced::Color::from_rgba8(2, 9, 14, 0.8).into()),
                border: iced::border::rounded(8. * scale),
                ..Default::default()
            });
        stack = stack
            .push(mouse_area(scrim).on_press(UiMessage::PosterMenu(
                PosterMenuMessage::Close(key.clone()),
            )))
            .push(container(art).center(Length::Fill));
    }
    let (icon, hint, action) = if open {
        (
            Icon::X,
            "Show poster",
            PosterMenuMessage::Close(key.clone()),
        )
    } else {
        (
            Icon::Waypoints,
            "Turn over for Connections",
            PosterMenuMessage::ShowConnections(key.clone()),
        )
    };
    let action = UiMessage::PosterMenu(action);
    let corner = button(icon_text_with_size(icon, 18. * scale))
        .padding(10. * scale)
        .style(move |_, status| button::Style {
            background: Some(iced::Color::from_rgba8(4, 16, 21, 0.94).into()),
            text_color: theme::MediaServerTheme::ACCENT,
            border: iced::Border {
                width: if status == button::Status::Hovered {
                    1.5 * scale
                } else {
                    0.
                },
                color: theme::MediaServerTheme::ACCENT,
                radius: (20. * scale).into(),
            },
            ..Default::default()
        })
        .on_press(action.clone());
    let action = media_action_with_menu(
        corner,
        action,
        scale,
        format!("wide-turn:{key:?}"),
        None,
        Some(menu),
    );
    let corner = hint_tooltip(
        action,
        text(hint).size(14. * scale),
        tooltip::Position::Bottom,
        scale,
    );
    stack
        .push(
            container(corner)
                .padding(9. * scale)
                .align_right(Length::Fill),
        )
        .into()
}

pub(crate) fn wide_art_height(geometry: SurfaceGeometry, scale: f32) -> f32 {
    (geometry.card_width * 0.41)
        .clamp(130.0 * scale, 220.0 * scale)
        .min((geometry.card_height - 236.0 * scale).max(1.0))
}

/// Bounded row virtualization shared by ordinary library and collection results.
pub fn surface<'a, Message: Clone + 'a>(
    items: &[LibraryCard],
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    render_card: impl Fn(LibraryCard, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    surface_inset(items, retained, geometry, 0.0, render_card, on_scroll)
}

/// Keep viewport scrollbars at the window edge while insetting only content.
pub fn surface_inset<'a, Message: Clone + 'a>(
    items: &[LibraryCard],
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    inset: f32,
    render_card: impl Fn(LibraryCard, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    surface_indexed_inset(
        items.len(),
        retained,
        geometry,
        inset,
        |index, geometry| render_card(items[index].clone(), geometry),
        on_scroll,
    )
}

/// Render retained ordered positions without hydrating or allocating offscreen cards.
pub(crate) fn surface_indexed_inset<'a, Message: Clone + 'a>(
    count: usize,
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    inset: f32,
    render_card: impl Fn(usize, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    surface_indexed_window(
        count,
        retained,
        geometry,
        inset,
        None,
        render_card,
        on_scroll,
    )
}

pub(crate) fn surface_indexed_window<'a, Message: Clone + 'a>(
    count: usize,
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    inset: f32,
    window: Option<f32>,
    render_card: impl Fn(usize, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    let visible = geometry.visible(count, retained);
    let first_row = visible.start / geometry.columns;
    let end_row = visible.end.div_ceil(geometry.columns);
    let total_rows = count.div_ceil(geometry.columns);
    let mut content =
        column![Space::new().height(first_row as f32 * geometry.row_height)]
            .spacing(0);
    for row_index in first_row..end_row {
        let mut cards = row![].spacing(geometry.gap);
        for index in row_index * geometry.columns
            ..((row_index + 1) * geometry.columns).min(count)
        {
            cards = cards.push(
                container(render_card(index, geometry))
                    .width(geometry.card_width)
                    .height(geometry.card_height),
            );
        }
        let full_width = geometry.columns as f32 * geometry.card_width
            + geometry.columns.saturating_sub(1) as f32 * geometry.gap;
        content = content.push(if inset > 0.0 {
            container(cards.width(full_width))
                .width(Length::Fill)
                .align_x(iced::Alignment::Center)
                .height(geometry.row_height)
        } else {
            container(cards).height(geometry.row_height)
        });
    }
    content = content.push(Space::new().height(
        total_rows.saturating_sub(end_row) as f32 * geometry.row_height,
    ));
    scrollable(
        container(content)
            .padding(iced::Padding::from([
                if window.is_some() { 0.0 } else { 8.0 },
                inset,
            ]))
            .width(Length::Fill),
    )
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::default(),
    ))
    .id(retained.scroll_id.clone())
    .on_scroll(on_scroll)
    .height(window.map_or(Length::Fill, Length::Fixed))
    .into()
}

pub fn mode_control<'a, Message: Clone + 'a + 'static>(
    mode: ViewMode,
    on_change: impl Fn(ViewMode) -> Message,
) -> Element<'a, Message> {
    mode_control_inner(mode, on_change, None)
}
pub fn mode_control_named<'a, Message: Clone + 'a + 'static>(
    mode: ViewMode,
    on_change: impl Fn(ViewMode) -> Message,
    scale: f32,
) -> Element<'a, Message> {
    mode_control_inner(mode, on_change, Some(scale))
}
fn mode_control_inner<'a, Message: Clone + 'a + 'static>(
    mode: ViewMode,
    on_change: impl Fn(ViewMode) -> Message,
    named: Option<f32>,
) -> Element<'a, Message> {
    let accent = crate::infra::theme::accent::accent();
    row([(ViewMode::Wide, "Wide"), (ViewMode::Posters, "Posters")]
        .into_iter()
        .map(|(value, label)| {
            let action = on_change(value);
            let control = button(
                column![
                    text(label),
                    container(Space::new().height(2))
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(
                                if mode == value {
                                    accent
                                } else {
                                    iced::Color::TRANSPARENT
                                }
                                .into()
                            ),
                            ..Default::default()
                        })
                ]
                .width(Length::Shrink),
            )
            .width(Length::Shrink)
            .on_press(action.clone())
            .style(theme::Button::Text.style())
            .padding([8, 12]);
            if let Some(scale) = named {
                crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                    control, action, scale, format!("browse-mode-{label}"),
                )
            } else {
                control.into()
            }
        }))
    .spacing(4)
    .width(Length::Shrink)
    .into()
}

/// Owners supply authorized data and action widgets; this primitive only renders.
pub fn wide_card<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    actions: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    wide_card_with_poster(state, card, geometry, None, actions)
}

/// Additive art seam: the owner supplies an authorized poster IID separately;
/// None renders an explicit fallback without a second catalogue lookup.
pub fn wide_card_with_poster<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    poster_iid: Option<uuid::Uuid>,
    actions: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    wide_card_with_poster_priority(
        state,
        card,
        geometry,
        poster_iid,
        ferrex_core::player_prelude::Priority::Visible,
        actions,
    )
}
pub(crate) fn wide_card_with_poster_priority<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    poster_iid: Option<uuid::Uuid>,
    priority: ferrex_core::player_prelude::Priority,
    actions: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let poster_identity = format!("library-wide:{}", card.key.0);
    wide_card_content(
        state,
        WideCardContent {
            natural_height: false,
            reflection_key: card.key.0,
            poster_identity,
            media_id: card.media.map(|media| media.media_id),
            title: card.title,
            metadata: card.metadata,
            synopsis: card.synopsis,
            backdrop: card.backdrop,
        },
        geometry,
        poster_iid,
        Some(priority),
        actions,
    )
}

/// Wide artwork for an accepted Home item, without a library/media lookup.
/// The owner bounds the rendered occurrences and supplies their image priority.
/// `occurrence_id` is an opaque snapshot/row/ordinal/type presentation identity;
/// only the typed media ID and supplied IIDs select media and artwork.
/// Progress, playback and other actions remain with the caller.
pub(crate) fn wide_discovery_card<'a>(
    state: &'a State,
    authority: &ContentTaskAuthority,
    occurrence_id: &str,
    item: &DiscoveryItem,
    geometry: SurfaceGeometry,
    priority: impl Into<Option<Priority>>,
    actions: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    if authority.snapshot.is_none() || !authority.is_current(state) {
        return Space::new()
            .width(geometry.card_width)
            .height(geometry.card_height)
            .into();
    }
    let identity = format!("discovery-wide:{occurrence_id}");
    wide_card_content(
        state,
        WideCardContent {
            natural_height: state.interface_mode.is_tenfoot(),
            reflection_key: identity.clone(),
            poster_identity: identity,
            media_id: Some(item.media_id),
            title: item.title.clone(),
            metadata: if state.interface_mode.is_tenfoot() {
                item.subtitle.clone().unwrap_or_default()
            } else {
                continue_metadata(item)
            },
            synopsis: item.reason.clone(),
            backdrop: item.backdrop_iid,
        },
        geometry,
        item.poster_iid,
        priority.into(),
        actions,
    )
}

/// Time remaining comes from the disclosed position on this Home card.
/// Do not infer the next episode or round a nearly-finished title to zero.
fn continue_metadata(item: &DiscoveryItem) -> String {
    let label = item
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| item.release_year.map(|year| year.to_string()));
    let remaining = item.watch.as_ref().and_then(|watch| {
        let position = watch.position_seconds?;
        let duration = watch.duration_seconds?;
        if !position.is_finite()
            || !duration.is_finite()
            || position <= 0.
            || position >= duration
        {
            return None;
        }
        let minutes = ((duration - position) / 60.).ceil() as u32;
        Some(match (minutes / 60, minutes % 60) {
            (0, m) => format!("{m} min left"),
            (h, 0) => format!("{h}h left"),
            (h, m) => format!("{h}h {m}m left"),
        })
    });
    label
        .into_iter()
        .chain(remaining)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Render inputs only. These keys never establish catalogue or library identity.
struct WideCardContent {
    // Home owns measured row heights; grid callers retain fixed geometry.
    natural_height: bool,
    reflection_key: String,
    poster_identity: String,
    media_id: Option<MediaID>,
    title: String,
    metadata: String,
    synopsis: Option<String>,
    backdrop: Option<uuid::Uuid>,
}

fn wide_card_content<'a>(
    state: &'a State,
    card: WideCardContent,
    geometry: SurfaceGeometry,
    poster_iid: Option<uuid::Uuid>,
    priority: Option<Priority>,
    actions: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let request_art = priority.is_some();
    let priority = priority.unwrap_or(Priority::Visible);
    use crate::infra::shader_widgets::poster::artwork::{
        ReflectedArtwork, ReflectionAxis,
    };
    use ferrex_core::player_prelude::{ImageRequest, ImageSize, MediaIDLike};
    use std::hash::{Hash, Hasher};
    let scale = state.domains.ui.state.size_provider.scale;
    let plane = iced::Color::from_rgb8(10, 17, 23);
    let primary = iced::Color::from_rgb8(242, 242, 235);
    let muted = iced::Color::from_rgb8(179, 192, 194);
    let text_cache = super::card_text::cache(state);
    use super::card_text::Treatment;
    let card_text = |content, size, lines, color, treatment| {
        super::card_text::styled(
            Some(text_cache),
            content,
            size,
            lines,
            color,
            if state.interface_mode.is_tenfoot() {
                Treatment::Label
            } else {
                treatment
            },
        )
    };
    let art_height = if card.natural_height {
        (geometry.card_width * 0.41)
            .clamp(130.0 * scale, 220.0 * scale)
            .min((geometry.card_height - 160.0 * scale).max(1.0))
    } else if matches!(
        super::super::tenfoot::route(state),
        Some(super::super::tenfoot::Route::Browse(_))
    ) {
        wide_art_height(geometry, scale)
    } else {
        (geometry.card_width * 0.41).clamp(130.0 * scale, 220.0 * scale)
    };
    let poster_width = 76.0 * scale;
    let poster_height = 114.0 * scale;
    // Reserve the same artwork area while pending or missing. Give the
    // small fallback poster a visible silhouette on an empty backdrop.
    let desktop = !state.interface_mode.is_tenfoot();
    let fallback = if desktop {
        iced::Background::Gradient(
            iced::gradient::Linear::new(iced::Radians::PI)
                .add_stop(0., iced::Color::from_rgb8(28, 49, 58))
                .add_stop(0.85, plane)
                .into(),
        )
    } else {
        plane.into()
    };
    let artwork: Element<'a, UiMessage> = card
        .backdrop
        .filter(|_| card.media_id.is_some())
        .and_then(|iid| {
            let request = ImageRequest::new(
                iid,
                ImageSize::Backdrop(super::wide_images::backdrop_size(
                    state,
                    iid,
                    geometry.card_width,
                )),
            )
            .with_priority(priority);
            if let Some((handle, _, _)) =
                state.image_service.take_loaded_entry(&request)
            {
                Some(handle)
            } else {
                if request_art {
                    state.image_service.request_image(request);
                }
                None
            }
        })
        .map_or_else(
            || {
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(fallback),
                        ..Default::default()
                    })
                    .into()
            },
            |handle| {
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                card.reflection_key.hash(&mut hash);
                iced::widget::shader(ReflectedArtwork {
                    handle,
                    id: hash.finish(),
                    axis: ReflectionAxis::Below,
                    extent: art_height,
                    blur_radius: art_height * (52.0 / 313.76),
                    fallback: plane,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            },
        );
    let heading = container(
        column![
            card_text(
                card.title.clone(),
                22.0 * scale,
                2,
                primary,
                Treatment::Heading
            ),
            card_text(
                card.metadata.clone(),
                14.0 * scale,
                1,
                muted,
                Treatment::Label
            )
        ]
        .spacing(6.0 * scale),
    )
    .padding(iced::Padding::ZERO.left(poster_width + 14.0 * scale))
    .height(if card.natural_height {
        Length::Shrink
    } else {
        Length::Fixed(90.0 * scale)
    });
    let mut reading = column![heading].spacing(10.0 * scale);
    if let Some(synopsis) = card.synopsis {
        reading = reading.push(card_text(
            synopsis,
            14.0 * scale,
            4,
            muted,
            Treatment::Synopsis,
        ));
    }
    reading = reading
        .push(Space::new().height(if card.natural_height {
            Length::Fixed(0.0)
        } else {
            Length::Fill
        }))
        .push(actions);
    let content = column![
        Space::new().height(art_height),
        container(reading)
            .padding(16.0 * scale)
            .width(Length::Fill)
            .height(if card.natural_height {
                Length::Shrink
            } else {
                Length::Fill
            })
    ]
    .width(geometry.card_width)
    .height(if card.natural_height {
        Length::Shrink
    } else {
        Length::Fixed(geometry.card_height)
    });
    let poster: Element<'a, UiMessage> = if let Some(media_id) =
        card.media_id.filter(|_| poster_iid.is_some())
    {
        crate::domains::ui::widgets::image_for(media_id.to_uuid())
            .iid(poster_iid)
            .skip_request(!request_art)
            .request_size(ImageSize::Poster(super::wide_images::poster_size(
                state, poster_iid, scale,
            )))
            .display_size(poster_width, poster_height)
            .radius(4.0)
            .placeholder(lucide_icons::Icon::Film)
            .theme_color(plane)
            .priority(priority)
            .tight_bounds()
            .no_animation()
            .hover_scale_enabled(false)
            .context_menu(false)
            .item_identity(card.poster_identity)
            .into()
    } else {
        // Missing local metadata/artwork gets the native film placeholder;
        // an empty shader face is not an availability verdict.
        // The caller's metadata and actions carry that presentation policy.
        container(crate::common::ui_utils::icon_text_with_size(
            lucide_icons::Icon::Film,
            24.0 * scale,
        ))
        .center_x(poster_width)
        .center_y(poster_height)
        .style(move |_| {
            if desktop {
                container::Style {
                    background: Some(iced::Color::from_rgb8(35, 51, 61).into()),
                    text_color: Some(muted),
                    border: iced::Border {
                        radius: (4. * scale).into(),
                        color: muted.scale_alpha(0.25),
                        width: scale,
                    },
                    ..Default::default()
                }
            } else {
                container::Style::default()
            }
        })
        .into()
    };
    let stack = Stack::new()
        .push(content)
        .push_under(artwork)
        .push(
            container(poster).padding(
                iced::Padding::ZERO
                    .top(art_height - 30.0 * scale)
                    .left(16.0 * scale),
            ),
        )
        .clip(true);
    container(stack)
        .width(geometry.card_width)
        .height(if card.natural_height {
            Length::Shrink
        } else {
            Length::Fixed(geometry.card_height)
        })
        .style(move |theme| {
            let mut style = theme::Container::Card.style()(theme);
            style.text_color = Some(primary);
            style.background = Some(plane.into());
            style.border.color = iced::Color::from_rgb8(56, 80, 90);
            style
        })
        .into()
}

/// Separate titled groups in one virtualized scroll surface.
pub fn sections<'a, Message: Clone + 'a>(
    groups: &[(&str, &[LibraryCard])],
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    render_card: impl Fn(LibraryCard, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    let counts: Vec<_> = groups
        .iter()
        .map(|(label, items)| (*label, items.len()))
        .collect();
    sections_indexed(
        &counts,
        retained,
        geometry,
        |group, index, geometry| {
            render_card(groups[group].1[index].clone(), geometry)
        },
        on_scroll,
    )
}

/// Render only viewport rows from retained ID partitions. The caller hydrates
/// selected IDs; this primitive never visits or allocates offscreen records.
pub fn sections_indexed<'a, Message: Clone + 'a>(
    groups: &[(&str, usize)],
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    render_card: impl Fn(usize, usize, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    sections_indexed_inset(
        groups,
        retained,
        geometry,
        0.0,
        render_card,
        on_scroll,
    )
}

/// Apply desktop side padding inside the full-width scrolling viewport.
pub fn sections_indexed_inset<'a, Message: Clone + 'a>(
    groups: &[(&str, usize)],
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    inset: f32,
    render_card: impl Fn(usize, usize, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    aligned_sections(
        groups,
        retained,
        geometry,
        inset,
        None,
        render_card,
        on_scroll,
    )
}

pub(crate) struct SectionHeading {
    pub(crate) art_inset: f32,
    pub(crate) title_size: f32,
}

pub(crate) fn aligned_sections<'a, Message: Clone + 'a>(
    groups: &[(&str, usize)],
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    inset: f32,
    heading: Option<SectionHeading>,
    render_card: impl Fn(usize, usize, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    let mut content = column![].spacing(0);
    let mut top = 0.0;
    let header = SurfaceGeometry::SECTION_HEIGHT;
    // The centered block includes empty columns at the end of a short
    // row. Match its left edge, then account for the poster's own padding.
    let full_width = geometry.columns as f32 * geometry.card_width
        + geometry.columns.saturating_sub(1) as f32 * geometry.gap;
    let heading_row = |label: String, title: bool| -> Element<'a, Message> {
        let Some(heading) = &heading else {
            let line = text(label);
            return container(if title { line.size(24) } else { line })
                .height(header)
                .into();
        };
        let size = heading.title_size.min(header / 1.25);
        let line = text(label)
            .size(if title { size } else { size * 0.7 })
            .shaping(iced::widget::text::Shaping::Advanced);
        container(
            container(line)
                .padding(iced::Padding::ZERO.left(heading.art_inset))
                .width(full_width)
                .center_y(header),
        )
        .center_x(Length::Fill)
        .into()
    };
    for (group, (label, count)) in groups.iter().enumerate() {
        content = content.push(heading_row(label.to_string(), true));
        top += header;
        if *count == 0 {
            content = content
                .push(heading_row("No titles available yet".into(), false));
            top += header;
            continue;
        }
        let rows = count.div_ceil(geometry.columns);
        let visible = geometry.section_rows(*count, top, retained);
        let (start, end) = (visible.start, visible.end);
        content = content
            .push(Space::new().height(start as f32 * geometry.row_height));
        for index in start..end {
            let mut cards = row![].spacing(geometry.gap);
            for item in (index * geometry.columns)
                ..((index + 1) * geometry.columns).min(*count)
            {
                cards = cards.push(
                    container(render_card(group, item, geometry))
                        .width(geometry.card_width)
                        .height(geometry.card_height),
                );
            }
            content = content.push(if inset > 0.0 {
                container(cards.width(full_width))
                    .width(Length::Fill)
                    .align_x(iced::Alignment::Center)
                    .height(geometry.row_height)
            } else {
                container(cards).height(geometry.row_height)
            });
        }
        content = content.push(
            Space::new().height((rows - end) as f32 * geometry.row_height),
        );
        top += rows as f32 * geometry.row_height;
    }
    scrollable(
        container(content)
            .padding(iced::Padding::from([8.0, inset]))
            .width(Length::Fill),
    )
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::default(),
    ))
    .id(retained.scroll_id.clone())
    .on_scroll(on_scroll)
    .height(Length::Fill)
    .into()
}

fn text<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(value).font(iced::Font::with_name("Inter"))
}

/// Desktop content edge, measured in logical units and responsive at short widths.
pub fn content_inset(width: f32, scale: f32) -> f32 {
    ((width / scale) / 30.0).clamp(16.0, 48.0) * scale
}
