#[cfg(feature = "demo")]
use crate::infra::api_types::DemoStatus;
use crate::{
    common::{
        focus::{FocusArea, FocusMessage},
        messages::{DomainMessage, DomainUpdateResult},
        task::into_iced_task,
    },
    domains::{
        library::update_handlers::{
            handle_fetch_movie_reference_batch, handle_fetch_series_bundle,
            handle_scan_library,
        },
        ui::{
            tabs::{TabId, TabState},
            update_handlers::{
                emit_initial_all_tab_snapshots_combined, init_all_tab_view,
                virtual_carousel_updates::maybe_send_snapshot_for_key,
            },
            views::virtual_carousel::types::{CarouselConfig, CarouselKey},
        },
    },
    infra::api_types::Media,
    state::State,
};

use super::messages::LibraryMessage;
use crate::domains::auth::types::AuthenticationFlow;
use iced::Task;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use ferrex_core::player_prelude::{Library, LibraryId, MediaIDLike, MediaOps};
#[cfg(feature = "demo")]
use ferrex_model::library::LibraryType;
use ferrex_player_api::services::api::ApiService;
use ferrex_player_foundation::{
    domain::DomainTask, repository::RepositoryResult,
};
use ferrex_player_library::{
    LibraryDomainState,
    types::LibrariesBootstrapPayload,
    update::{
        LibraryUpdateContext, update_library as update_library_state_machine,
    },
    update_handlers::library_loaded::LibrariesLoadedContext,
};

impl LibrariesLoadedContext for State {
    fn library_state_mut(&mut self) -> &mut LibraryDomainState {
        &mut self.domains.library.state
    }

    fn install_libraries_bootstrap(
        &mut self,
        payload: LibrariesBootstrapPayload,
    ) -> RepositoryResult<()> {
        super::update_handlers::library_loaded::install_libraries_bootstrap_payload(
            self, payload,
        )
    }

    fn mark_loading(&mut self, loading: bool) {
        self.loading = loading;
    }

    fn session_user_id(&self) -> Option<uuid::Uuid> {
        match &self.domains.auth.state.auth_flow {
            AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
            _ => None,
        }
    }

    fn server_url(&self) -> &str {
        &self.server_url
    }
}

impl LibraryUpdateContext for State {
    type AppMessage = DomainMessage;

    fn library_message(message: LibraryMessage) -> Self::AppMessage {
        DomainMessage::Library(message)
    }

    fn is_authenticated(&self) -> bool {
        self.is_authenticated
    }

    fn api_service(&self) -> Arc<dyn ApiService> {
        Arc::clone(&self.api_service)
    }

    fn set_libraries_for_navigation(&mut self, libraries: &[Library]) {
        let libraries: Vec<_> = libraries
            .iter()
            .filter(|library| {
                self.content_access.as_ref().is_some_and(|snapshot| {
                    snapshot.is_current_at(chrono::Utc::now())
                        && snapshot.permitted_library_ids.contains(&library.id)
                })
            })
            .cloned()
            .collect();
        self.domains.library.state.libraries = libraries.clone();
        self.tab_manager.set_libraries(&libraries);
    }

