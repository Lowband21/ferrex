use super::model::*;
use crate::{
    domains::ui::{messages::UiMessage, theme},
    state::State,
};
use iced::{
    Element, Length,
    widget::{Space, Stack, button, column, container, row, scrollable, text},
};

/// Bounded row virtualization shared by ordinary library and collection results.
pub fn surface<'a, Message: Clone + 'a>(
    items: &[LibraryCard],
    retained: &SurfaceState,
    geometry: SurfaceGeometry,
    render_card: impl Fn(LibraryCard, SurfaceGeometry) -> Element<'a, Message>,
    on_scroll: impl Fn(scrollable::Viewport) -> Message + 'a,
) -> Element<'a, Message> {
    let visible = geometry.visible(items.len(), retained);
    let first_row = visible.start / geometry.columns;
    let end_row = visible.end.div_ceil(geometry.columns);
    let total_rows = items.len().div_ceil(geometry.columns);
    let mut content =
        column![Space::new().height(first_row as f32 * geometry.row_height)]
            .spacing(0);
    for row_index in first_row..end_row {
        let mut cards = row![].spacing(geometry.gap);
        for item in items
            .iter()
            .skip(row_index * geometry.columns)
            .take(geometry.columns)
        {
            cards = cards.push(
                container(render_card(item.clone(), geometry))
                    .width(geometry.card_width)
                    .height(geometry.card_height),
            );
        }
        content = content.push(container(cards).height(geometry.row_height));
    }
    content = content.push(Space::new().height(
        total_rows.saturating_sub(end_row) as f32 * geometry.row_height,
    ));
    scrollable(container(content).padding([8, 16]).width(Length::Fill))
        .id(retained.scroll_id.clone())
        .on_scroll(on_scroll)
        .height(Length::Fill)
        .into()
}

pub fn mode_control<'a, Message: Clone + 'a>(
    mode: ViewMode,
    on_change: impl Fn(ViewMode) -> Message,
) -> Element<'a, Message> {
    row([(ViewMode::Wide, "Wide"), (ViewMode::Posters, "Posters")]
        .into_iter()
        .map(|(value, label)| {
            button(text(label))
                .on_press(on_change(value))
                .style(if mode == value {
                    theme::Button::HeaderTabActive.style()
                } else {
                    theme::Button::HeaderIcon.style()
                })
                .padding([8, 12])
                .into()
        }))
    .spacing(4)
    .into()
}

/// Owners supply authorized data and action widgets; this primitive only renders.
pub fn wide_card<'a>(
    state: &'a State,
    card: LibraryCard,
    geometry: SurfaceGeometry,
    actions: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    use crate::infra::shader_widgets::poster::artwork::{
        ReflectedArtwork, ReflectionAxis,
    };
    use ferrex_core::player_prelude::{
        BackdropSize, ImageRequest, ImageSize, Priority,
    };
    use std::hash::{Hash, Hasher};
    let scale = state.domains.ui.state.size_provider.scale;
    let art_width = (geometry.card_width * 0.36).max(100.0 * scale);
    let plane = iced::Color::from_rgb8(38, 40, 51);
    let artwork: Element<'a, UiMessage> = card
        .backdrop
        .and_then(|iid| {
            let request = ImageRequest::new(
                iid,
                ImageSize::Backdrop(BackdropSize::W1280),
            )
            .with_priority(Priority::Visible);
            if let Some((handle, _, _)) =
                state.image_service.take_loaded_entry(&request)
            {
                Some(handle)
            } else {
                state.image_service.request_image(request);
                None
            }
        })
        .map_or_else(
            || {
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(plane.into()),
                        ..Default::default()
                    })
                    .into()
            },
            |handle| {
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                card.key.hash(&mut hash);
                iced::widget::shader(ReflectedArtwork {
                    handle,
                    id: hash.finish(),
                    axis: ReflectionAxis::Beside,
                    extent: art_width,
                    blur_radius: 24.0 * scale,
                    fallback: plane,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            },
        );
    let mut copy = column![
        text(card.title.clone())
            .font(iced::Font::with_name("Inter"))
            .size(22.0 * scale),
        text(card.metadata.clone()).size(14.0 * scale)
    ]
    .spacing(8.0 * scale);
    if let Some(synopsis) = &card.synopsis {
        let excerpt: String = synopsis.chars().take(160).collect();
        copy = copy.push(text(excerpt).size(14.0 * scale));
    }
    copy = copy.push(Space::new().height(Length::Fill)).push(actions);
    let content = row![
        Space::new().width(art_width),
        container(copy)
            .padding(16.0 * scale)
            .width(Length::Fill)
            .height(Length::Fill)
    ];
    container(Stack::new().push(content).push_under(artwork).clip(true))
        .width(geometry.card_width)
        .height(geometry.card_height)
        .style(theme::Container::Card.style())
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
    let mut content = column![].spacing(0);
    let mut top = 0.0;
    let header = 48.0;
    for (label, items) in groups {
        content = content
            .push(container(text(label.to_string()).size(24)).height(header));
        top += header;
        if items.is_empty() {
            content = content.push(
                container(text("No titles available yet")).height(header),
            );
            top += header;
            continue;
        }
        let rows = items.len().div_ceil(geometry.columns);
        let start = ((retained.scroll_y - top).max(0.0) / geometry.row_height)
            .floor() as usize;
        let start = start.saturating_sub(1).min(rows);
        let end = (((retained.scroll_y + retained.viewport_height - top)
            .max(0.0)
            / geometry.row_height)
            .ceil() as usize
            + 2)
        .min(rows)
        .max(start);
        content = content
            .push(Space::new().height(start as f32 * geometry.row_height));
        for index in start..end {
            let mut cards = row![].spacing(geometry.gap);
            for item in items
                .iter()
                .skip(index * geometry.columns)
                .take(geometry.columns)
            {
                cards = cards.push(
                    container(render_card(item.clone(), geometry))
                        .width(geometry.card_width)
                        .height(geometry.card_height),
                );
            }
            content =
                content.push(container(cards).height(geometry.row_height));
        }
        content = content.push(
            Space::new().height((rows - end) as f32 * geometry.row_height),
        );
        top += rows as f32 * geometry.row_height;
    }
    scrollable(container(content).padding([8, 16]).width(Length::Fill))
        .id(retained.scroll_id.clone())
        .on_scroll(on_scroll)
        .height(Length::Fill)
        .into()
}
