//! Authentication domain integration for the desktop player.
//!
//! Authentication state and policy live in `ferrex-player-auth`. This module
//! routes UI updates and cross-domain events.

pub mod permissions;
pub mod server_recovery;
pub mod update;
pub mod update_handlers;

pub use ferrex_player_auth::{
    AuthDomainState, AuthManager, AuthManagerAdapter, AuthService,
    MockAuthService, adapter, dto, errors, hardware_fingerprint, messages,
    security, service, state_types, storage, testkit, types,
};
pub use ferrex_player_auth::{
    AuthError, AuthResult, AuthenticationFlow, DeviceError, NetworkError,
    StorageError, TokenError,
};
pub use ferrex_player_auth::{DeviceIdentity, UserListItemDto};

use crate::common::messages::{CrossDomainEvent, DomainMessage};
use iced::Task;

#[derive(Debug)]
pub struct AuthDomain {
    pub state: AuthDomainState,
    pub server_editor: Option<server_recovery::Draft>,
}

impl AuthDomain {
    pub fn new(state: AuthDomainState) -> Self {
        Self {
            state,
            server_editor: None,
        }
    }

    pub fn handle_event(
        &mut self,
        event: &CrossDomainEvent,
    ) -> Task<DomainMessage> {
        match event {
            CrossDomainEvent::DatabaseCleared => {
                self.state.reset_runtime_auth_state();
                self.server_editor = None;
                Task::none()
            }
            _ => Task::none(),
        }
    }
}
