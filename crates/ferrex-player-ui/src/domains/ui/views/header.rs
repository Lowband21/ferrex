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
            .style(|_| container::Style {
                background: Some(iced::Color::from_rgb8(13, 23, 30).into()),
                ..Default::default()
            })
            .padding([
                0.0,
                if browse
                    || matches!(
                        state.domains.ui.state.view,
                        ViewState::Library
                            | ViewState::Channels
                            | ViewState::Search(_)
                            | ViewState::CollectionDetail { .. }
                    )
                {
                    0.0
                } else {
                    inset * sizes.scale
                },
            ])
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
                interface_mode_toggle_button(state),
                activity_button(sizes.scale),
                button(
                    container(icon_text_with_size(Icon::UserPen, 16.0))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill)
                )
                .on_press(SettingsUiMessage::ShowSettings.into())
                .style(theme::Button::HeaderIcon.style())
                .width(Length::Fixed(HEIGHT))
                .height(HEIGHT),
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

            right_section = right_section
                .push(interface_mode_toggle_button(state))
                .push(activity_button(sizes.scale));
            // Profile button remains anchored at the right edge.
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

            right_section = right_section
                .push(interface_mode_toggle_button(state))
                .push(activity_button(sizes.scale));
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
            let right_section = row![
                interface_mode_toggle_button(state),
                activity_button(sizes.scale)
            ]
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
            let right_section = row![
                interface_mode_toggle_button(state),
                activity_button(sizes.scale)
            ]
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
    let scale = state.domains.ui.state.size_provider.scale;
    let height = super::tenfoot::header_height(state);
    let width = (88.0 * scale)
        .min(state.window_size.width / HEADER_TARGETS.len() as f32);
    let active = crate::domains::ui::shell_ui::destinations::active(state);
    let mut controls = row![];
    for target in HEADER_TARGETS {
        if target == HeaderTarget::Search {
            controls = controls.push(Space::new().width(Length::Fill));
        }
        let icon = match target {
            HeaderTarget::Home => Icon::House,
            HeaderTarget::Browse => Icon::LibraryBig,
            HeaderTarget::Collections => Icon::Layers,
            HeaderTarget::Channels => Icon::MonitorPlay,
            HeaderTarget::Search => Icon::Search,
            HeaderTarget::NowPlaying => Icon::Cast,
            HeaderTarget::Account => Icon::User,
            HeaderTarget::WatchRecovery => Icon::RotateCcw,
        };
        let selected = match target {
            HeaderTarget::Home => active == Some(Destination::Home),
            HeaderTarget::Browse => matches!(
                active,
                Some(Destination::Browse(_) | Destination::BrowseAll)
            ),
            HeaderTarget::Collections => {
                active == Some(Destination::Collections)
            }
            HeaderTarget::Channels => active == Some(Destination::Channels),
            HeaderTarget::Search => matches!(
                super::tenfoot::route(state),
                Some(super::tenfoot::Route::Search)
            ),
            HeaderTarget::Account => matches!(
                super::tenfoot::route(state),
                Some(
                    super::tenfoot::Route::Settings
                        | super::tenfoot::Route::Management(_)
                )
            ),
            _ => false,
        };
        let focused =
            state.domains.ui.state.tenfoot_shell.header_focus == Some(target);
        let button = button(
            container(icon_text_with_size(icon, 26.0 * scale))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .on_press(Message::ActivateHeader(target).into())
        .width(width)
        .height(height)
        .padding(0)
        .style(cell_style(selected, focused));
        let framed = cell_frame(button, false, focused);
        let framed: Element<'a, UiMessage> = if focused {
            Stack::new()
                .push(framed)
                .push(
                    iced::widget::float(
                        container(text(target.label()).size(16.0 * scale))
                            .padding(8.0 * scale)
                            .style(theme::Container::Card.style()),
                    )
                    .translate(move |bounds, viewport| {
                        iced::Vector::new(
                            (viewport.x + viewport.width
                                - bounds.x
                                - bounds.width)
                                .min(0.0),
                            height + 4.0 * scale,
                        )
                    }),
                )
                .into()
        } else {
            framed
        };
        controls = controls.push(
            container(hint_tooltip(
                framed,
                target.label(),
                tooltip::Position::Bottom,
                scale,
            ))
            .id(iced::widget::Id::from(format!("tenfoot-header:{target:?}"))),
        );
    }
    container(row_baseline(controls.width(Length::Fill).height(height)))
        .style(|_| container::Style {
            background: Some(iced::Color::from_rgb8(17, 29, 37).into()),
            ..Default::default()
        })
        .into()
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

