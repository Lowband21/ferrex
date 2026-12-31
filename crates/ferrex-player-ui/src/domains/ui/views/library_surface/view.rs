use super::{cursor, model::*};
use crate::domains::ui::widgets::min_thumb_scrollable::hidden_inner_scrollbar_style;
use crate::{
    common::messages::ContentTaskAuthority,
    domains::ui::{messages::UiMessage, theme},
    state::State,
};
use ferrex_core::{
    api::types::discovery::DiscoveryItem,
    player_prelude::{MediaID, Priority},
};
use ferrex_player_kit::{picture, tone, word};
use iced::{
    Element, Length, Size,
    widget::{Space, Stack, button, column, container, row, scrollable},
};

/// How round a wide card is. It has the corner of the posters that stand in
/// its place in the other view.
pub(crate) fn corner(state: &State) -> f32 {
    state.domains.ui.state.scaled_layout.corner_radius
}

/// Desktop Home and Browse have one row of commands. The caller supplies
/// only the commands available for this occurrence and their focus IDs.
pub(crate) fn wide_actions<'a>(
    state: &'a State,
    play_label: &'static str,
    command: impl Fn(WideAction) -> Option<(String, UiMessage)>,
) -> Element<'a, UiMessage> {
    wide_actions_with_details(state, play_label, "Details", command)
}

/// A failed collection read offers Retry in place of Details. The original
/// occurrence's focus ID stays on that action while its label changes.
pub(crate) fn wide_actions_with_details<'a, I: Into<iced::widget::Id>>(
    state: &'a State,
    play_label: &'static str,
    details_label: &'static str,
    command: impl Fn(WideAction) -> Option<(I, UiMessage)>,
) -> Element<'a, UiMessage> {
    let mut controls =
        row![].spacing(state.domains.ui.state.size_provider.scale(8.));
    for (action, label) in [
        (WideAction::Play, play_label),
        (WideAction::Details, details_label),
        (WideAction::Save, "Save"),
    ] {
        if let Some((id, message)) = command(action) {
            controls = controls.push(wide_action(
                state,
                id,
                label,
                action == WideAction::Play,
                message,
            ));
        }
    }
    controls.wrap().into()
}

pub(crate) fn wide_action<'a>(
    state: &'a State,
    id: impl Into<iced::widget::Id>,
    label: &'static str,
    primary: bool,
    message: UiMessage,
) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let control = wide_button(state, label, primary).on_press(message.clone());
    crate::domains::ui::widgets::keyboard_action::media_action(
        control, message, scale, id,
    )
}

/// What an action on a wide card looks like. The one that plays the title
/// leads.
pub(crate) fn wide_button<'a>(
    state: &State,
    label: &'static str,
    primary: bool,
) -> iced::widget::Button<'a, UiMessage> {
    use crate::domains::ui::views::components::primitives::{
        ControlRole, ControlStyle,
    };
    let sizes = &state.domains.ui.state.size_provider;
    let role = if primary {
        ControlRole::Primary
    } else {
        ControlRole::Secondary
    };
    let text = iced::widget::text(label)
        .size(sizes.scale(14.))
        .font(role.font())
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
    button(content.push(text))
        .padding([sizes.scale(9.), sizes.scale(12.)])
        .style(ControlStyle::desktop(sizes).button(role, Default::default()))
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
        GridWindow::default(),
        render_card,
        on_scroll,
    )
}

#[derive(Default)]
pub(crate) struct GridWindow {
    pub height: Option<f32>,
    pub grouped: bool,
}

pub(crate) fn surface_indexed_window<'a, Message: Clone + 'a>(
    count: usize,
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    inset: f32,
    window: GridWindow,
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
    let scroll = scrollable(
        container(content)
            .padding(iced::Padding::from([
                if window.height.is_some() {
                    0.0
                } else {
                    SurfaceGeometry::PADDING
                },
                inset,
            ]))
            .width(Length::Fill),
    )
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::default(),
    ))
    .id(retained.scroll_id.clone())
    .on_scroll(on_scroll)
    .height(window.height.map_or(Length::Fill, Length::Fixed));
    if window.grouped {
        scroll.style(hidden_inner_scrollbar_style).into()
    } else {
        scroll.style(theme::Scrollable::style()).into()
    }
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
        None,
    )
}
pub(crate) fn wide_card_with_poster_priority<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    poster_iid: Option<uuid::Uuid>,
    priority: ferrex_core::player_prelude::Priority,
    actions: Element<'a, UiMessage>,
    sweep: Option<cursor::Sweep>,
) -> Element<'a, UiMessage> {
    wide_card_with_art(
        state,
        card,
        geometry,
        WideArt {
            poster: poster_iid,
            still: None,
        },
        priority,
        actions,
        sweep,
    )
}

