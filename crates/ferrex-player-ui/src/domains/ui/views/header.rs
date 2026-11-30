use crate::domains::ui::views::components::primitives::hint_tooltip;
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
    let browse = super::browse_controls::active(state);
    let content = if browse {
        super::browse_controls::view(state)
    } else {
        view_header_content(state)
    };
    let sizes = &state.domains.ui.state.size_provider;
    let content: Element<'a, UiMessage> = if !browse
        && !state.interface_mode.is_tenfoot()
        && matches!(
            state.domains.ui.state.view,
            ViewState::Library
                | ViewState::Channels
                | ViewState::Search(_)
                | ViewState::CollectionDetail { .. }
                | ViewState::MovieDetail { .. }
                | ViewState::SeriesDetail { .. }
                | ViewState::SeasonDetail { .. }
                | ViewState::EpisodeDetail { .. }
                | ViewState::AdminDashboard
                | ViewState::UserSettings
                | ViewState::LibraryManagement
                | ViewState::AdminUsers
        ) {
        row![content, activity_button(sizes.scale)]
            .align_y(iced::Alignment::Center)
            .width(Length::Fill)
            .into()
    } else {
        content
    };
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
            .height(if browse {
                Length::Shrink
            } else {
                Length::Fixed(height)
            })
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
            desktop_primary_header(state, height)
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
                    container(text(crate::domains::ui::shell_ui::navigation::back_label(state)).size(fonts.body))
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Shrink)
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
            let search_button = search_shortcut_button(
                state.domains.ui.state.size_provider.scale,
            );

            let right_section = row![
                play_on_button(state),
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
                    container(text(crate::domains::ui::shell_ui::navigation::back_label(state)).size(fonts.body))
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
                    container(text(crate::domains::ui::shell_ui::navigation::back_label(state)).size(fonts.body))
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Shrink)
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
                    container(text(crate::domains::ui::shell_ui::navigation::back_label(state)).size(fonts.body))
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Shrink)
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
                    container(text(crate::domains::ui::shell_ui::navigation::back_label(state)).size(fonts.body))
                        .center_y(Length::Fill),
                )
                .on_press(UiShellMessage::NavigateBack.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Shrink)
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

pub(super) fn tenfoot_header_inset(state: &State) -> f32 {
    (24.0 * state.domains.ui.state.size_provider.scale)
        .min(state.window_size.width * 0.04)
}

pub(super) fn tenfoot_navigation_width(state: &State) -> f32 {
    use crate::domains::ui::shell_ui::tenfoot::HEADER_TARGETS;
    use iced::advanced::text::{Paragraph as _, Shaping, Text, Wrapping};
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let font_size = sizes.scale_font(24.0);
    let labels = HEADER_TARGETS
        .iter()
        .map(|target| {
            iced::advanced::graphics::text::Paragraph::with_text(Text {
                content: target.label(),
                bounds: iced::Size::new(f32::INFINITY, f32::INFINITY),
                size: font_size.into(),
                line_height: Default::default(),
                font: iced::Font::DEFAULT,
                align_x: Default::default(),
                align_y: iced::alignment::Vertical::Center,
                shaping: Shaping::default(),
                wrapping: Wrapping::None,
            })
            .min_bounds()
            .width
            .ceil()
                + 28.0 * scale
        })
        .sum::<f32>();
    labels
        + 8.0 * scale * (HEADER_TARGETS.len() + 2) as f32
        + 2.0 * tenfoot_header_inset(state)
}

fn view_tenfoot_primary_header<'a>(state: &'a State) -> Element<'a, UiMessage> {
    use crate::domains::ui::shell_ui::tenfoot::{
        HEADER_TARGETS, HeaderTarget, Message, header_row_split,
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
    // Retained watch recovery uses the shell's chrome focus owner, but draws
    // its focus on the pinned footer rather than a second header control.
    let focused = state
        .domains
        .ui
        .state
        .tenfoot_shell
        .header_focus
        .filter(|target| *target != HeaderTarget::WatchRecovery);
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
        // Left/Right keep traversing all header targets; OK/Back retain their usual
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
            hint_tooltip(
                button,
                target.map_or("", HeaderTarget::label),
                iced::widget::tooltip::Position::Bottom,
                scale,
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
        for (index, target) in HEADER_TARGETS.into_iter().enumerate() {
            if wraps && index == header_row_split() {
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
    let toolbar_width = super::tenfoot::browse::inline_toolbar_width(state);
    let navigation = if let Some(width) = toolbar_width {
        row![
            navigation,
            super::tenfoot::browse::inline_toolbar(state, width)
        ]
        .spacing(8.0 * scale)
        .align_y(iced::Alignment::Center)
        .into()
    } else {
        navigation
    };
    container(navigation)
        .width(Length::Fill)
        .height(crate::domains::ui::views::tenfoot::header_height(state))
        .align_y(iced::alignment::Vertical::Center)
        .padding([
            if toolbar_width.is_some() { 4.0 } else { 6.0 } * scale,
            tenfoot_header_inset(state),
        ])
        .into()
}

// Both primary presentations dispatch the same destination and shell messages.
// No compact-route or selected-tab state is retained alongside the shell owner.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PrimaryDestination {
    label: &'static str,
    destination: Destination,
}

impl std::fmt::Display for PrimaryDestination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label)
    }
}

