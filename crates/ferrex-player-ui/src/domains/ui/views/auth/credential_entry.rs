//! Credential entry view for both password and PIN

use super::components::{
    auth_container, entry_card, error_message, form_action, form_option,
    spacing, title,
};
use crate::common::focus::FocusMessage;
use crate::common::focus::ids;
use crate::common::messages::DomainMessage;
use crate::domains::auth::messages as auth;
use crate::domains::auth::pin_policy::{
    PinPolicyRules, validate_pin_with_policy,
};
use crate::domains::auth::security::secure_credential::SecureCredential;
use crate::domains::auth::types::CredentialType;
use crate::domains::ui::theme;
use crate::domains::ui::views::components::primitives::ControlRole::{
    Primary, Quiet, Secondary,
};
use ferrex_core::player_prelude::User;
use iced::{
    Alignment, Element, Length, Theme,
    widget::{Space, column, container, text, text_input},
};

/// Shows the credential entry screen (password or PIN)
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_credential_entry<'a>(
    state: &'a crate::state::State,
    user: &'a User,
    input_type: &'a CredentialType,
    input: &'a SecureCredential,
    show_password: bool,
    remember_device: bool,
    error: Option<&'a str>,
    attempts_remaining: Option<u8>,
    loading: bool,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let fonts = &sizes.font;
    let field_padding = sizes.scale(12.);
    let desktop = !state.interface_mode.is_tenfoot();
    let mut content = column![
        // User info
        container(
            column![
                text(user.display_name.chars().next().unwrap_or('U')).size(48),
            ]
            .align_x(Alignment::Center)
        )
        .width(Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .style(|theme: &Theme| {
            let palette = theme.extended_palette();
            container::Style {
                background: Some(palette.primary.weak.color.into()),
                text_color: Some(palette.primary.weak.text),
                border: iced::Border {
                    radius: 40.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .width(Length::Fixed(80.0))
        .height(Length::Fixed(80.0))
        .align_y(iced::alignment::Vertical::Center),
        spacing(),
        title(&user.display_name, fonts.title_lg),
        text(format!("@{}", user.username))
            .size(fonts.body)
            .style(|theme: &Theme| {
                text::Style {
                    color: Some(
                        theme.extended_palette().background.strong.text,
                    ),
                }
            })
            .align_x(iced::alignment::Horizontal::Center),
        spacing(),
    ];

    // Keep a stable widget tree before the input field to avoid focus loss when
    // error/warning content appears/disappears (iced widget state is positional).
    let has_error = error.is_some();
    let error_slot: Element<'a, DomainMessage> = error
        .map(|err| error_message(err, fonts.caption).into())
        .unwrap_or_else(|| Space::new().into());
    content = content.push(error_slot);
    content = content.push(Space::new().height(if has_error {
        Length::Fixed(12.0)
    } else {
        Length::Shrink
    }));

    let show_attempts_warning = attempts_remaining.is_some_and(|a| a < 3);
    let attempts_warning: Element<'a, DomainMessage> = if let Some(attempts) =
        attempts_remaining
        && attempts < 3
    {
        let noun = if attempts == 1 { "attempt" } else { "attempts" };
        text(format!("{attempts} {noun} remaining"))
            .size(fonts.caption)
            .color(theme::MediaServerTheme::WARNING)
            .into()
    } else {
        Space::new().into()
    };
    content = content.push(attempts_warning);
    content = content.push(Space::new().height(if show_attempts_warning {
        Length::Fixed(8.0)
    } else {
        Length::Shrink
    }));

    if matches!(input_type, CredentialType::Password) {
        content = content
            .push(
                text("Name this device")
                    .width(if desktop {
                        Length::Fill
                    } else {
                        Length::Shrink
                    })
                    .size(fonts.caption),
            )
            .push(Space::new().height(sizes.spacing.xs))
            .push(
                text_input("Device name", state.remote.proposed_name())
                    .id("auth-device-name")
                    .style(theme::TextInput::form(
                        state.interface_mode.is_tenfoot(),
                    ))
                    .size(fonts.body)
                    .on_input(|name| {
                        DomainMessage::Remote(
                            crate::remote::Message::ProposedName(name),
                        )
                    })
                    .padding(field_padding),
            )
            .push(spacing());
    }
    // Keep the field identifiable when the placeholder becomes obscured.
    if desktop {
        let label = match input_type {
            CredentialType::Password => "Password",
            CredentialType::Pin { .. } => "PIN",
        };
        content = content
            .push(text(label).size(fonts.caption).width(Length::Fill))
            .push(Space::new().height(sizes.spacing.xs));
    }
    match input_type {
        CredentialType::Password => {
            content = content.push(
                text_input("Password", input.as_str())
                    .style(theme::TextInput::form(
                        state.interface_mode.is_tenfoot(),
                    ))
                    .on_input(|s| {
                        DomainMessage::Auth(
                            auth::AuthMessage::UpdateCredential(s),
                        )
                    })
                    .on_submit(DomainMessage::Auth(
                        auth::AuthMessage::SubmitCredential,
                    ))
                    .secure(!show_password)
                    .id(ids::auth_password_entry())
                    .padding(field_padding)
                    .size(fonts.body)
                    .width(Length::Fill),
            );

            content = content.push(Space::new().height(Length::Fixed(8.0)));

            let show = form_option(
                state,
                "Show password",
                "credential-show-password",
                show_password,
                auth::AuthMessage::TogglePasswordVisibility,
            );
            let remember = form_option(
                state,
                "Remember this device",
                "credential-remember-device",
                remember_device,
                auth::AuthMessage::ToggleRememberDevice,
            );
            content = if desktop {
                content.push(
                    iced::widget::row![show, remember]
                        .spacing(sizes.spacing.md)
                        .width(Length::Fill)
                        .wrap(),
                )
            } else {
                content.push(show).push(remember)
            };
        }
        CredentialType::Pin { .. } => {
            content = content.push(
                text_input("PIN", input.as_str())
                    .on_input(|s| {
                        DomainMessage::Auth(
                            auth::AuthMessage::UpdateCredential(s),
                        )
                    })
                    .on_submit(DomainMessage::Auth(
                        auth::AuthMessage::SubmitCredential,
                    ))
                    .secure(true)
                    .id(ids::auth_pin_entry())
                    .padding(field_padding)
                    .size(fonts.body)
                    .width(Length::Fill)
                    .style(theme::TextInput::form(
                        state.interface_mode.is_tenfoot(),
                    )),
            );
        }
    }

    content = content.push(spacing());

    // Submit button
    let submit_label = if loading {
        "Signing in..."
    } else {
        match input_type {
            CredentialType::Password => "Sign in",
            CredentialType::Pin { .. } => "Enter",
        }
    };

    let base_pin_policy: PinPolicyRules =
        (&state.domains.auth.state.pin_policy).into();
    let pin_can_submit = match input_type {
        CredentialType::Password => true,
        CredentialType::Pin {
            min_length,
            max_length,
        } => {
            let pin_policy = PinPolicyRules {
                min_length: *min_length,
                max_length: *max_length,
                ..base_pin_policy
            };
            validate_pin_with_policy(input.as_str(), pin_policy).is_ok()
        }
    };
    content = content.push(form_action(
        state,
        submit_label,
        (!loading && pin_can_submit)
            .then_some(auth::AuthMessage::SubmitCredential),
        Primary,
        "auth-submit-credential",
    ));

    let action = |label, message, role, id| {
        form_action(state, label, Some(message), role, id)
    };
    let gap = state.domains.ui.state.size_provider.spacing.sm;
    if matches!(input_type, CredentialType::Pin { .. }) {
        content = content.push(Space::new().height(gap)).push(action(
            "Use password instead",
            auth::AuthMessage::UsePasswordLogin,
            Secondary,
            "auth-use-password",
        ));
    }

    if error.is_some() {
        content = content.push(Space::new().height(gap)).push(action(
            "Retry",
            auth::AuthMessage::Retry,
            Secondary,
            "auth-retry",
        ));
    }

    content = content
        .push(Space::new().height(gap))
        .push(action(
            if state.interface_mode.is_tenfoot() {
                "Reset local auth state"
            } else {
                super::components::CLEAR_SIGN_IN
            },
            auth::AuthMessage::ResetLocalAuthState,
            Quiet,
            "auth-reset-local",
        ))
        .push(Space::new().height(gap))
        .push(action(
            "Back",
            auth::AuthMessage::Back,
            Secondary,
            "auth-back",
        ));

    let card = entry_card(content.align_x(Alignment::Center), state);
    auth_container(card, &state.domains.ui.state.size_provider).into()
}

/// Shows a pre-auth login screen with username and password (no server-provided user yet)
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_pre_auth_login<'a>(
    state: &'a crate::state::State,
    username: &'a str,
    password: &'a SecureCredential,
    show_password: bool,
    remember_device: bool,
    error: Option<&'a str>,
    loading: bool,
) -> Element<'a, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let fonts = &sizes.font;
    let field_padding = sizes.scale(12.);
    let mut content = column![
        title(
            if state.interface_mode.is_tenfoot() {
                "Sign in"
            } else {
                "Sign in to Ferrex"
            },
            fonts.title_lg
        ),
        Space::new().height(sizes.spacing.sm)
    ];
    content =
        content.push(super::server_recovery::login_server(state, loading));

    // Keep a stable widget tree before inputs to preserve focus when errors are cleared.
    let has_error = error.is_some();
    let error_slot: Element<'a, DomainMessage> = error
        .map(|err| error_message(err, fonts.caption).into())
        .unwrap_or_else(|| Space::new().into());
    content = content.push(error_slot);
    content = content.push(Space::new().height(if has_error {
        Length::Fixed(12.0)
    } else {
        Length::Shrink
    }));

    content = content
        .push(text("Username").size(fonts.caption))
        .push(Space::new().height(sizes.spacing.xs));
    content = content.push(
        text_input("Enter username", username)
            .on_input(|s| {
                DomainMessage::Auth(auth::AuthMessage::PreAuthUpdateUsername(s))
            })
            .on_submit(DomainMessage::Focus(FocusMessage::Traverse {
                backwards: false,
            }))
            .id(ids::auth_pre_auth_username())
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot()))
            .padding(field_padding)
            .size(fonts.body)
            .width(Length::Fill),
    );

    content = content.push(Space::new().height(Length::Fixed(8.0)));

    content = content
        .push(text("Password").size(fonts.caption))
        .push(Space::new().height(sizes.spacing.xs));
    content = content.push(
        text_input("Enter password", password.as_str())
            .on_input(|s| {
                DomainMessage::Auth(auth::AuthMessage::UpdateCredential(s))
            })
            .on_submit(DomainMessage::Auth(auth::AuthMessage::PreAuthSubmit))
            .secure(!show_password)
            .id(ids::auth_pre_auth_password())
            .style(theme::TextInput::form(state.interface_mode.is_tenfoot()))
            .padding(field_padding)
            .size(fonts.body)
            .width(Length::Fill),
    );

    content = content.push(Space::new().height(Length::Fixed(8.0)));

    content = content
        .push(text("Name this device").size(fonts.caption))
        .push(Space::new().height(sizes.spacing.xs))
        .push(
            text_input("Device name", state.remote.proposed_name())
                .id("auth-device-name")
                .style(theme::TextInput::form(
                    state.interface_mode.is_tenfoot(),
                ))
                .size(fonts.body)
                .on_input(|name| {
                    DomainMessage::Remote(crate::remote::Message::ProposedName(
                        name,
                    ))
                })
                .padding(field_padding),
        )
        .push(spacing());

    let options = iced::widget::row![
        form_option(
            state,
            "Show password",
            "login-show-password",
            show_password,
            auth::AuthMessage::PreAuthTogglePasswordVisibility
        ),
        form_option(
            state,
            "Remember this device",
            "login-remember-device",
            remember_device,
            auth::AuthMessage::PreAuthToggleRememberDevice
        ),
    ]
    .spacing(sizes.spacing.md)
    .wrap();
    content = content
        .push(options)
        .push(Space::new().height(sizes.spacing.sm));

    // Submit button
    let submit_label = if loading { "Signing in…" } else { "Sign in" };
    content = content
        .push(form_action(
            state,
            submit_label,
            (!loading).then_some(auth::AuthMessage::PreAuthSubmit),
            Primary,
            "login-submit",
        ))
        .push(
            Space::new()
                .height(state.domains.ui.state.size_provider.spacing.sm),
        )
        .push(form_action(
            state,
            if state.interface_mode.is_tenfoot() {
                "Reset local auth state"
            } else {
                super::components::CLEAR_SIGN_IN
            },
            Some(auth::AuthMessage::ResetLocalAuthState),
            Quiet,
            "login-reset-local",
        ));

    // Wrap in auth container (centered on screen)
    let card = entry_card(
        container(content)
            .width(Length::Fill)
            .height(Length::Shrink),
        state,
    );

    auth_container(card, &state.domains.ui.state.size_provider).into()
}