/// Some individual episodes have a still in addition to their series art.
/// Request it as a thumbnail, never as a catalogue backdrop.
pub(crate) struct WideArt {
    pub poster: Option<uuid::Uuid>,
    pub still: Option<uuid::Uuid>,
}

pub(crate) fn wide_card_with_art<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    pictures: WideArt,
    priority: ferrex_core::player_prelude::Priority,
    actions: Element<'a, UiMessage>,
    sweep: Option<cursor::Sweep>,
) -> Element<'a, UiMessage> {
    let poster_identity = format!("library-wide:{}", card.key.0);
    wide_card_content(
        state,
        WideCardContent {
            sweep,
            natural_height: false,
            reflection_key: card.key.0,
            poster_identity,
            media_id: card.media.map(|media| media.media_id),
            title: card.title,
            metadata: card.metadata,
            technical: card.technical,
            synopsis: card.synopsis,
            backdrop: card.backdrop,
            still: pictures.still,
        },
        geometry,
        pictures.poster,
        Some(priority),
        actions,
        None,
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
            sweep: None,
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
            technical: None,
            backdrop: item.backdrop_iid,
            still: None,
        },
        geometry,
        item.poster_iid,
        priority.into(),
        actions,
        None,
    )
}

/// Local catalog art is bound to the current account and revision. Keep
/// the original aspect ratio of an album in the inset cover.
pub(crate) struct ScopedArt<'a> {
    pub cover: Element<'a, UiMessage>,
    pub scene: Option<iced::widget::image::Handle>,
    pub square: bool,
}

pub(crate) fn wide_scoped<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    art: ScopedArt<'a>,
    actions: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    wide_card_content(
        state,
        WideCardContent {
            sweep: None,
            natural_height: false,
            reflection_key: card.key.0.clone(),
            poster_identity: card.key.0,
            media_id: None,
            title: card.title,
            metadata: card.metadata,
            technical: card.technical,
            synopsis: card.synopsis,
            backdrop: None,
            still: None,
        },
        geometry,
        None,
        None,
        actions,
        Some(art),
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
    sweep: Option<cursor::Sweep>,
    // Home owns measured row heights; grid callers retain fixed geometry.
    natural_height: bool,
    reflection_key: String,
    poster_identity: String,
    media_id: Option<MediaID>,
    title: String,
    metadata: String,
    technical: Option<String>,
    synopsis: Option<String>,
    backdrop: Option<uuid::Uuid>,
    still: Option<uuid::Uuid>,
}

