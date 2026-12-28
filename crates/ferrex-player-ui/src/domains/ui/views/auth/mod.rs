//! What stands there while nobody is signed in: a server that is looked for,
//! who is watching, a password or a PIN, and the first account.

mod parts;
mod server;
mod setup;
mod sign_in;
#[cfg(test)]
mod tests;
mod waiting;

use crate::{
    common::messages::DomainMessage,
    domains::auth::types::AuthenticationFlow as Flow, state::State,
};
use ferrex_presentation::connection_lifecycle::ConnectionState as Connection;
use iced::Element;

#[cfg(test)]
pub(crate) use waiting::{connecting, people as loading_people};

/// Draws the step that signing in has reached.
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_auth(state: &State) -> Element<'_, DomainMessage> {
    // The connection lifecycle decides what shows before a login: restoring
    // the session, or the server being unavailable (D6). Its signed-out
    // states show the native login flow.
    let content = if recovery_shown(state) {
        server::status(state)
    } else if matches!(
        state.connection.state(),
        Some(Connection::Connecting { .. })
    ) {
        waiting::connecting(state)
    } else {
        step(state)
    };
    if state.interface_mode.is_tenfoot() {
        content
    } else {
        server::with_editor(state, content)
    }
}

fn step(state: &State) -> Element<'_, DomainMessage> {
    let flow = &state.domains.auth.state.auth_flow;
    match flow {
        Flow::FirstRunSetup { .. } => setup::view(state, flow),
        Flow::PreAuthLogin {
            username,
            password,
            show_password,
            remember_device,
            error,
            loading,
        } => sign_in::by_name(
            state,
            username,
            password,
            *show_password,
            *remember_device,
            error.as_deref(),
            *loading,
        ),
        Flow::SignInCode {
            kind,
            input,
            show_password,
            remember_device,
            error,
            loading,
        } => sign_in::code(
            state,
            kind,
            input,
            *show_password,
            *remember_device,
            error.as_deref(),
            *loading,
        ),
        Flow::SelectingUser { users, error } => {
            sign_in::people(state, users, error.as_deref())
        }
        Flow::EnteringCredentials {
            user,
            input_type,
            input,
            show_password,
            remember_device,
            error,
            attempts_remaining,
            loading,
        } => sign_in::credentials(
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
        Flow::SettingUpPin {
            user,
            pin,
            confirm_pin,
            purpose,
            error,
            loading,
        } => sign_in::enrollment(
            state,
            user,
            pin,
            confirm_pin,
            error.as_deref(),
            *loading,
            *purpose
                == Some(
                    ferrex_player_api::auth::EnrollmentPurpose::VerifyExisting,
                ),
        ),
        // Whoever is signed in sees the app instead.
        Flow::LoadingUsers
        | Flow::CheckingDevice { .. }
        | Flow::Authenticated { .. } => waiting::people(state),
    }
}

/// The lifecycle refuses or cannot verify access (a refusal, a clock
/// mismatch, a lapse while the server is unreachable, or a retry of either
/// with the session still bound): its view shows in place of content, and
/// on ten-foot its actions take the controller (D6).
pub fn access_error_shown(state: &State) -> bool {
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

/// [`access_error_shown`]'s screen on the desktop, with the form for another
/// server that its Change server opens.
pub fn view_access_error(state: &State) -> Element<'_, DomainMessage> {
    let waits = matches!(
        state.connection.state(),
        Some(Connection::Connecting { .. })
    ) && state.connection.actions().is_empty();
    let content = if waits {
        waiting::connecting(state)
    } else {
        server::status(state)
    };
    server::with_editor(state, content)
}

/// The lifecycle has no server to sign in to, or cannot reach it with no
/// session bound: its recovery card shows in place of the login flow (D6).
pub fn recovery_shown(state: &State) -> bool {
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