fn primary_destinations(
    state: &State,
) -> [(&'static str, Option<Destination>); 4] {
    [
        ("Home", Some(Destination::Home)),
        (
            "Browse",
            crate::domains::ui::shell_ui::destinations::browse_destination(
                state,
            ),
        ),
        ("Collections", Some(Destination::Collections)),
        ("Channels", Some(Destination::Channels)),
    ]
}

fn destination_selected(
    active: Option<Destination>,
    label: &str,
    destination: Option<Destination>,
) -> bool {
    (destination.is_some() && active == destination)
        || (label == "Browse"
            && matches!(
                active,
                Some(Destination::Browse(_) | Destination::BrowseAll)
            ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrimaryTool {
    Search,
    FitScreen,
    Fullscreen(bool),
    Account,
    TvMode,
}

impl std::fmt::Display for PrimaryTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Search => "Search · Ctrl+F",
            Self::FitScreen => "Fit screen",
            Self::Fullscreen(true) => "Leave fullscreen",
            Self::Fullscreen(false) => "Enter fullscreen",
            Self::Account => "Account",
            Self::TvMode => "TV mode",
        })
    }
}

fn compact_primary_navigation<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let active = crate::domains::ui::shell_ui::destinations::active(state);
    let choices: Vec<_> = primary_destinations(state)
        .into_iter()
        .filter_map(|(label, destination)| {
            destination
                .map(|destination| PrimaryDestination { label, destination })
        })
        .collect();
    let selected = choices.iter().copied().find(|choice| {
        destination_selected(active, choice.label, Some(choice.destination))
    });
    crate::domains::ui::widgets::pick_list_scope::dismiss_on_escape(
        "primary-destination-selector",
        iced::widget::pick_list(choices, selected, |choice| {
            UiShellMessage::SelectDestination(choice.destination).into()
        })
        .placeholder(
            if matches!(state.domains.ui.state.view, ViewState::Search(_)) {
                "Search"
            } else {
                "Navigate"
            },
        )
        .text_size(state.domains.ui.state.size_provider.font.body)
        .padding([8, 12]),
    )
}

fn compact_primary_tools<'a>(state: &'a State) -> Element<'a, UiMessage> {
    crate::domains::ui::widgets::pick_list_scope::dismiss_on_escape(
        "primary-tool-selector",
        iced::widget::pick_list(
            [
                PrimaryTool::Search,
                if state.windows.native_display_fit() {
                    PrimaryTool::FitScreen
                } else {
                    PrimaryTool::Fullscreen(fullscreen_active(state))
                },
                PrimaryTool::Account,
                PrimaryTool::TvMode,
            ],
            None::<PrimaryTool>,
            |tool| match tool {
                PrimaryTool::Search => UiShellMessage::OpenSearchOverlay.into(),
                PrimaryTool::FitScreen | PrimaryTool::Fullscreen(_) => {
                    UiShellMessage::ToggleFullscreen.into()
                }
                PrimaryTool::Account => SettingsUiMessage::ShowSettings.into(),
                PrimaryTool::TvMode => {
                    UiShellMessage::ToggleInterfaceMode.into()
                }
            },
        )
        .placeholder("Tools")
        .text_size(state.domains.ui.state.size_provider.font.caption)
        .padding([8, 12]),
    )
}

fn primary_scan_indicator(state: &State) -> Option<Element<'_, UiMessage>> {
    let count = state.domains.library.state.active_scans.len();
    (count != 0).then(|| {
        hint_tooltip(
            container(
                row![
                    icon_text_with_size(Icon::FileScan, 16.0),
                    text(format!(" {count}"))
                        .size(state.domains.ui.state.size_provider.font.caption)
                        .color(theme::MediaServerTheme::TEXT_PRIMARY),
                ]
                .spacing(6)
                .align_y(iced::Alignment::Center),
            )
            .padding([0, 12])
            .style(theme::Container::HeaderAccent.style()),
            text(format!("{count} scans in progress")),
            tooltip::Position::Bottom,
            state.domains.ui.state.size_provider.scale,
        )
        .into()
    })
}