    fn fetch_libraries_bootstrap_task(
        &self,
        api_service: Arc<dyn ApiService>,
        libraries: Vec<Library>,
    ) -> DomainTask<Self::AppMessage> {
        let media_repo_cache = self.disk_media_repo_cache.clone();
        DomainTask::perform(
            super::update_handlers::library_loaded::fetch_libraries_bootstrap(
                api_service,
                media_repo_cache,
                libraries,
            ),
            |result| {
                DomainMessage::Library(LibraryMessage::LibrariesLoaded(
                    result.map_err(|err| format!("{err:#}")),
                ))
            },
        )
    }
}

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn update_library(
    state: &mut State,
    message: LibraryMessage,
) -> DomainUpdateResult {
    match message {
        LibraryMessage::RefreshLibrary => {
            let task =
                super::update_handlers::refresh_library::handle_refresh_library(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        // Library management
        message @ (LibraryMessage::LibrariesLoaded(_)
        | LibraryMessage::LibrariesListLoaded(_)
        | LibraryMessage::LoadLibraries) => {
            let bootstrap_completed =
                matches!(&message, LibraryMessage::LibrariesLoaded(Ok(_)));
            let result = update_library_state_machine(state, message);
            let mut tasks = vec![into_iced_task(result.task)];
            if bootstrap_completed
                && matches!(
                    state.domains.library.state.load_state,
                    super::LibrariesLoadState::Succeeded { .. }
                )
                && crate::common::messages::ContentTaskAuthority::capture(state)
                    .is_some_and(|a| a.is_current(state))
            {
                if let crate::domains::ui::types::ViewState::CollectionDetail {collection_id}=state.domains.ui.state.view {
                    tasks.push(Task::done(DomainMessage::Ui(crate::domains::ui::collections::CollectionsMessage::EnsureMemberMedia(collection_id).into())));
                }
            }
            DomainUpdateResult::task(Task::batch(tasks))
        }

        LibraryMessage::CreateLibrary {
            library,
            start_scan,
        } => {
            let task = super::update_handlers::library_management::handle_create_library(
                state,
                library,
                start_scan,
                state.server_url.clone(),
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::LibraryCreated(result) => {
            let task =
                super::update_handlers::library_management::handle_library_created(state, result);
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::UpdateLibrary(library) => {
            let task = super::update_handlers::library_management::handle_update_library(
                state,
                library,
                state.server_url.clone(),
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::LibraryUpdated(result) => {
            let task =
                super::update_handlers::library_management::handle_library_updated(state, result);
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::DeleteLibrary(library_id) => {
            let task = super::update_handlers::library_management::handle_delete_library(
                state,
                library_id,
                state.server_url.clone(),
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::LibraryDeleted(result) => {
            let task =
                super::update_handlers::library_management::handle_library_deleted(state, result);
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::SelectLibrary(library_id) => {
            // This handler returns DomainUpdateResult directly
            super::update_handlers::select_library::handle_select_library(
                state, library_id,
            )
        }

        LibraryMessage::LibrarySelected(_library_id, _result) => {
            // Legacy handler removed - using reference-based API
            DomainUpdateResult::task(Task::none())
        }

        LibraryMessage::ScanLibrary(library_id) => {
            let task = handle_scan_library(state, library_id);
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::FetchMovieBatch {
            library_id,
            batch_id,
        } => {
            let task = handle_fetch_movie_reference_batch(
                state.api_service.clone(),
                library_id,
                batch_id,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::FetchSeriesBundle {
            library_id,
            series_id,
        } => {
            let task = handle_fetch_series_bundle(
                state.api_service.clone(),
                library_id,
                series_id,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::MovieBatchLoaded {
            library_id,
            batch_id,
            result,
        } => {
            let _ = state
                .domains
                .library
                .state
                .repo_accessor
                .invalidate_local_catalogue(library_id);
            let bytes = match result {
                Ok(bytes) => bytes,
                Err(err) => {
                    let _ = state
                        .domains
                        .library
                        .state
                        .repo_accessor
                        .catalogue_fetch_failed(
                        library_id,
                        ferrex_player_repository::CatalogueOverlay::MovieBatch(
                            batch_id,
                        ),
                        err.clone(),
                    );
                    log::warn!(
                        "[Library] Movie batch load failed: library {} batch {} err={}",
                        library_id,
                        batch_id,
                        err
                    );
                    return DomainUpdateResult::task(Task::none());
                }
            };

            log::info!(
                "[Library] Movie batch loaded: library {} batch {} bytes={}",
                library_id,
                batch_id,
                bytes.len()
            );

            let outcome = match state
                .domains
                .library
                .state
                .repo_accessor
                .install_movie_reference_batch(library_id, batch_id, bytes)
            {
                Ok(outcome) => outcome,
                Err(err) => {
                    log::error!(
                        "[Library] Failed to install movie batch: library {} batch {} err={}",
                        library_id,
                        batch_id,
                        err
                    );
                    return DomainUpdateResult::task(Task::none());
                }
            };

            for movie_id in outcome.movie_ids.iter() {
                state.domains.ui.state.movie_yoke_cache.remove(movie_id);
            }

            log::info!(
                "[Library] Installed movie batch: library {} batch {} movies={} pruned_runtime={}",
                library_id,
                batch_id,
                outcome.movies_indexed,
                outcome.movies_replaced_from_runtime_overlay
            );

            DomainUpdateResult::task(refresh_tabs_for_libraries(
                state,
                &HashSet::from([library_id]),
            ))
        }

        LibraryMessage::SeriesBundleLoaded {
            library_id,
            series_id,
            result,
        } => {
            let _ = state
                .domains
                .library
                .state
                .repo_accessor
                .invalidate_local_catalogue(library_id);
            let bytes = match result {
                Ok(bytes) => {
                    log::debug!(
                        "[Library] Series bundle loaded {} bytes",
                        bytes.len()
                    );
                    bytes
                }
                Err(err) => {
                    let _ = state.domains.library.state.repo_accessor.catalogue_fetch_failed(library_id,
                        ferrex_player_repository::CatalogueOverlay::SeriesBundle(series_id), err.clone());
                    log::warn!(
                        "[Library] Series bundle load failed: library {} series {} err={}",
                        library_id,
                        series_id,
                        err
                    );
                    return DomainUpdateResult::task(Task::none());
                }
            };

            log::info!(
                "[Library] Series bundle loaded: library {} series {} bytes={}",
                library_id,
                series_id,
                bytes.len()
            );

            let outcome = match state
                .domains
                .library
                .state
                .repo_accessor
                .install_series_bundle(library_id, series_id, bytes)
            {
                Ok(outcome) => outcome,
                Err(err) => {
                    log::error!(
                        "[Library] Failed to install series bundle: library {} series {} err={}",
                        library_id,
                        series_id,
                        err
                    );
                    return DomainUpdateResult::task(Task::none());
                }
            };
            state
                .domains
                .ui
                .state
                .series_yoke_cache
                .remove(&outcome.series_id);

            for season_id in outcome.season_ids.iter() {
                state.domains.ui.state.series_yoke_cache.remove(season_id);
            }
            for episode_id in outcome.episode_ids.iter() {
                state.domains.ui.state.series_yoke_cache.remove(episode_id);
            }

            if let Err(err) = state
                .domains
                .library
                .state
                .repo_accessor
                .mark_episode_len_dirty(&library_id)
            {
                log::warn!(
                    "[Library] Failed to mark episode length cache dirty: library {} err={}",
                    library_id,
                    err
                );
            }

            log::info!(
                "[Library] Installed series bundle: library {} series {} seasons={} episodes={} pruned_runtime={}",
                library_id,
                series_id,
                outcome.seasons_indexed,
                outcome.episodes_indexed,
                outcome.items_replaced_from_runtime_overlay,
            );

            DomainUpdateResult::task(refresh_tabs_for_libraries(
                state,
                &HashSet::from([library_id]),
            ))
        }

        LibraryMessage::PauseScan {
            library_id,
            scan_id,
        } => {
            let task = super::update_handlers::scan_updates::handle_pause_scan(
                state, library_id, scan_id,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ResumeScan {
            library_id,
            scan_id,
        } => {
            let task = super::update_handlers::scan_updates::handle_resume_scan(
                state, library_id, scan_id,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::CancelScan {
            library_id,
            scan_id,
        } => {
            let task = super::update_handlers::scan_updates::handle_cancel_scan(
                state, library_id, scan_id,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        #[cfg(feature = "demo")]
        LibraryMessage::FetchDemoStatus => {
            let task = super::update_handlers::handle_fetch_demo_status(state);
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        #[cfg(feature = "demo")]
        LibraryMessage::DemoStatusLoaded(result) => {
            state.domains.library.state.demo_controls.is_loading = false;
            match result {
                Ok(status) => apply_demo_status(state, status),
                Err(err) => {
                    state.domains.library.state.demo_controls.error = Some(err);
                }
            }
            DomainUpdateResult::task(Task::none())
        }

        #[cfg(feature = "demo")]
        LibraryMessage::ApplyDemoSizing(request) => {
            let task = super::update_handlers::handle_apply_demo_sizing(
                state, request,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        #[cfg(feature = "demo")]
        LibraryMessage::DemoSizingApplied(result) => {
            state.domains.library.state.demo_controls.is_updating = false;
            match result {
                Ok(status) => {
                    // Update UI/control state from returned status
                    apply_demo_status(state, status.clone());

                    // Demo sizing uses incremental server-side scanning; avoid
                    // triggering a full rescan from the client.
                    DomainUpdateResult::task(Task::none())
                }
                Err(err) => {
                    state.domains.library.state.demo_controls.error = Some(err);
                    DomainUpdateResult::task(Task::none())
                }
            }
        }

        LibraryMessage::FetchScanMetrics => {
            let task =
                super::update_handlers::scan_updates::handle_fetch_scan_metrics(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ScanMetricsLoaded(result) => {
            match result {
                Ok(metrics) => {
                    state.domains.library.state.scan_metrics = Some(metrics);
                }
                Err(err) => {
                    log::warn!("Failed to fetch scan metrics: {}", err);
                }
            }
            DomainUpdateResult::task(Task::none())
        }

        LibraryMessage::FetchScanConfig => {
            let task =
                super::update_handlers::scan_updates::handle_fetch_scan_config(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ScanConfigLoaded(result) => {
            match result {
                Ok(cfg) => {
                    state.domains.library.state.scan_config = Some(cfg);
                }
                Err(err) => {
                    log::warn!("Failed to fetch scan config: {}", err);
                }
            }
            DomainUpdateResult::task(Task::none())
        }

        LibraryMessage::ResetLibrary(library_id) => {
            let task =
                super::update_handlers::library_management::handle_reset_library(state, library_id);
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ResetLibraryDone(result) => {
            let reset_library_id =
                match state.domains.ui.state.library_maintenance_in_flight {
                    Some(
                        crate::domains::ui::LibraryMaintenanceAction::Reset(
                            library_id,
                        ),
                    ) => Some(library_id),
                    _ => None,
                };
            state.domains.ui.state.library_maintenance_in_flight = None;

            match result {
                Ok(reset) => {
                    debug_assert_eq!(reset_library_id, Some(reset.library_id));
                    state.domains.library.state.library_form_errors.clear();
                    state.domains.ui.state.error_message = None;
                    state.domains.library.state.library_form_success = Some(
                        if reset.scan.is_some() {
                            "Library reset successfully; a fresh scan has started"
                                .to_string()
                        } else {
                            "Library reset successfully; enable it to start a fresh scan"
                                .to_string()
                        },
                    );
                }
                Err(err) => {
                    let message = format!("Library reset failed: {}", err);
                    state.domains.ui.state.error_message =
                        Some(message.clone());
                    state.domains.library.state.library_form_success = None;
                    state.domains.library.state.library_form_errors.clear();
                    state
                        .domains
                        .library
                        .state
                        .library_form_errors
                        .push(message);
                }
            }

            // Reconcile library contents and scan state after success or an
            // error returned after the transactional reset boundary.
            let fetch = super::update_handlers::library_loaded::fetch_libraries(
                state.api_service.clone(),
                state.disk_media_repo_cache.clone(),
            );
            DomainUpdateResult::task(Task::batch([
                Task::perform(fetch, |res| {
                    LibraryMessage::LibrariesLoaded(
                        res.map_err(|e| format!("{:#}", e)),
                    )
                })
                .map(DomainMessage::Library),
                Task::done(DomainMessage::Library(
                    LibraryMessage::FetchActiveScans,
                )),
            ]))
        }

        // Library form management - using actual handlers
        LibraryMessage::ShowLibraryForm(library) => {
            let task = super::update_handlers::library_management::handle_show_library_form(
                state, library,
            );
            let focus_task =
                if state.domains.library.state.library_form_data.is_some() {
                    Task::done(DomainMessage::Focus(FocusMessage::Activate(
                        FocusArea::LibraryForm,
                    )))
                } else {
                    Task::none()
                };

            DomainUpdateResult::task(Task::batch(vec![
                task.map(DomainMessage::Library),
                focus_task,
            ]))
        }

        LibraryMessage::HideLibraryForm => {
            let task = super::update_handlers::library_management::handle_hide_library_form(state);
            let clear_task =
                Task::done(DomainMessage::Focus(FocusMessage::Clear));
            DomainUpdateResult::task(Task::batch(vec![
                task.map(DomainMessage::Library),
                clear_task,
            ]))
        }

        LibraryMessage::UpdateLibraryFormName(name) => {
            let task = super::update_handlers::library_management::handle_update_libarary_form_name(
                state, name,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::UpdateLibraryFormType(library_type) => {
            let task = super::update_handlers::library_management::handle_update_library_form_type(
                state,
                library_type,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::UpdateLibraryFormPaths(paths) => {
            let task = super::update_handlers::library_management::handle_update_library_form_paths(
                state, paths,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::UpdateLibraryFormScanInterval(interval) => {
            let task = super::update_handlers::library_management::handle_update_library_form_scan_interval(
                state, interval,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ToggleLibraryFormEnabled => {
            let task =
                super::update_handlers::library_management::handle_toggle_library_form_enabled(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ToggleLibraryFormAutoScan => {
            let task = super::update_handlers::library_management::handle_toggle_library_form_auto_scan(
                state,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ToggleLibraryFormWatchForChanges => {
            let task = super::update_handlers::library_management::handle_toggle_library_form_watch_for_changes(
                state,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ToggleLibraryFormStartScan => {
            let task =
                super::update_handlers::library_management::handle_toggle_library_form_start_scan(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::SubmitLibraryForm => {
            let task =
                super::update_handlers::library_management::handle_submit_library_form(state);
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::MediaRootBrowser(inner) => {
            let task = super::update_handlers::media_root_browser::update(
                state, inner,
            );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        // Scanning - duplicate handler removed
        // Already handled above
        LibraryMessage::ScanStarted {
            library_id,
            response,
        } => {
            log::info!(
                "Scan start accepted: library={}, scan={}, correlation={}, mode={}, status={}, disposition={:?}",
                library_id,
                response.scan_id,
                response.correlation_id,
                response.mode.as_str(),
                response.status.as_str(),
                response.disposition
            );

            state
                .domains
                .library
                .state
                .apply_scan_start_response(library_id, &response);

            let task =
                super::update_handlers::scan_updates::handle_fetch_active_scans(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::FetchActiveScans => {
            let task =
                super::update_handlers::scan_updates::handle_fetch_active_scans(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ScanMonitorCompleted {
            request_id,
            outcome,
        } => {
            super::update_handlers::scan_monitor::complete(
                state, request_id, outcome,
            );
            DomainUpdateResult::task(Task::none())
        }

        LibraryMessage::ActiveScansUpdated(snapshots) => {
            super::update_handlers::scan_updates::apply_active_scan_snapshot(
                state, snapshots,
            );
            DomainUpdateResult::task(Task::none())
        }

        LibraryMessage::ScanProgressFrame(frame) => {
            let status = frame.status.clone();
            super::update_handlers::scan_updates::apply_scan_progress_frame(
                state,
                frame.clone(),
            );

            match status.as_str() {
                "completed" => {
                    if !super::update_handlers::scan_updates::progress_frame_has_recovery_affordance(
                        &frame,
                    ) {
                        super::update_handlers::scan_updates::remove_scan(
                            state,
                            frame.scan_id,
                        );
                    }
                    let refresh_task =
                        super::update_handlers::refresh_library::handle_refresh_library(state);
                    DomainUpdateResult::task(
                        refresh_task.map(DomainMessage::Library),
                    )
                }
                "failed"
                | "failed_needs_attention"
                | "needs_attention"
                | "skipped" => {
                    if !super::update_handlers::scan_updates::progress_frame_has_recovery_affordance(
                        &frame,
                    ) {
                        super::update_handlers::scan_updates::remove_scan(
                            state,
                            frame.scan_id,
                        );
                    }
                    DomainUpdateResult::task(Task::none())
                }
                "canceled" | "cancelled" => {
                    super::update_handlers::scan_updates::remove_scan(
                        state,
                        frame.scan_id,
                    );
                    DomainUpdateResult::task(Task::none())
                }
                _ => DomainUpdateResult::task(Task::none()),
            }
        }

        LibraryMessage::ScanCommandFailed { library_id, error } => {
            if let Some(id) = library_id {
                state.domains.library.state.finish_scan_start(
                    id,
                    ferrex_core::player_prelude::ScanRunMode::Manual,
                );
                log::error!("Scan command failed for {}: {}", id, error);
            } else {
                log::error!("Scan command failed: {}", error);
            }
            state.domains.ui.state.error_message = Some(error);
            DomainUpdateResult::task(Task::none())
        }

        // Media references - inline handlers from update.rs
        LibraryMessage::LibraryMediasLoaded(result) => match result {
            Ok(response) => {
                log::info!("Loaded {} media references", response.media.len());

                /*
                // Check if any media needs metadata fetching
                let library_id = response.library.id;
                let needs_metadata: Vec<_> = response
                    .media
                    .iter()
                    .filter(|m| {
                        // Check if media needs metadata - typically if it lacks details or has no TMDB ID
                        match m {
                            crate::infra::api_types::Media::Movie(movie) => {
                                movie.tmdb_id == 0
                                    || matches!(
                                        movie.details,
                                        MediaDetailsOption::Endpoint(_)
                                    )
                            }
                            crate::infra::api_types::Media::Series(series) => {
                                series.tmdb_id == 0
                                    || matches!(
                                        series.details,
                                        MediaDetailsOption::Endpoint(_)
                                    )
                            }
                            _ => false,
                        }
                    })
                    .cloned()
                    .collect(); */

                // Process the media references (populates MediaStore)
                //let tasks = state.process_media_references(response);

                // Refresh the All tab after MediaStore is populated
                // This ensures content is visible on startup with poster placeholders
                state.tab_manager.refresh_active_tab();
                //state.all_view_model.refresh_from_store();
                log::info!(
                    "Refreshed All tab after loading media references - UI should display immediately"
                );

                /*
                // If items need metadata, emit batch metadata fetch event
                // This will fetch metadata in the background without blocking UI
                if !needs_metadata.is_empty() {
                    log::info!(
                        "Requesting batch metadata fetch for {} items (non-blocking)",
                        needs_metadata.len()
                    );
                    let library_data = vec![(library_id, needs_metadata)];
                    DomainUpdateResult::with_events(
                        Task::batch(tasks).map(DomainMessage::Library),
                        vec![CrossDomainEvent::RequestBatchMetadataFetch(library_data)],
                    )
                } else {
                    DomainUpdateResult::task(Task::batch(tasks).map(DomainMessage::Library))
                } */
                //DomainUpdateResult::task(Task::batch(tasks).map(DomainMessage::Library))
                DomainUpdateResult::task(Task::none())
            }
            Err(e) => {
                log::error!("Failed to load media references: {}", e);
                state.domains.ui.state.error_message =
                    Some(format!("Failed to load media: {}", e));
                state.loading = false;
                DomainUpdateResult::task(Task::none())
            }
        },

        LibraryMessage::RefreshCurrentLibrary => {
            let task =
                super::update_handlers::refresh_library::handle_refresh_library(
                    state,
                );
            DomainUpdateResult::task(task.map(DomainMessage::Library))
        }

        LibraryMessage::ScanCurrentLibrary => {
            // Scan the currently selected library if one is selected
            if let Some(library_id) = state.domains.ui.state.scope.lib_id() {
                log::info!("Scanning library: {}", library_id);
                let task =
                    super::update_handlers::scan_updates::handle_scan_library(
                        state, library_id,
                    );
                DomainUpdateResult::task(task.map(DomainMessage::Library))
            } else {
                log::warn!("No library currently selected to scan");
                DomainUpdateResult::task(Task::none())
            }
        }

        // Media events from server
        LibraryMessage::MediaDiscovered(references) => {
            crate::domains::ui::library_ui::all_libraries::invalidate(state);
            use super::update_handlers::media_events::{
                apply_media_discovered, build_children_changed_events,
            };

            let outcome = apply_media_discovered(state, references);

            // Inline additions only for Movies/Series in the active grid
            let inline_updated = apply_discovered_media_to_tabs(
                state,
                &outcome.inline_additions,
            );

            let filters = mark_tabs_after_media_changes(
                state,
                &outcome.touched_libraries,
                &inline_updated,
            );

            // Build targeted UI events for series/season children
            let ui_events = build_children_changed_events(
                &outcome.affected_series,
                &outcome.affected_seasons,
            );

            DomainUpdateResult::with_events(filters, ui_events)
        }

        LibraryMessage::MediaUpdated(media) => {
            crate::domains::ui::library_ui::all_libraries::invalidate(state);
            use super::update_handlers::media_events::{
                apply_media_updated, build_children_changed_events,
            };

            // Apply update to repo and collect affected parents
            let outcome = apply_media_updated(state, media);

            let filters =
                refresh_tabs_for_libraries(state, &outcome.touched_libraries);

            // Build targeted UI events for series/season children
            let ui_events = build_children_changed_events(
                &outcome.affected_series,
                &outcome.affected_seasons,
            );

            DomainUpdateResult::with_events(filters, ui_events)
        }

        LibraryMessage::MediaDeleted(id) => {
            crate::domains::ui::library_ui::all_libraries::invalidate(state);
            let mut touched_libraries: HashSet<LibraryId> = HashSet::new();

            let library_for_refresh =
                match state.domains.library.state.repo_accessor.get(&id) {
                    Ok(media) => media_library_id(&media),
                    Err(err) => {
                        log::warn!(
                            "Failed to resolve media {} before deletion: {}",
                            id,
                            err
                        );
                        None
                    }
                };

            match state.domains.library.state.repo_accessor.delete(&id) {
                Ok(()) => {
                    if let Some(lib_id) = library_for_refresh {
                        touched_libraries.insert(lib_id);
                    }
                }
                Err(err) => {
                    log::error!("Failed to delete media {}: {}", id, err);
                }
            }

            DomainUpdateResult::task(refresh_tabs_for_libraries(
                state,
                &touched_libraries,
            ))
        }

        // No-op
        LibraryMessage::NoOp => DomainUpdateResult::task(Task::none()),
    }
}

fn media_library_id(media: &Media) -> Option<LibraryId> {
    match media {
        Media::Movie(movie) => Some(movie.library_id),
        Media::Series(series) => Some(series.library_id),
        Media::Season(season) => Some(season.library_id),
        Media::Episode(episode) => Some(episode.library_id),
    }
}

// fn image_request_for_media(media: &Media) -> Option<ImageRequest> {
//     match media {
//         Media::Movie(movie) => Some(
//             ImageRequest::new(
//                 movie.id.to_uuid(),
//                 ImageSize::poster(),
//                 MediaType::Movie,
//             )
//             .with_priority(Priority::Visible)
//             .with_index(0),
//         ),
//         Media::Series(series) => Some(
//             ImageRequest::new(
//                 series.id.to_uuid(),
//                 ImageSize::poster(),
//                 MediaType::Series,
//             )
//             .with_priority(Priority::Visible)
//             .with_index(0),
//         ),
//         Media::Season(season) => Some(
//             ImageRequest::new(
//                 season.id.to_uuid(),
//                 ImageSize::poster(),
//                 MediaType::Season,
//             )
//             .with_priority(Priority::Visible)
//             .with_index(0),
//         ),
//         Media::Episode(episode) => Some(
//             ImageRequest::new(
//                 *episode.id.as_uuid(),
//                 ImageSize::thumbnail(),
//                 MediaType::Episode,
//             )
//             .with_priority(Priority::Visible)
//             .with_index(0),
//         ),
//     }
// }

fn refresh_tabs_for_libraries(
    state: &mut State,
    libraries: &HashSet<LibraryId>,
) -> Task<DomainMessage> {
    if libraries.is_empty() {
        return Task::none();
    }

    let active_tab = state.tab_manager.active_tab_id();

    for library_id in libraries {
        let _ = state
            .domains
            .library
            .state
            .repo_accessor
            .invalidate_local_catalogue(*library_id);
        let tab_id = TabId::Library(*library_id);

        // Ensure the tab exists so downstream All-tab carousel helpers can read
        // its cached IDs.
        let tab = state.tab_manager.get_or_create_tab(tab_id);
        if let TabState::Library(tab_state) = tab {
            tab_state.mark_needs_refresh();
            tab_state.refresh_from_repo();
        }
    }

    // Refreshing the "Home" (All) view is not driven by TabManager::refresh_active_tab.
    // Instead, the All view's carousels are wired through UI-level helpers that
    // re-sync per-library carousels from each library tab's cached IDs and emit
    // demand snapshots for poster loading.
    if active_tab == TabId::Home {
        init_all_tab_view(state);
        emit_initial_all_tab_snapshots_combined(state);
    } else if libraries.iter().any(|id| TabId::Library(*id) == active_tab) {
        state.tab_manager.refresh_active_tab();
    }

    Task::batch(
        libraries
            .iter()
            .map(|id| {
                crate::domains::ui::library_ui::query_state::reapply(state, *id)
            })
            .collect::<Vec<_>>(),
    )
}

#[cfg(feature = "demo")]
fn apply_demo_status(state: &mut State, status: DemoStatus) {
    let ctrl = &mut state.domains.library.state.demo_controls;
    let was_updating = ctrl.is_updating;
    ctrl.is_loading = false;
    ctrl.is_updating = false;
    ctrl.error = None;

    ctrl.demo_library_ids = status
        .libraries
        .iter()
        .map(|library| library.library_id)
        .collect();

    ctrl.demo_root = Some(status.root.clone());
    ctrl.demo_username = Some(status.username.clone());

    ctrl.movies_current = status
        .libraries
        .iter()
        .find(|library| matches!(library.library_type, LibraryType::Movies))
        .map(|library| library.primary_item_count);

    ctrl.series_current = status
        .libraries
        .iter()
        .find(|library| matches!(library.library_type, LibraryType::Series))
        .map(|library| library.primary_item_count);

    if was_updating || ctrl.movies_input.trim().is_empty() {
        ctrl.movies_input = ctrl
            .movies_current
            .map(|value| value.to_string())
            .unwrap_or_default();
    }

    if was_updating || ctrl.series_input.trim().is_empty() {
        ctrl.series_input = ctrl
            .series_current
            .map(|value| value.to_string())
            .unwrap_or_default();
    }
}

fn apply_discovered_media_to_tabs(
    state: &mut State,
    additions: &HashMap<LibraryId, Vec<Media>>,
) -> HashSet<LibraryId> {
    if additions.is_empty() {
        return HashSet::new();
    }

    let active_tab = state.tab_manager.active_tab_id();
    let mut inline_updated: HashSet<LibraryId> = HashSet::new();

    for (library_id, media_items) in additions {
        let tab_id = TabId::Library(*library_id);
        let home_is_active = active_tab == TabId::Home;
        if tab_id != active_tab && !home_is_active {
            continue;
        }

        if let TabState::Library(tab_state) =
            state.tab_manager.get_or_create_tab(tab_id)
        {
            // Filtered membership must be decided by the submitted server spec,
            // not by an unconditional inline insertion from a scan event.
            if tab_state.query.submitted.is_some() {
                continue;
            }
            let mut inserted_any = false;
            let mut represented_on_home = false;
            for media in media_items {
                if tab_state.insert_media_reference(media) {
                    inserted_any = true;
                }
                represented_on_home |= home_is_active
                    && tab_state
                        .contains_cached_media_id(&media.media_id().to_uuid());
            }
            if inserted_any || represented_on_home {
                inline_updated.insert(*library_id);
            }
        }
    }

    inline_updated
}

fn mark_tabs_after_media_changes(
    state: &mut State,
    libraries: &HashSet<LibraryId>,
    inline_updated: &HashSet<LibraryId>,
) -> Task<DomainMessage> {
    if libraries.is_empty() {
        return Task::none();
    }

    let active_tab = state.tab_manager.active_tab_id();
    let mut active_needs_refresh = false;

    for library_id in libraries {
        let _ = state
            .domains
            .library
            .state
            .repo_accessor
            .invalidate_local_catalogue(*library_id);
        let tab_id = TabId::Library(*library_id);
        let skip_active_refresh = inline_updated.contains(library_id)
            && (active_tab == tab_id || active_tab == TabId::Home);

        if skip_active_refresh {
            continue;
        }

        state.tab_manager.mark_tab_needs_refresh(tab_id);
        if active_tab == tab_id {
            active_needs_refresh = true;
        }
    }

    if active_needs_refresh {
        state.tab_manager.refresh_active_tab();
    }

    if active_tab == TabId::Home && !inline_updated.is_empty() {
        sync_home_library_carousels(state, inline_updated);
    }

    Task::batch(
        libraries
            .iter()
            .map(|id| {
                crate::domains::ui::library_ui::query_state::reapply(state, *id)
            })
            .collect::<Vec<_>>(),
    )
}

/// Keep the active Home view's per-library rails in sync with inline scan
/// additions without rebuilding every curated list for every discovered item.
/// Poster demand is limited by the carousel snapshot debounce, while the item
/// count itself changes immediately so each addition is visible to the view.
fn sync_home_library_carousels(
    state: &mut State,
    libraries: &HashSet<LibraryId>,
) {
    for library_id in libraries {
        let Some(TabState::Library(tab_state)) =
            state.tab_manager.get_tab(TabId::Library(*library_id))
        else {
            continue;
        };

        let key = match tab_state.library_type {
            crate::infra::api_types::LibraryType::Movies => {
                CarouselKey::LibraryMovies(library_id.to_uuid())
            }
            crate::infra::api_types::LibraryType::Series => {
                CarouselKey::LibrarySeries(library_id.to_uuid())
            }
        };
        let total = tab_state.cached_index_ids.len();

        if let Some(carousel) =
            state.domains.ui.state.carousel_registry.get_mut(&key)
        {
            if carousel.total_items != total {
                carousel.set_total_items(total);
            }
        } else {
            let width = state.window_size.width.max(1.0);
            let scale = state.domains.ui.state.scaled_layout.scale;
            state.domains.ui.state.carousel_registry.ensure_default(
                key.clone(),
                total,
                width,
                CarouselConfig::poster_defaults(),
                scale,
            );
        }
        maybe_send_snapshot_for_key(state, &key, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::player_prelude::{
        MediaID, MovieBatchId, MovieID, MovieReference,
        MovieReferenceBatchResponse, ScanCommandAcceptedResponse,
        ScanLifecycleStatus, ScanRunMode, ScanStartDisposition,
    };
    use ferrex_model::{
        EnhancedMovieDetails, MediaFile, details::ExternalIds,
        image::metadata::MediaImages, titles::MovieTitle, urls::MovieURL,
    };
    use uuid::Uuid;

    fn movie_details(id: u64, title: &str) -> EnhancedMovieDetails {
        EnhancedMovieDetails {
            original_language: None,
            metadata_coverage: Vec::new(),
            id,
            title: title.to_string(),
            original_title: None,
            overview: None,
            release_date: None,
            runtime: None,
            vote_average: None,
            vote_count: None,
            popularity: None,
            content_rating: None,
            content_ratings: Vec::new(),
            release_dates: Vec::new(),
            genres: Vec::new(),
            spoken_languages: Vec::new(),
            production_companies: Vec::new(),
            production_countries: Vec::new(),
            homepage: None,
            status: None,
            tagline: None,
            budget: None,
            revenue: None,
            poster_path: None,
            backdrop_path: None,
            logo_path: None,
            primary_poster_iid: None,
            primary_backdrop_iid: None,
            images: MediaImages::default(),
            cast: Vec::new(),
            crew: Vec::new(),
            videos: Vec::new(),
            keywords: Vec::new(),
            external_ids: ExternalIds::default(),
            alternative_titles: Vec::new(),
            translations: Vec::new(),
            collection: None,
            recommendations: Vec::new(),
            similar: Vec::new(),
        }
    }

    fn movie_reference(
        library_id: LibraryId,
        batch_id: MovieBatchId,
        index: u64,
    ) -> MovieReference {
        let movie_id = MovieID(Uuid::from_u128(10_000 + u128::from(index)));
        let title = format!("Movie {index:03}");
        MovieReference {
            id: movie_id,
            library_id,
            batch_id: Some(batch_id),
            tmdb_id: index,
            title: MovieTitle::from(title.clone()),
            details: movie_details(index, &title),
            endpoint: MovieURL::from(format!("/media/{index}")),
            file: MediaFile {
                id: Uuid::from_u128(20_000 + u128::from(index)),
                media_id: MediaID::Movie(movie_id),
                path: std::path::PathBuf::from(format!(
                    "/tmp/movie-{index}.mkv"
                )),
                filename: format!("movie-{index}.mkv"),
                size: index + 1,
                discovered_at: ferrex_model::chrono::Utc::now(),
                created_at: ferrex_model::chrono::Utc::now(),
                media_file_metadata: None,
                library_id,
            },
            theme_color: None,
        }
    }

    fn library_item_count(state: &State, library_id: LibraryId) -> usize {
        match state
            .tab_manager
            .get_tab(TabId::Library(library_id))
            .expect("library tab exists")
        {
            TabState::Library(tab) => tab.grid_state.total_items,
            TabState::Home(_) | TabState::Collections(_) => {
                panic!("expected library tab")
            }
        }
    }

    fn home_movie_item_count(state: &State, library_id: LibraryId) -> usize {
        state
            .domains
            .ui
            .state
            .carousel_registry
            .get(&CarouselKey::LibraryMovies(library_id.to_uuid()))
            .expect("Home movie carousel exists")
            .total_items
    }

    fn home_recent_movie_count(state: &State) -> usize {
        match state
            .tab_manager
            .get_tab(TabId::Home)
            .expect("Home tab exists")
        {
            TabState::Home(tab) => tab.recent_movies.len(),
            TabState::Library(_) | TabState::Collections(_) => {
                panic!("expected Home tab")
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn catalogue_grant_timestamps_survive_bootstrap_and_root_renewal() {
        use crate::common::messages::CrossDomainEvent;
        use crate::domains::library::{
            types::{LibrariesBootstrapPayload, MovieBatchInstallCart},
            update_handlers::library_loaded::install_libraries_bootstrap_payload,
        };
        use ferrex_core::{
            domain::content_access::ContentAccessSnapshot,
            player_prelude::MovieReferenceBatchResponse,
        };
        use ferrex_model::LibraryLikeMut;
        use ferrex_player_api::testing::TestApiService;
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let library = Library::new(
            "A".into(),
            ferrex_model::LibraryType::Movies,
            vec!["/tmp".into()],
        );
        let now = chrono::Utc::now();
        let original = ContentAccessSnapshot {
            account_id: user.id,
            server_id: Uuid::now_v7(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![library.id],
            verified_at: now - chrono::Duration::minutes(5),
            expires_at: now + chrono::Duration::minutes(55),
        };
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api;
        state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        state.content_access = Some(original.clone());
        let mut bootstrap_grant = original.clone();
        bootstrap_grant.verified_at += chrono::Duration::minutes(1);
        bootstrap_grant.expires_at += chrono::Duration::minutes(1);
        let install = |state: &mut State, grant: &ContentAccessSnapshot| {
            let batch_id = MovieBatchId::new(1).unwrap();
            let cart = rkyv::to_bytes::<rkyv::rancor::Error>(
                &MovieReferenceBatchResponse {
                    library_id: library.id,
                    batch_id,
                    movies: vec![movie_reference(library.id, batch_id, 1)],
                },
            )
            .unwrap();
            install_libraries_bootstrap_payload(
                state,
                LibrariesBootstrapPayload {
                    catalogue_load_boundary: Some(
                        ferrex_player_repository::catalogue_load_boundary(),
                    ),
                    catalogue_receipts: Default::default(),
                    content_access: Some(grant.clone()),
                    libraries: vec![library.clone()],
                    movie_batches: vec![MovieBatchInstallCart {
                        library_id: library.id,
                        batch_id,
                        version: 1,
                        cart,
                    }],
                    series_bundles: vec![],
                },
            )
            .unwrap();
        };
        install(&mut state, &bootstrap_grant);
        let initial = state
            .domains
            .library
            .state
            .repo_accessor
            .local_catalogue_snapshot(
                state.content_access.as_ref().unwrap(),
                None,
            )
            .unwrap();
        assert_eq!(
            initial.records.len(),
            1,
            "new bootstrap times must work with the equivalent retained State grant"
        );
        assert_eq!(
            initial.receipts[&library.id].authority.as_ref(),
            Some(&bootstrap_grant)
        );
        let mut renewed = original.clone();
        renewed.verified_at = now;
        renewed.expires_at = now + chrono::Duration::hours(1);
        let _ = crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
                account_id: renewed.account_id,
                server_url: "http://127.0.0.1:9".into(),
                snapshot: Some(renewed.clone()),
                unreachable: false,
            }),
        );
        assert_eq!(state.content_access.as_ref(), Some(&renewed));
        let after = state
            .domains
            .library
            .state
            .repo_accessor
            .local_catalogue_snapshot(
                state.content_access.as_ref().unwrap(),
                Some(initial.generation),
            )
            .unwrap();
        assert_eq!(after.records.len(), 1);
        assert_eq!(
            after.receipts[&library.id].authority.as_ref(),
            Some(&bootstrap_grant),
            "renewal must not rewrite historical receipt timestamps"
        );
        let mut revised = renewed.clone();
        revised.policy_revision += 1;
        let _ = crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
                account_id: revised.account_id,
                server_url: "http://127.0.0.1:9".into(),
                snapshot: Some(revised.clone()),
                unreachable: false,
            }),
        );
        assert!(!state.domains.library.state.repo_accessor.is_initialized());
        install(&mut state, &revised);
        assert_eq!(
            state
                .domains
                .library
                .state
                .repo_accessor
                .local_catalogue_snapshot(&revised, None)
                .unwrap()
                .records
                .len(),
            1
        );
        let _ = crate::update::update(
            &mut state,
            DomainMessage::Event(CrossDomainEvent::ContentAccessChecked {
                account_id: revised.account_id,
                server_url: "http://127.0.0.1:9".into(),
                snapshot: None,
                unreachable: false,
            }),
        );
        assert!(state.content_access.is_none());
        assert!(!state.domains.library.state.repo_accessor.is_initialized());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn catalogue_live_batch_failure_invalidates_only_affected_library() {
        use ferrex_model::LibraryLikeMut;
        use ferrex_player_repository::{
            CatalogueOrigin, CatalogueReceipt, LocalCatalogueStatus, MediaRepo,
        };
        let libraries = vec![
            Library::new(
                "A".into(),
                ferrex_model::LibraryType::Movies,
                vec!["/tmp".into()],
            ),
            Library::new(
                "B".into(),
                ferrex_model::LibraryType::Movies,
                vec!["/tmp".into()],
            ),
        ];
        let now = chrono::Utc::now();
        let authority =
            ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id: Uuid::now_v7(),
                server_id: Uuid::now_v7(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: libraries.iter().map(|l| l.id).collect(),
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            };
        let mut repo = MediaRepo::new(
            rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
        )
        .unwrap();
        repo.set_catalogue_receipts(
            libraries
                .iter()
                .map(|l| {
                    (
                        l.id,
                        CatalogueReceipt {
                            authority: Some(authority.clone()),
                            origin: CatalogueOrigin::Online,
                            ..Default::default()
                        },
                    )
                })
                .collect(),
        );
        let mut state = State::new("http://127.0.0.1:9".into());
        *state.media_repo.write() = Some(repo);
        state.tab_manager.set_libraries(&libraries);
        state
            .tab_manager
            .set_active_tab(TabId::Library(libraries[1].id));
        let old = state
            .domains
            .library
            .state
            .repo_accessor
            .local_catalogue_snapshot(&authority, None)
            .unwrap();
        let _ = update_library(
            &mut state,
            LibraryMessage::MovieBatchLoaded {
                library_id: libraries[0].id,
                batch_id: MovieBatchId::new(1).unwrap(),
                result: Err("unavailable".into()),
            },
        );
        let current = state
            .domains
            .library
            .state
            .repo_accessor
            .local_catalogue_snapshot(&authority, None)
            .unwrap();
        assert!(current.generation > old.generation);
        assert_eq!(
            current.receipts[&libraries[0].id].status(),
            LocalCatalogueStatus::Partial
        );
        assert_eq!(
            current.receipts[&libraries[0].id].failures[0].reason,
            "unavailable"
        );
        assert_eq!(
            current.receipts[&libraries[1].id].status(),
            LocalCatalogueStatus::UnknownExhaustiveness
        );
        assert_eq!(
            state.tab_manager.active_tab_id(),
            TabId::Library(libraries[1].id)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn double_click_scan_started_reuses_one_active_scan_entry() {
        let mut state = State::new("http://localhost:3000".to_string());
        let library_id = LibraryId(uuid::Uuid::now_v7());
        let scan_id = uuid::Uuid::now_v7();
        let correlation_id = uuid::Uuid::now_v7();
        let response = ScanCommandAcceptedResponse {
            scan_id,
            correlation_id,
            status: ScanLifecycleStatus::Pending,
            mode: ScanRunMode::Manual,
            idempotency_key: format!("scan-{scan_id}"),
            run_key: ScanRunMode::Manual.run_key(library_id),
            disposition: ScanStartDisposition::Created,
        };

        for _ in 0..2 {
            let _ = update_library(
                &mut state,
                LibraryMessage::ScanStarted {
                    library_id,
                    response: response.clone(),
                },
            );
        }

        assert_eq!(state.domains.library.state.active_scans.len(), 1);
        let snapshot = state
            .domains
            .library
            .state
            .active_scans
            .get(&scan_id)
            .expect("scan remains tracked once");
        assert_eq!(snapshot.library_id, library_id);
        assert_eq!(snapshot.correlation_id, correlation_id);
        assert_eq!(snapshot.mode, ScanRunMode::Manual);
        assert_eq!(snapshot.run_key, ScanRunMode::Manual.run_key(library_id));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn home_movie_additions_stream_then_batch_replacement_deduplicates() {
        use crate::infra::{
            api_types::LibraryType, repository::media_repo::MediaRepo,
        };

        let mut state = State::new("http://localhost:3000".to_string());
        *state.media_repo.write() = Some(MediaRepo::new_empty());

        let library_id = LibraryId(Uuid::from_u128(1));
        let batch_id = MovieBatchId::new(1).expect("valid batch id");
        state
            .tab_manager
            .register_library(library_id, LibraryType::Movies);
        init_all_tab_view(&mut state);
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Home);
        assert_eq!(home_movie_item_count(&state, library_id), 0);

        let movies: Vec<_> = (0..100)
            .map(|index| movie_reference(library_id, batch_id, index))
            .collect();

        for (index, movie) in movies.iter().cloned().enumerate() {
            let _ = update_library(
                &mut state,
                LibraryMessage::MediaDiscovered(vec![Media::Movie(Box::new(
                    movie,
                ))]),
            );
            assert_eq!(
                home_movie_item_count(&state, library_id),
                index + 1,
                "Home must expose each MovieAdded event before batch finalization"
            );
            assert_eq!(
                home_recent_movie_count(&state),
                0,
                "per-item additions must not rebuild every curated Home rail"
            );
        }

        let batch = MovieReferenceBatchResponse {
            library_id,
            batch_id,
            movies: movies.clone(),
        };
        let batch_bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&batch)
            .expect("serialize movie batch");
        let _ = update_library(
            &mut state,
            LibraryMessage::MovieBatchLoaded {
                library_id,
                batch_id,
                result: Ok(batch_bytes),
            },
        );

        assert_eq!(home_movie_item_count(&state, library_id), 100);
        assert_eq!(library_item_count(&state, library_id), 100);
        assert!(
            state
                .domains
                .library
                .state
                .repo_accessor
                .is_movie_backed_by_batch(&movies[0].id)
                .expect("batch lookup succeeds")
        );

        let _ = update_library(
            &mut state,
            LibraryMessage::MediaDiscovered(vec![Media::Movie(Box::new(
                movies[0].clone(),
            ))]),
        );
        assert_eq!(
            home_movie_item_count(&state, library_id),
            100,
            "a late duplicate MovieAdded must not duplicate a batch-backed Home item"
        );
    }

    #[tokio::test]
    async fn filtered_scan_and_batch_refresh_reapply_exact_spec_without_foreground_drift()
     {
        use crate::{
            domains::ui::library_ui::{
                LibraryUiMessage as L, query_state, update_library_ui,
            },
            infra::{
                api_types::LibraryType, repository::media_repo::MediaRepo,
            },
        };
        use ferrex_player_api::{
            services::api::ApiService, testing::TestApiService,
        };
        use futures::StreamExt;
        let api =
            std::sync::Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut state = State::new("http://127.0.0.1:9".into());
        let account_id = user.id;
        state.api_service = api.clone();
        state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            ferrex_player_auth::AuthenticationFlow::Authenticated {
                user,
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        let a = LibraryId::new();
        let b = LibraryId::new();
        let now = chrono::Utc::now();
        state.content_access =
            Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id,
                server_id: Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![a, b],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            });
        *state.media_repo.write() = Some(MediaRepo::new_empty());
        state.tab_manager.register_library(a, LibraryType::Movies);
        state.tab_manager.register_library(b, LibraryType::Series);
        state.tab_manager.set_active_tab(TabId::Library(a));
        let _ = update_library_ui(
            &mut state,
            L::SetFilterDecade(ferrex_core::player_prelude::UiDecade::Y1980s),
        );
        let _ = update_library_ui(&mut state, L::ApplyFilters);
        let _ = update_library_ui(
            &mut state,
            L::SetFilterDecade(ferrex_core::player_prelude::UiDecade::Y1990s),
        );
        state.tab_manager.set_active_tab(TabId::Library(b));
        query_state::project(&mut state);
        state.domains.search.state.query = "unrelated text".into();
        let batch_id = MovieBatchId::new(1).unwrap();
        let movie = movie_reference(a, batch_id, 1);
        let scan = update_library(
            &mut state,
            LibraryMessage::MediaDiscovered(vec![
                Media::Movie(Box::new(movie.clone())),
                Media::Movie(Box::new(movie.clone())),
            ]),
        );
        let batch = MovieReferenceBatchResponse {
            library_id: a,
            batch_id,
            movies: vec![movie],
        };
        let loaded = update_library(
            &mut state,
            LibraryMessage::MovieBatchLoaded {
                library_id: a,
                batch_id,
                result: Ok(
                    rkyv::to_bytes::<rkyv::rancor::Error>(&batch).unwrap()
                ),
            },
        );
        for task in [loaded.task, scan.task] {
            let mut stream = iced_runtime::task::into_stream(task).unwrap();
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(
                    DomainMessage::ContentScoped { authority, message },
                ) = action
                {
                    assert!(authority.is_current(&state));
                    if let DomainMessage::Ui(
                        crate::domains::ui::messages::UiMessage::Library(
                            message,
                        ),
                    ) = *message
                    {
                        let _ = update_library_ui(&mut state, message);
                    }
                }
            }
        }
        let requests = api.filtered_indices_requests();
        assert_eq!(
            requests.len(),
            2,
            "one request per touched library per repository event"
        );
        assert!(requests.iter().all(|(id, spec)| *id == a.to_uuid()
            && spec.search.is_none()
            && spec.year_range
                == Some(ferrex_core::api::types::ScalarRange::new(
                    1980, 1989
                ))));
        assert_eq!(state.tab_manager.active_tab_id(), TabId::Library(b));
        assert!(state.domains.ui.state.selected_decade.is_none());
        assert!(state.domains.ui.state.error_message.is_none());
        let Some(TabState::Library(tab)) =
            state.tab_manager.get_tab(TabId::Library(a))
        else {
            panic!()
        };
        assert_eq!(
            tab.query.draft.decade,
            Some(ferrex_core::player_prelude::UiDecade::Y1990s)
        );

        state.domains.ui.state.scope =
            crate::domains::ui::shell_ui::Scope::Library(b);
        state.domains.ui.state.current_library_id = Some(b);
        let pending =
            refresh_tabs_for_libraries(&mut state, &HashSet::from([a]));
        let mut stream = iced_runtime::task::into_stream(pending).unwrap();
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(
                DomainMessage::ContentScoped { message, .. },
            ) = action
            {
                if let DomainMessage::Ui(
                    crate::domains::ui::messages::UiMessage::Library(
                        L::ApplyFilteredPositions(id, _, request, _),
                    ),
                ) = *message
                {
                    let _ = update_library_ui(
                        &mut state,
                        L::SortedIndexFailed(
                            id,
                            request,
                            "offline during refresh".into(),
                        ),
                    );
                }
            }
        }
        assert_eq!(
            library_item_count(&state, a),
            0,
            "failed refresh must not publish the full catalogue"
        );
        assert!(state.domains.ui.state.error_message.is_none());
        let retry = crate::domains::ui::shell_ui::update_shell_ui(
            &mut state,
            crate::domains::ui::shell_ui::UiShellMessage::SelectDestination(
                crate::domains::ui::shell_ui::Destination::Browse(a),
            ),
        );
        assert!(
            state
                .domains
                .ui
                .state
                .error_message
                .as_ref()
                .unwrap()
                .contains("offline during refresh")
        );
        let repeated = crate::domains::ui::shell_ui::update_shell_ui(
            &mut state,
            crate::domains::ui::shell_ui::UiShellMessage::SelectDestination(
                crate::domains::ui::shell_ui::Destination::Browse(a),
            ),
        );
        assert_eq!(repeated.task.units(), 0);
        let mut stream = iced_runtime::task::into_stream(retry.task).unwrap();
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(
                DomainMessage::ContentScoped { message, .. },
            ) = action
            {
                if let DomainMessage::Ui(
                    crate::domains::ui::messages::UiMessage::Library(message),
                ) = *message
                {
                    let _ = update_library_ui(&mut state, message);
                }
            }
        }
        assert!(state.domains.ui.state.error_message.is_none());
        assert_eq!(api.filtered_indices_requests().len(), 4);
        assert_eq!(
            update_library(&mut state, LibraryMessage::NoOp)
                .task
                .units(),
            0
        );
    }
}
