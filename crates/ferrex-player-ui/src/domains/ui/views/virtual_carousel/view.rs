//! Windowed carousel with measured headings and retained horizontal navigation.

use iced::{
    Element, Length,
    widget::{
        Space, button, column, container, mouse_area, row, scrollable, text,
    },
};

use crate::domains::ui::{messages::UiMessage, theme};
use crate::infra::theme::accent;
use lucide_icons::Icon;

use super::{state::VirtualCarouselState, types::CarouselKey};
use crate::infra::constants::calculations::ScaledLayout;
use crate::infra::constants::virtual_carousel::layout as vcl;

/// Build a virtual carousel view for a given key/state.
#[allow(unused_variables)]
pub fn virtual_carousel<'a, F>(
    key: CarouselKey,
    title: &'a str,
    total_items: usize,
    state: &VirtualCarouselState,
    create_item: F,
    is_active: bool,
    fonts: &crate::infra::design_tokens::FontTokens,
    scaled_layout: &ScaledLayout,
    viewport_right_reserved_px: f32,
) -> Element<'a, UiMessage>
where
    F: Fn(usize) -> Option<Element<'a, UiMessage>>,
{
    virtual_carousel_with_header(
        key,
        title,
        total_items,
        state,
        create_item,
        is_active,
        fonts,
        scaled_layout,
        viewport_right_reserved_px,
        None,
    )
}

pub(crate) struct HomeHeader<'a> {
    pub sizes: &'a crate::infra::design_tokens::SizeProvider,
    pub page_inset: f32,
    pub rail_inset: f32,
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
    viewport_right_reserved_px: f32,
    home: Option<HomeHeader<'a>>,
) -> Element<'a, UiMessage>
where
    F: Fn(usize) -> Option<Element<'a, UiMessage>>,
{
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
        if let Some(header) = &home {
            use crate::domains::ui::{
                views::components::primitives::{ControlRole, ControlStyle},
                widgets::keyboard_action::keyboard_action_with_id,
            };
            let sizes = header.sizes;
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
            if let Some(action) = action {
                return keyboard_action_with_id(
                    item,
                    action,
                    sizes.scale,
                    format!(
                        "home-rail-{key:?}-{}",
                        if left { "previous" } else { "next" }
                    ),
                );
            }
            return item.into();
        }
        button(
            text(icon_char(icon))
                .font(lucide_font())
                .size(fonts.subtitle)
                .color(if enabled {
                    theme::MediaServerTheme::TEXT_PRIMARY
                } else {
                    theme::MediaServerTheme::TEXT_DIMMED
                }),
        )
        .on_press_maybe(action)
        .padding(8)
        .style(theme::Button::Secondary.style())
        .into()
    };

    let title_color = if is_active {
        accent()
    } else {
        theme::MediaServerTheme::TEXT_PRIMARY
    };

    let base_padding = scaled_layout.min_viewport_padding().max(0.0);
    let viewport_right_reserved_px = viewport_right_reserved_px.max(0.0);

    // Carousels already apply their own "page" padding. When a parent scrollable
    // reserves layout space on the right (e.g. an embedded vertical scrollbar),
    // we subtract that reserved space from the carousel's own *right* padding so
    // the overall inset from the window edge stays stable (and symmetric).
    let page = home.as_ref().map_or(base_padding, |h| h.page_inset);
    let rail = home.as_ref().map_or(base_padding, |h| h.rail_inset);
    let left_padding = rail;
    let right_padding = (rail - viewport_right_reserved_px).max(0.0);
    let arrows = (home.is_none() || state.max_scroll > 0.5).then(|| {
        row![
            control(true),
            Space::new().width(5. * scaled_layout.scale),
            control(false)
        ]
        .align_y(iced::Alignment::Center)
    });

    let mut heading = row![].spacing(8.0 * scaled_layout.scale);
    let disclosure = if let Some(home) = home {
        heading = heading.push(
            super::super::library_surface::card_text::bounded_text(
                None,
                title.to_owned(),
                fonts.title,
                1,
                title_color,
            ),
        );
        if let Some(info) = home.info {
            heading = heading.push(info);
        }
        if let Some(all) = home.see_all {
            heading = heading.push(all);
        }
        heading = heading.height(vcl::HEADER_HEIGHT_EST * scaled_layout.scale);
        home.disclosure
    } else {
        heading = heading
            .push(text(title).size(fonts.title).color(title_color))
            .push(Space::new().width(Length::Fill));
        None
    };
    if let Some(arrows) = arrows {
        heading = heading.push(arrows);
    }
    let mut header =
        column![heading.align_y(iced::Alignment::Center).width(Length::Fill)];
    if let Some(disclosure) = disclosure {
        header = header.push(disclosure);
    }
    let header = container(header)
        .width(Length::Fill)
        .padding(iced::Padding {
            top: 0.0,
            right: (page - viewport_right_reserved_px).max(0.),
            bottom: 0.0,
            left: page,
        });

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

    let scroll = scrollable(row![item_row])
        .id(state.scrollable_id.clone())
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(0).scroller_width(0),
        ))
        .on_scroll(move |viewport| {
            UiMessage::VirtualCarousel(
                super::messages::VirtualCarouselMessage::ViewportChanged(
                    key_for_scroll.clone(),
                    viewport,
                ),
            )
        })
        .width(Length::Fill)
        .height(Length::Fixed(scaled_layout.row_height));

    // Apply horizontal padding; no additional styling for active state
    let scroll_padded =
        container(scroll)
            .width(Length::Fill)
            .padding(iced::Padding {
                top: 0.0,
                right: right_padding,
                bottom: 0.0,
                left: left_padding,
            });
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

fn lucide_font() -> iced::Font {
    iced::Font::with_name("lucide")
}
fn icon_char(icon: Icon) -> String {
    icon.unicode().to_string()
}
