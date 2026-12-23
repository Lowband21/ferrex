//! User selection carousel view

use super::components::{
    auth_card, auth_container, error_message, spacing, title,
};
use crate::domains::auth::messages as auth;
use crate::domains::ui::views::carousel::CarouselState;
use crate::state::State;
use crate::{common::messages::DomainMessage, domains::auth::UserListItemDto};
use ferrex_core::player_prelude::UserPermissions;

use iced::{
    Alignment, Element, Length, Theme,
    widget::{Space, button, column, container, row, scrollable, text},
};
use lucide_icons::Icon;

/// State for user carousel
#[derive(Debug, Clone)]
pub struct UserCarouselState {
    pub carousel_state: CarouselState,
    pub users: Vec<UserListItemDto>,
    pub selected_index: Option<usize>,
    pub error: Option<String>,
}

impl Default for UserCarouselState {
    fn default() -> Self {
        Self {
            carousel_state: CarouselState::new_with_dimensions(0, 120.0, 20.0), // Avatar-sized items
            users: Vec::new(),
            selected_index: None,
            error: None,
        }
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::all_functions
)]
impl UserCarouselState {
    /// Create new state with users
    pub fn new(users: Vec<UserListItemDto>) -> Self {
        let mut carousel_state =
            CarouselState::new_with_dimensions(users.len(), 120.0, 20.0);
        carousel_state.items_per_page = 5; // Show 5 users at a time

        Self {
            carousel_state,
            users,
            selected_index: None,
            error: None,
        }
    }

    /// Update users and refresh carousel state
    pub fn set_users(&mut self, users: Vec<UserListItemDto>) {
        self.users = users;
        self.carousel_state.set_total_items(self.users.len());
        self.selected_index = None;
    }

    /// Set selected user index
    pub fn set_selected(&mut self, index: usize) {
        if index < self.users.len() {
            self.selected_index = Some(index);
        }
    }

    /// Set error state
    pub fn set_error(&mut self, error: Option<String>) {
        self.error = error;
    }

    /// Get selected user
    pub fn selected_user(&self) -> Option<&UserListItemDto> {
        self.selected_index.and_then(|i| self.users.get(i))
    }
}

/// Messages for user carousel
#[derive(Debug, Clone)]
pub enum UserCarouselMessage {
    Previous,
    Next,
    SelectUser(usize),
    Scrolled(scrollable::Viewport),
}

/// Shows the user selection carousel
pub fn view_user_carousel<'a>(
    app_state: &'a State,
    carousel_state: &'a UserCarouselState,
    user_permissions: Option<&'a UserPermissions>,
) -> Element<'a, DomainMessage> {
    let fonts = &app_state.domains.ui.state.size_provider.font;

    let mut content = column![title("Select User", fonts.title_lg), spacing(),];

    // Show error if present
    if let Some(error) = &carousel_state.error {
        content = content.push(error_message(error, fonts.caption));
        content = content.push(spacing());
    }

    // User carousel
    if carousel_state.users.is_empty() {
        content = content.push(
            container(text("No users found").size(fonts.body).style(
                |theme: &Theme| text::Style {
                    color: Some(
                        theme.extended_palette().background.strong.text,
                    ),
                },
            ))
            .width(Length::Fill)
            .padding(40)
            .align_x(iced::alignment::Horizontal::Center),
        );
    } else {
        let carousel = create_user_carousel(
            carousel_state,
            user_permissions,
            fonts.display,
            fonts.caption,
            fonts.subtitle,
        );
        content = content.push(carousel);
    }

    content = content.push(cache_fallback_notice(fonts.caption));
    content = content.push(recovery_actions(fonts.caption));

    let card = auth_card(content, &app_state.domains.ui.state.size_provider);
    auth_container(card, &app_state.domains.ui.state.size_provider).into()
}

