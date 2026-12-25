use ferrex_core::player_prelude::UserScale;
use iced::Task;

use crate::infra::cache::PlayerDiskImageCacheLimits;
use crate::{
    common::{
        ViewState, input_focus,
        messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    },
    domains::{
        library::messages::LibraryMessage,
        settings::{
            SettingsSection,
            messages::SettingsMessage,
            persistence, story, subtitles,
            workspace::{self, Route},
        },
        ui::{
            LibraryMaintenanceAction,
            feedback_ui::{FeedbackMessage, ToastNotification},
            settings_ui::SettingsUiMessage,
        },
    },
    state::State,
};

#[cfg(feature = "demo")]
use crate::domains::ui::update_handlers::demo_controls;

pub fn update_settings_ui(
    state: &mut State,
    message: SettingsUiMessage,
) -> DomainUpdateResult {
    match message {
        SettingsUiMessage::Story(message) => story::update(state, message),
        SettingsUiMessage::SubtitlePreference(message) => subtitles::update(state, message),
        SettingsUiMessage::Escape(window) => super::keyboard::update(state, window),
        SettingsUiMessage::Workspace(message) => crate::domains::settings::workspace::update(state, message),
        SettingsUiMessage::Onwards(input) => {
            DomainUpdateResult::task(input_focus::main(input))
        }
        SettingsUiMessage::Pane(change) => {
            let panes = &mut state.domains.settings.panes;
            panes.apply(change);
            if change.settled {
                crate::infra::panes::store("settings", panes);
            }
            // The details of a library or a device can be pushed shut.
            if !change.shut {
                return DomainUpdateResult::task(Task::none());
            }
            match state.domains.settings.current_section {
                SettingsSection::PersonalVideos => {
                    crate::domains::ui::catalog::back(state)
                }
                _ => {
                    let close = workspace::Message::Choose(None);
                    workspace::update(state, close)
                }
            }
        }
        SettingsUiMessage::Connection(message) => {
            crate::domains::auth::server_recovery::update(state, message)
        }
        SettingsUiMessage::NavigateToSection(section) => {
            if state.domains.settings.workspace.is_changing() {
                return DomainUpdateResult::task(Task::none());
            }
            open_section(state, section)
        }

        SettingsUiMessage::OpenConsole => {
            let open = crate::domains::console::Message::Open(None);
            DomainUpdateResult::task(Task::done(DomainMessage::Console(open)))
        }
        SettingsUiMessage::ShowAdminDashboard => {
            let opened = crate::domains::ui::shell_ui::navigation::open_settings(state);
            if crate::domains::settings::workspace::allowed(state,"users:create") || crate::domains::settings::workspace::allowed(state,"users:update") || crate::domains::settings::workspace::allowed(state,"users:manage_roles") || crate::domains::settings::workspace::allowed(state,"users:delete") {
                select_section(state, crate::domains::settings::SettingsSection::Users);
                let mut entered = crate::domains::settings::workspace::enter(state, crate::domains::settings::workspace::Route::Users);
                entered.task = Task::batch([opened, entered.task]);
                entered
            } else {
                select_section(state, crate::domains::settings::SettingsSection::Libraries);
                let scroll = crate::domains::settings::workspace::begin_root_section(state);
                DomainUpdateResult::task(Task::batch([opened, Task::done(DomainMessage::Library(LibraryMessage::FetchActiveScans)), scroll]))
            }
        }
        SettingsUiMessage::HideAdminDashboard => {
            DomainUpdateResult::task(crate::domains::ui::shell_ui::navigation::back(
                state,
                ferrex_presentation::navigation::BackSource::Explicit,
            ))
        }

        SettingsUiMessage::ShowLibraryManagement => {
            let opened = crate::domains::ui::shell_ui::navigation::open_settings(state);
            state.domains.library.state.library_form_success = None;
            select_section(state, crate::domains::settings::SettingsSection::Libraries);
            state.domains.library.state.show_library_management = true;
            let scroll = crate::domains::settings::workspace::begin_root_section(state);

            let fetch_scans_task = Task::done(DomainMessage::Library(
                LibraryMessage::FetchActiveScans,
            ));

            let combined_task =
                Task::batch([opened, fetch_scans_task, scroll]);

            // Request library refresh if needed
            if !state.domains.ui.state.repo_accessor.is_initialized() {
                DomainUpdateResult::with_events(
                    combined_task,
                    vec![CrossDomainEvent::RequestLibraryRefresh],
                )
            } else {
                DomainUpdateResult::task(combined_task)
            }
        }
        SettingsUiMessage::HideLibraryManagement => {
            DomainUpdateResult::task(Task::done(DomainMessage::Ui(crate::domains::ui::shell_ui::UiShellMessage::NavigateBack.into())))
        }
        SettingsUiMessage::ShowSettings => {
            let opened =
                crate::domains::ui::shell_ui::navigation::open_settings(state);
            // The page starts anew, its forms too.
            forget_secrets(state);
            let section = state.domains.settings.current_section;
            let mut entered = open_section(state, section);
            entered.task = Task::batch([opened, entered.task]);
            entered
        }
        SettingsUiMessage::ShowUserManagement => {
            state.domains.ui.state.view = ViewState::UserSettings;
            select_section(state, crate::domains::settings::SettingsSection::Users);
            crate::domains::settings::workspace::enter(state, crate::domains::settings::workspace::Route::Users)
        }
        SettingsUiMessage::HideUserManagement => {
            let left = crate::domains::ui::shell_ui::navigation::back(
                state,
                ferrex_presentation::navigation::BackSource::Explicit,
            );
            state.domains.library.state.show_library_management = false;
            state.domains.library.state.library_form_data = None; // Clear form when leaving management view
            state.domains.library.state.library_form_success = None;
            DomainUpdateResult::task(left)
        }
         SettingsUiMessage::UserAdminDelete(user_id) => {
                // Proxy to user_management domain delete confirm action
                let task = Task::done(DomainMessage::UserManagement(
                    crate::domains::user_management::messages::UserManagementMessage::DeleteUserConfirm(user_id),
                ));
                DomainUpdateResult::task(task)
            }
        #[cfg(feature = "demo")]
            SettingsUiMessage::DemoMoviesTargetChanged(value) => {

                demo_controls::handle_movies_input(state, value)
            }
        #[cfg(feature = "demo")]
            SettingsUiMessage::DemoSeriesTargetChanged(value) => {
                demo_controls::handle_series_input(state, value)
            }
        #[cfg(feature = "demo")]
            SettingsUiMessage::DemoApplySizing => demo_controls::handle_apply_sizing(state),
        #[cfg(feature = "demo")]
            SettingsUiMessage::DemoDiscardSizing => demo_controls::handle_discard_sizing(state),
        #[cfg(feature = "demo")]
            SettingsUiMessage::DemoRefreshStatus => demo_controls::handle_refresh_status(state),
        SettingsUiMessage::ShowLibraryMaintenanceConfirm(action) => {
            if state
                .domains
                .ui
                .state
                .library_maintenance_in_flight
                .is_none()
            {
                state.domains.ui.state.library_maintenance_confirmation =
                    Some(action);
                state.domains.library.state.library_form_errors.clear();
                state.domains.library.state.library_form_success = None;
                state.domains.ui.state.error_message = None;
            }
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::HideLibraryMaintenanceConfirm => {
            state.domains.ui.state.library_maintenance_confirmation = None;
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::ClearDatabase => {
            if state
                .domains
                .ui
                .state
                .library_maintenance_in_flight
                .is_some()
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.library_maintenance_confirmation = None;
            state.domains.ui.state.library_maintenance_in_flight =
                Some(LibraryMaintenanceAction::ClearAllData);
            let task = crate::common::clear_database::handle_clear_database(state);
            DomainUpdateResult::task(task)
        }
        SettingsUiMessage::DatabaseCleared(result) => {
                let task = crate::common::clear_database::handle_database_cleared(state, result);
                DomainUpdateResult::task(task)
            }
        SettingsUiMessage::ShowChangePassword => {
                state.domains.settings.workspace.error = None;
                crate::domains::settings::update::update_settings(state, SettingsMessage::ShowChangePassword)
            }
        SettingsUiMessage::UpdatePasswordCurrent(value) => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::UpdatePasswordCurrent(value))
            }
        SettingsUiMessage::UpdatePasswordNew(value) => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::UpdatePasswordNew(value))
            }
        SettingsUiMessage::UpdatePasswordConfirm(value) => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::UpdatePasswordConfirm(value))
            }
        SettingsUiMessage::TogglePasswordVisibility => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::TogglePasswordVisibility)
            }
        SettingsUiMessage::SubmitPasswordChange => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::SubmitPasswordChange)
            }
        SettingsUiMessage::PasswordChangeResult(_result) => {
                // UI handles displaying the result
                DomainUpdateResult::task(Task::none())
            }
        SettingsUiMessage::CancelPasswordChange => {
                state.domains.settings.workspace.clear_secrets();
                state.domains.settings.workspace.error = None;
                crate::domains::settings::update::update_settings(state, SettingsMessage::CancelPasswordChange)
            }
        SettingsUiMessage::ShowSetPin => crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::ShowSetPin),
        SettingsUiMessage::ShowChangePin => DomainUpdateResult::task(Task::done(
                DomainMessage::Settings(crate::domains::settings::messages::SettingsMessage::ShowChangePin),
            )),
        SettingsUiMessage::UpdatePinCurrent(value) => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::UpdatePinCurrent(value))
            }
        SettingsUiMessage::UpdatePinNew(value) => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::UpdatePinNew(value))
            }
        SettingsUiMessage::UpdatePinConfirm(value) => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::UpdatePinConfirm(value))
            }
        SettingsUiMessage::SubmitPinChange => DomainUpdateResult::task(Task::done(
                DomainMessage::Settings(crate::domains::settings::messages::SettingsMessage::SubmitPinChange),
            )),
        SettingsUiMessage::SubmitPinRemoval => DomainUpdateResult::task(Task::done(
                DomainMessage::Settings(crate::domains::settings::messages::SettingsMessage::SubmitPinRemoval),
            )),
        SettingsUiMessage::PinChangeResult(_result) => {
                DomainUpdateResult::task(Task::none())
            }
        SettingsUiMessage::CancelPinChange => DomainUpdateResult::task(Task::done(
                DomainMessage::Settings(SettingsMessage::CancelPinChange),
            )),
        SettingsUiMessage::EnableAdminPinUnlock => {
                DomainUpdateResult::task(Task::done(DomainMessage::Auth(
                    crate::domains::auth::messages::AuthMessage::EnableAdminPinUnlock,
                )))
            }
        SettingsUiMessage::DisableAdminPinUnlock => {
                DomainUpdateResult::task(Task::done(DomainMessage::Auth(
                    crate::domains::auth::messages::AuthMessage::DisableAdminPinUnlock,
                )))
            }
        SettingsUiMessage::ToggleAutoLogin(enabled) => {
                crate::domains::settings::update::update_settings(state, SettingsMessage::ToggleAutoLogin(enabled))
            }
        SettingsUiMessage::AutoLoginToggled(result) => {
                crate::domains::settings::update::update_settings(state, SettingsMessage::AutoLoginToggled(result))
            }
        SettingsUiMessage::SetUserScale(user_scale) => {
            forget_size(state);
            crate::domains::settings::update::update_settings(state, SettingsMessage::SetUserScale(user_scale))
        }
        SettingsUiMessage::SetScalePreset(preset) => {
            forget_size(state);
            crate::domains::settings::update::update_settings(state, SettingsMessage::SetScalePreset(preset))
        }
        SettingsUiMessage::ScaleSliderPreview(value) => {
            forget_size(state);
            state.domains.ui.state.scale_slider_preview = Some(value);
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::ScaleTyped(percent) => {
            forget_size(state);
            state.domains.ui.state.scale_typed = Some(percent);
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::ScaleSettled => {
            let settled = state.domains.ui.state.scale_slider_preview;
            settled.map_or_else(
                || DomainUpdateResult::task(Task::none()),
                |scale| {
                    let scale = UserScale::Custom(scale);
                    let settled = SettingsUiMessage::SetUserScale(scale);
                    update_settings_ui(state, settled)
                },
            )
        }
        SettingsUiMessage::FineTuning => {
            let settings = &mut state.domains.settings;
            settings.fine_tuning = !settings.fine_tuning;
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::LoadDevices => {
                crate::domains::settings::update::update_settings(state, SettingsMessage::LoadDevices)
            }
        SettingsUiMessage::DevicesLoaded(_result) => {
                // This message should now come from settings domain, but kept for compatibility
                log::warn!("DevicesLoaded should now come from settings domain via cross-domain event");
                DomainUpdateResult::task(Task::none())
            }
        SettingsUiMessage::RefreshDevices => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::RefreshDevices)
            }
        SettingsUiMessage::RevokeDevice(device_id) => {
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::RevokeDevice(device_id))
            }
        SettingsUiMessage::DeviceRevoked(_result) => {
                log::warn!("DeviceRevoked should now come from settings domain via cross-domain event");
                DomainUpdateResult::task(Task::none())
            }
        SettingsUiMessage::Logout => {
                use crate::domains::auth::messages as auth;
                DomainUpdateResult::task(Task::done(DomainMessage::Auth(
                    auth::AuthMessage::Logout,
                )))
            }
        SettingsUiMessage::ResetLocalAuthState => {
                use crate::domains::auth::messages as auth;
                DomainUpdateResult::task(Task::done(DomainMessage::Auth(
                    auth::AuthMessage::ResetLocalAuthState,
                )))
            }

        // Library management proxies (admin UI)
        SettingsUiMessage::ShowLibraryForm(library) => DomainUpdateResult::task(
            Task::done(DomainMessage::Library(LibraryMessage::ShowLibraryForm(
                library,
            ))),
        ),
        SettingsUiMessage::HideLibraryForm => DomainUpdateResult::task(
            Task::done(DomainMessage::Library(LibraryMessage::HideLibraryForm)),
        ),
        SettingsUiMessage::ScanLibrary(library_id) => DomainUpdateResult::task(
            Task::done(DomainMessage::Library(LibraryMessage::ScanLibrary(
                library_id,
            ))),
        ),
        SettingsUiMessage::DeleteLibrary(library_id) => {
            if state
                .domains
                .ui
                .state
                .library_maintenance_in_flight
                .is_some()
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.library_maintenance_confirmation = None;
            state.domains.ui.state.library_maintenance_in_flight =
                Some(LibraryMaintenanceAction::Delete(library_id));
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::DeleteLibrary(library_id),
            )))
        }
        SettingsUiMessage::UpdateLibraryFormName(name) => {
            crate::domains::library::update::update_library(state, LibraryMessage::UpdateLibraryFormName(name))
        }
        SettingsUiMessage::UpdateLibraryFormType(library_type) => {
            crate::domains::library::update::update_library(state, LibraryMessage::UpdateLibraryFormType(library_type))
        }
        SettingsUiMessage::UpdateLibraryFormPaths(paths) => {
            crate::domains::library::update::update_library(state, LibraryMessage::UpdateLibraryFormPaths(paths))
        }
        SettingsUiMessage::UpdateLibraryFormScanInterval(interval) => {
            crate::domains::library::update::update_library(state, LibraryMessage::UpdateLibraryFormScanInterval(interval))
        }
        SettingsUiMessage::ToggleLibraryFormEnabled => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::ToggleLibraryFormEnabled,
            )))
        }
        SettingsUiMessage::ToggleLibraryFormAutoScan => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::ToggleLibraryFormAutoScan,
            )))
        }
        SettingsUiMessage::ToggleLibraryFormWatchForChanges => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::ToggleLibraryFormWatchForChanges,
            )))
        }
        SettingsUiMessage::ToggleLibraryFormStartScan => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::ToggleLibraryFormStartScan,
            )))
        }
        SettingsUiMessage::SubmitLibraryForm => DomainUpdateResult::task(
            Task::done(DomainMessage::Library(LibraryMessage::SubmitLibraryForm)),
        ),
        SettingsUiMessage::LibraryMediaRoot(message) => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::MediaRootBrowser(message),
            )))
        }
        SettingsUiMessage::PauseLibraryScan(library_id, scan_id) => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::PauseScan {
                    library_id,
                    scan_id,
                },
            )))
        }
        SettingsUiMessage::ResumeLibraryScan(library_id, scan_id) => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::ResumeScan {
                    library_id,
                    scan_id,
                },
            )))
        }
        SettingsUiMessage::CancelLibraryScan(library_id, scan_id) => {
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::CancelScan {
                    library_id,
                    scan_id,
                },
            )))
        }
        SettingsUiMessage::FetchScanMetrics => DomainUpdateResult::task(
            Task::done(DomainMessage::Library(
                LibraryMessage::FetchScanMetrics,
            )),
        ),
        SettingsUiMessage::ResetLibrary(library_id) => {
            if state
                .domains
                .ui
                .state
                .library_maintenance_in_flight
                .is_some()
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.library_maintenance_confirmation = None;
            state.domains.ui.state.library_maintenance_in_flight =
                Some(LibraryMaintenanceAction::Reset(library_id));
            DomainUpdateResult::task(Task::done(DomainMessage::Library(
                LibraryMessage::ResetLibrary(library_id),
            )))
        }

        SettingsUiMessage::Tune(tuning, amount) => {
            tuning.set(&mut state.runtime_config, Some(amount));
            use_skips(state);
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::Tuned(tuning) => {
            keep(state, tuning.limits_a_cache());
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::Untune(tunings) => {
            for tuning in &tunings {
                tuning.set(&mut state.runtime_config, None);
            }
            use_skips(state);
            keep(state, tunings.iter().any(|one| one.limits_a_cache()));
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::Playback(msg) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Playback(msg))
        }

        // Display settings sub-router - routes to settings domain
        SettingsUiMessage::Display(msg) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(msg))
        }

        // Theme settings sub-router - routes to settings domain
        SettingsUiMessage::Background(msg) => crate::domains::settings::sections::theme::background::update(state, msg),
        SettingsUiMessage::Theme(msg) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Theme(msg))
        }
        SettingsUiMessage::CopyAccent => {
            let accent = state.domains.settings.theme.accent_color;
            let value = accent.primary_color().to_string();
            let said = ToastNotification::success(format!("{value} is copied."));
            let said = FeedbackMessage::ShowToast(said);
            DomainUpdateResult::task(Task::batch([
                iced::clipboard::write(value),
                Task::done(DomainMessage::Ui(said.into())),
            ]))
        }
    }
}

