//! Cross-domain event coordination module
//!
//! This module handles events that require coordination between multiple domains.
//! It acts as a mediator to maintain proper domain boundaries while enabling
//! necessary cross-domain workflows.

use crate::{
    common::messages::{CrossDomainEvent, DomainMessage},
    domains::{
        auth, library, player,
        ui::{
            self,
            scroll_manager::ScrollStateExt,
            shell_ui::{Scope, UiShellMessage},
        },
    },
    state::State,
};
use iced::Task;

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn handle_event(
    state: &mut State,
    event: CrossDomainEvent,
) -> Task<DomainMessage> {
    let unreachable = state.content_access_unreachable;
    let task = handle(state, event);
    // The server answered again with a current grant: the connection is
    // usable, so the save controller checks what is unresolved (D24).
    if unreachable
        && !state.content_access_unreachable
        && state.content_access.is_some()
    {
        return Task::batch([
            task,
            Task::done(DomainMessage::Ui(
                ui::collection_save::CollectionSaveMessage::Resumed.into(),
            )),
        ]);
    }
    task
}

fn handle(state: &mut State, event: CrossDomainEvent) -> Task<DomainMessage> {
    log::debug!("[CrossDomain] Processing event: {:?}", event);

    match event {
        CrossDomainEvent::ContentAccessChecked {
            session,
            snapshot,
            unreachable,
        } => {
            if !session.is_current(state) {
                return Task::none();
            }
            let account_id = session.account_id;
            let now = chrono::Utc::now();
            if let Some(receipt) = snapshot.as_ref()
                && receipt.account_id == account_id
                && receipt.is_current_at(receipt.verified_at)
                && receipt.verified_at > now
                && receipt.verified_at <= now + chrono::Duration::seconds(5)
            {
                // A nearby server can reply faster than a small NTP offset.
                // Refetching every time creates an endless future receipt.
                // Re-evaluate these exact bytes once their timestamp is valid;
                // do not grant early, change expiry, or discard session fences.
                let delay = (receipt.verified_at - now).to_std().unwrap()
                    + std::time::Duration::from_millis(5);
                log::debug!(
                    "Waiting {}ms for content verification timestamp",
                    delay.as_millis()
                );
                return Task::perform(
                    async move {
                        tokio::time::sleep(delay).await;
                        CrossDomainEvent::ContentAccessChecked {
                            session,
                            snapshot,
                            unreachable,
                        }
                    },
                    DomainMessage::Event,
                );
            }
            let Some(snapshot) = snapshot.filter(|s| {
                s.account_id == account_id
                    && s.is_current_at(chrono::Utc::now())
            }) else {
                if unreachable
                    && state
                        .content_access
                        .as_ref()
                        .is_some_and(|s| s.is_current_at(chrono::Utc::now()))
                {
                    // Browsing continues on the retained grant; Play waits
                    // for the server (D8).
                    state.content_access_unreachable = true;
                    return Task::none();
                }
                state.content_access_unreachable = false;
                state.content_access = None;
                // The host leaves what it can no longer draw for Home, and
                // the navigation controller goes Home with it.
                let home =
                    crate::domains::ui::shell_ui::navigation::home(state);
                clear_cached_content(state);
                state.domains.ui.state.error_message = Some("Content access could not be verified. Reconnect to refresh your libraries.".into());
                return Task::batch([
                    home,
                    Task::done(DomainMessage::Player(
                        player::messages::PlayerMessage::Stop,
                    )),
                ]);
            };
            // The server answered with a current grant.
            state.content_access_unreachable = false;
            if state.content_access.as_ref().is_some_and(|current| {
                current.account_id == snapshot.account_id
                    && current.server_id == snapshot.server_id
                    && (snapshot.policy_revision < current.policy_revision
                        || snapshot.corpus_revision < current.corpus_revision)
            }) || state
                .disk_media_repo_cache
                .as_ref()
                .is_some_and(|cache| !cache.observe(&snapshot))
            {
                return Task::none();
            }
            let changed = state.content_access.as_ref().is_some_and(|old| {
                old.server_id != snapshot.server_id
                    || old.account_id != snapshot.account_id
                    || old.policy_revision != snapshot.policy_revision
                    || old.corpus_revision != snapshot.corpus_revision
                    || old.permitted_library_ids
                        != snapshot.permitted_library_ids
            });
            if !changed
                && let Some(cache) = state.disk_media_repo_cache.as_ref()
            {
                cache.renew(snapshot.clone());
            }
            state.content_access = Some(snapshot);
            if changed {
                let kept = clear_cached_content_keeping_frames(state);
                let scan = library::update_handlers::scan_monitor::fetch(state)
                    .map(DomainMessage::Library);
                return Task::batch([
                    kept,
                    scan,
                    Task::done(DomainMessage::Player(
                        player::messages::PlayerMessage::Stop,
                    )),
                    library::startup::update(
                        state,
                        library::startup::Message::AccessChanged,
                    ),
                ]);
            }
            Task::batch([
                library::startup::update(
                    state,
                    library::startup::Message::AccessChanged,
                ),
                library::update_handlers::scan_monitor::fetch(state)
                    .map(DomainMessage::Library),
            ])
        }
        CrossDomainEvent::ContentAccessExpiryCheck => {
            if state
                .content_access
                .as_ref()
                .is_some_and(|s| !s.is_current_at(chrono::Utc::now()))
            {
                state.content_access = None;
                let home =
                    crate::domains::ui::shell_ui::navigation::home(state);
                clear_cached_content(state);
                state.domains.ui.state.error_message = Some("Content access verification expired. Reconnect to refresh your libraries.".into());
                return Task::batch([
                    home,
                    Task::done(DomainMessage::Player(
                        player::messages::PlayerMessage::Stop,
                    )),
                ]);
            }
            Task::none()
        }
        // Authentication flow completion
        CrossDomainEvent::AuthenticationComplete => library::startup::update(
            state,
            library::startup::Message::Authenticated,
        ),

        // Auth command execution requested
        CrossDomainEvent::AuthCommandRequested(command) => {
            log::info!(
                "[CrossDomain] Auth command requested: {}",
                command.sanitized_display()
            );
            Task::done(DomainMessage::Auth(
                auth::messages::AuthMessage::ExecuteCommand(command),
            ))
        }

        // Auth command execution completed
        CrossDomainEvent::AuthCommandCompleted(command, result) => {
            log::info!(
                "[CrossDomain] Auth command completed: {} - {:?}",
                command.name(),
                result.is_success()
            );

            // Convert auth command result to appropriate settings message
            match command {
                auth::messages::AuthCommand::ChangePassword { .. } => {
                    let settings_result = match result {
                        auth::messages::AuthCommandResult::Success => Ok(()),
                        auth::messages::AuthCommandResult::Error(msg) => {
                            Err(msg.clone())
                        }
                    };
                    Task::done(DomainMessage::Settings(
                        crate::domains::settings::messages::SettingsMessage::PasswordChangeResult(
                            settings_result,
                        ),
                    ))
                }
                auth::messages::AuthCommand::SetUserPin { .. }
                | auth::messages::AuthCommand::ChangeUserPin { .. } => {
                    let settings_result = match result {
                        auth::messages::AuthCommandResult::Success => Ok(()),
                        auth::messages::AuthCommandResult::Error(msg) => {
                            Err(msg.clone())
                        }
                    };
                    Task::done(DomainMessage::Settings(
                        crate::domains::settings::messages::SettingsMessage::PinChangeResult(
                            settings_result,
                        ),
                    ))
                }
                auth::messages::AuthCommand::RemoveUserPin { .. } => {
                    let settings_result = match result {
                        auth::messages::AuthCommandResult::Success => Ok(()),
                        auth::messages::AuthCommandResult::Error(msg) => {
                            Err(msg.clone())
                        }
                    };
                    Task::done(DomainMessage::Settings(
                        crate::domains::settings::messages::SettingsMessage::PinRemovalResult(
                            settings_result,
                        ),
                    ))
                }
                _ => Task::none(),
            }
        }

        // Auth configuration changed
        CrossDomainEvent::AuthConfigurationChanged => {
            log::info!("[CrossDomain] Auth configuration changed");
            // Could trigger UI updates, permission refresh, etc.
            Task::none()
        }

        // Database cleared - need to refresh data
        CrossDomainEvent::DatabaseCleared => handle_database_cleared(state),

        // Library refresh requested
        CrossDomainEvent::RequestLibraryRefresh => {
            // Also notify UI to refresh ViewModels
            // [MediaStoreNotifier] RefreshViewModels no longer needed here
            handle_library_refresh_request(state)
        }

        // User authenticated - store in state
        CrossDomainEvent::UserAuthenticated(user, permissions) => {
            state.scan_monitor = Default::default();
            state.domains.library.state.clear_scan_tracking();
            state.is_authenticated = true;
            state.domains.auth.state.is_authenticated = true;
            state.domains.auth.state.user_permissions = Some(permissions);
            log::info!("[CrossDomain] User {} authenticated", user.username);

            Task::none()
        }

        // User logged out - clear state
        CrossDomainEvent::UserLoggedOut => {
            state.content_access = None;
            clear_cached_content(state);
            if let Some(cache) = state.disk_media_repo_cache.as_ref() {
                cache.revoke();
            }
            crate::domains::ui::collections::reset_collection_session(state);
            // Revoke pending save/undo completions even if the same user signs
            // back in before the old transport request finishes.
            state.domains.ui.state.collection_save = Default::default();
            state.domains.media.state.pending_resume_position = None;
            state.domains.ui.state.channels =
                crate::domains::ui::channels::ChannelsState {
                    epoch: uuid::Uuid::new_v4(),
                    ..Default::default()
                };
            // Fence pending tickets and engine callbacks synchronously, before queued cleanup.
            state.domains.player.state.reset();
            state.is_authenticated = false;
            state.domains.auth.state.is_authenticated = false;
            state.domains.auth.state.user_permissions = None;
            log::info!(
                "[CrossDomain] User logged out - emitting cleanup events"
            );

            // Clear all sensitive data
            Task::batch(vec![
                Task::done(DomainMessage::Event(
                    CrossDomainEvent::ClearMediaStore,
                )),
                Task::done(DomainMessage::Event(
                    CrossDomainEvent::ClearLibraries,
                )),
                Task::done(DomainMessage::Event(
                    CrossDomainEvent::ClearCurrentShowData,
                )),
            ])
        }

        // Library events
        CrossDomainEvent::LibrarySelected(library_id) => {
            state.domains.ui.state.scope = Scope::Library(library_id);

            // Restore scroll state for the new library context
            let scroll_task =
                state.restore_library_scroll_state(Some(library_id));

            Task::batch(vec![
                scroll_task,
                Task::done(DomainMessage::Library(
                    library::messages::LibraryMessage::SelectLibrary(Some(
                        library_id,
                    )),
                )),
                // Notify UI to update view models
                // [MediaStoreNotifier] RefreshViewModels no longer needed here
            ])
        }
        CrossDomainEvent::LibrarySelectHome => {
            state.domains.ui.state.scope = Scope::Home;

            // Restore scroll state for the global context (all libraries)
            let scroll_task = state.restore_library_scroll_state(None);

            // Broadcast the event to all domains (e.g., UI switches to Curated)
            let broadcast = state
                .domains
                .handle_event(CrossDomainEvent::LibrarySelectHome);

            Task::batch(vec![
                scroll_task,
                broadcast,
                // Update the library domain directly without re-emitting events
                Task::done(DomainMessage::Library(
                    library::messages::LibraryMessage::SelectLibrary(None),
                )),
            ])
        }
        CrossDomainEvent::LibraryChanged(library_id) => {
            log::info!("[CrossDomain] Library changed to: {}", library_id);
            // Notify all domains about library change
            state
                .domains
                .handle_event(CrossDomainEvent::LibraryChanged(library_id))
        }
        CrossDomainEvent::SeriesChildrenChanged(series_id) => {
            // Forward to domains (UI domain will invalidate caches/refresh)
            state
                .domains
                .handle_event(CrossDomainEvent::SeriesChildrenChanged(
                    series_id,
                ))
        }
        CrossDomainEvent::SeasonChildrenChanged(season_id) => {
            // Forward to domains (UI domain will invalidate caches/refresh)
            state
                .domains
                .handle_event(CrossDomainEvent::SeasonChildrenChanged(
                    season_id,
                ))
        }
        CrossDomainEvent::LibraryUpdated => {
            crate::domains::ui::home_rows::runtime::invalidate(state);
            log::info!("[CrossDomain] Library updated");
            Task::none()
        }
        // Media events
        CrossDomainEvent::MediaListChanged => {
            crate::domains::ui::home_rows::runtime::invalidate(state);
            log::info!("[CrossDomain] Media list changed");
            // UI ViewModels notified via MediaStoreNotifier pattern
            Task::none()
        }
        CrossDomainEvent::MediaLoaded => {
            log::info!(
                "[CrossDomain] Media loaded - running search calibration"
            );
            // Run search calibration after media is loaded
            Task::perform(
                async move {
                    // Small delay to ensure media store is fully populated
                    tokio::time::sleep(tokio::time::Duration::from_millis(500))
                        .await;
                },
                |_| {
                    DomainMessage::Search(crate::domains::search::messages::SearchMessage::RunCalibration)
                },
            )
        }

        // Toggle fullscreen mode
        CrossDomainEvent::MediaToggleFullscreen => {
            log::info!("[CrossDomain] Toggle fullscreen requested");
            Task::done(DomainMessage::Player(
                crate::domains::player::messages::PlayerMessage::ToggleFullscreen,
            ))
        }

        // Play media with ID
        CrossDomainEvent::MediaPlayWithId(media_file, media_id) => {
            log::info!("[CrossDomain] Play media with ID: {:?}", media_id);

            // The shared start rule (D2) decides the resume position.
            let watch_state =
                state.domains.media.state.user_watch_state.as_ref();
            let resume_opt =
                crate::domains::ui::playback_ui::start::saved_start_seconds(
                    watch_state,
                    media_id,
                );
            let watch_duration_hint = watch_state
                .and_then(|watch| watch.get_by_media_id(media_id.as_uuid()))
                .filter(|item| item.duration > 0.0)
                .map(|item| item.duration as f64);

            // Prefer metadata duration when available, fall back to watch cache hint
            let metadata_duration_hint = media_file
                .media_file_metadata
                .as_ref()
                .and_then(|meta| meta.duration)
                .filter(|d| *d > 0.0);

            let duration_hint = watch_duration_hint.or(metadata_duration_hint);

            // Seed player state with progress hints so UI can update immediately
            state.domains.player.state.last_valid_position =
                resume_opt.map(|pos| pos as f64).unwrap_or(0.0);
            state.domains.player.state.last_valid_duration =
                duration_hint.unwrap_or(0.0);

            // Store resume position so the player picks it up during PlayMediaWithId
            state.domains.media.state.pending_resume_position = resume_opt;
            // Also prime the player domain for immediate seek during load
            state.domains.player.state.pending_resume_position = resume_opt;

            Task::done(DomainMessage::Player(
                crate::domains::player::messages::PlayerMessage::PlayMediaWithId(
                    media_file, media_id,
                ),
            ))
        }

        // // Legacy transcoding events (deprecated)
        // CrossDomainEvent::RequestTranscoding(_)
        // | CrossDomainEvent::TranscodingReady(_) => {
        //     log::warn!(
        //         "[CrossDomain] Legacy transcoding event received - ignoring"
        //     );
        //     Task::none()
        // }

        // Window management events
        CrossDomainEvent::HideWindow => {
            log::info!("[CrossDomain] Hide window requested");
            iced::window::latest().and_then(|id| {
                log::info!("Hiding window with id: {:?}", id);
                //iced::window::set_mode(id, iced::window::Mode::Fullscreen)
                iced::window::minimize(id, true)
            })
        }

        CrossDomainEvent::RestoreWindow(fullscreen) => {
            log::info!(
                "[CrossDomain] Restore window requested (fullscreen: {})",
                fullscreen
            );
            let minimize_task = iced::window::latest().and_then(|id| {
                log::info!("Hiding window with id: {:?}", id);
                //iced::window::set_mode(id, iced::window::Mode::Fullscreen)
                iced::window::minimize(id, true)
            });

            let mode = if fullscreen {
                iced::window::Mode::Fullscreen
            } else {
                iced::window::Mode::Windowed
            };
            let restore_task = iced::window::latest().and_then(move |id| {
                log::info!("Re storing window {:?} to mode: {:?}", id, mode);
                iced::window::set_mode(id, mode)
            });
            Task::batch(vec![minimize_task, restore_task])
        }

        CrossDomainEvent::SetWindowMode(mode) => {
            log::info!("[CrossDomain] Set window mode: {:?}", mode);
            iced::window::latest().and_then(move |id| {
                log::info!("Setting window {:?} to mode: {:?}", id, mode);
                iced::window::set_mode(id, mode)
            })
        }

        CrossDomainEvent::NativePresenterAttached => {
            log::info!(
                "[CrossDomain] Native presenter attached; activating player overlay"
            );
            ui::windows::controller::activate_player_overlay(state).task
        }

        CrossDomainEvent::NativePresenterUnavailable => {
            log::warn!(
                "[CrossDomain] Native presenter unavailable; dismissing player overlay"
            );
            ui::windows::controller::dismiss_player_overlay(state).task
        }

        CrossDomainEvent::PlaybackExited => {
            log::info!(
                "[CrossDomain] Playback exited; restoring the retained main window"
            );
            ui::windows::controller::dismiss_player_overlay(state).task
        }

        // Media playback events
        CrossDomainEvent::MediaStartedPlaying(media_file) => {
            log::info!("[CrossDomain] Media started playing");
            Task::done(DomainMessage::Player(
                player::messages::PlayerMessage::PlayMedia(media_file),
            ))
        }

        CrossDomainEvent::MediaStopped => {
            log::info!("[CrossDomain] Media stopped");
            Task::none()
        }

        CrossDomainEvent::MediaPaused => {
            log::info!("[CrossDomain] Media paused");
            Task::none()
        }

        // Cleanup events - handled directly by domains via their event handlers
        CrossDomainEvent::ClearMediaStore
        | CrossDomainEvent::ClearLibraries
        | CrossDomainEvent::ClearCurrentShowData => {
            log::info!(
                "[CrossDomain] Cleanup event {:?} - handled by domain event handlers",
                event
            );
            // Special handling for ClearLibraries to reset scope to Home
            if matches!(event, CrossDomainEvent::ClearLibraries) {
                state.domains.ui.state.scope = Scope::Home;
            }
            Task::none()
        }

        // Metadata events
        CrossDomainEvent::BatchMetadataReady(items) => {
            log::info!(
                "[CrossDomain] Batch metadata ready: {} items",
                items.len()
            );

            // Log details about what we received
            let movies_with_details = 0;
            let series_with_details = 0;
            let still_need_fetch = 0;

            /*
            for item in &items {
                match item {
                    crate::infra::api_types::Media::Movie(movie) => {
                        if crate::infra::api_types::needs_details_fetch(&movie.details) {
                            still_need_fetch += 1;
                            log::debug!(
                                "Movie {} still has Endpoint, not Details",
                                movie.title.as_str()
                            );
                        } else {
                            movies_with_details += 1;
                            log::debug!("Movie {} has full Details", movie.title.as_str());
                        }
                    }
                    crate::infra::api_types::Media::Series(series) => {
                        if crate::infra::api_types::needs_details_fetch(&series.details) {
                            still_need_fetch += 1;
                            log::debug!(
                                "Series {} still has Endpoint, not Details",
                                series.title.as_str()
                            );
                        } else {
                            series_with_details += 1;
                            log::debug!("Series {} has full Details", series.title.as_str());
                        }
                    }
                    _ => {}
                }
            } */

            log::info!(
                "[CrossDomain] Batch contains: {} movies with details, {} series with details, {} still need fetch",
                movies_with_details,
                series_with_details,
                still_need_fetch
            );

            // Update MediaStore directly - don't create a task that can be re-executed
            //let media_store = Arc::clone(&state.domains.media.state.media_store);
            //let items_clone = items.clone();

            /*
            // Spawn processing on background thread directly
            tokio::spawn(async move {
                let coordinator = crate::domains::media::store::BatchCoordinator::new(media_store);

                // Process as metadata batch (not initial load)
                match coordinator.process_metadata_batch(items_clone).await {
                    Ok(_) => {
                        log::info!("[CrossDomain] Batch metadata processing completed");
                    }
                    Err(e) => {
                        log::error!("[CrossDomain] Failed to process metadata batch: {}", e);
                    }
                }
            });*/

            // Return Task::none() - processing happens in the background
            Task::none()
        }

        CrossDomainEvent::RequestBatchMetadataFetch(libraries_data) => {
            log::info!(
                "[CrossDomain] Batch metadata fetch requested for {} libraries",
                libraries_data.len()
            );
            // Forward to metadata domain to handle the batch fetching
            //Task::done(DomainMessage::Metadata(
            //    crate::domains::metadata::messages::Message::FetchBatchMetadata(libraries_data),
            //))
            Task::none()
        }

        // Search-related events
        CrossDomainEvent::SearchInProgress(is_searching) => {
            log::debug!("[CrossDomain] Search in progress: {}", is_searching);
            // UI might want to show a loading indicator
            Task::none()
        }

        CrossDomainEvent::NavigateToMedia(media_ref) => {
            log::info!("[CrossDomain] Navigate to media requested");
            Task::done(DomainMessage::Ui(media_detail_navigation_message(
                media_ref,
            )))
        }

        CrossDomainEvent::RequestMediaDetails(media_ref) => {
            log::debug!("[CrossDomain] Media details requested");
            Task::done(DomainMessage::Ui(media_detail_navigation_message(
                media_ref,
            )))
        }

        CrossDomainEvent::NoOp => Task::none(),

        // Other events that don't require special handling yet
        _ => {
            log::trace!(
                "[CrossDomain] Event {:?} - no special handling needed",
                event
            );
            Task::none()
        }
    }
}

