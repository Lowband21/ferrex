//! Individual step views for the setup wizard

use crate::{
    common::{
        focus::{FocusMessage, ids},
        messages::DomainMessage,
    },
    domains::{
        auth::{
            messages as auth,
            pin_policy::{PinPolicyRules, policy_label_for},
            security::secure_credential::SecureCredential,
            types::{PinEntryTarget, SetupClaimStatus},
        },
        ui::{
            theme,
            views::auth::components::{error_message, form_action},
        },
    },
    infra::design_tokens::FontTokens,
    state::State,
};

use iced::{
    Alignment, Element, Length, Theme,
    widget::{Space, column, container, text, text_input},
};

pub(super) fn desktop_welcome<'a>(
    fonts: &FontTokens,
) -> Element<'a, DomainMessage> {
    column![
        text("Welcome to Ferrex")
            .size(fonts.title_lg)
            .font(iced::Font {
                weight: iced::font::Weight::Bold,
                ..iced::Font::with_name("Inter")
            })
            .center(),
        text("Create an admin account to set up your server.")
            .size(fonts.body)
            .color(theme::MediaServerTheme::TEXT_SECONDARY)
            .center(),
    ]
    .spacing(fonts.body * 0.75)
    .padding([fonts.body * 0.5, 0.])
    .align_x(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// Welcome step - brief introduction
pub fn view_welcome_step<'a>(fonts: &FontTokens) -> Element<'a, DomainMessage> {
    column![
        text("Welcome to Ferrex")
            .size(fonts.title_lg)
            .align_x(Alignment::Center),
        Space::new().height(16),
        text("Let's set up your admin account.")
            .size(fonts.body)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.strong.text),
            })
            .align_x(Alignment::Center),
        Space::new().height(24),
        text("This only takes a minute.")
            .size(fonts.caption)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.weak.text),
            })
            .align_x(Alignment::Center),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// Account step - username, display name, password
pub fn view_account_step<'a>(
    username: &'a str,
    display_name: &'a str,
    password: &'a SecureCredential,
    confirm_password: &'a SecureCredential,
    show_password: bool,
    error: Option<&'a str>,
    state: &crate::state::State,
) -> Element<'a, DomainMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let mut content = column![
        text("Create Your Account")
            .size(fonts.title)
            .align_x(Alignment::Center),
        Space::new().height(24),
        // Username field
        text("Username").size(fonts.caption),
        Space::new().height(4),
        text_input("Enter username", username)
            .on_input(|s| {
                DomainMessage::Auth(auth::AuthMessage::UpdateSetupField(
                    auth::SetupField::Username(s),
                ))
            })
            .id(ids::auth_first_run_username())
            .padding(12)
            .size(fonts.body)
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot())),
        Space::new().height(16),
        // Display name field
        text("Display Name").size(fonts.caption),
        Space::new().height(4),
        text_input("Enter display name", display_name)
            .on_input(|s| {
                DomainMessage::Auth(auth::AuthMessage::UpdateSetupField(
                    auth::SetupField::DisplayName(s),
                ))
            })
            .id(ids::auth_first_run_display_name())
            .padding(12)
            .size(fonts.body)
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot())),
        Space::new().height(16),
        // Password field
        text("Password").size(fonts.caption),
        Space::new().height(4),
        text_input("Enter password", password.as_str())
            .on_input(|s| {
                DomainMessage::Auth(auth::AuthMessage::UpdateSetupField(
                    auth::SetupField::Password(s),
                ))
            })
            .secure(!show_password)
            .id(ids::auth_first_run_password())
            .padding(12)
            .size(fonts.body)
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot())),
        Space::new().height(12),
        // Confirm password field
        text("Confirm Password").size(fonts.caption),
        Space::new().height(4),
        text_input("Confirm password", confirm_password.as_str())
            .on_input(|s| {
                DomainMessage::Auth(auth::AuthMessage::UpdateSetupField(
                    auth::SetupField::ConfirmPassword(s),
                ))
            })
            .secure(!show_password)
            .id(ids::auth_first_run_confirm_password())
            .padding(12)
            .size(fonts.body)
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot())),
        Space::new().height(8),
        super::super::components::form_option(
            state,
            "Show password",
            "setup-show-password",
            show_password,
            auth::AuthMessage::ToggleSetupPasswordVisibility
        ),
    ]
    .width(Length::Fill);

    // Add error message if present
    if let Some(err) = error {
        content = content
            .push(Space::new().height(16))
            .push(error_message(err, fonts.caption));
    }

    content.into()
}

