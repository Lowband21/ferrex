use crate::{
    common::ui_utils::icon_text_with_size,
    domains::{
        auth::permissions::StatePermissionExt,
        ui::{
            messages::UiMessage,
            settings_ui::SettingsUiMessage,
            shell_ui::{Destination, UiShellMessage},
            theme,
            types::ViewState,
        },
    },
    infra::constants::layout::header::HEIGHT,
    state::State,
};

use iced::{
    Element, Length,
    widget::{Space, Stack, button, container, row, text, tooltip},
};

use lucide_icons::Icon;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_header<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let content = view_header_content(state);
    let sizes = &state.domains.ui.state.size_provider;
    let inset = sizes
        .design
        .as_ref()
        .filter(|d| {
            d.platform == ferrex_design::Platform::Desktop
                && !state.interface_mode.is_tenfoot()
        })
        .and_then(|d| d.dimension("preview.header.contentInset"));
    if let Some(inset) = inset {
        container(content)
            .padding([0.0, inset * sizes.scale])
            .height(64.0 * sizes.scale)
            .align_y(iced::alignment::Vertical::Center)
            .width(Length::Fill)
            .into()
    } else {
        content
    }
}

fn view_header_content<'a>(state: &'a State) -> Element<'a, UiMessage> {
    if state.interface_mode.is_tenfoot() {
        return view_tenfoot_primary_header(state);
    }

    let sizes = &state.domains.ui.state.size_provider;
    let height = if sizes.design.as_ref().is_some_and(|d| {
        d.platform == ferrex_design::Platform::Desktop
            && d.number("preview.controls.quietMarkers") == Some(1.0)
    }) {
        64.0 * sizes.scale
    } else {
        HEIGHT
    };
    let fonts = &state.domains.ui.state.size_provider.font;

    match &state.domains.ui.state.view {
        ViewState::Library | ViewState::Channels | ViewState::Search(_) => {
            // New header layout: Left (Home, Back if history exists, Library tabs), Center (Search), Right (Controls)
            let mut left_section_items = vec![];

            // Home button
            left_section_items.push(
                button(
                    container(icon_text_with_size(Icon::House, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateHome.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
            );

            // Back button (only if navigation history exists)
            if !state.domains.ui.state.navigation_history.is_empty() {
                left_section_items.push(
                    button(
                        container(icon_text_with_size(Icon::ChevronLeft, 16.0))
                            .center_x(Length::Fill)
                            .center_y(Length::Fill),
                    )
                    .on_press(UiShellMessage::NavigateBack.into())
                    .style(theme::Button::HeaderIcon.style())
                    .width(Length::Fixed(HEIGHT))
                    .height(HEIGHT)
                    .into(),
                );
            }

            left_section_items.push(Space::new().width(20).into()); // Gap between buttons and library tabs

            // Library tabs
            left_section_items.push(
                container(create_library_tabs(state))
                    .align_y(iced::alignment::Vertical::Center)
                    .into(),
            );

            let left_section =
                row(left_section_items).align_y(iced::Alignment::Center);

            // Center section left empty to keep layout balanced
            let center_section =
                container(Space::new().width(Length::Shrink).height(height))
                    .width(Length::Shrink)
                    .height(height)
                    .align_x(iced::alignment::Horizontal::Center)
                    .align_y(iced::alignment::Vertical::Center);

            // Right section - Controls
            let search_button = search_shortcut_button();

            let mut right_section = row![
                search_button,
                button(
                    container(icon_text_with_size(
                        if fullscreen_active(state) {
                            Icon::Minimize
                        } else {
                            Icon::Maximize
                        },
                        16.0,
                    ))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::ToggleFullscreen.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
            ]
            .align_y(iced::Alignment::Center);

            if !state.domains.library.state.active_scans.is_empty() {
                let active_count =
                    state.domains.library.state.active_scans.len();
                right_section = right_section.push(
                    container(
                        row![
                            icon_text_with_size(Icon::FileScan, 16.0),
                            text(format!(" {}", active_count))
                                .size(fonts.caption)
                                .color(theme::MediaServerTheme::TEXT_PRIMARY),
                        ]
                        .spacing(6)
                        .align_y(iced::Alignment::Center),
                    )
                    .padding([0, 12])
                    .style(theme::Container::HeaderAccent.style()),
                );
            }

            // right_section = right_section.push({
            //     let element: Element<UiMessage> = if state
            //         .permission_checker()
            //         .can_view_admin_dashboard()
            //     {
            //         button(
            //             container(icon_text_with_size(Icon::Settings, 16.0))
            //                 .center_x(Length::Fill)
            //                 .center_y(Length::Fill),
            //         )
            //         .on_press(SettingsUiMessage::ShowLibraryManagement.into())
            //         .style(theme::Button::HeaderIcon.style())
            //         .width(Length::Fixed(height))
            //         .height(height)
            //         .into()
            //     } else {
            //         Space::new().width(height).into()
            //     };
            //     element
            // });

            right_section = right_section.push(
                button(
                    container(icon_text_with_size(Icon::Settings, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(SettingsUiMessage::ShowSettings.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
            );
            right_section =
                right_section.push(interface_mode_toggle_button(state));

            // Stack layout to achieve proper center alignment
            Stack::new()
                .push(
                    // Base layer: centered search
                    container(center_section)
                        .width(Length::Fill)
                        .height(height)
                        .align_x(iced::alignment::Horizontal::Center)
                        .align_y(iced::alignment::Vertical::Center),
                )
                .push(
                    // Top layer: left and right sections
                    row![
                        container(left_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                        Space::new().width(Length::Fill),
                        container(right_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                    ]
                    .width(Length::Fill)
                    .height(height)
                    .align_y(if height == HEIGHT {
                        iced::Alignment::Start
                    } else {
                        iced::Alignment::Center
                    }),
                )
                .width(Length::Fill)
                .height(height)
                .into()
        }
        ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. }
        | ViewState::EpisodeDetail { .. }
        | ViewState::CollectionDetail { .. } => {
            // Detail views header with global search in the center
            let left_section_items = vec![
                // Home button
                button(
                    container(icon_text_with_size(Icon::House, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateHome.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
                // Back button (always shown in detail views since we came from somewhere)
                button(
                    container(icon_text_with_size(Icon::ChevronLeft, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
            ];

            let left_section =
                row(left_section_items).align_y(iced::Alignment::Center);

            let center_section =
                container(Space::new().width(Length::Shrink).height(height))
                    .width(Length::Shrink)
                    .height(height)
                    .align_x(iced::alignment::Horizontal::Center)
                    .align_y(iced::alignment::Vertical::Center);

            // Right section - same controls as library view
            let search_button = search_shortcut_button();

            let right_section = row![
                search_button,
                // Fullscreen toggle
                button(
                    container(icon_text_with_size(
                        if fullscreen_active(state) {
                            Icon::Minimize
                        } else {
                            Icon::Maximize
                        },
                        16.0,
                    ))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                )
                .on_press(UiShellMessage::ToggleFullscreen.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
                // Admin settings (show only if user has permissions)
                {
                    let admin_element: Element<'_, UiMessage> = if state
                        .permission_checker()
                        .can_view_admin_dashboard()
                    {
                        button(
                            container(icon_text_with_size(
                                Icon::Settings,
                                16.0,
                            ))
                            .center_x(Length::Fill)
                            .center_y(Length::Fill),
                        )
                        .on_press(
                            SettingsUiMessage::ShowLibraryManagement.into(),
                        )
                        .style(theme::Button::HeaderIcon.style())
                        .width(Length::Fixed(HEIGHT))
                        .height(HEIGHT)
                        .into()
                    } else {
                        Space::new().width(height).into()
                    };
                    admin_element
                },
                button(
                    container(icon_text_with_size(Icon::UserPen, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill)
                )
                .on_press(SettingsUiMessage::ShowSettings.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
                interface_mode_toggle_button(state),
            ]
            .align_y(iced::Alignment::Center);

            Stack::new()
                .push(
                    // Base layer: centered search
                    container(center_section)
                        .width(Length::Fill)
                        .height(height)
                        .align_x(iced::alignment::Horizontal::Center)
                        .align_y(iced::alignment::Vertical::Center),
                )
                .push(
                    // Top layer: left and right sections
                    row![
                        container(left_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                        Space::new().width(Length::Fill),
                        container(right_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                    ]
                    .width(Length::Fill)
                    .height(height)
                    .align_y(if height == HEIGHT {
                        iced::Alignment::Start
                    } else {
                        iced::Alignment::Center
                    }),
                )
                .width(Length::Fill)
                .height(height)
                .into()
        }
        ViewState::AdminDashboard => {
            // Generic header for admin dashboard with back/home and controls
            let left_section_items = vec![
                // Home button
                button(
                    container(icon_text_with_size(Icon::House, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateHome.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
                // Back button
                button(
                    container(icon_text_with_size(Icon::ChevronLeft, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(SettingsUiMessage::HideAdminDashboard.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
            ];

            let left_section =
                row(left_section_items).align_y(iced::Alignment::Center);

            // Right section - Controls
            let mut right_section = row![
                // Fullscreen toggle
                button(
                    container(icon_text_with_size(
                        if fullscreen_active(state) {
                            Icon::Minimize
                        } else {
                            Icon::Maximize
                        },
                        16.0,
                    ))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                )
                .on_press(UiShellMessage::ToggleFullscreen.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
            ]
            .align_y(iced::Alignment::Center);

            // Library management (admin) button
            right_section = right_section.push({
                let element: Element<UiMessage> = if state
                    .permission_checker()
                    .can_view_admin_dashboard()
                {
                    button(
                        container(icon_text_with_size(Icon::Settings, 16.0))
                            .center_x(Length::Fill)
                            .center_y(Length::Fill),
                    )
                    .on_press(SettingsUiMessage::ShowLibraryManagement.into())
                    .style(theme::Button::HeaderIcon.style())
                    .width(Length::Fixed(HEIGHT))
                    .height(HEIGHT)
                    .into()
                } else {
                    Space::new().width(height).into()
                };
                element
            });

            // Users management button
            right_section = right_section.push({
                let element: Element<UiMessage> =
                    if state.permission_checker().can_view_users() {
                        button(
                            container(icon_text_with_size(Icon::Users, 16.0))
                                .center_x(Length::Fill)
                                .center_y(Length::Fill),
                        )
                        .on_press(SettingsUiMessage::ShowUserManagement.into())
                        .style(theme::Button::HeaderIcon.style())
                        .width(Length::Fixed(HEIGHT))
                        .height(HEIGHT)
                        .into()
                    } else {
                        Space::new().width(height).into()
                    };
                element
            });

            // Profile button
            right_section = right_section.push(
                button(
                    container(icon_text_with_size(Icon::UserPen, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(SettingsUiMessage::ShowSettings.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
            );
            right_section =
                right_section.push(interface_mode_toggle_button(state));

            Stack::new()
                .push(
                    // Base layer: centered title
                    container(
                        text("Admin Dashboard")
                            .size(fonts.subtitle)
                            .color(theme::MediaServerTheme::TEXT_PRIMARY),
                    )
                    .width(Length::Fill)
                    .height(height)
                    .align_x(iced::alignment::Horizontal::Center)
                    .align_y(iced::alignment::Vertical::Center),
                )
                .push(
                    // Top layer: left and right sections
                    row![
                        container(left_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                        Space::new().width(Length::Fill),
                        container(right_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                    ]
                    .width(Length::Fill)
                    .height(height)
                    .align_y(if height == HEIGHT {
                        iced::Alignment::Start
                    } else {
                        iced::Alignment::Center
                    }),
                )
                .width(Length::Fill)
                .height(height)
                .into()
        }
        ViewState::UserSettings => {
            // Simple header for user settings view
            let left_section = row![
                button(
                    container(icon_text_with_size(Icon::House, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateHome.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
                button(
                    container(icon_text_with_size(Icon::ChevronLeft, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
            ]
            .align_y(iced::Alignment::Center);

            let mut right_section = row![
                button(
                    container(icon_text_with_size(
                        if fullscreen_active(state) {
                            Icon::Minimize
                        } else {
                            Icon::Maximize
                        },
                        16.0,
                    ))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                )
                .on_press(UiShellMessage::ToggleFullscreen.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
            ]
            .align_y(iced::Alignment::Center);

            right_section = right_section.push(
                button(
                    container(icon_text_with_size(Icon::UserPen, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(SettingsUiMessage::ShowSettings.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
            );
            right_section =
                right_section.push(interface_mode_toggle_button(state));

            Stack::new()
                .push(
                    container(
                        text("User Settings")
                            .size(fonts.subtitle)
                            .color(theme::MediaServerTheme::TEXT_PRIMARY),
                    )
                    .width(Length::Fill)
                    .height(height)
                    .align_x(iced::alignment::Horizontal::Center)
                    .align_y(iced::alignment::Vertical::Center),
                )
                .push(
                    row![
                        container(left_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                        Space::new().width(Length::Fill),
                        container(right_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                    ]
                    .width(Length::Fill)
                    .height(height)
                    .align_y(if height == HEIGHT {
                        iced::Alignment::Start
                    } else {
                        iced::Alignment::Center
                    }),
                )
                .width(Length::Fill)
                .height(height)
                .into()
        }
        ViewState::LibraryManagement => {
            let left_section_items = vec![
                // Home button
                button(
                    container(icon_text_with_size(Icon::House, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateHome.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
                // Back button (always shown since we came from library)
                button(
                    container(icon_text_with_size(Icon::ChevronLeft, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
            ];

            let left_section =
                row(left_section_items).align_y(iced::Alignment::Center);
            let right_section = row![interface_mode_toggle_button(state)]
                .align_y(iced::Alignment::Center);

            Stack::new()
                .push(
                    // Base layer: centered title
                    container(
                        text("Library Management")
                            .size(fonts.subtitle)
                            .color(theme::MediaServerTheme::TEXT_PRIMARY),
                    )
                    .width(Length::Fill)
                    .height(height)
                    .align_x(iced::alignment::Horizontal::Center)
                    .align_y(iced::alignment::Vertical::Center),
                )
                .push(
                    // Top layer: left and right sections
                    row![
                        container(left_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                        Space::new().width(Length::Fill),
                        container(right_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                    ]
                    .width(Length::Fill)
                    .height(height)
                    .align_y(if height == HEIGHT {
                        iced::Alignment::Start
                    } else {
                        iced::Alignment::Center
                    }),
                )
                .width(Length::Fill)
                .height(height)
                .into()
        }
        // Note: Duplicate AdminDashboard branch removed (handled above)
        ViewState::AdminUsers => {
            // Header for User Management view
            let left_section_items = vec![
                // Home button
                button(
                    container(icon_text_with_size(Icon::House, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateHome.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
                // Back button
                button(
                    container(icon_text_with_size(Icon::ChevronLeft, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT)
                .into(),
            ];

            let left_section =
                row(left_section_items).align_y(iced::Alignment::Center);
            let right_section = row![interface_mode_toggle_button(state)]
                .align_y(iced::Alignment::Center);

            Stack::new()
                .push(
                    container(
                        text("User Management")
                            .size(fonts.subtitle)
                            .color(theme::MediaServerTheme::TEXT_PRIMARY),
                    )
                    .width(Length::Fill)
                    .height(height)
                    .align_x(iced::alignment::Horizontal::Center)
                    .align_y(iced::alignment::Vertical::Center),
                )
                .push(
                    row![
                        container(left_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                        Space::new().width(Length::Fill),
                        container(right_section)
                            .padding([0, 0])
                            .align_y(iced::alignment::Vertical::Center),
                    ]
                    .width(Length::Fill)
                    .height(height)
                    .align_y(if height == HEIGHT {
                        iced::Alignment::Start
                    } else {
                        iced::Alignment::Center
                    }),
                )
                .width(Length::Fill)
                .height(height)
                .into()
        }
        _ => {
            // No header for other views
            Space::new().height(0).into()
        }
    }
}

fn view_tenfoot_primary_header<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let is_detail = matches!(
        state.domains.ui.state.view,
        ViewState::MovieDetail { .. }
            | ViewState::SeriesDetail { .. }
            | ViewState::SeasonDetail { .. }
            | ViewState::EpisodeDetail { .. }
            | ViewState::CollectionDetail { .. }
    );

    let mut left_section_items =
        vec![shell_icon_button(Icon::House, UiShellMessage::NavigateHome)];

    if is_detail || !state.domains.ui.state.navigation_history.is_empty() {
        left_section_items.push(shell_icon_button(
            Icon::ChevronLeft,
            UiShellMessage::NavigateBack,
        ));
    }

    if !is_detail {
        left_section_items.push(Space::new().width(20).into());
        left_section_items.push(
            container(create_library_tabs(state))
                .align_y(iced::alignment::Vertical::Center)
                .into(),
        );
    }

    let left_section = row(left_section_items).align_y(iced::Alignment::Center);

    let title = if is_detail { "Details" } else { "Ferrex Home" };
    let center_section = container(
        text(title)
            .size(fonts.subtitle)
            .color(theme::MediaServerTheme::TEXT_PRIMARY),
    )
    .width(Length::Shrink)
    .height(HEIGHT)
    .align_x(iced::alignment::Horizontal::Center)
    .align_y(iced::alignment::Vertical::Center);

    let mut right_section =
        row![search_shortcut_button(), fullscreen_toggle_button(state),]
            .align_y(iced::Alignment::Center);

    if !state.domains.library.state.active_scans.is_empty() {
        let active_count = state.domains.library.state.active_scans.len();
        right_section = right_section.push(
            container(
                row![
                    icon_text_with_size(Icon::FileScan, 16.0),
                    text(format!(" {}", active_count))
                        .size(fonts.caption)
                        .color(theme::MediaServerTheme::TEXT_PRIMARY),
                ]
                .spacing(6)
                .align_y(iced::Alignment::Center),
            )
            .padding([0, 12])
            .style(theme::Container::HeaderAccent.style()),
        );
    }

    right_section = right_section.push(interface_mode_toggle_button(state));

    Stack::new()
        .push(
            container(center_section)
                .width(Length::Fill)
                .height(HEIGHT)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Center),
        )
        .push(
            row![
                container(left_section)
                    .padding([0, 0])
                    .align_y(iced::alignment::Vertical::Center),
                Space::new().width(Length::Fill),
                container(right_section)
                    .padding([0, 0])
                    .align_y(iced::alignment::Vertical::Center),
            ]
            .width(Length::Fill)
            .height(HEIGHT),
        )
        .width(Length::Fill)
        .height(HEIGHT)
        .into()
}

fn search_shortcut_button<'a>() -> Element<'a, UiMessage> {
    tooltip(
        shell_icon_button(Icon::Search, UiShellMessage::OpenSearchOverlay),
        "Search · Ctrl+F",
        tooltip::Position::Bottom,
    )
    .into()
}

fn shell_icon_button<'a>(
    icon: Icon,
    message: UiShellMessage,
) -> Element<'a, UiMessage> {
    button(
        container(icon_text_with_size(icon, 16.0))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .on_press(message.into())
    .style(theme::Button::HeaderIcon.style())
    .width(Length::Fixed(HEIGHT))
    .height(HEIGHT)
    .into()
}

fn fullscreen_active(state: &State) -> bool {
    state.is_fullscreen
        || state.domains.ui.state.is_fullscreen
        || state.domains.player.state.is_fullscreen
}

fn fullscreen_toggle_button<'a>(state: &State) -> Element<'a, UiMessage> {
    shell_icon_button(
        if fullscreen_active(state) {
            Icon::Minimize
        } else {
            Icon::Maximize
        },
        UiShellMessage::ToggleFullscreen,
    )
}

fn interface_mode_toggle_button<'a>(state: &State) -> Element<'a, UiMessage> {
    shell_icon_button(
        if state.interface_mode.is_tenfoot() {
            Icon::Monitor
        } else {
            Icon::Tv
        },
        UiShellMessage::ToggleInterfaceMode,
    )
}

fn create_library_tabs<'a>(state: &'a State) -> Element<'a, UiMessage> {
    use crate::domains::ui::tabs::TabId;

    let fonts = &state.domains.ui.state.size_provider.font;

    // Tabs are driven by the library domain's metadata list, not the media repo cache.
    // This allows the header to populate as soon as libraries are known, even if the
    // library cache is still bootstrapping/syncing in the background.
    let mut tabs_vec: Vec<Element<UiMessage>> = Vec::new();

    let active_tab_id = state.tab_manager.active_tab_id();
    let search_active =
        matches!(state.domains.ui.state.view, ViewState::Search(_));
    let channels_active =
        crate::domains::ui::shell_ui::destinations::active(state)
            == Some(Destination::Channels);

    let sizes = &state.domains.ui.state.size_provider;
    if !state.interface_mode.is_tenfoot()
        && sizes.design.as_ref().is_some_and(|d| {
            d.platform == ferrex_design::Platform::Desktop
                && d.number("preview.controls.quietMarkers") == Some(1.0)
        })
    {
        use crate::domains::ui::views::components::primitives::{
            ControlState, ControlStyle,
        };
        let accent = crate::infra::theme::accent::accent();
        let mut items = Vec::new();
        let mut add = |label: String,
                       destination: Destination,
                       selected: bool,
                       id: String| {
            items.push(ControlStyle::quiet_navigation(
                label,
                id,
                Some(UiMessage::from(UiShellMessage::SelectDestination(
                    destination,
                ))),
                ControlState {
                    selected,
                    focused: false,
                },
                sizes,
                accent,
            ));
        };
        add(
            "Home".into(),
            Destination::Home,
            !search_active && !channels_active && active_tab_id == TabId::Home,
            "quiet-home".into(),
        );
        add(
            "Collections".into(),
            Destination::Collections,
            !search_active
                && !channels_active
                && active_tab_id == TabId::Collections,
            "quiet-collections".into(),
        );
        add(
            "Channels".into(),
            Destination::Channels,
            channels_active,
            "quiet-channels".into(),
        );
        for library in state
            .domains
            .library
            .state
            .libraries
            .iter()
            .filter(|l| l.enabled)
        {
            add(
                library.name.clone(),
                Destination::Browse(library.id),
                !search_active
                    && !channels_active
                    && active_tab_id == TabId::Library(library.id),
                format!("quiet-library-{}", library.id),
            );
        }
        return row(items).align_y(iced::Alignment::Center).into();
    }

    // Home tab - curated collections across all libraries
    let home_style =
        if !search_active && !channels_active && active_tab_id == TabId::Home {
            if state
                .design_preview
                .as_ref()
                .is_some_and(|p| p.atmosphere.is_some())
            {
                atmosphere_home_tab_style
            } else {
                theme::Button::HeaderTabActive.style()
            }
        } else {
            theme::Button::HeaderIcon.style()
        };
    tabs_vec.push(
        button(
            container(text("Home").size(fonts.caption)).center_y(Length::Fill),
        )
        .on_press(UiShellMessage::SelectDestination(Destination::Home).into())
        .style(home_style)
        .padding([0, 16])
        .height(HEIGHT)
        .into(),
    );

    let collections_style = if !search_active
        && !channels_active
        && active_tab_id == TabId::Collections
    {
        theme::Button::HeaderTabActive.style()
    } else {
        theme::Button::HeaderIcon.style()
    };
    tabs_vec.push(
        button(
            container(text("Collections").size(fonts.caption))
                .center_y(Length::Fill),
        )
        .on_press(
            UiShellMessage::SelectDestination(Destination::Collections).into(),
        )
        .style(collections_style)
        .padding([0, 16])
        .height(HEIGHT)
        .into(),
    );

    tabs_vec.push(
        button(
            container(text("Channels").size(fonts.caption))
                .center_y(Length::Fill),
        )
        .on_press(
            UiShellMessage::SelectDestination(Destination::Channels).into(),
        )
        .style(if channels_active {
            theme::Button::HeaderTabActive.style()
        } else {
            theme::Button::HeaderIcon.style()
        })
        .padding([0, 16])
        .height(HEIGHT)
        .into(),
    );

    // Library tabs from server/library domain metadata
    for library in state
        .domains
        .library
        .state
        .libraries
        .iter()
        .filter(|l| l.enabled)
    {
        let tab_id = TabId::Library(library.id);
        let button_style =
            if !search_active && !channels_active && active_tab_id == tab_id {
                theme::Button::HeaderTabActive.style()
            } else {
                theme::Button::HeaderIcon.style()
            };

        tabs_vec.push(
            button(
                container(text(library.name.as_str()).size(fonts.caption))
                    .center_y(Length::Fill),
            )
            .on_press(
                UiShellMessage::SelectDestination(Destination::Browse(
                    library.id,
                ))
                .into(),
            )
            .style(button_style)
            .padding([0, 16])
            .height(HEIGHT)
            .into(),
        );
    }

    row(tabs_vec).into()
}

// A bounded native material study keeps the production tab action and input,
// with a quieter local active treatment. Ordinary navigation is unchanged.
fn atmosphere_home_tab_style(
    _theme: &iced::Theme,
    status: button::Status,
) -> button::Style {
    button::Style {
        background: Some(iced::Background::Color(
            if status == button::Status::Hovered {
                iced::Color::from_rgb8(34, 63, 69)
            } else {
                iced::Color::from_rgb8(23, 38, 43)
            },
        )),
        text_color: iced::Color::from_rgb8(170, 225, 230),
        border: iced::Border {
            color: iced::Color::from_rgb8(52, 105, 111),
            width: 1.,
            radius: 2.into(),
        },
        ..Default::default()
    }
}