/// Opens a section where it begins, and asks the server for what it shows.
fn open_section(
    state: &mut State,
    section: SettingsSection,
) -> DomainUpdateResult {
    select_section(state, section);
    let route = match section {
        SettingsSection::Profile => Some(Route::Profile),
        SettingsSection::Devices => Some(Route::Devices),
        SettingsSection::Users => Some(Route::Users),
        SettingsSection::Server => Some(Route::Playback),
        _ => None,
    };
    if let Some(route) = route {
        return workspace::enter(state, route);
    }
    let scroll = workspace::begin_root_section(state);
    let read = match section {
        SettingsSection::Libraries => {
            Task::done(DomainMessage::Library(LibraryMessage::FetchActiveScans))
        }
        SettingsSection::Security => read_auto_login(state),
        SettingsSection::Playback => Task::batch([
            subtitles::update(state, subtitles::Message::Look).task,
            story::refresh(state),
        ]),
        #[cfg(feature = "demo")]
        SettingsSection::Demo => {
            demo_controls::handle_refresh_status(state).task
        }
        _ => Task::none(),
    };
    let entered = SettingsMessage::NavigateToSection(section);
    let entered = Task::done(DomainMessage::Settings(entered));
    DomainUpdateResult::task(Task::batch([entered, read, scroll]))
}