/// View for user selection that creates its own carousel state
pub fn view_user_selection_with_carousel<'a>(
    app_state: &'a State,
    users: &'a [crate::domains::auth::dto::UserListItemDto],
    error: Option<&'a str>,
    user_permissions: Option<&'a UserPermissions>,
) -> Element<'a, DomainMessage> {
    let fonts = &app_state.domains.ui.state.size_provider.font;

    if !app_state.interface_mode.is_tenfoot() {
        return desktop_profiles(app_state, users, error, user_permissions);
    }

    // Create a static carousel state that will persist between renders
    static CAROUSEL_STATE: std::sync::OnceLock<
        std::sync::Mutex<CarouselState>,
    > = std::sync::OnceLock::new();

    let carousel_state = CAROUSEL_STATE.get_or_init(|| {
        std::sync::Mutex::new(CarouselState::new_with_dimensions(
            users.len(),
            120.0,
            20.0,
        ))
    });

    // Update carousel state if user count changed
    if let Ok(mut state) = carousel_state.lock()
        && state.total_items != users.len()
    {
        state.set_total_items(users.len());
    }

    let mut content = column![title("Select User", fonts.title_lg), spacing(),];

    // Show error if present
    if let Some(err) = error {
        content = content.push(error_message(err, fonts.caption));
        content = content.push(spacing());
    }

    // User carousel
    if users.is_empty() {
        content = content.push(
            container(text("No users found").size(fonts.body).style(
                |theme: &Theme| text::Style {
                    color: Some(
                        theme.extended_palette().background.strong.text,
                    ),
                },
            ))
            .width(Length::Fill)
            .padding(40)
            .align_x(iced::alignment::Horizontal::Center),
        );
    } else {
        let carousel = create_user_carousel_from_data(
            users,
            user_permissions,
            fonts.display,
            fonts.caption,
            fonts.subtitle,
        );
        content = content.push(carousel);
    }

    content = content.push(cache_fallback_notice(fonts.caption));
    content = content.push(recovery_actions(fonts.caption));

    let card = auth_card(content, &app_state.domains.ui.state.size_provider);
    auth_container(card, &app_state.domains.ui.state.size_provider).into()
}

/// Create the user carousel component
fn create_user_carousel<'a>(
    state: &'a UserCarouselState,
    user_permissions: Option<&'a UserPermissions>,
    plus_icon_size: f32,
    name_size: f32,
    nav_icon_size: f32,
) -> Element<'a, DomainMessage> {
    let carousel_state = &state.carousel_state;

    // Create navigation buttons
    let left_button = if carousel_state.can_go_left() {
        button(
            text(icon_char(Icon::ChevronLeft))
                .font(lucide_font())
                .size(nav_icon_size),
        )
        .on_press(DomainMessage::Auth(auth::AuthMessage::SelectUser(
            state.users[0].id,
        ))) // TODO: Proper navigation
        .padding(8)
        .style(button_style)
    } else {
        button(
            text(icon_char(Icon::ChevronLeft))
                .font(lucide_font())
                .size(nav_icon_size),
        )
        .padding(8)
        .style(button_style_disabled)
    };

    let right_button = if carousel_state.can_go_right() {
        button(
            text(icon_char(Icon::ChevronRight))
                .font(lucide_font())
                .size(nav_icon_size),
        )
        .on_press(DomainMessage::Auth(auth::AuthMessage::SelectUser(
            state.users[0].id,
        ))) // TODO: Proper navigation
        .padding(8)
        .style(button_style)
    } else {
        button(
            text(icon_char(Icon::ChevronRight))
                .font(lucide_font())
                .size(nav_icon_size),
        )
        .padding(8)
        .style(button_style_disabled)
    };

    // Create user items row
    let mut user_row = row![].spacing(carousel_state.item_spacing);

    // Get visible range for virtualization
    let visible_range = carousel_state.get_visible_range();

    // Add visible user items
    for (index, user) in state.users.iter().enumerate() {
        if visible_range.contains(&index) {
            let is_selected = state.selected_index == Some(index);
            user_row = user_row.push(create_user_avatar(
                user,
                is_selected,
                plus_icon_size,
                name_size,
            ));
        }
    }

    // Add "Add User" button for admins
    if let Some(permissions) = user_permissions
        && (permissions.has_role("admin")
            || permissions.has_permission("users:create"))
    {
        user_row =
            user_row.push(create_add_user_button(plus_icon_size, name_size));
    }

    // Create scrollable carousel
    let carousel_content =
        scrollable(container(user_row).padding([20, 40]).width(Length::Fill))
            .id(carousel_state.scrollable_id.clone())
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new()
                    .width(0) // Hide scrollbar
                    .scroller_width(0),
            ))
            .width(Length::Fill)
            .height(Length::Fixed(200.0));

    // Build complete carousel layout
    column![
        // Navigation row
        container(
            row![
                Space::new().width(Length::Fill),
                left_button,
                Space::new().width(10),
                right_button,
                Space::new().width(Length::Fill),
            ]
            .align_y(Alignment::Center)
        )
        .padding([10, 0]),
        // Carousel content
        carousel_content,
        spacing(),
    ]
    .width(Length::Fill)
    .into()
}