pub(super) fn cell_style(
    selected: bool,
    focused: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(iced::Background::Color(if selected || focused {
            iced::Color::from_rgb8(32, 53, 61)
        } else if status == button::Status::Hovered {
            iced::Color::from_rgb8(33, 52, 62)
        } else {
            iced::Color::from_rgb8(13, 23, 30)
        })),
        text_color: if status == button::Status::Disabled {
            theme::MediaServerTheme::TEXT_SECONDARY
        } else {
            theme::MediaServerTheme::TEXT_PRIMARY
        },
        border: iced::Border::default(),
        ..Default::default()
    }
}
pub(super) fn layout_style(
    selected: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(
            if selected {
                iced::Color::from_rgb8(43, 72, 82)
            } else if status == button::Status::Hovered {
                iced::Color::from_rgb8(27, 45, 54)
            } else {
                iced::Color::from_rgb8(8, 17, 22)
            }
            .into(),
        ),
        text_color: if selected {
            theme::MediaServerTheme::TEXT_PRIMARY
        } else {
            theme::MediaServerTheme::TEXT_SECONDARY
        },
        border: iced::Border::default(),
        ..Default::default()
    }
}

pub(super) fn cell_frame<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    selected: bool,
    focused: bool,
) -> Element<'a, UiMessage> {
    segment_frame(content, selected, focused, true)
}

/// Adjacent layout choices share one track rather than independent cell borders.
pub(super) fn segment_frame<'a>(
    content: impl Into<Element<'a, UiMessage>>,
    selected: bool,
    focused: bool,
    end_divider: bool,
) -> Element<'a, UiMessage> {
    let divider = row![
        Space::new().width(Length::Fill),
        container(Space::new())
            .width(1)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(iced::Color::from_rgb8(51, 67, 76).into()),
                ..Default::default()
            })
    ]
    .height(Length::Fill);
    let mut stack = Stack::new().push(content);
    if end_divider {
        stack = stack.push(divider);
    }
    if selected {
        stack = stack.push(iced::widget::column![
            Space::new().height(Length::Fill),
            container(Space::new())
                .height(2)
                .width(Length::Fill)
                .style(|_| container::Style {
                    background: Some(theme::design_accent().into()),
                    ..Default::default()
                })
        ]);
    }
    if focused {
        stack = stack.push(
            container(
                container(Space::new())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(|_| container::Style {
                        border: iced::Border {
                            color: theme::design_accent(),
                            width: 2.0,
                            radius: 0.0.into(),
                        },
                        ..Default::default()
                    }),
            )
            .padding(4)
            .width(Length::Fill)
            .height(Length::Fill),
        );
    }
    stack.into()
}
pub(super) fn header_icon<'a>(
    icon: Icon,
    label: &'static str,
    message: Option<UiMessage>,
    selected: bool,
    scale: f32,
    width: f32,
) -> Element<'a, UiMessage> {
    let control = button(
        container(icon_text_with_size(icon, 22.0 * scale))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .on_press_maybe(message.clone())
    .style(cell_style(selected, false))
    .padding(0)
    .width(width)
    .height(64.0 * scale);
    let control: Element<'a, UiMessage> = if let Some(message) = message {
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            control,
            message,
            scale,
            if label == "Save as collection" {
                "browse-save-as-collection".into()
            } else {
                format!("global-{label}")
            },
        )
        .into()
    } else {
        control.into()
    };
    hint_tooltip(
        cell_frame(control, false, false),
        label,
        tooltip::Position::Bottom,
        scale,
    )
    .into()
}
fn desktop_primary_header<'a>(
    state: &'a State,
    _height: f32,
) -> Element<'a, UiMessage> {
    let content = iced::widget::responsive(move |bounds| {
        let (navigation, tools) = desktop_primary_parts(
            state,
            bounds.width < 820.0 * state.domains.ui.state.size_provider.scale,
        );
        row![navigation, Space::new().width(Length::Fill), tools]
            .width(Length::Fill)
            .into()
    })
    .height(64.0 * state.domains.ui.state.size_provider.scale);
    row_baseline(content)
}