/// Switches the section. Those of an account never reach the settings reducer,
/// so leaving Security closes its PIN and password forms here; otherwise their
/// drafts would reappear on return.
fn select_section(state: &mut State, section: SettingsSection) {
    if section != SettingsSection::Security {
        forget_secrets(state);
    }
    forget_size(state);
    state.domains.settings.current_section = section;
}

/// Drops a size that somebody typed or slid to and that does not count yet.
fn forget_size(state: &mut State) {
    let ui = &mut state.domains.ui.state;
    ui.scale_slider_preview = None;
    ui.scale_typed = None;
}

/// Closes the forms for the password and the PIN, and forgets what was typed
/// into them.
fn forget_secrets(state: &mut State) {
    let settings = &mut state.domains.settings;
    ferrex_player_settings::update::navigation::leave_security(
        &mut settings.security,
    );
    settings.workspace.clear_secrets();
}

/// Runs after every update. There are many ways out of the settings, such as
/// a film that somebody starts on this device from their phone. None of them
/// leaves a password behind for whoever opens the settings next.
pub(crate) fn reconcile(state: &mut State) {
    let open = matches!(state.domains.ui.state.view, ViewState::UserSettings);
    if !open || !state.is_authenticated {
        forget_secrets(state);
    }
}

/// Asks whether this device signs in by itself. The account may allow it while
/// the device does not.
fn read_auto_login(state: &State) -> Task<DomainMessage> {
    let service = state.domains.auth.state.auth_service.clone();
    Task::perform(
        async move { service.is_current_user_auto_login_enabled().await },
        |known| match known {
            Ok(enabled) => DomainMessage::Ui(
                SettingsUiMessage::AutoLoginToggled(Ok(enabled)).into(),
            ),
            // What the sign-in said stays on the page.
            Err(_) => DomainMessage::NoOp,
        },
    )
}

/// The buttons of the player draw from its own copy of the skip lengths.
fn use_skips(state: &mut State) {
    state.domains.player.state.seek_amounts =
        state.runtime_config.seek_amounts();
}

/// Keeps the amounts. New limits of the caches count only now, because a
/// lower one throws pictures away.
fn keep(state: &mut State, limits: bool) {
    if limits {
        let config = &state.runtime_config;
        state
            .image_service
            .set_ram_max_bytes(config.image_cache_ram_max_bytes());
        if let Some(cache) = &state.disk_image_cache {
            cache.set_limits_and_enforce(PlayerDiskImageCacheLimits {
                max_bytes: config.image_cache_disk_max_bytes(),
                ttl: config.image_cache_disk_ttl(),
                ..PlayerDiskImageCacheLimits::defaults()
            });
        }
    }
    let saved = persistence::save(state);
    let error = &mut state.domains.settings.preferences.error;
    persistence::record_save(error, saved, persistence::NOT_SAVED);
}