/// Create the user carousel component from raw data
fn create_user_carousel_from_data<'a>(
    users: &'a [UserListItemDto],
    user_permissions: Option<&'a UserPermissions>,
    plus_icon_size: f32,
    name_size: f32,
    _nav_icon_size: f32,
) -> Element<'a, DomainMessage> {
    // Create a simple carousel without state management
    let mut user_row = row![].spacing(20.0);

    // Add all user items (no virtualization for simplicity)
    for user in users.iter() {
        user_row = user_row.push(create_user_avatar(
            user,
            false,
            plus_icon_size,
            name_size,
        ));
    }

    // Add "Add User" button for admins
    if let Some(permissions) = user_permissions
        && (permissions.has_role("admin")
            || permissions.has_permission("users:create"))
    {
        user_row =
            user_row.push(create_add_user_button(plus_icon_size, name_size));
    }

    // Create scrollable carousel
    let carousel_content = scrollable(container(user_row).padding([20, 40]))
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new()
                .width(0) // Hide scrollbar
                .scroller_width(0),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(200.0));

    column![carousel_content, spacing(),]
        .width(Length::Fill)
        .into()
}

/// Create a user avatar item for the carousel
fn create_user_avatar<'a>(
    user: &'a crate::domains::auth::dto::UserListItemDto,
    is_selected: bool,
    avatar_size: f32,
    name_size: f32,
) -> Element<'a, DomainMessage> {
    let avatar_content = column![
        // Avatar circle
        container(
            text(user.display_name.chars().next().unwrap_or('U'))
                .size(avatar_size)
        )
        .width(Length::Fixed(80.0))
        .height(Length::Fixed(80.0))
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
        .style(move |theme: &Theme| {
            let palette = theme.extended_palette();
            container::Style {
                background: Some(if is_selected {
                    palette.primary.base.color.into()
                } else {
                    palette.primary.weak.color.into()
                }),
                border: iced::Border {
                    radius: 40.0.into(),
                    width: if is_selected { 3.0 } else { 0.0 },
                    color: palette.primary.strong.color,
                },
                ..Default::default()
            }
        }),
        Space::new().height(8),
        // User name
        text(&user.display_name)
            .size(name_size)
            .align_x(iced::alignment::Horizontal::Center)
            .style(move |theme: &Theme| text::Style {
                color: Some(if is_selected {
                    theme.extended_palette().primary.base.text
                } else {
                    theme.extended_palette().background.base.text
                }),
            }),
        text(if user.has_pin {
            "PIN ready"
        } else {
            "Password"
        })
        .size(name_size * 0.8)
        .align_x(iced::alignment::Horizontal::Center)
        .style(move |theme: &Theme| text::Style {
            color: Some(if user.has_pin {
                theme.extended_palette().success.weak.color
            } else {
                theme.extended_palette().background.strong.text
            }),
        }),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fixed(120.0));

    button(avatar_content)
        .on_press(DomainMessage::Auth(auth::AuthMessage::SelectUser(user.id)))
        .style(|_theme: &Theme, _status| button::Style {
            background: None,
            ..Default::default()
        })
        .into()
}

