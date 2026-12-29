use super::Alert;
use crate::{
    domains::{
        settings::{SettingsSection as Section, subtitles, workspace},
        ui::{catalog, settings_ui::SettingsUiMessage as Settings},
    },
    state::State,
};

pub(super) fn collect(state: &State, all: &mut Vec<Alert>) {
    let settings = &state.domains.settings;
    if let Some(why) = &settings.preferences.error {
        all.push(Alert::new("This device did not keep the change", why));
    }
    let section = settings.current_section;
    let couch = state.interface_mode.is_tenfoot();
    if (couch || section == Section::Playback)
        && let Some(why) = &settings.subtitles.error
    {
        all.push(
            Alert::new("The server did not keep your subtitles", why).action(
                "Ask again",
                "settings-retry-subtitles",
                subtitles::message(subtitles::Message::Refresh),
            ),
        );
    }
    if couch {
        return;
    }
    if section == Section::PersonalVideos {
        catalog::alerts(state, all);
    }
    #[cfg(feature = "demo")]
    if section == Section::Demo {
        let demo = &state.domains.library.state.demo_controls;
        if demo.demo_root.is_some()
            && let Some(error) = &demo.error
        {
            all.push(Alert::new("That did not work", error).ui(
                "Look again",
                "settings-demo-refresh",
                Settings::DemoRefreshStatus,
            ));
        }
    }
    if section == Section::Connection {
        if crate::domains::auth::server_recovery::current(state).is_some() {
            return;
        }
        if let Some(why) = state.connection_problem() {
            all.push(Alert::new("Connection problem", why).quietly());
        }
    }
    // A form reports mistakes in its own fixed validation space.
    if section == Section::Security && settings.security.showing_password_change
    {
        return;
    }
    let workspace = &settings.workspace;
    if matches!(
        section,
        Section::Profile
            | Section::Devices
            | Section::Security
            | Section::Connection
    ) && let Some(why) = &workspace.error
    {
        let name = if workspace.loaded.data.is_null() {
            "Try again"
        } else {
            "Refresh"
        };
        let alert = Alert::new("That did not work", why).ui(
            name,
            "settings-refresh",
            Settings::Workspace(workspace::Message::Refresh),
        );
        all.push(if workspace.read_failed {
            alert.quietly()
        } else {
            alert
        });
    }
}