/// The row owns its lower edge, including the flexible space between tools.
fn row_baseline<'a>(
    content: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    Stack::new()
        .push(content)
        .push(iced::widget::column![
            Space::new().height(Length::Fill),
            container(Space::new())
                .width(Length::Fill)
                .height(1)
                .style(|_| container::Style {
                    background: Some(iced::Color::from_rgb8(51, 67, 76).into()),
                    ..Default::default()
                })
        ])
        .into()
}
pub(super) fn desktop_primary_parts<'a>(
    state: &'a State,
    compact: bool,
) -> (Element<'a, UiMessage>, Element<'a, UiMessage>) {
    let scale = state.domains.ui.state.size_provider.scale;
    let width = if compact { 40.0 } else { 64.0 } * scale;
    let active = crate::domains::ui::shell_ui::destinations::active(state);
    let mut navigation = row![];
    if state.domains.ui.state.navigation.depth() > 1 {
        navigation = navigation.push(header_icon(
            Icon::ArrowLeft,
            "Back",
            Some(UiShellMessage::NavigateBack.into()),
            false,
            scale,
            width,
        ));
    }
    for (label, destination) in primary_destinations(state) {
        let icon = match label {
            "Home" => Icon::House,
            "Browse" => Icon::LibraryBig,
            "Collections" => Icon::Layers,
            _ => Icon::MonitorPlay,
        };
        navigation = navigation.push(header_icon(
            icon,
            label,
            destination.map(|d| UiShellMessage::SelectDestination(d).into()),
            destination_selected(active, label, destination),
            scale,
            width,
        ));
    }
    let mut tools = row![
        header_icon(
            Icon::Search,
            "Search",
            Some(UiShellMessage::OpenSearchOverlay.into()),
            false,
            scale,
            width
        ),
        header_icon(
            if fullscreen_active(state) {
                Icon::Minimize
            } else {
                Icon::Maximize
            },
            "Fullscreen",
            Some(UiShellMessage::ToggleFullscreen.into()),
            false,
            scale,
            width
        ),
        header_icon(
            Icon::Sofa,
            "TV mode",
            Some(UiShellMessage::ToggleInterfaceMode.into()),
            false,
            scale,
            width
        ),
        header_icon(
            Icon::Cast,
            "Now playing on your devices",
            Some(UiShellMessage::OpenRemoteController.into()),
            false,
            scale,
            width
        ),
    ];
    if let Some(scans) = primary_scan_indicator(state) {
        tools = tools.push(scans);
    }
    tools = tools.push(header_icon(
        Icon::User,
        "Account",
        Some(SettingsUiMessage::ShowSettings.into()),
        false,
        scale,
        width,
    ));
    (navigation.into(), tools.into())
}
pub(super) fn activity_button<'a>(scale: f32) -> Element<'a, UiMessage> {
    header_icon(
        Icon::Cast,
        "Now playing on your devices",
        Some(UiShellMessage::OpenRemoteController.into()),
        false,
        scale,
        64.0 * scale,
    )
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

fn interface_mode_toggle_button<'a>(state: &State) -> Element<'a, UiMessage> {
    shell_icon_button(
        if state.interface_mode.is_tenfoot() {
            Icon::Monitor
        } else {
            Icon::Sofa
        },
        UiShellMessage::ToggleInterfaceMode,
    )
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

pub(super) fn picker_text_width(label: &str, size: f32) -> f32 {
    use iced::advanced::text::{Paragraph as _, Shaping, Text, Wrapping};
    iced::advanced::graphics::text::Paragraph::with_text(Text {
        content: label,
        bounds: iced::Size::new(f32::INFINITY, f32::INFINITY),
        size: size.into(),
        line_height: Default::default(),
        font: iced::Font::with_name("Inter"),
        align_x: Default::default(),
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    })
    .min_bounds()
    .width
    .ceil()
}
pub(super) fn picker_elide(label: &str, width: f32, size: f32) -> String {
    if picker_text_width(label, size) <= width {
        return label.into();
    }
    let chars: Vec<_> = label.chars().collect();
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let candidate = format!("{}…", chars[..mid].iter().collect::<String>());
        if picker_text_width(&candidate, size) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    format!("{}…", chars[..low].iter().collect::<String>())
}