fn cache_fallback_notice<'a>(font_size: f32) -> Element<'a, DomainMessage> {
    container(
        text(
            "Profiles are refreshed from the server for known devices; cached profiles are only an offline fallback. If this list is stale, reset local auth state and sign in with your password.",
        )
        .size(font_size * 0.9)
        .style(|theme: &Theme| text::Style {
            color: Some(theme.extended_palette().background.strong.text),
        }),
    )
    .width(Length::Fill)
    .padding([8, 0])
    .into()
}

fn recovery_actions<'a>(font_size: f32) -> Element<'a, DomainMessage> {
    row![
        button(text("Retry").size(font_size))
            .on_press(DomainMessage::Auth(auth::AuthMessage::Retry)),
        button(text("Reset local auth state").size(font_size)).on_press(
            DomainMessage::Auth(auth::AuthMessage::ResetLocalAuthState),
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

// Helper functions
fn lucide_font() -> iced::Font {
    iced::Font::with_name("lucide")
}

fn icon_char(icon: Icon) -> String {
    icon.unicode().to_string()
}

fn button_style(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.extended_palette();
    match status {
        button::Status::Active | button::Status::Pressed => button::Style {
            background: Some(palette.background.weak.color.into()),
            text_color: palette.background.base.text,
            border: iced::Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(palette.background.strong.color.into()),
            text_color: palette.background.base.text,
            border: iced::Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        },
        button::Status::Disabled => button::Style {
            background: Some(palette.background.weak.color.into()),
            text_color: palette.background.strong.text,
            border: iced::Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        },
    }
}

fn button_style_disabled(
    theme: &Theme,
    _status: button::Status,
) -> button::Style {
    let palette = theme.extended_palette();
    button::Style {
        background: Some(palette.background.weak.color.into()),
        text_color: palette.background.strong.text,
        border: iced::Border {
            radius: 6.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Create an "Add User" button for admin users
fn create_add_user_button<'a>(
    icon_size: f32,
    label_size: f32,
) -> Element<'a, DomainMessage> {
    let add_user_content = column![
        // Add icon circle
        container(text("+").size(icon_size).style(|theme: &Theme| {
            text::Style {
                color: Some(theme.extended_palette().primary.base.text),
            }
        }))
        .width(Length::Fixed(80.0))
        .height(Length::Fixed(80.0))
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
        .style(|theme: &Theme| {
            let palette = theme.extended_palette();
            container::Style {
                background: Some(palette.background.strong.color.into()),
                border: iced::Border {
                    radius: 40.0.into(),
                    width: 2.0,
                    color: palette.primary.base.color,
                },
                ..Default::default()
            }
        }),
        Space::new().height(8),
        // "Add User" text
        text("Add User")
            .size(label_size)
            .align_x(iced::alignment::Horizontal::Center)
            .style(|theme: &Theme| text::Style {
                color: Some(theme.extended_palette().background.base.text),
            }),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fixed(120.0));

    button(add_user_content)
        .on_press(DomainMessage::Auth(auth::AuthMessage::ShowCreateUser))
        .style(|theme: &Theme, status| {
            let palette = theme.extended_palette();
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    ..Default::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(palette.background.weak.color.into()),
                    border: iced::Border {
                        radius: 8.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(palette.primary.weak.color.into()),
                    border: iced::Border {
                        radius: 8.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    ..Default::default()
                },
            }
        })
        .into()
}

/// Use the same scroll and focus surface as the credential form. A profile
/// must remain reachable when it is below the fold or has a long name.
fn desktop_profiles<'a>(
    state: &'a State,
    users: &'a [UserListItemDto],
    error: Option<&'a str>,
    permissions: Option<&UserPermissions>,
) -> Element<'a, DomainMessage> {
    use super::components::{CLEAR_SIGN_IN, entry_card, form_action};
    use crate::domains::ui::{
        theme::MediaServerTheme,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        },
        widgets::keyboard_action::keyboard_action_with_id,
    };
    let sizes = &state.domains.ui.state.size_provider;
    let fonts = &sizes.font;
    let mut body = column![title("Choose a profile", fonts.title_lg)]
        .width(Length::Fill)
        .spacing(sizes.spacing.sm);
    if let Some(error) = error {
        body = body.push(error_message(error, fonts.caption));
    }
    if users.is_empty() {
        body = body.push(
            text("No profiles found")
                .size(fonts.body)
                .width(Length::Fill)
                .center(),
        );
    }
    for user in users {
        let name = if user.display_name.trim().is_empty() {
            &user.username
        } else {
            &user.display_name
        };
        let initial = name.trim().chars().next().unwrap_or('?');
        let extent = sizes.scale(44.);
        let avatar = container(
            text(initial)
                .size(fonts.title)
                .shaping(text::Shaping::Advanced),
        )
        .center_x(extent)
        .center_y(extent)
        .style(move |theme: &Theme| {
            let pair = theme.extended_palette().primary.weak;
            container::Style {
                background: Some(pair.color.into()),
                text_color: Some(pair.text),
                border: iced::border::rounded(extent / 2.),
                ..Default::default()
            }
        });
        let labels = column![
            text(name.as_str())
                .size(fonts.body)
                .shaping(text::Shaping::Advanced)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
            text(if user.has_pin {
                "PIN ready"
            } else {
                "Password"
            })
            .size(fonts.caption)
            .color(MediaServerTheme::TEXT_SECONDARY),
        ]
        .width(Length::Fill)
        .spacing(sizes.spacing.xs);
        let choose =
            DomainMessage::Auth(auth::AuthMessage::SelectUser(user.id));
        let profile = button(
            row![
                avatar,
                labels,
                crate::common::ui_utils::icon_text_with_size(
                    Icon::ChevronRight,
                    fonts.body
                )
            ]
            .spacing(sizes.spacing.md)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([sizes.spacing.sm, sizes.spacing.md])
        .style(
            ControlStyle::desktop(sizes)
                .button(ControlRole::Secondary, ControlState::default()),
        )
        .on_press(choose.clone());
        body = body.push(keyboard_action_with_id(
            profile,
            choose,
            sizes.scale,
            format!("auth-profile-{}", user.id),
        ));
    }
    if !users.is_empty()
        && permissions.is_some_and(|p| {
            p.has_role("admin") || p.has_permission("users:create")
        })
    {
        body = body.push(form_action(
            state,
            "Add user",
            Some(auth::AuthMessage::ShowCreateUser),
            ControlRole::Secondary,
            "profiles-add",
        ));
    }
    body=body.push(form_action(state,"Refresh profiles",Some(auth::AuthMessage::Retry),
        ControlRole::Secondary,"profiles-refresh"))
        .push(text("Saved profiles can be out of date when offline. If you clear sign-in data, you’ll need your password to sign in again.")
            .size(fonts.caption).line_height(iced::advanced::text::LineHeight::Relative(1.4))
            .width(Length::Fill).center().color(MediaServerTheme::TEXT_SECONDARY))
        .push(form_action(state,CLEAR_SIGN_IN,Some(auth::AuthMessage::ResetLocalAuthState),ControlRole::Quiet,"profiles-reset"));
    auth_container(entry_card(body, state), sizes).into()
}
