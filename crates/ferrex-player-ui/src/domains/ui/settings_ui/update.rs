use iced::Task;

use crate::infra::cache::PlayerDiskImageCacheLimits;
use crate::{
    common::{
        ViewState,
        messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    },
    domains::{
        library::messages::LibraryMessage,
        settings::{
            messages::SettingsMessage,
            sections::{
                display::DisplayMessage, performance::PerformanceMessage,
                playback::PlaybackMessage,
            },
        },
        ui::{
            LibraryMaintenanceAction,
            feedback_ui::{FeedbackMessage, ToastNotification},
            settings_ui::{RuntimeConfigMessage, SettingsUiMessage},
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
        SettingsUiMessage::Story(message) => crate::domains::settings::story::update(state,message),
        SettingsUiMessage::SubtitlePreference(message) => crate::domains::settings::subtitles::update(state, message),
        SettingsUiMessage::Escape(window) => super::keyboard::update(state, window),
        SettingsUiMessage::PerformanceScrolled(y) => {
            state.domains.settings.workspace.performance_scroll_y = y;
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::Workspace(message) => crate::domains::settings::workspace::update(state, message),
        // Unified settings navigation (new sidebar)
        SettingsUiMessage::NavigateToSection(section) => {
            use crate::domains::settings::{SettingsSection, workspace::{self,Route}};
            if state.domains.settings.workspace.busy { return DomainUpdateResult::task(Task::none()); }
            select_section(state, section);
            let account_route = match section { SettingsSection::Profile=>Some(Route::Profile), SettingsSection::Users=>Some(Route::Users),SettingsSection::Server=>Some(Route::Playback),SettingsSection::Devices=>Some(Route::Devices),_=>None };
            if let Some(route)=account_route { return workspace::enter(state,route); }
            let scroll = workspace::begin_root_section(state);
            let scroll = if section==SettingsSection::Playback {
                Task::batch([scroll,crate::domains::settings::story::refresh(state)])
            } else {scroll};
            if section==SettingsSection::Libraries { return DomainUpdateResult::task(Task::batch([Task::done(DomainMessage::Library(LibraryMessage::FetchActiveScans)), scroll])); }

            // Check if any in-use setting was modified and show toast
            let was_dirty = state.runtime_config.take_dirty();
            let nav_task = Task::done(DomainMessage::Settings(
                SettingsMessage::NavigateToSection(section),
            ));

            if was_dirty {
                let toast_task = Task::done(DomainMessage::Ui(
                    FeedbackMessage::ShowToast(ToastNotification::success("Settings applied"))
                        .into(),
                ));
                DomainUpdateResult::task(Task::batch([nav_task, toast_task, scroll]))
            } else {
                DomainUpdateResult::task(Task::batch([nav_task, scroll]))
            }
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

            let tasks = {
                let tasks = vec![opened, fetch_scans_task, scroll];

                #[cfg(feature = "demo")]
                let tasks = {
                    use crate::domains::ui::update_handlers::demo_controls;

                    demo_controls::augment_show_library_management_tasks(
                        state, tasks,
                    )
                };

                tasks
            };

            let combined_task = Task::batch(tasks);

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
                let opened = crate::domains::ui::shell_ui::navigation::open_settings(state);

                if matches!(state.domains.settings.current_section, crate::domains::settings::SettingsSection::Profile) {
                    let mut entered = crate::domains::settings::workspace::enter(state, crate::domains::settings::workspace::Route::Profile);
                    entered.task = Task::batch([opened, entered.task]);
                    return entered;
                }
                let scroll = crate::domains::settings::workspace::begin_root_section(state);

                // Load auto-login preference when showing settings
                let svc = state.domains.auth.state.auth_service.clone();

                DomainUpdateResult::task(Task::batch([
                    opened,
                    Task::perform(
                        async move {
                            svc.is_current_user_auto_login_enabled()
                                .await
                                .unwrap_or(false)
                        },
                        |enabled| SettingsUiMessage::AutoLoginToggled(Ok(enabled)).into(),
                    )
                    .map(DomainMessage::Ui),
                    scroll,
                ]))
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
                crate::domains::settings::workspace::update(state,
                    crate::domains::settings::workspace::Message::OpenSection(
                        crate::domains::settings::SettingsSection::Profile,
                        crate::domains::settings::workspace::Route::Profile,
                    ))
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
                crate::domains::settings::update::update_settings(state, crate::domains::settings::messages::SettingsMessage::CancelPasswordChange)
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
        SettingsUiMessage::AutoLoginToggled(_result) => {
                DomainUpdateResult::task(Task::none())
            }
        SettingsUiMessage::SetUserScale(user_scale) => {
            // Clear preview when scale is applied
            state.domains.ui.state.scale_slider_preview = None;
            // Update text input to match applied value
            if let ferrex_core::player_prelude::UserScale::Custom(v) = user_scale {
                state.domains.ui.state.scale_text_input = format!("{:.2}", v);
            }
            crate::domains::settings::update::update_settings(state, SettingsMessage::SetUserScale(user_scale))
        }
        SettingsUiMessage::SetScalePreset(preset) => {
            // Clear preview and update text input when preset is selected
            state.domains.ui.state.scale_slider_preview = None;
            state.domains.ui.state.scale_text_input =
                format!("{:.2}", preset.scale_factor());
            crate::domains::settings::update::update_settings(state, SettingsMessage::SetScalePreset(preset))
        }
        SettingsUiMessage::ScaleSliderPreview(value) => {
            // Update preview value during slider drag (UI-only, no domain update)
            state.domains.ui.state.scale_slider_preview = Some(value);
            state.domains.ui.state.scale_text_input = format!("{:.2}", value);
            DomainUpdateResult::task(Task::none())
        }
        SettingsUiMessage::ScaleTextInput(text) => {
            // Update text input field (UI-only, no domain update until submit)
            state.domains.ui.state.scale_text_input = text;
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

        // Playback settings - route to settings domain
        SettingsUiMessage::SetSeekForwardCoarse(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Playback(PlaybackMessage::SetSeekForwardCoarse(value)))
        }
        SettingsUiMessage::SetSeekBackwardCoarse(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Playback(PlaybackMessage::SetSeekBackwardCoarse(value)))
        }
        SettingsUiMessage::SetSeekForwardFine(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Playback(PlaybackMessage::SetSeekForwardFine(value)))
        }
        SettingsUiMessage::SetSeekBackwardFine(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Playback(PlaybackMessage::SetSeekBackwardFine(value)))
        }

        // Display settings - route to settings domain
        SettingsUiMessage::SetPosterWidth(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(DisplayMessage::SetPosterBaseWidth(value)))
        }
        SettingsUiMessage::SetPosterHeight(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(DisplayMessage::SetPosterBaseHeight(value)))
        }
        SettingsUiMessage::SetCornerRadius(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(DisplayMessage::SetPosterCornerRadius(value)))
        }
        SettingsUiMessage::SetGridSpacing(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(DisplayMessage::SetGridPosterGap(value)))
        }
        SettingsUiMessage::SetRowSpacing(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(DisplayMessage::SetGridRowSpacing(value)))
        }
        SettingsUiMessage::SetHoverScale(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(DisplayMessage::SetAnimationHoverScale(value)))
        }
        SettingsUiMessage::SetAnimationDuration(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Display(DisplayMessage::SetAnimationDefaultDuration(value)))
        }

        // Performance settings - route to settings domain
        SettingsUiMessage::SetScrollDebounce(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Performance(PerformanceMessage::SetScrollDebounceMs(value)))
        }
        SettingsUiMessage::SetScrollMaxVelocity(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Performance(PerformanceMessage::SetScrollMaxVelocity(value)))
        }
        SettingsUiMessage::SetScrollDecay(value) => {
            crate::domains::settings::update::update_settings(state, SettingsMessage::Performance(PerformanceMessage::SetScrollDecayTauMs(value)))
        }

        // RuntimeConfig sub-router - updates runtime config directly and shows toast
        SettingsUiMessage::RuntimeConfig(msg) => {
            update_runtime_config(state, msg)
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
    }
}