/// Setup token step - for servers requiring a token
pub fn view_setup_token_step<'a>(
    setup_token: &'a str,
    error: Option<&'a str>,
    state: &State,
) -> Element<'a, DomainMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let mut content = column![
        text("Server Setup Token")
            .size(fonts.title)
            .align_x(Alignment::Center),
        Space::new().height(16),
        text("Your server requires a setup token.")
            .size(fonts.body)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.strong.text),
            })
            .align_x(Alignment::Center),
        Space::new().height(24),
        text("Setup Token").size(fonts.caption),
        Space::new().height(4),
        text_input("Enter setup token", setup_token)
            .on_input(|s| {
                DomainMessage::Auth(auth::AuthMessage::UpdateSetupField(
                    auth::SetupField::SetupToken(s),
                ))
            })
            .id(ids::auth_first_run_setup_token())
            .padding(12)
            .size(fonts.body)
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot())),
        Space::new().height(12),
        container(
            text(
                "Run `just show-setup-token` on your server to get this token."
            )
            .size(fonts.small)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.weak.text),
            }),
        )
        .padding([8, 12])
        .style(theme::Container::TechDetail.style()),
    ]
    .width(Length::Fill);

    if let Some(err) = error {
        content = content
            .push(Space::new().height(16))
            .push(error_message(err, fonts.caption));
    }

    content.into()
}

/// Device claim step - verify this device can set up the server
pub fn view_device_claim_step<'a>(
    state: &State,
    claim_code: Option<&'a str>,
    claim_status: &SetupClaimStatus,
    claim_loading: bool,
    error: Option<&'a str>,
    fonts: &FontTokens,
) -> Element<'a, DomainMessage> {
    let mut content = column![
        text("Secure Device Binding")
            .size(fonts.title)
            .align_x(Alignment::Center),
        Space::new().height(16),
        text("This binds your device to the server setup.")
            .size(fonts.body)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.strong.text),
            })
            .align_x(Alignment::Center),
        Space::new().height(24),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fill);

    // Show claim code or loading state
    if claim_loading && claim_code.is_none() {
        content = content.push(
            text("Requesting binding code...")
                .size(fonts.body)
                .style(|theme: &Theme| iced::widget::text::Style {
                    color: Some(theme.extended_palette().background.weak.text),
                })
                .align_x(Alignment::Center),
        );
    } else if let Some(code) = claim_code {
        // Show the claim code prominently
        content =
            content.push(text("Your Binding Code").size(fonts.caption).style(
                |theme: &Theme| iced::widget::text::Style {
                    color: Some(
                        theme.extended_palette().background.strong.text,
                    ),
                },
            ));
        content = content.push(Space::new().height(8));

        // Large code display
        let code_display =
            container(text(code).size(fonts.title_lg * 1.5).style(
                |theme: &Theme| iced::widget::text::Style {
                    color: Some(theme.extended_palette().primary.base.color),
                },
            ))
            .padding([16, 32])
            .style(|theme: &Theme| container::Style {
                background: Some(
                    theme.extended_palette().background.weak.color.into(),
                ),
                border: iced::Border {
                    color: theme.extended_palette().primary.weak.color,
                    width: 2.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            });

        content = content.push(
            container(code_display)
                .width(Length::Fill)
                .align_x(Alignment::Center),
        );

        content = content.push(Space::new().height(20));

        // Status indicator
        let is_confirmed = matches!(claim_status, SetupClaimStatus::Confirmed);
        let is_pending = matches!(claim_status, SetupClaimStatus::Pending);

        if is_confirmed {
            content = content.push(
                text("Device bound successfully!")
                    .size(fonts.body)
                    .style(|theme: &Theme| iced::widget::text::Style {
                        color: Some(
                            theme.extended_palette().success.base.color,
                        ),
                    })
                    .align_x(Alignment::Center),
            );
            content = content.push(Space::new().height(16));
        } else if is_pending {
            // Explanation text
            content = content.push(
                container(
                    text("This code confirms you have access to this device on your local network. Click below to bind this device to the server setup.")
                        .size(fonts.caption)
                        .style(|theme: &Theme| iced::widget::text::Style {
                            color: Some(theme.extended_palette().background.weak.text),
                        })
                        .align_x(Alignment::Center),
                )
                .padding([8, 16])
                .width(Length::Fill),
            );

            content = content.push(Space::new().height(16));

            // Bind device button
            let button_label = if claim_loading {
                "Binding..."
            } else {
                "Bind This Device"
            };
            use crate::domains::ui::views::components::primitives::ControlRole;
            let bind = form_action(
                state,
                button_label,
                (!claim_loading)
                    .then_some(auth::AuthMessage::ConfirmSetupClaim),
                ControlRole::Primary,
                "setup-bind",
            );
            let width = if state.interface_mode.is_tenfoot() {
                200.
            } else {
                240. * state.domains.ui.state.size_provider.scale
            };
            content = content.push(
                container(container(bind).max_width(width))
                    .center_x(Length::Fill),
            );
        }
    }

    if !claim_loading {
        content = content.push(Space::new().height(16)).push(
            form_action(state,"Restart verification",Some(auth::AuthMessage::StartSetupClaim),
                crate::domains::ui::views::components::primitives::ControlRole::Secondary,"setup-restart"),
        );
    }

    // Error message
    if let Some(err) = error {
        content = content.push(Space::new().height(16));
        content = content.push(error_message(err, fonts.caption));
    }

    content.into()
}

