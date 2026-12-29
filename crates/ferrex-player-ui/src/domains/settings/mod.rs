//! Settings management domain integration for the desktop player.
//!
//! Settings state, messages, section DTOs, and reducer source live in
//! `ferrex-player-settings`. This module handles desktop tasks and cross-domain routing.

pub mod messages;
pub mod persistence;
pub mod sections;
pub mod shared_look;
pub mod state;
pub mod story;
pub mod subtitles;
pub mod tuning;
pub mod update;
pub mod workspace;

pub use ferrex_player_settings::{
    ScalePreset, SettingsDomainState, SettingsMessage, SettingsSection,
};

use std::path::PathBuf;
use std::sync::Arc;

use crate::common::messages::{CrossDomainEvent, DomainMessage};
use crate::infra::panes;
use crate::infra::services::api::ApiService;
use crate::infra::services::auth::AuthService;
use ferrex_core::player_prelude::UserPermissions;
use ferrex_player_kit::{Change, Panes, Seam};
use iced::Task;

use sections::display::DisplayState;
use sections::playback::PlaybackState;
use sections::theme::Look;

/// Desktop settings domain wrapper.
pub struct SettingsDomain {
    /// Where this device keeps what somebody chose. Before the app names the
    /// folder of whoever uses it, this is one that nobody has: tests and
    /// pictures neither show nor change what somebody chose.
    pub folder: Option<PathBuf>,
    /// The section that is open.
    pub current_section: state::SettingsSection,
    /// The sizes of the panes of the settings and of the search.
    pub panes: Panes,
    /// Whether the amounts for the last percent are shown.
    pub fine_tuning: bool,
    pub workspace: workspace::Workspace,
    pub security: state::SecurityState,
    pub preferences: state::PreferencesState,
    pub subtitles: subtitles::StateData,
    pub story: story::StateData,

    /// Playback settings section state.
    pub playback: PlaybackState,
    /// Display settings section state.
    pub display: DisplayState,
    /// The colors and the wallpaper.
    pub theme: Look,
    /// How this look goes to the other apps of the account, and theirs here.
    pub look: shared_look::StateData,

    /// Authenticated user's permissions, when available.
    pub user_permissions: Option<UserPermissions>,
    /// Authentication service used by settings commands.
    pub auth_service: Arc<dyn AuthService>,
    /// API service reference retained for settings integrations.
    pub api_service: Arc<dyn ApiService>,
}

impl SettingsDomain {
    pub fn new(state: SettingsDomainState) -> Self {
        Self {
            folder: Some(persistence::apart()),
            current_section: state.current_section,
            panes: Default::default(),
            fine_tuning: false,
            workspace: Default::default(),
            security: state.security,
            preferences: state.preferences,
            subtitles: Default::default(),
            story: Default::default(),
            playback: state.playback,
            display: state.display,
            theme: state.theme,
            look: Default::default(),
            user_permissions: state.user_permissions,
            auth_service: state.auth_service,
            api_service: state.api_service,
        }
    }

    /// Gives a pane another size, and keeps it as soon as the hand lets go.
    pub fn resize(&mut self, change: Change) {
        self.panes.apply(change);
        if change.settled {
            self.keep_panes();
        }
    }

    /// Opens a pane that was pushed shut, at the size it had.
    pub fn reopen(&mut self, seam: &Seam) {
        if self.panes.is_collapsed(seam) {
            self.panes.collapse(seam, false);
            self.keep_panes();
        }
    }

    fn keep_panes(&self) {
        let folder = self.folder.as_deref();
        panes::store(folder, persistence::PANES, &self.panes);
    }

    pub fn handle_event(
        &mut self,
        event: &CrossDomainEvent,
    ) -> Task<DomainMessage> {
        match event {
            CrossDomainEvent::UserAuthenticated(_user, permissions) => {
                self.current_section = SettingsSection::Profile;
                self.workspace = Default::default();
                self.security = Default::default();
                self.subtitles = Default::default();
                self.story = Default::default();
                self.user_permissions = Some(permissions.clone());
                Task::none()
            }
            CrossDomainEvent::UserLoggedOut => {
                self.workspace = Default::default();
                self.security = Default::default();
                self.subtitles = Default::default();
                self.story = Default::default();
                self.user_permissions = None;
                Task::none()
            }
            _ => Task::none(),
        }
    }
}

impl std::fmt::Debug for SettingsDomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsDomain")
            .field("current_section", &self.current_section)
            .field("security", &"<omitted>")
            .field("preferences", &self.preferences)
            .field("playback", &self.playback)
            .field("display", &self.display)
            .field("theme", &self.theme)
            .field("user_permissions", &self.user_permissions)
            .field("auth_service", &"AuthService(..)")
            .field("api_service", &"ApiClientAdapter(..)")
            .finish()
    }
}