fn wide_card_content<'a>(
    state: &'a State,
    card: WideCardContent,
    geometry: SurfaceGeometry,
    poster_iid: Option<uuid::Uuid>,
    priority: Option<Priority>,
    actions: Element<'a, UiMessage>,
    scoped: Option<ScopedArt<'a>>,
) -> Element<'a, UiMessage> {
    let request_art = priority.is_some();
    let priority = priority.unwrap_or(Priority::Visible);
    use crate::infra::shader_widgets::poster::artwork::{
        ReflectedArtwork, ReflectionAxis,
    };
    use ferrex_core::player_prelude::{ImageRequest, ImageSize, MediaIDLike};
    use std::hash::{Hash, Hasher};
    let scale = state.domains.ui.state.size_provider.scale;
    let corner = corner(state);
    let plane = tone::canvas();
    let primary = word::text();
    let muted = word::soft();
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
    let square = scoped.as_ref().is_some_and(|a| a.square);
    let poster_width = if square { 114.0 } else { 76.0 } * scale;
    let poster_height = 114.0 * scale;
    // The poster begins above the lower edge of the artwork and hangs down
    // beside the title.
    let above = 30.0 * scale;
    let inner = 16.0 * scale;
    // Reserve the same artwork area while pending or missing. Give the
    // small fallback poster a visible silhouette on an empty backdrop.
    let desktop = !state.interface_mode.is_tenfoot();
    let fallback = if desktop {
        iced::Background::Gradient(
            iced::gradient::Linear::new(iced::Radians::PI)
                .add_stop(0., tone::selected())
                .add_stop(0.85, plane)
                .into(),
        )
    } else {
        plane.into()
    };
    let scene =
        card.still
            .map(|iid| (iid, ImageSize::thumbnail()))
            .or_else(|| {
                let iid = card.backdrop?;
                Some((
                    iid,
                    ImageSize::Backdrop(super::wide_images::backdrop_size(
                        state,
                        iid,
                        geometry.card_width,
                    )),
                ))
            });
    let artwork: Element<'a, UiMessage> = scene
        .filter(|_| card.media_id.is_some())
        .and_then(|(iid, size)| {
            let request = ImageRequest::new(iid, size).with_priority(priority);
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
        .or_else(|| scoped.as_ref()?.scene.clone())
        .map_or_else(
            || {
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(fallback),
                        border: iced::border::rounded(corner),
                        ..Default::default()
                    })
                    .into()
            },
            |handle| {
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                card.reflection_key.hash(&mut hash);
                iced::widget::shader(ReflectedArtwork {
                    crop: None,
                    handle,
                    id: hash.finish(),
                    axis: ReflectionAxis::Below,
                    extent: art_height,
                    blur_radius: art_height * (52.0 / 313.76),
                    corner,
                    fallback: plane,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            },
        );
    // Keep the existing 90px heading, including two complete title lines.
    // 2 × 22 × 1.2 + 2 × 13 × 1.2 + two 2.5px gaps = 89px.
    let expanded = card.technical.is_some();
    let browse = matches!(
        super::current_surface(state),
        Some(super::SurfaceId::Library(_) | super::SurfaceId::BrowseAll)
    );
    let mut labels = column![
        cursor::title(
            card_text(
                card.title.clone(),
                22.0 * scale,
                2,
                primary,
                Treatment::Heading
            ),
            card.sweep
        ),
        if expanded || browse {
            super::card_text::facts(
                Some(text_cache),
                card.metadata.clone(),
                if expanded { 13.0 } else { 14.0 } * scale,
                if expanded { primary } else { muted },
            )
        } else {
            card_text(
                card.metadata.clone(),
                14.0 * scale,
                1,
                muted,
                Treatment::Label,
            )
        }
    ]
    .spacing(if expanded { 2.5 } else { 6.0 } * scale);
    if let Some(technical) = card.technical {
        labels = labels.push(super::card_text::facts(
            Some(text_cache),
            technical,
            13.0 * scale,
            muted,
        ));
    }
    let heading = container(row![
        // What follows a short title stays clear of the poster.
        Space::new().height(poster_height - above - inner),
        labels,
    ])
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
        cursor::artwork(
            Space::new().width(Length::Fill).height(art_height).into(),
            card.sweep,
            corner
        ),
        container(reading)
            .padding(inner)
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
    let poster: Element<'a, UiMessage> = if let Some(scoped) = scoped {
        scoped.cover
    } else if let Some(media_id) =
        card.media_id.filter(|_| poster_iid.is_some())
    {
        crate::domains::ui::widgets::image_for(media_id.to_uuid())
            .iid(poster_iid)
            .skip_request(!request_art)
            .request_size(ImageSize::Poster(super::wide_images::poster_size(
                state, poster_iid, scale,
            )))
            .display_size(poster_width, poster_height)
            .placeholder(lucide_icons::Icon::Film)
            .theme_color(plane)
            .priority(priority)
            .tight_bounds()
            .no_animation()
            .hover_scale_enabled(false)
            .item_identity(card.poster_identity)
            .into()
    } else {
        // Missing local metadata/artwork gets the native film placeholder;
        // an empty shader face is not an availability verdict.
        // The caller's metadata and actions carry that presentation policy.
        let corner = picture::corner(Size::new(poster_width, poster_height));
        container(crate::common::ui_utils::icon_text_with_size(
            lucide_icons::Icon::Film,
            24.0 * scale,
        ))
        .center_x(poster_width)
        .center_y(poster_height)
        .style(move |_| {
            if desktop {
                container::Style {
                    background: Some(tone::selected().into()),
                    text_color: Some(muted),
                    border: iced::Border {
                        color: tone::seam_strong(),
                        width: 1.0,
                        radius: corner.into(),
                    },
                    ..Default::default()
                }
            } else {
                container::Style::default()
            }
        })
        .into()
    };
    let stack =
        Stack::new()
            .push(content)
            .push_under(artwork)
            .push(container(poster).padding(
                iced::Padding::ZERO.top(art_height - above).left(inner),
            ))
            .clip(true);
    container(stack)
        .width(geometry.card_width)
        .height(if card.natural_height {
            Length::Shrink
        } else {
            Length::Fixed(geometry.card_height)
        })
        .style(move |theme| {
            let mut style = theme::cover(corner)(theme);
            style.text_color = Some(primary);
            style.background = Some(plane.into());
            style.border.color = tone::seam_strong();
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
    pub(crate) grouped: bool,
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
    let scroll = scrollable(
        container(content)
            .padding(iced::Padding::from([SurfaceGeometry::PADDING, inset]))
            .width(Length::Fill),
    )
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::default(),
    ))
    .id(retained.scroll_id.clone())
    .on_scroll(on_scroll)
    .height(Length::Fill);
    if heading.is_some_and(|h| h.grouped) {
        scroll.style(hidden_inner_scrollbar_style).into()
    } else {
        scroll.into()
    }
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