fn media_detail_navigation_message(
    media_ref: crate::infra::api_types::Media,
) -> ui::messages::UiMessage {
    use crate::infra::api_types::Media;

    match media_ref {
        Media::Movie(movie) => {
            UiShellMessage::ViewMovieDetails(movie.id).into()
        }
        Media::Series(series) => UiShellMessage::ViewTvShow(series.id).into(),
        Media::Season(season) => {
            UiShellMessage::ViewSeason(season.series_id, season.id).into()
        }
        Media::Episode(episode) => {
            UiShellMessage::ViewEpisode(episode.id).into()
        }
    }
}

/// Handle database cleared - refresh all data
fn handle_database_cleared(_state: &State) -> Task<DomainMessage> {
    log::info!("[CrossDomain] Database cleared - refreshing all data");

    // After database is cleared, we need to reload libraries
    Task::done(DomainMessage::Library(
        library::messages::LibraryMessage::LoadLibraries,
    ))
}

/// Handle library refresh request
fn handle_library_refresh_request(state: &State) -> Task<DomainMessage> {
    log::info!("[CrossDomain] Library refresh requested");

    let mut tasks = vec![];

    if !state.domains.library.state.repo_accessor.is_initialized() {
        use crate::domains::library::LibrariesLoadState;
        match state.domains.library.state.load_state {
            LibrariesLoadState::NotStarted
            | LibrariesLoadState::Failed { .. } => {
                // Reload libraries
                tasks.push(Task::done(DomainMessage::Library(
                    library::messages::LibraryMessage::LoadLibraries,
                )));
            }
            LibrariesLoadState::InProgress
            | LibrariesLoadState::Succeeded { .. } => {}
        }
    }

    // If we have a current library, refresh its content
    if let Some(_library_id) = state.domains.ui.state.scope.lib_id() {
        tasks.push(Task::done(DomainMessage::Library(
            library::messages::LibraryMessage::RefreshLibrary,
        )));
    }

    // UI domain will be notified separately via its own event handler
    // We can't call handle_event here because state is immutable

    Task::batch(tasks)
}