/// Switch the settings section. Account sections and Libraries never reach the
/// settings reducer, so leaving Security closes its PIN and password forms
/// here; otherwise their drafts would reappear on return.
fn select_section(
    state: &mut State,
    section: crate::domains::settings::SettingsSection,
) {
    if section != crate::domains::settings::SettingsSection::Security {
        ferrex_player_settings::update::navigation::leave_security(
            &mut state.domains.settings.security,
        );
    }
    state.domains.settings.current_section = section;
}

/// Handle RuntimeConfig updates - modifies state directly (values take effect immediately)
/// Marks dirty only for settings that are actively consumed by the application.
fn update_runtime_config(
    state: &mut State,
    msg: RuntimeConfigMessage,
) -> DomainUpdateResult {
    let config = &mut state.runtime_config;

    // Track whether this is an in-use setting (wired to actual consumers)
    let is_in_use = matches!(
        msg,
        // Grid Scrolling - used in motion_controller/update.rs
        RuntimeConfigMessage::ScrollDebounce(_)
            | RuntimeConfigMessage::ScrollBaseVelocity(_)
            | RuntimeConfigMessage::ScrollMaxVelocity(_)
            | RuntimeConfigMessage::ScrollDecayTau(_)
            | RuntimeConfigMessage::ScrollRamp(_)
            | RuntimeConfigMessage::ScrollBoost(_)
            // Carousel motion - used in ensure_scroller_for_key
            | RuntimeConfigMessage::CarouselBaseVelocity(_)
            | RuntimeConfigMessage::CarouselMaxVelocity(_)
            | RuntimeConfigMessage::CarouselDecayTau(_)
            | RuntimeConfigMessage::CarouselRamp(_)
            | RuntimeConfigMessage::CarouselBoost(_)
            // Snap animations - used in virtual_carousel_updates.rs and home_focus.rs
            | RuntimeConfigMessage::SnapItemDuration(_)
            | RuntimeConfigMessage::SnapPageDuration(_)
            | RuntimeConfigMessage::SnapHoldThreshold(_)
            | RuntimeConfigMessage::SnapEpsilon(_)
            // Carousel prefetch - used in planner
            | RuntimeConfigMessage::CarouselPrefetch(_)
            | RuntimeConfigMessage::CarouselBackground(_)
            // Grid prefetch - used in scroll_updates.rs, window_update.rs, library_ui/update.rs, shell_ui/update.rs
            | RuntimeConfigMessage::PrefetchRowsAbove(_)
            | RuntimeConfigMessage::PrefetchRowsBelow(_)
            // Keep-alive - used in utils.rs bump_keep_alive
            | RuntimeConfigMessage::KeepAlive(_)
            // Image cache - used in metadata loader + UnifiedImageService
            | RuntimeConfigMessage::ImageCacheRamMax(_)
            | RuntimeConfigMessage::ImageCacheDiskMax(_)
            | RuntimeConfigMessage::ImageCacheDiskTtlDays(_)
            // Animation effects - used in AnimationConfig via runtime_config.animation_config()
            | RuntimeConfigMessage::HoverScale(_)
            | RuntimeConfigMessage::HoverTransition(_)
            | RuntimeConfigMessage::HoverScaleDownDelay(_)
            | RuntimeConfigMessage::AnimationDuration(_)
            | RuntimeConfigMessage::TextureFadeInitial(_)
            | RuntimeConfigMessage::TextureFade(_)
            // Player seeking - keyboard subscription and transport buttons
            | RuntimeConfigMessage::SeekForwardCoarse(_)
            | RuntimeConfigMessage::SeekBackwardCoarse(_)
            | RuntimeConfigMessage::SeekForwardFine(_)
            | RuntimeConfigMessage::SeekBackwardFine(_)
    );

    match msg {
        // Grid Scrolling (IN USE)
        RuntimeConfigMessage::ScrollDebounce(v) => {
            config.scroll_debounce_ms = Some(v)
        }
        RuntimeConfigMessage::ScrollBaseVelocity(v) => {
            config.scroll_base_velocity = Some(v)
        }
        RuntimeConfigMessage::ScrollMaxVelocity(v) => {
            config.scroll_max_velocity = Some(v)
        }
        RuntimeConfigMessage::ScrollDecayTau(v) => {
            config.scroll_decay_tau_ms = Some(v)
        }
        RuntimeConfigMessage::ScrollRamp(v) => config.scroll_ramp_ms = Some(v),
        RuntimeConfigMessage::ScrollBoost(v) => {
            config.scroll_boost_multiplier = Some(v)
        }

        // Carousel Motion (IN USE)
        RuntimeConfigMessage::CarouselBaseVelocity(v) => {
            config.carousel_base_velocity = Some(v)
        }
        RuntimeConfigMessage::CarouselMaxVelocity(v) => {
            config.carousel_max_velocity = Some(v)
        }
        RuntimeConfigMessage::CarouselDecayTau(v) => {
            config.carousel_decay_tau_ms = Some(v)
        }
        RuntimeConfigMessage::CarouselRamp(v) => {
            config.carousel_ramp_ms = Some(v)
        }
        RuntimeConfigMessage::CarouselBoost(v) => {
            config.carousel_boost_multiplier = Some(v)
        }

        // Snap Animations (IN USE)
        RuntimeConfigMessage::SnapItemDuration(v) => {
            config.snap_item_duration_ms = Some(v)
        }
        RuntimeConfigMessage::SnapPageDuration(v) => {
            config.snap_page_duration_ms = Some(v)
        }
        RuntimeConfigMessage::SnapHoldThreshold(v) => {
            config.snap_hold_threshold_ms = Some(v)
        }
        RuntimeConfigMessage::SnapEpsilon(v) => {
            config.snap_epsilon_fraction = Some(v)
        }

        // Animation Effects (used in AnimationConfig via runtime_config.animation_config())
        RuntimeConfigMessage::HoverScale(v) => {
            config.animation_hover_scale = Some(v);
            // Update global for immediate effect on all posters
            crate::infra::shader_widgets::poster::set_hover_scale(v);
        }
        RuntimeConfigMessage::HoverTransition(v) => {
            config.animation_hover_transition_ms = Some(v);
            // Update global for immediate effect on all posters
            crate::infra::shader_widgets::poster::set_hover_transition_ms(v);
        }
        RuntimeConfigMessage::HoverScaleDownDelay(v) => {
            config.animation_hover_scale_down_delay_ms = Some(v);
            // Update global for immediate effect on all posters
            crate::infra::shader_widgets::poster::set_hover_scale_down_delay_ms(
                v,
            );
        }
        RuntimeConfigMessage::AnimationDuration(v) => {
            config.animation_default_duration_ms = Some(v)
        }
        RuntimeConfigMessage::TextureFadeInitial(v) => {
            config.animation_texture_fade_initial_ms = Some(v)
        }
        RuntimeConfigMessage::TextureFade(v) => {
            config.animation_texture_fade_ms = Some(v)
        }

        // GPU/Memory (CarouselPrefetch/Background IN USE)
        RuntimeConfigMessage::TextureUploads(v) => {
            config.texture_max_uploads = Some(v)
        }
        RuntimeConfigMessage::PrefetchRowsAbove(v) => {
            config.prefetch_rows_above = Some(v)
        }
        RuntimeConfigMessage::PrefetchRowsBelow(v) => {
            config.prefetch_rows_below = Some(v)
        }
        RuntimeConfigMessage::CarouselPrefetch(v) => {
            config.carousel_prefetch_items = Some(v)
        }
        RuntimeConfigMessage::CarouselBackground(v) => {
            config.carousel_background_items = Some(v)
        }
        RuntimeConfigMessage::KeepAlive(v) => config.keep_alive_ms = Some(v),

        // Image Cache (IN USE)
        RuntimeConfigMessage::ImageCacheRamMax(byte_size) => {
            config.image_cache_ram_max_bytes = Some(byte_size);
            state.image_service.set_ram_max_bytes(byte_size);
        }
        RuntimeConfigMessage::ImageCacheDiskMax(byte_size) => {
            config.image_cache_disk_max_bytes = Some(byte_size);
            if let Some(cache) = state.disk_image_cache.as_ref() {
                cache.set_limits_and_enforce(PlayerDiskImageCacheLimits {
                    max_bytes: config.image_cache_disk_max_bytes(),
                    ttl: config.image_cache_disk_ttl(),
                    touch_interval: PlayerDiskImageCacheLimits::defaults()
                        .touch_interval,
                    access_index_flush_interval:
                        PlayerDiskImageCacheLimits::defaults()
                            .access_index_flush_interval,
                });
            }
        }
        RuntimeConfigMessage::ImageCacheDiskTtlDays(days) => {
            config.image_cache_disk_ttl_days = Some(days.max(1));
            if let Some(cache) = state.disk_image_cache.as_ref() {
                cache.set_limits_and_enforce(PlayerDiskImageCacheLimits {
                    max_bytes: config.image_cache_disk_max_bytes(),
                    ttl: config.image_cache_disk_ttl(),
                    touch_interval: PlayerDiskImageCacheLimits::defaults()
                        .touch_interval,
                    access_index_flush_interval:
                        PlayerDiskImageCacheLimits::defaults()
                            .access_index_flush_interval,
                });
            }
        }

        // Player Seeking (IN USE)
        RuntimeConfigMessage::SeekForwardCoarse(v) => {
            config.seek_forward_coarse = Some(v)
        }
        RuntimeConfigMessage::SeekBackwardCoarse(v) => {
            config.seek_backward_coarse = Some(v)
        }
        RuntimeConfigMessage::SeekForwardFine(v) => {
            config.seek_forward_fine = Some(v)
        }
        RuntimeConfigMessage::SeekBackwardFine(v) => {
            config.seek_backward_fine = Some(v)
        }
    }
    // The transport buttons render from the player's copy of the amounts.
    state.domains.player.state.seek_amounts = config.seek_amounts();

    // Only mark dirty if this setting is actually being consumed
    if is_in_use {
        config.mark_dirty();
    }

    let saved = crate::domains::settings::persistence::save(state);
    crate::domains::settings::persistence::record_save(
        &mut state.domains.settings.preferences.error,
        saved,
        crate::domains::settings::persistence::NOT_SAVED,
    );
    let offset = state.domains.settings.workspace.performance_scroll_y;
    if state.domains.settings.current_section
        == crate::domains::settings::SettingsSection::Performance
        && offset > 0.0
    {
        DomainUpdateResult::task(iced::widget::operation::scroll_to(
            "settings-performance",
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: offset },
        ))
    } else {
        DomainUpdateResult::task(Task::none())
    }
}
