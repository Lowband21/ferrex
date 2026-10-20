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
        .and_then(|d| d.dimension("preview.header.contentInset"))
        .or_else(|| {
            (!state.interface_mode.is_tenfoot()).then_some(
                (super::library_surface::view::content_inset(
                    state.window_size.width,
                    sizes.scale,
                ) / sizes.scale
                    - 16.0)
                    .max(0.0),
            )
        });
    if let Some(inset) = inset {
        let height =
            if matches!(state.domains.ui.state.view, ViewState::UserSettings)
                && super::settings::compact_height(state)
            {
                HEIGHT
            } else {
                64.0 * sizes.scale
            };
        container(content)
            .padding([0.0, inset * sizes.scale])
            .height(height)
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
    let height =
        if matches!(state.domains.ui.state.view, ViewState::UserSettings)
            && super::settings::compact_height(state)
        {
            HEIGHT
        } else if sizes.design.as_ref().is_some_and(|d| {
            d.platform == ferrex_design::Platform::Desktop
                && d.number("preview.controls.quietMarkers") == Some(1.0)
        }) {
            64.0 * sizes.scale
        } else {
            HEIGHT
        };
    let fonts = &state.domains.ui.state.size_provider.font;

    match &state.domains.ui.state.view {
        ViewState::Library
        | ViewState::Channels
        | ViewState::Search(_)
        | ViewState::CollectionDetail { .. } => {
            // New header layout: Left (Home, Back if history exists, Library tabs), Center (Search), Right (Controls)
            let mut left_section_items = vec![];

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
                    container(
                        row![
                            icon_text_with_size(Icon::User, 16.0),
                            text("Account")
                                .font(iced::Font::with_name("Inter"))
                                .size(fonts.caption)
                        ]
                        .spacing(6)
                        .align_y(iced::Alignment::Center),
                    )
                    .center_y(Length::Fill),
                )
                .on_press(SettingsUiMessage::ShowSettings.into())
                .style(theme::Button::HeaderIcon.style())
                .padding([0, 12])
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
        | ViewState::EpisodeDetail { .. } => {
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
            let title: Element<'a, UiMessage> =
                if super::settings::compact_height(state) {
                    Space::new().into()
                } else {
                    text("User Settings")
                        .size(fonts.subtitle)
                        .color(theme::MediaServerTheme::TEXT_PRIMARY)
                        .into()
                };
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
                    container(title)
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
    use crate::domains::ui::shell_ui::tenfoot::{
        HEADER_TARGETS, HeaderTarget, Message,
    };
    use crate::domains::ui::views::tenfoot::Route;
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let active = match crate::domains::ui::views::tenfoot::route(state) {
        Some(Route::Home) => Some(HeaderTarget::Home),
        Some(Route::Browse(_)) => Some(HeaderTarget::Browse),
        Some(Route::Collections | Route::Collection(_)) => {
            Some(HeaderTarget::Collections)
        }
        Some(Route::Channels) => Some(HeaderTarget::Channels),
        Some(Route::Search) => Some(HeaderTarget::Search),
        Some(Route::Settings | Route::Management(_)) => {
            Some(HeaderTarget::Account)
        }
        _ => crate::domains::ui::shell_ui::destinations::active(state).map(
            |destination| match destination {
                Destination::Home => HeaderTarget::Home,
                Destination::Browse(_) | Destination::BrowseAll => {
                    HeaderTarget::Browse
                }
                Destination::Collections => HeaderTarget::Collections,
                Destination::Channels => HeaderTarget::Channels,
            },
        ),
    };
    let focused = state.domains.ui.state.tenfoot_shell.header_focus;
    let control = |target: HeaderTarget, label: &'static str| {
        let selected = active == Some(target);
        let has_focus = focused == Some(target);
        button(text(label).size(sizes.scale_font(24.0)))
            .padding([10.0 * scale, 14.0 * scale])
            .on_press(Message::ActivateHeader(target).into())
            .style(move |_: &iced::Theme, status| iced::widget::button::Style {
                background: matches!(
                    status,
                    iced::widget::button::Status::Hovered
                )
                .then_some(iced::Background::Color(iced::Color::from_rgba(
                    0.52, 0.78, 0.79, 0.1,
                ))),
                text_color: if selected || has_focus {
                    theme::MediaServerTheme::TEXT_PRIMARY
                } else {
                    theme::MediaServerTheme::TEXT_SECONDARY
                },
                border: iced::Border {
                    color: if has_focus {
                        theme::MediaServerTheme::TEXT_PRIMARY
                    } else if selected {
                        theme::design_accent()
                    } else {
                        iced::Color::TRANSPARENT
                    },
                    width: if has_focus {
                        2.0 * scale
                    } else if selected {
                        1.0 * scale
                    } else {
                        0.0
                    },
                    radius: (8.0 * scale).into(),
                },
                ..Default::default()
            })
    };
    let collapsed = crate::domains::ui::views::tenfoot::header_collapsed(state);
    let navigation: Element<'a, UiMessage> = if collapsed {
        // The existing semantic header focus chooses the visible destination.
        // Left/Right keep traversing all six targets; OK/Back retain their usual
        // command/return paths. Pointer arrows activate adjacent destinations.
        let current = focused.or(active).unwrap_or(HeaderTarget::Home);
        let index = HEADER_TARGETS
            .iter()
            .position(|target| *target == current)
            .unwrap_or(0);
        let previous = index.checked_sub(1).map(|index| HEADER_TARGETS[index]);
        let next = HEADER_TARGETS.get(index + 1).copied();
        let edge = |target: Option<HeaderTarget>, label| {
            let button = control(target.unwrap_or(current), label)
                .width(40.0 * scale)
                .padding([10.0 * scale, 0.0])
                .style(theme::Button::Text.style())
                .on_press_maybe(
                    target.map(|target| Message::ActivateHeader(target).into()),
                );
            tooltip(
                button,
                target.map_or("", HeaderTarget::label),
                iced::widget::tooltip::Position::Bottom,
            )
        };
        row![
            edge(previous, "‹"),
            container(control(current, current.label()).width(Length::Fill))
                .width(Length::Fill)
                .id(iced::widget::Id::from(format!(
                    "tenfoot-header:{current:?}"
                ))),
            edge(next, "›"),
        ]
        .spacing(8.0 * scale)
        .align_y(iced::Alignment::Center)
        .into()
    } else {
        let wraps = crate::domains::ui::views::tenfoot::header_wraps(state);
        let mut first_row = None;
        let mut navigation =
            row![].spacing(8.0 * scale).align_y(iced::Alignment::Center);
        for target in HEADER_TARGETS {
            if wraps && target == HeaderTarget::Channels {
                first_row = Some(navigation);
                navigation = row![]
                    .spacing(8.0 * scale)
                    .align_y(iced::Alignment::Center);
            }
            if !wraps && target == HeaderTarget::Search {
                navigation = navigation.push(Space::new().width(Length::Fill));
            }
            navigation =
                navigation.push(container(control(target, target.label())).id(
                    iced::widget::Id::from(format!(
                        "tenfoot-header:{target:?}"
                    )),
                ));
        }
        if let Some(first) = first_row {
            iced::widget::column![first, navigation]
                .spacing(8.0 * scale)
                .into()
        } else {
            navigation.into()
        }
    };
    container(navigation)
        .width(Length::Fill)
        .height(crate::domains::ui::views::tenfoot::header_height(state))
        .align_y(iced::alignment::Vertical::Center)
        .padding([
            6.0 * scale,
            (24.0 * scale).min(state.window_size.width * 0.04),
        ])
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
    use crate::domains::ui::views::components::primitives::{
        ControlState, ControlStyle,
    };
    let active = crate::domains::ui::shell_ui::destinations::active(state);
    let sizes = &state.domains.ui.state.size_provider;
    let browse =
        crate::domains::ui::shell_ui::destinations::browse_destination(state);
    let items = [
        ("Home", Some(Destination::Home)),
        ("Browse", browse),
        ("Collections", Some(Destination::Collections)),
        ("Channels", Some(Destination::Channels)),
    ];
    row(items.into_iter().map(|(label, destination)| {
        let selected = (destination.is_some() && active == destination)
            || (label == "Browse"
                && matches!(
                    active,
                    Some(Destination::Browse(_) | Destination::BrowseAll)
                ));
        ControlStyle::quiet_navigation(
            label,
            format!("primary-{label}"),
            destination.map(|destination| {
                UiMessage::from(UiShellMessage::SelectDestination(destination))
            }),
            ControlState {
                selected,
                focused: false,
            },
            sizes,
            crate::infra::theme::accent::accent(),
        )
    }))
    .align_y(iced::Alignment::Center)
    .into()
}

/// Height of the existing native primary header wrapper.
pub fn actual_height(state: &State) -> f32 {
    if state.interface_mode.is_tenfoot() {
        crate::domains::ui::views::tenfoot::header_height(state)
    } else {
        64.0 * state.domains.ui.state.size_provider.scale
    }
}