/// PIN step - optional secure PIN setup
pub fn view_pin_step<'a>(
    state: &'a State,
    pin: &'a SecureCredential,
    confirm_pin: &'a SecureCredential,
    _pin_entry_target: PinEntryTarget,
    error: Option<&'a str>,
) -> Element<'a, DomainMessage> {
    let fonts = &state.domains.ui.state.size_provider.font;
    let policy: PinPolicyRules = (&state.domains.auth.state.pin_policy).into();

    let mut content = column![
        text("Quick Access PIN")
            .size(fonts.title)
            .align_x(Alignment::Center),
        Space::new().height(12),
        text("Create a secure PIN for faster logins.")
            .size(fonts.body)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.strong.text),
            })
            .align_x(Alignment::Center),
        Space::new().height(8),
        text(policy_label_for(policy))
            .size(fonts.caption)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.weak.text),
            })
            .align_x(Alignment::Center),
        Space::new().height(24),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fill);

    // Reserve feedback slots so clearing an error cannot remount the inputs.
    let error_slot: Element<'_, DomainMessage> = error.map_or_else(
        || Space::new().into(),
        |err| error_message(err, fonts.caption).into(),
    );
    content = content.push(error_slot);
    content = content.push(Space::new().height(if error.is_some() {
        Length::Fixed(16.0)
    } else {
        Length::Shrink
    }));

    // PIN entry label
    content =
        content
            .push(text("Enter PIN").size(fonts.caption).style(
                |theme: &Theme| iced::widget::text::Style {
                    color: Some(
                        theme.extended_palette().background.strong.text,
                    ),
                },
            ))
            .push(Space::new().height(8));

    content = content.push(
        text_input("Enter PIN", pin.as_str())
            .on_input(|value| {
                DomainMessage::Auth(auth::AuthMessage::UpdatePin(value))
            })
            .on_submit(DomainMessage::Focus(FocusMessage::Traverse {
                backwards: false,
            }))
            .secure(true)
            .id(ids::auth_first_run_pin())
            .padding(12)
            .size(fonts.body)
            .width(Length::Fill)
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot())),
    );

    content = content.push(Space::new().height(16));

    // Confirm PIN label
    content =
        content
            .push(text("Confirm PIN").size(fonts.caption).style(
                |theme: &Theme| iced::widget::text::Style {
                    color: Some(
                        theme.extended_palette().background.strong.text,
                    ),
                },
            ))
            .push(Space::new().height(8));

    content = content.push(
        text_input("Confirm PIN", confirm_pin.as_str())
            .on_input(|value| {
                DomainMessage::Auth(auth::AuthMessage::UpdateConfirmPin(value))
            })
            .on_submit(DomainMessage::Auth(auth::AuthMessage::SetupNextStep))
            .secure(true)
            .id(ids::auth_first_run_confirm_pin())
            .padding(12)
            .size(fonts.body)
            .width(Length::Fill)
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot())),
    );

    content.into()
}

/// Final review before the account is created
pub fn view_complete_step<'a>(
    error: Option<&'a str>,
    fonts: &FontTokens,
) -> Element<'a, DomainMessage> {
    let mut content = column![
        text("Ready to Get Started")
            .size(fonts.title_lg)
            .width(Length::Fill)
            .align_x(Alignment::Center),
        Space::new().height(20),
        text("Your setup details are ready.")
            .size(fonts.body)
            .width(Length::Fill)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.strong.text),
            })
            .align_x(Alignment::Center),
        Space::new().height(32),
        text("Click 'Get Started' to create your admin account and sign in.")
            .size(fonts.caption)
            .width(Length::Fill)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.extended_palette().background.weak.text),
            })
            .align_x(Alignment::Center),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fill);

    if let Some(error) = error {
        content = content
            .push(Space::new().height(16))
            .push(error_message(error, fonts.caption))
            .push(Space::new().height(8))
            .push(text("Use Back to correct your details. If verification expired or the server was reset, go back to Device Binding and select Restart verification.")
                .size(fonts.caption)
                .width(Length::Fill));
    }

    content.into()
}