fn desktop_primary_header<'a>(
    state: &'a State,
    height: f32,
) -> Element<'a, UiMessage> {
    iced::widget::responsive(move |bounds| {
        let sizes = &state.domains.ui.state.size_provider;
        let compact =
            sizes.viewport(bounds.width, bounds.height).design_width < 820.0;
        let (navigation, tools) = desktop_primary_parts(state, compact);
        if compact {
            return iced::widget::scrollable(
                row![navigation, tools]
                    .spacing(sizes.scale(8.0))
                    .align_y(iced::Alignment::Center),
            )
            .horizontal()
            .width(Length::Fill)
            .height(height)
            .id("desktop-primary-navigation")
            .into();
        }
        row![navigation, Space::new().width(Length::Fill), tools]
            .width(Length::Fill)
            .height(height)
            .align_y(if height == HEIGHT {
                iced::Alignment::Start
            } else {
                iced::Alignment::Center
            })
            .into()
    })
    .height(height)
    .into()
}

pub(super) fn desktop_primary_parts<'a>(
    state: &'a State,
    compact: bool,
) -> (Element<'a, UiMessage>, Element<'a, UiMessage>) {
    let sizes = &state.domains.ui.state.size_provider;
    let mut navigation = row![].align_y(iced::Alignment::Center);
    if state.domains.ui.state.navigation.depth() > 1 {
        navigation = navigation.push(hint_tooltip(
            shell_icon_button(Icon::ChevronLeft, UiShellMessage::NavigateBack),
            "Back",
            tooltip::Position::Bottom,
            sizes.scale,
        ));
    }
    if compact {
        let mut tools = row![compact_primary_tools(state)]
            .spacing(sizes.scale(8.0))
            .align_y(iced::Alignment::Center);
        if let Some(scans) = primary_scan_indicator(state) {
            tools = tools.push(scans);
        }
        return (
            navigation
                .push(compact_primary_navigation(state))
                .spacing(sizes.scale(8.0))
                .into(),
            tools.into(),
        );
    }
    navigation = navigation.push(create_library_tabs(state));
    let mut controls = row![
        search_shortcut_button(sizes.scale),
        hint_tooltip(
            fullscreen_toggle_button(state),
            if state.windows.native_display_fit() {
                "Fit screen"
            } else if fullscreen_active(state) {
                "Leave fullscreen"
            } else {
                "Enter fullscreen"
            },
            tooltip::Position::Bottom,
            sizes.scale,
        ),
    ]
    .align_y(iced::Alignment::Center);
    if let Some(scans) = primary_scan_indicator(state) {
        controls = controls.push(scans);
    }
    controls = controls
        .push(
            button(
                container(
                    row![
                        icon_text_with_size(Icon::User, 16.0),
                        text("Account")
                            .font(iced::Font::with_name("Inter"))
                            .size(sizes.font.caption),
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
        )
        .push(hint_tooltip(
            interface_mode_toggle_button(state),
            "TV mode",
            tooltip::Position::Bottom,
            sizes.scale,
        ));
    (navigation.into(), controls.into())
}

pub(super) fn activity_button<'a>(scale: f32) -> Element<'a, UiMessage> {
    let message: UiMessage = UiShellMessage::OpenRemoteController.into();
    let control =
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            button(
                container(icon_text_with_size(Icon::Radio, 16.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            )
            .on_press(message.clone())
            .style(theme::Button::HeaderIcon.style())
            .width(HEIGHT)
            .height(HEIGHT),
            message,
            scale,
            "remote-open",
        );
    hint_tooltip(
        control,
        "Now playing on your devices",
        tooltip::Position::Bottom,
        scale,
    )
    .into()
}

fn play_on_button<'a>(state: &'a State) -> Element<'a, UiMessage> {
    use ferrex_core::player_prelude::MediaID;
    let item = match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id } => MediaID::Movie(movie_id),
        ViewState::EpisodeDetail { episode_id } => MediaID::Episode(episode_id),
        _ => return Space::new().width(0).into(),
    };
    let message: UiMessage = UiShellMessage::PlayOn(item).into();
    crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
        button(
            text("Play on…")
                .size(state.domains.ui.state.size_provider.font.caption),
        )
        .padding([0, 12])
        .height(HEIGHT)
        .style(theme::Button::HeaderIcon.style())
        .on_press(message.clone()),
        message,
        state.domains.ui.state.size_provider.scale,
        "remote-play-on",
    )
}

fn search_shortcut_button<'a>(scale: f32) -> Element<'a, UiMessage> {
    hint_tooltip(
        shell_icon_button(Icon::Search, UiShellMessage::OpenSearchOverlay),
        "Search · Ctrl+F",
        tooltip::Position::Bottom,
        scale,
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
    row(primary_destinations(state)
        .into_iter()
        .map(|(label, destination)| {
            let selected = destination_selected(active, label, destination);
            ControlStyle::quiet_navigation(
                label,
                format!("primary-{label}"),
                destination.map(|destination| {
                    UiMessage::from(UiShellMessage::SelectDestination(
                        destination,
                    ))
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
        let minimum = 64.0 * state.domains.ui.state.size_provider.scale;
        if super::browse_controls::active(state) {
            super::library_surface::retained(state)
                .browse_controls
                .height
                .max(minimum)
        } else {
            minimum
        }
    }
}
