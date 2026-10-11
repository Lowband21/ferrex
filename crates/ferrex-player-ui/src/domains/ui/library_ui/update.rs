#[cfg(test)]
use crate::{common::messages::DomainMessage, infra::api_types::LibraryType};
use iced::Task;

use crate::{
    common::messages::DomainUpdateResult,
    domains::{
        metadata::demand_planner::DemandSnapshot,
        ui::{
            library_ui::LibraryUiMessage,
            tabs::{TabId, TabState},
            utils::{bump_keep_alive, primary_poster_iid_for_library_media},
        },
    },
    infra::constants::layout,
    state::State,
};

use super::query_state;
use ferrex_core::player_prelude::{SortOrder, UiResolution, UiWatchStatus};

pub fn update_library_ui(
    state: &mut State,
    message: LibraryUiMessage,
) -> DomainUpdateResult {
    let result = match message {
        LibraryUiMessage::ViewPreferencesLoaded(generation, result) => {
            let surfaces =
                crate::domains::ui::views::library_surface::retained_mut(state);
            if generation == surfaces.preference_generation {
                match result {
                    Ok(preferences) => surfaces.preferences = preferences,
                    Err(error) => surfaces.preference_error = Some(error),
                }
            }
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::ViewPreferencesSaved(generation, result) => {
            let surfaces =
                crate::domains::ui::views::library_surface::retained_mut(state);
            if generation == surfaces.preference_generation {
                surfaces.preference_error = result.err();
            }
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::SetViewMode(id, mode) => {
            let scroll =
                crate::domains::ui::views::library_surface::change_browse_mode(
                    state, id, mode,
                );
            let surfaces =
                crate::domains::ui::views::library_surface::retained_mut(state);
            surfaces.preferences.set(id, mode);
            surfaces.surface_mut(id);
            surfaces.preference_generation += 1;
            let generation = surfaces.preference_generation;
            let preferences = surfaces.preferences.clone();
            let sequence=crate::domains::ui::views::library_surface::preferences::next_write();
            DomainUpdateResult::task(Task::batch([scroll,Task::perform(crate::domains::ui::views::library_surface::preferences::save(preferences,sequence), move|result|crate::common::messages::DomainMessage::Ui(LibraryUiMessage::ViewPreferencesSaved(generation,result).into()))]))
        }
        LibraryUiMessage::SurfaceScrolled(id, viewport) => {
            crate::domains::ui::views::library_surface::retained_mut(state)
                .surface_mut(id)
                .scrolled(viewport);
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::SetSortBy(sort_by) => {
            bump_keep_alive(state);
            // Update UI sort state and immediately refresh the active tab
            // to keep the grid populated while filtered indices are fetched.
            state.domains.ui.state.sort_by = sort_by;
            state
                .tab_manager
                .set_active_sort(sort_by, state.domains.ui.state.sort_order);

            // Ensure the grid reflects the new sort right away
            state.tab_manager.refresh_active_tab();

            let fetch_task = query_state::submit(state, false);
            if let Some(handle) =
                state.domains.metadata.state.planner_handle.as_ref()
                && let TabState::Library(lib_state) =
                    state.tab_manager.active_tab()
            {
                let now = std::time::Instant::now();
                let mut visible_ids: Vec<uuid::Uuid> = Vec::new();
                let vr = lib_state.grid_state.visible_range.clone();
                if let Some(slice) = lib_state.cached_index_ids.get(vr) {
                    visible_ids.extend(slice.iter().copied().filter_map(
                        |id| {
                            primary_poster_iid_for_library_media(
                                state,
                                lib_state.library_type,
                                id,
                            )
                        },
                    ));
                }
                let prefetch_rows = state.runtime_config.prefetch_rows_above();
                let pr = lib_state.grid_state.get_preload_range(prefetch_rows);
                let mut prefetch_ids: Vec<uuid::Uuid> = Vec::new();
                if let Some(slice) = lib_state.cached_index_ids.get(pr) {
                    prefetch_ids.extend(slice.iter().copied().filter_map(
                        |id| {
                            primary_poster_iid_for_library_media(
                                state,
                                lib_state.library_type,
                                id,
                            )
                        },
                    ));
                }
                prefetch_ids.retain(|id| !visible_ids.contains(id));
                let br = lib_state.grid_state.get_background_range(
                    prefetch_rows,
                    layout::virtual_grid::BACKGROUND_ROWS_BELOW,
                );
                let mut background_ids: Vec<uuid::Uuid> = Vec::new();
                if let Some(slice) = lib_state.cached_index_ids.get(br) {
                    background_ids.extend(slice.iter().copied().filter_map(
                        |id| {
                            primary_poster_iid_for_library_media(
                                state,
                                lib_state.library_type,
                                id,
                            )
                        },
                    ));
                }
                background_ids.retain(|id| {
                    !visible_ids.contains(id) && !prefetch_ids.contains(id)
                });
                let poster_size =
                    state.domains.settings.display.library_poster_quality;
                handle.send(DemandSnapshot {
                    visible_ids,
                    prefetch_ids,
                    background_ids,
                    timestamp: now,
                    context: None,
                    poster_size,
                });
            }
            DomainUpdateResult::task(fetch_task)
        }
        LibraryUiMessage::ToggleSortOrder => {
            bump_keep_alive(state);
            // Toggle sort order and refresh the active tab immediately so the grid stays visible.
            state.domains.ui.state.sort_order =
                match state.domains.ui.state.sort_order {
                    SortOrder::Ascending => SortOrder::Descending,
                    SortOrder::Descending => SortOrder::Ascending,
                };
            state.tab_manager.set_active_sort(
                state.domains.ui.state.sort_by,
                state.domains.ui.state.sort_order,
            );

            // Keep the current grid populated while we fetch filtered indices
            state.tab_manager.refresh_active_tab();

            let fetch_task = query_state::submit(state, false);
            if let Some(handle) =
                state.domains.metadata.state.planner_handle.as_ref()
                && let TabState::Library(lib_state) =
                    state.tab_manager.active_tab()
            {
                let now = std::time::Instant::now();
                let mut visible_ids: Vec<uuid::Uuid> = Vec::new();
                let vr = lib_state.grid_state.visible_range.clone();
                if let Some(slice) = lib_state.cached_index_ids.get(vr) {
                    visible_ids.extend(slice.iter().copied().filter_map(
                        |id| {
                            primary_poster_iid_for_library_media(
                                state,
                                lib_state.library_type,
                                id,
                            )
                        },
                    ));
                }
                let prefetch_rows = state.runtime_config.prefetch_rows_above();
                let pr = lib_state.grid_state.get_preload_range(prefetch_rows);
                let mut prefetch_ids: Vec<uuid::Uuid> = Vec::new();
                if let Some(slice) = lib_state.cached_index_ids.get(pr) {
                    prefetch_ids.extend(slice.iter().copied().filter_map(
                        |id| {
                            primary_poster_iid_for_library_media(
                                state,
                                lib_state.library_type,
                                id,
                            )
                        },
                    ));
                }
                prefetch_ids.retain(|id| !visible_ids.contains(id));
                let br = lib_state.grid_state.get_background_range(
                    prefetch_rows,
                    layout::virtual_grid::BACKGROUND_ROWS_BELOW,
                );
                let mut background_ids: Vec<uuid::Uuid> = Vec::new();
                if let Some(slice) = lib_state.cached_index_ids.get(br) {
                    background_ids.extend(slice.iter().copied().filter_map(
                        |id| {
                            primary_poster_iid_for_library_media(
                                state,
                                lib_state.library_type,
                                id,
                            )
                        },
                    ));
                }
                background_ids.retain(|id| {
                    !visible_ids.contains(id) && !prefetch_ids.contains(id)
                });
                let poster_size =
                    state.domains.settings.display.library_poster_quality;
                handle.send(DemandSnapshot {
                    visible_ids,
                    prefetch_ids,
                    background_ids,
                    timestamp: now,
                    context: None,
                    poster_size,
                });
            }
            DomainUpdateResult::task(fetch_task)
        }
        LibraryUiMessage::ApplyFilteredPositions(
            library_id,
            cache_key,
            request_id,
            positions,
        ) => {
            bump_keep_alive(state);
            // Apply server-provided positions directly to the active library tab.
            // Do NOT call refresh_active_tab() here; it would clear the applied positions
            // and briefly reset the grid, causing it to appear empty.
            if !query_state::response_current(state, library_id) {
                return DomainUpdateResult::task(Task::none());
            }
            let foreground =
                state.tab_manager.active_tab_id() == TabId::Library(library_id);
            let mut applied = false;
            if let Some(tab) =
                state.tab_manager.get_tab_mut(TabId::Library(library_id))
                && let TabState::Library(lib_state) = tab
            {
                if !lib_state.finish_filter_request(request_id) {
                    return DomainUpdateResult::task(Task::none());
                }
                let old_error = lib_state.query.error.take();
                if foreground
                    && old_error.as_ref().is_some_and(|error| {
                        state.domains.ui.state.error_message.as_deref()
                            == Some(
                                format!("Unable to apply sort/filter: {error}")
                                    .as_str(),
                            )
                    })
                {
                    state.domains.ui.state.error_message = None;
                }
                lib_state.apply_sorted_positions(&positions, Some(cache_key));
                let scroll = crate::domains::ui::scroll_manager::ScrollState::from_grid_state(&lib_state.grid_state);
                state
                    .domains
                    .ui
                    .state
                    .scroll_manager
                    .save_tab_scroll(&TabId::Library(library_id), scroll);
                applied = true;
            }
            if applied
                && state.tab_manager.active_tab_id()
                    == TabId::Library(library_id)
            {
                if let Some(handle) =
                    state.domains.metadata.state.planner_handle.as_ref()
                    && let TabState::Library(lib_state) =
                        state.tab_manager.active_tab()
                {
                    let now = std::time::Instant::now();
                    let mut visible_ids: Vec<uuid::Uuid> = Vec::new();
                    let vr = lib_state.grid_state.visible_range.clone();
                    if let Some(slice) = lib_state.cached_index_ids.get(vr) {
                        visible_ids.extend(slice.iter().copied().filter_map(
                            |id| {
                                primary_poster_iid_for_library_media(
                                    state,
                                    lib_state.library_type,
                                    id,
                                )
                            },
                        ));
                    }
                    let prefetch_rows =
                        state.runtime_config.prefetch_rows_above();
                    let pr =
                        lib_state.grid_state.get_preload_range(prefetch_rows);
                    let mut prefetch_ids: Vec<uuid::Uuid> = Vec::new();
                    if let Some(slice) = lib_state.cached_index_ids.get(pr) {
                        prefetch_ids.extend(slice.iter().copied().filter_map(
                            |id| {
                                primary_poster_iid_for_library_media(
                                    state,
                                    lib_state.library_type,
                                    id,
                                )
                            },
                        ));
                    }
                    prefetch_ids.retain(|id| !visible_ids.contains(id));
                    let br = lib_state.grid_state.get_background_range(
                        prefetch_rows,
                        layout::virtual_grid::BACKGROUND_ROWS_BELOW,
                    );
                    let mut background_ids: Vec<uuid::Uuid> = Vec::new();
                    if let Some(slice) = lib_state.cached_index_ids.get(br) {
                        background_ids.extend(
                            slice.iter().copied().filter_map(|id| {
                                primary_poster_iid_for_library_media(
                                    state,
                                    lib_state.library_type,
                                    id,
                                )
                            }),
                        );
                    }
                    background_ids.retain(|id| {
                        !visible_ids.contains(id) && !prefetch_ids.contains(id)
                    });
                    let poster_size =
                        state.domains.settings.display.library_poster_quality;
                    handle.send(DemandSnapshot {
                        visible_ids,
                        prefetch_ids,
                        background_ids,
                        timestamp: now,
                        context: None,
                        poster_size,
                    });
                }

                DomainUpdateResult::task(Task::none())
            } else {
                DomainUpdateResult::task(Task::none())
            }
        }
        LibraryUiMessage::RequestFilteredPositions => {
            bump_keep_alive(state);
            DomainUpdateResult::task(query_state::submit(state, true))
        }
        LibraryUiMessage::ToggleFilterPanel => {
            state.domains.ui.state.show_filter_panel =
                !state.domains.ui.state.show_filter_panel;
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::ToggleFilterGenre(g) => {
            if let Some(pos) = state
                .domains
                .ui
                .state
                .selected_genres
                .iter()
                .position(|x| x == &g)
            {
                state.domains.ui.state.selected_genres.remove(pos);
            } else {
                state.domains.ui.state.selected_genres.push(g);
            }
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::SetFilterDecade(d) => {
            state.domains.ui.state.selected_decade = Some(d);
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::ClearFilterDecade => {
            state.domains.ui.state.selected_decade = None;
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::SetFilterResolution(r) => {
            state.domains.ui.state.selected_resolution = r;
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::SetFilterWatchStatus(ws) => {
            state.domains.ui.state.selected_watch_status = ws;
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::ApplyFilters => {
            bump_keep_alive(state);
            // Reuse RequestFilteredPositions path; it will read current UI fields
            DomainUpdateResult::task(query_state::submit(state, true))
        }
        LibraryUiMessage::ClearFilters => {
            bump_keep_alive(state);
            state.domains.ui.state.selected_genres.clear();
            state.domains.ui.state.selected_decade = None;
            state.domains.ui.state.selected_resolution = UiResolution::Any;
            state.domains.ui.state.selected_watch_status = UiWatchStatus::Any;
            DomainUpdateResult::task(query_state::submit(state, true))
        }
        LibraryUiMessage::ApplySortedPositions(
            library_id,
            cache_key,
            positions,
        ) => {
            bump_keep_alive(state);

            if let Some(tab) =
                state.tab_manager.get_tab_mut(TabId::Library(library_id))
                && let TabState::Library(lib_state) = tab
            {
                let count = positions.len();
                let first = positions.first().copied();
                let last = positions.last().copied();
                log::debug!(
                    "ApplySortedPositions: library {} received {} positions (first={:?}, last={:?})",
                    library_id,
                    count,
                    first,
                    last
                );
                lib_state.apply_sorted_positions(&positions, cache_key);
            }
            // Do not refresh here; keep applied positions intact.
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::SortedIndexFailed(library_id, request_id, err) => {
            if !query_state::response_current(state, library_id) {
                return DomainUpdateResult::task(Task::none());
            }
            let foreground =
                state.tab_manager.active_tab_id() == TabId::Library(library_id);
            let Some(TabState::Library(tab)) =
                state.tab_manager.get_tab_mut(TabId::Library(library_id))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if !tab.finish_filter_request(request_id) {
                return DomainUpdateResult::task(Task::none());
            }
            log::warn!("Sorted index fetch failed: {}", err);
            tab.query.error = Some(err.clone());
            tab.query.needs_reapply = true;
            if foreground {
                state.domains.ui.state.error_message =
                    Some(format!("Unable to apply sort/filter: {}", err));
            }
            DomainUpdateResult::task(Task::none())
        }
    };
    query_state::capture(state);
    result
}

#[cfg(test)]
mod filter_contract_tests {
    use super::*;
    use crate::domains::ui::messages::UiMessage;
    use ferrex_core::player_prelude::{LibraryId, MediaTypeFilter, UiDecade};
    use ferrex_player_api::{
        services::api::ApiService, testing::TestApiService,
    };
    use futures::StreamExt;
    use std::sync::Arc;

    async fn fixture(
        kind: LibraryType,
    ) -> (State, Arc<TestApiService>, LibraryId) {
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let account_id = user.id;
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api.clone();
        state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            ferrex_player_auth::AuthenticationFlow::Authenticated {
                user,
                mode: ferrex_player_auth::types::AuthenticationMode::Online,
            };
        let id = LibraryId::new();
        let now = chrono::Utc::now();
        state.content_access =
            Some(ferrex_core::domain::content_access::ContentAccessSnapshot {
                account_id,
                server_id: uuid::Uuid::new_v4(),
                policy_revision: 1,
                corpus_revision: 1,
                permitted_library_ids: vec![id],
                verified_at: now,
                expires_at: now + chrono::Duration::hours(1),
            });
        state.tab_manager.register_library(id, kind);
        state.tab_manager.set_active_tab(TabId::Library(id));
        (state, api, id)
    }
    async fn output(task: Task<DomainMessage>) -> LibraryUiMessage {
        let mut stream = iced_runtime::task::into_stream(task).unwrap();
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(
                DomainMessage::ContentScoped { message, .. },
            ) = action
            {
                if let DomainMessage::Ui(UiMessage::Library(message)) = *message
                {
                    return message;
                }
            }
        }
        panic!("no filter response")
    }
    #[tokio::test]
    async fn apply_and_clear_target_library_without_global_search_text() {
        for kind in [LibraryType::Movies, LibraryType::Series] {
            let (mut state, api, id) = fixture(kind).await;
            api.set_filtered_indices_response(vec![4, 2]);
            state.domains.search.state.query = "unrelated Search editor".into();
            let _ = update_library_ui(
                &mut state,
                LibraryUiMessage::SetFilterDecade(UiDecade::Y1980s),
            );
            let task =
                update_library_ui(&mut state, LibraryUiMessage::ApplyFilters)
                    .task;
            // Switch before the task is polled: it must retain the originating target/spec.
            state.tab_manager.set_active_tab(TabId::Home);
            let reply = output(task).await;
            let _ = update_library_ui(&mut state, reply);
            let requests = api.filtered_indices_requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].0, id.to_uuid());
            assert!(requests[0].1.search.is_none());
            assert_eq!(
                requests[0].1.year_range,
                Some(ferrex_core::api::types::ScalarRange::new(1980, 1989))
            );
            assert_eq!(
                requests[0].1.media_type,
                Some(match kind {
                    LibraryType::Movies => MediaTypeFilter::Movie,
                    LibraryType::Series => MediaTypeFilter::Series,
                })
            );
            state.tab_manager.set_active_tab(TabId::Library(id));
            api.set_filtered_indices_response(vec![0, 1, 2, 3, 4]);
            let reply = output(
                update_library_ui(&mut state, LibraryUiMessage::ClearFilters)
                    .task,
            )
            .await;
            let _ = update_library_ui(&mut state, reply);
            assert!(api.filtered_indices_requests()[1].1.year_range.is_none());
            let TabState::Library(tab) = state.tab_manager.active_tab() else {
                panic!()
            };
            assert_eq!(tab.cached_positions, Some(vec![0, 1, 2, 3, 4]));
        }
    }
    #[tokio::test]
    async fn late_replies_authority_drift_and_background_errors_are_fenced() {
        let (mut state, api, id) = fixture(LibraryType::Series).await;
        api.set_filtered_indices_response(vec![1]);
        let older = output(
            update_library_ui(&mut state, LibraryUiMessage::ApplyFilters).task,
        )
        .await;
        let old_request = match older {
            LibraryUiMessage::ApplyFilteredPositions(_, _, request, _) => {
                request
            }
            _ => panic!(),
        };
        api.set_filtered_indices_response(vec![0, 1, 2]);
        let newer = output(
            update_library_ui(&mut state, LibraryUiMessage::ClearFilters).task,
        )
        .await;
        let _ = update_library_ui(&mut state, newer);
        let _ = update_library_ui(&mut state, older);
        let _ = update_library_ui(
            &mut state,
            LibraryUiMessage::SortedIndexFailed(
                id,
                old_request,
                "old error".into(),
            ),
        );
        let TabState::Library(tab) = state.tab_manager.active_tab() else {
            panic!()
        };
        assert_eq!(tab.cached_positions, Some(vec![0, 1, 2]));
        assert!(state.domains.ui.state.error_message.is_none());
        let reply = output(
            update_library_ui(&mut state, LibraryUiMessage::ApplyFilters).task,
        )
        .await;
        let request = match reply {
            LibraryUiMessage::ApplyFilteredPositions(_, _, request, _) => {
                request
            }
            _ => panic!(),
        };
        state.tab_manager.set_active_tab(TabId::Home);
        let _ = update_library_ui(
            &mut state,
            LibraryUiMessage::SortedIndexFailed(
                id,
                request,
                "background error".into(),
            ),
        );
        assert!(state.domains.ui.state.error_message.is_none());
        state.tab_manager.set_active_tab(TabId::Library(id));
        api.set_filtered_indices_response(vec![2]);
        let reply = output(
            update_library_ui(&mut state, LibraryUiMessage::ApplyFilters).task,
        )
        .await;
        state.content_access.as_mut().unwrap().policy_revision += 1;
        let _ = update_library_ui(&mut state, reply);
        let TabState::Library(tab) = state.tab_manager.active_tab() else {
            panic!()
        };
        assert_eq!(tab.cached_positions, Some(vec![0, 1, 2]));
    }
}
