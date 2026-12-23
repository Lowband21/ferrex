//! Authentication views module
//!
//! This module provides all authentication-related UI components in a modular way.
//! Each authentication flow state has its own view component.

mod components;
mod credential_entry;
mod loading_users;
mod pin_setup;
mod server_recovery;
mod setup_wizard;
mod user_carousel;
mod user_selection;

use crate::common::messages::DomainMessage;
use crate::domains::auth::types::AuthenticationFlow;
use crate::domains::ui::views::auth::credential_entry::view_pre_auth_login;
use ferrex_core::player_prelude::UserPermissions;
use iced::Element;

pub use components::*;
pub use credential_entry::view_credential_entry;
#[cfg(test)]
pub(crate) use loading_users::view_connecting;
pub use loading_users::view_loading_users;
pub use pin_setup::view_pin_setup;
pub use user_carousel::{
    UserCarouselMessage, UserCarouselState, view_user_carousel,
    view_user_selection_with_carousel,
};
pub use user_selection::view_user_selection;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_auth<'a>(
    state: &'a crate::state::State,
    auth_flow: &'a AuthenticationFlow,
    user_permissions: Option<&'a UserPermissions>,
) -> Element<'a, DomainMessage> {
    use AuthenticationFlow::*;
    use ferrex_presentation::connection_lifecycle::ConnectionState as Connection;

    // The connection lifecycle decides what shows before a login: restoring
    // the session, or the server being unavailable (D6). Its signed-out
    // states show the native login flow.
    let connection: Option<Element<'a, DomainMessage>> =
        if recovery_shown(state) {
            let sizes = &state.domains.ui.state.size_provider;
            Some(
                auth_container(
                    auth_card(server_recovery::status(state), sizes),
                    sizes,
                )
                .into(),
            )
        } else if matches!(
            state.connection.state(),
            Some(Connection::Connecting { .. })
        ) {
            Some(loading_users::view_connecting(state))
        } else {
            None
        };
    let content: Element<'a, DomainMessage> =
        if let Some(connection) = connection {
            connection
        } else {
            match auth_flow {
                PreAuthLogin {
                    username,
                    password,
                    show_password,
                    remember_device,
                    error,
                    loading,
                } => view_pre_auth_login(
                    state,
                    username,
                    password,
                    *show_password,
                    *remember_device,
                    error.as_deref(),
                    *loading,
                ),

                FirstRunSetup {
                    current_step,
                    username,
                    password,
                    confirm_password,
                    display_name,
                    setup_token,
                    show_password,
                    claim_code,
                    claim_status,
                    claim_loading,
                    pin,
                    confirm_pin,
                    pin_entry_target,
                    error,
                    loading,
                    setup_token_required,
                    transition_direction,
                    transition_progress,
                    ..
                } => setup_wizard::view_setup_wizard(
                    state,
                    current_step,
                    username,
                    password,
                    confirm_password,
                    display_name,
                    setup_token,
                    *show_password,
                    claim_code.as_deref(),
                    claim_status,
                    *claim_loading,
                    pin,
                    confirm_pin,
                    *pin_entry_target,
                    error.as_deref(),
                    *loading,
                    *setup_token_required,
                    transition_direction,
                    *transition_progress,
                ),

                LoadingUsers => view_loading_users(state),

                SelectingUser { users, error } => {
                    view_user_selection_with_carousel(
                        state,
                        users,
                        error.as_deref(),
                        user_permissions,
                    )
                }

                CheckingDevice { user: _user } => {
                    view_loading_users(state) // Show loading while checking device
                }

                EnteringCredentials {
                    user,
                    input_type,
                    input,
                    show_password,
                    remember_device,
                    error,
                    attempts_remaining,
                    loading,
                } => view_credential_entry(
                    state,
                    user,
                    input_type,
                    input,
                    *show_password,
                    *remember_device,
                    error.as_deref(),
                    *attempts_remaining,
                    *loading,
                ),

                SettingUpPin {
                    user,
                    pin,
                    confirm_pin,
                    pin_entry_target,
                    error,
                } => view_pin_setup(
                    state,
                    user,
                    pin,
                    confirm_pin,
                    *pin_entry_target,
                    error.as_deref(),
                ),

                Authenticated {
                    user: _user,
                    mode: _mode,
                } => {
                    // This state should not render auth views - the app should show main content
                    view_loading_users(state) // Fallback
                }
            }
        };
    if state.interface_mode.is_tenfoot() {
        content
    } else {
        server_recovery::with_editor(state, content)
    }
}

/// The lifecycle refuses or cannot verify access (a refusal, a clock
/// mismatch, a lapse while the server is unreachable, or a retry of either
/// with the session still bound): its view shows in place of content, and
/// on ten-foot its actions take the controller (D6).
pub fn access_error_shown(state: &crate::state::State) -> bool {
    use ferrex_presentation::connection_lifecycle::ConnectionState as Connection;
    match state.connection.state() {
        Some(
            Connection::AccessRejected { .. }
            | Connection::ClockMismatch { .. }
            | Connection::Unavailable {
                authority: Some(_),
                cached: false,
                ..
            },
        ) => true,
        Some(Connection::Connecting { .. }) => {
            state.connection.authority().is_some()
        }
        _ => false,
    }
}

/// [`access_error_shown`]'s screen on the desktop, with the address editor
/// its Change server opens.
pub fn view_access_error(
    state: &crate::state::State,
) -> Element<'_, DomainMessage> {
    if matches!(state.connection.state(), Some(ferrex_presentation::connection_lifecycle::ConnectionState::Connecting {..}))
        && state.connection.actions().is_empty() {
        return server_recovery::with_editor(state, loading_users::view_connecting(state));
    }
    let sizes = &state.domains.ui.state.size_provider;
    server_recovery::with_editor(
        state,
        auth_container(auth_card(server_recovery::status(state), sizes), sizes)
            .into(),
    )
}

/// The lifecycle has no server to sign in to, or cannot reach it with no
/// session bound: its recovery card shows in place of the login flow (D6).
pub fn recovery_shown(state: &crate::state::State) -> bool {
    use ferrex_presentation::connection_lifecycle::ConnectionState as Connection;
    matches!(
        state.connection.state(),
        Some(
            Connection::NoServer { .. }
                | Connection::Unavailable {
                    authority: None,
                    ..
                }
        )
    )
}