/// Helper to emit cross-domain events from domain handlers
///
/// Domain handlers should use this to emit events rather than
/// trying to send messages to other domains directly.
pub fn emit_event(event: CrossDomainEvent) -> Task<DomainMessage> {
    Task::done(DomainMessage::Event(event))
}

/// Drop every resident catalog projection synchronously when authority is lost.
pub(crate) fn clear_cached_content(state: &mut State) {
    reset_content(state, false);
}

/// [`clear_cached_content`] for a corpus or policy change of the same
/// account. The navigation controller keeps its frames and, once the
/// repository reloads, reads back which items still exist (I2), so a frame
/// above its root stays on screen. A root's browse state is reset, so a root
/// goes Home, and the controller with it.
pub(crate) fn clear_cached_content_keeping_frames(
    state: &mut State,
) -> Task<DomainMessage> {
    use ferrex_presentation::navigation::Surface;
    let keep =
        state.domains.ui.state.navigation.view().top.surface != Surface::Root;
    let home = if keep {
        Task::none()
    } else {
        crate::domains::ui::shell_ui::navigation::home(state)
    };
    reset_content(state, keep);
    home
}

fn reset_content(state: &mut State, keep_frame: bool) {
    library::startup::invalidate(state);
    crate::domains::ui::views::library_surface::card_summaries::invalidate_content(state);
    state.scan_monitor = Default::default();
    crate::domains::ui::search_sessions::clear(state);
    crate::domains::ui::exploration::clear(state);
    if let Some(cache) = state.disk_media_repo_cache.as_ref() {
        cache.revoke();
    }
    state.image_service.revoke_content_access();
    *state.media_repo.write() = None;
    state.domains.library.state.libraries.clear();
    state.domains.library.state.library_media_cache.clear();
    state.domains.library.state.clear_scan_tracking();
    state.domains.library.state.load_state =
        library::LibrariesLoadState::NotStarted;
    state.domains.media.state.current_season_details = None;
    state.domains.media.state.current_media_id = None;
    state.domains.search.state.clear();
    state.domains.search.state.cache.clear();
    let ui = &mut state.domains.ui.state;
    ui.library_surfaces.browse_all = Default::default();
    ui.library_surfaces.browse_library = None;
    ui.collection_save = Default::default();
    ui.channels = crate::domains::ui::channels::ChannelsState {
        epoch: uuid::Uuid::new_v4(),
        ..Default::default()
    };
    if !keep_frame {
        ui.view = crate::domains::ui::types::ViewState::Library;
        ui.scope = Scope::Home;
        ui.current_library_id = None;
    }
    ui.movie_yoke_cache.clear();
    ui.series_yoke_cache.clear();
    ui.season_yoke_cache.clear();
    ui.episode_yoke_cache.clear();
    ui.expanded_shows.clear();
    ui.poster_menu_states.clear();
    ui.poster_menu_open = None;
    ui.show_seasons_carousel = None;
    ui.season_episodes_carousel = None;
    ui.movies_carousel = Default::default();
    ui.tv_carousel = Default::default();
    ui.background_shader_state = Default::default();
    ui.tenfoot_home = Default::default();
    ui.tenfoot_detail = Default::default();
    state.tab_manager = crate::domains::ui::tabs::manager::TabManager::new(
        ui.repo_accessor.clone(),
    );
}
