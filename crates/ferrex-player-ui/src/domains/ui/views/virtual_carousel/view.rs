//! Windowed carousel with measured headings and retained horizontal navigation.

use ferrex_player_kit::word;
use iced::{
    Element, Length,
    widget::{Space, button, column, container, mouse_area, row, scrollable},
};

use crate::domains::ui::{messages::UiMessage, theme};
use lucide_icons::Icon;

use super::{state::VirtualCarouselState, types::CarouselKey};
use crate::infra::constants::calculations::ScaledLayout;
use crate::infra::constants::virtual_carousel::layout as vcl;

pub(crate) struct HomeHeader<'a> {
    pub sizes: &'a crate::infra::design_tokens::SizeProvider,
    pub page_inset: f32,
    pub info: Option<Element<'a, UiMessage>>,
    pub see_all: Option<Element<'a, UiMessage>>,
    pub disclosure: Option<Element<'a, UiMessage>>,
}

/// Home supplies qualified row disclosure and collection actions; the carousel
/// remains the single authority for rail bounds and horizontal navigation.
pub(crate) fn virtual_carousel_with_header<'a, F>(
    key: CarouselKey,
    title: &'a str,
    total_items: usize,
    state: &VirtualCarouselState,
    create_item: F,
    is_active: bool,
    fonts: &crate::infra::design_tokens::FontTokens,
    scaled_layout: &ScaledLayout,
    home: HomeHeader<'a>,
) -> Element<'a, UiMessage>
where
    F: Fn(usize) -> Option<Element<'a, UiMessage>>,
{
    use crate::domains::ui::{
        views::components::primitives::{ControlRole, ControlStyle},
        widgets::keyboard_action::keyboard_action_with_id,
    };
    let sizes = home.sizes;
    // Header with title and nav buttons
    let can_left = state.scroll_x > 0.5;
    let can_right = state.max_scroll - state.scroll_x > 0.5;

    let control = |left: bool| -> Element<'a, UiMessage> {
        let enabled = if left { can_left } else { can_right };
        let icon = if left {
            Icon::ChevronLeft
        } else {
            Icon::ChevronRight
        };
        let action = enabled.then(|| {
            UiMessage::VirtualCarousel(if left {
                super::messages::VirtualCarouselMessage::PrevItem(key.clone())
            } else {
                super::messages::VirtualCarouselMessage::NextItem(key.clone())
            })
        });
        let side = vcl::HEADER_HEIGHT_EST * sizes.scale;
        let item = button(
            container(crate::common::ui_utils::icon_text_with_size(
                icon,
                sizes.scale(19.),
            ))
            .center_x(side)
            .center_y(side),
        )
        .on_press_maybe(action.clone())
        .padding(0)
        .style(
            ControlStyle::desktop(sizes)
                .button(ControlRole::Quiet, Default::default()),
        );
        let Some(action) = action else {
            return item.into();
        };
        keyboard_action_with_id(
            item,
            action,
            sizes.scale,
            format!(
                "home-rail-{key:?}-{}",
                if left { "previous" } else { "next" }
            ),
        )
    };

    let title_color = if is_active {
        theme::design_accent()
    } else {
        word::text()
    };

    let arrows = (state.max_scroll > 0.5).then(|| {
        row![
            control(true),
            Space::new().width(5. * scaled_layout.scale),
            control(false)
        ]
        .align_y(iced::Alignment::Center)
    });

    let mut heading =
        row![super::super::library_surface::card_text::bounded_text(
            None,
            title.to_owned(),
            fonts.title,
            1,
            title_color,
        )]
        .spacing(8.0 * scaled_layout.scale)
        .height(vcl::HEADER_HEIGHT_EST * scaled_layout.scale);
    if let Some(info) = home.info {
        heading = heading.push(info);
    }
    if let Some(all) = home.see_all {
        heading = heading.push(all);
    }
    if let Some(arrows) = arrows {
        heading = heading.push(arrows);
    }
    let mut header =
        column![heading.align_y(iced::Alignment::Center).width(Length::Fill)];
    if let Some(disclosure) = home.disclosure {
        header = header.push(disclosure);
    }
    let header = container(header)
        .width(Length::Fill)
        .padding([0., home.page_inset]);

    // Build windowed row with spacers
    let stride = state.item_width + state.item_spacing;
    let mut item_row = row![].spacing(0);
    let vr = state.visible_range.clone();

    // Left spacer for items before visible range
    if vr.start > 0 {
        let spacer_w = vr.start as f32 * stride;
        item_row = item_row.push(Space::new().width(Length::Fixed(spacer_w)));
    }

    let mut first_item = true;
    for idx in vr.clone() {
        if idx < total_items {
            if let Some(el) = create_item(idx) {
                if !first_item {
                    item_row = item_row.push(
                        Space::new().width(Length::Fixed(state.item_spacing)),
                    );
                }
                item_row = item_row.push(el);
                first_item = false;
            } else {
                // Placeholder for missing elements keeps alignment stable
                if !first_item {
                    item_row = item_row.push(
                        Space::new().width(Length::Fixed(state.item_spacing)),
                    );
                }
                item_row = item_row
                    .push(Space::new().width(Length::Fixed(state.item_width)));
                first_item = false;
            }
        }
    }

    // Right spacer for items after visible range
    if vr.end < total_items {
        let remaining = total_items - vr.end;
        let spacer_w = remaining as f32 * stride;
        item_row = item_row.push(Space::new().width(Length::Fixed(spacer_w)));
    }

    // Clone key for closures that need ownership
    let key_for_scroll = key.clone();
    let key_for_enter = key.clone();
    let key_for_exit = key;

    // The last step can be shorter than a stride, so even a settled
    // row can cut through a cover. Leave the margin alone in a gap or
    // on a card edge (Iced rounds the translation to the nearest pixel).
    let clipped = state.scroll_x % stride.max(1.);
    let reveal = if clipped > 0.5 && clipped < state.item_width - 0.5 {
        clipped.min(home.page_inset)
    } else {
        0.
    };

    // Move that much padding inside the scrollable. Content and clip
    // grow equally, keeping every card and both scroll stops in place.
    let content = row![item_row].padding(iced::Padding::ZERO.left(reveal));
    let scroll = scrollable(content)
        .id(state.scrollable_id.clone())
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(0).scroller_width(0),
        ))
        .on_scroll(move |viewport| {
            UiMessage::VirtualCarousel(
                super::messages::VirtualCarouselMessage::ViewportChanged {
                    key: key_for_scroll.clone(),
                    scroll_x: viewport.absolute_offset().x,
                    // Report the width used for navigation, independent
                    // of how much of the leading cover is exposed.
                    viewport_width: (viewport.bounds().width - reveal).max(1.),
                },
            )
        })
        .width(Length::Fill)
        .height(Length::Fixed(scaled_layout.row_height));

    // Keep the heading inset on both sides. The media uses the right
    // margin to show part of the next cover.
    let scroll_padded = container(scroll)
        .width(Length::Fill)
        .padding(iced::Padding::ZERO.left(home.page_inset - reveal));
    let header_spacing = vcl::HEADER_SCROLL_SPACING * scaled_layout.scale;
    let section =
        column![header, Space::new().height(header_spacing), scroll_padded]
            .width(Length::Fill);

    // Wrap section with mouse_area to track hover for focus
    let section_with_hover = mouse_area(section)
        .on_enter(UiMessage::VirtualCarousel(
            super::messages::VirtualCarouselMessage::FocusKey(key_for_enter),
        ))
        .on_exit(UiMessage::VirtualCarousel(
            super::messages::VirtualCarouselMessage::BlurKey(key_for_exit),
        ));
    let section_with_hover = container(section_with_hover).width(Length::Fill);

    section_with_hover.into()
}
