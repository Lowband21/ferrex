use iced::border::Radius;
use iced::{
    Alignment, Background, Border, Element, Length, Shadow,
    widget::{
        Space, button, column, container, pick_list, row, scrollable, text,
    },
};
use lucide_icons::Icon;

use crate::{
    common::ui_utils::icon_text_with_size,
    domains::ui::{
        library_ui::LibraryUiMessage,
        messages::UiMessage,
        theme::{self, MediaServerTheme},
    },
    infra::theme::{accent, accent_hover},
    state::State,
};
use ferrex_core::player_prelude::{
    UiDecade, UiGenre, UiResolution, UiWatchStatus,
};

pub fn library_filter_panel<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let fonts = &sizes.font;
    let gap = sizes.spacing.sm;
    let inset = super::library_surface::view::content_inset(
        state.window_size.width,
        sizes.scale,
    );
    let viewport = sizes.viewport(
        (state.window_size.width - inset * 2.0).max(1.0),
        (state.window_size.height - super::header::actual_height(state))
            .max(1.0),
    );
    let panel_width = sizes.scale(520.0).min(viewport.width);
    let panel_height = sizes.scale(520.0).min(viewport.height * 0.82);
    let field_width = sizes
        .scale(150.0)
        .min((panel_width - sizes.spacing.md * 2.0).max(1.0));
    let ui_state = &state.domains.ui.state;

    let mut genre_groups = row![].spacing(gap).align_y(Alignment::Center);

    let genres = match state.tab_manager.active_tab() {
        crate::domains::ui::tabs::TabState::Library(tab) => {
            UiGenre::for_library_type(tab.library_type)
        }
        _ => UiGenre::all(),
    };
    for genre in genres {
        let is_selected = ui_state.selected_genres.iter().any(|x| x == genre);
        let chip = button(text(genre.to_string()).size(fonts.caption).color(
            if is_selected {
                MediaServerTheme::TEXT_PRIMARY
            } else {
                MediaServerTheme::TEXT_SECONDARY
            },
        ))
        .padding([sizes.scale(6.0), sizes.spacing.sm])
        .style(filter_chip_style(is_selected))
        .on_press(LibraryUiMessage::ToggleFilterGenre(*genre).into());
        genre_groups = genre_groups.push(chip);
    }
    let genre_groups = genre_groups.wrap();

    let mut ratings = row![].spacing(gap).align_y(Alignment::Center);
    for label in ferrex_core::api::types::filters::PARENTAL_RATINGS
        .iter()
        .copied()
        .chain(["OTHER", "UNRATED"])
    {
        let selected =
            ui_state.selected_content_ratings.iter().any(|r| r == label);
        ratings = ratings.push(
            button(text(label).size(fonts.caption))
                .padding([sizes.scale(6.0), sizes.spacing.sm])
                .style(filter_chip_style(selected))
                .on_press(
                    LibraryUiMessage::ToggleFilterContentRating(label).into(),
                ),
        );
    }

    // Decade dropdown
    let decades = UiDecade::all();
    let selected_decade = ui_state.selected_decade;
    let decade_pick = pick_list(decades, selected_decade, |opt| {
        LibraryUiMessage::SetFilterDecade(opt).into()
    })
    .placeholder("Decade")
    .text_size(fonts.caption)
    .width(Length::Fixed(field_width));

    // Resolution dropdown
    let resolutions = UiResolution::all();
    let res_pick =
        pick_list(resolutions, Some(ui_state.selected_resolution), |opt| {
            LibraryUiMessage::SetFilterResolution(opt).into()
        })
        .placeholder("Resolution")
        .text_size(fonts.caption)
        .width(Length::Fixed(field_width));

    // Watch status dropdown
    let watch_statuses = UiWatchStatus::all();
    let ws_pick = pick_list(
        watch_statuses,
        Some(ui_state.selected_watch_status),
        |opt| LibraryUiMessage::SetFilterWatchStatus(opt).into(),
    )
    .placeholder("Watch Status")
    .text_size(fonts.caption)
    .width(Length::Fixed(field_width));

    let selects = row![
        column![
            text("Decade")
                .size(fonts.small)
                .color(MediaServerTheme::TEXT_SECONDARY),
            decade_pick,
        ]
        .spacing(4),
        column![
            text("Resolution")
                .size(fonts.small)
                .color(MediaServerTheme::TEXT_SECONDARY),
            res_pick,
        ]
        .spacing(4),
        column![
            text("Watch Status")
                .size(fonts.small)
                .color(MediaServerTheme::TEXT_SECONDARY),
            ws_pick,
        ]
        .spacing(4),
    ]
    .spacing(gap)
    .align_y(Alignment::Start)
    .wrap();

    let actions = row![
        button(text("Clear").size(fonts.caption))
            .on_press(LibraryUiMessage::ClearFilters.into())
            .style(theme::Button::Text.style()),
        button(text("Apply").size(fonts.caption))
            .on_press(LibraryUiMessage::ApplyFilters.into())
            .style(theme::Button::Primary.style()),
    ]
    .spacing(12);

    let header = row![
        text("Filters")
            .size(fonts.body_lg)
            .color(MediaServerTheme::TEXT_PRIMARY),
        Space::new().width(Length::Fill),
        button(icon_text_with_size(Icon::X, sizes.icon.sm))
            .padding([6, 8])
            .style(theme::Button::Icon.style())
            .on_press(LibraryUiMessage::ToggleFilterPanel.into()),
    ]
    .align_y(Alignment::Center);

    let body = column![
        column![
            text("Genres")
                .size(fonts.small)
                .color(MediaServerTheme::TEXT_SECONDARY),
            genre_groups,
        ]
        .spacing(gap),
        column![
            text("Parental rating")
                .size(fonts.small)
                .color(MediaServerTheme::TEXT_SECONDARY),
            ratings.wrap(),
        ]
        .spacing(gap),
        selects,
    ]
    .spacing(sizes.spacing.md);
    let panel = super::components::primitives::PinnedPanel::new(
        scrollable(body)
            .id("browse-filter-body")
            .height(Length::Shrink),
        row![Space::new().width(Length::Fill), actions]
            .align_y(Alignment::Center),
    )
    .header(header)
    .spacing(sizes.spacing.md);
    container(
        container(panel)
            .padding(sizes.spacing.md)
            .width(Length::Fixed(panel_width))
            .max_height(panel_height)
            .style(theme::Container::Card.style()),
    )
    .align_x(iced::alignment::Horizontal::Right)
    .width(Length::Fill)
    .into()
}

fn filter_chip_style(
    is_selected: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
        let (background, border_color, text_color) = if is_selected {
            match status {
                button::Status::Hovered | button::Status::Pressed => {
                    (accent_hover(), accent(), MediaServerTheme::TEXT_PRIMARY)
                }
                _ => (accent(), accent(), MediaServerTheme::TEXT_PRIMARY),
            }
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => (
                    MediaServerTheme::CARD_HOVER,
                    accent(),
                    MediaServerTheme::TEXT_PRIMARY,
                ),
                _ => (
                    MediaServerTheme::CARD_BG,
                    MediaServerTheme::BORDER_COLOR,
                    MediaServerTheme::TEXT_SECONDARY,
                ),
            }
        };

        button::Style {
            text_color,
            background: Some(Background::Color(background)),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: Radius::from(16.0),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}
