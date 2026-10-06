use iced::Task;

use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::{
        metadata::demand_planner::DemandSnapshot,
        ui::{
            library_ui::LibraryUiMessage,
            tabs::{TabId, TabState},
            utils::{bump_keep_alive, primary_poster_iid_for_library_media},
        },
    },
    infra::{api_types::LibraryType, constants::layout},
    state::State,
};

use ferrex_core::{
    player_prelude::{MediaTypeFilter, SortOrder, UiResolution, UiWatchStatus},
    query::filtering::{
        FilterRequestParams, build_filter_indices_request, hash_filter_spec,
    },
};

pub fn update_library_ui(
    state: &mut State,
    message: LibraryUiMessage,
) -> DomainUpdateResult {
    match message {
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

            let fetch_task = Task::done(DomainMessage::Ui(
                LibraryUiMessage::RequestFilteredPositions.into(),
            ));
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

            let fetch_task = Task::done(DomainMessage::Ui(
                LibraryUiMessage::RequestFilteredPositions.into(),
            ));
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
            let mut applied = false;
            if let Some(tab) =
                state.tab_manager.get_tab_mut(TabId::Library(library_id))
                && let TabState::Library(lib_state) = tab
            {
                if !lib_state.finish_filter_request(request_id) {
                    return DomainUpdateResult::task(Task::none());
                }
                lib_state.apply_sorted_positions(&positions, Some(cache_key));
                applied = true;
            }
            if applied {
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
            // Apply the same server-owned filter expression to either library kind.
            let api = state.api_service.clone();
            let active_lib = state.tab_manager.active_tab_id().library_id();
            let active_type = state.tab_manager.active_tab_type().cloned();
            if let (Some(lib_id), Some(lib_type)) = (active_lib, active_type) {
                // Use core sort directly
                let core_sort = state.domains.ui.state.sort_by;
                let core_order = state.domains.ui.state.sort_order;
                let genre_names: Vec<String> = state
                    .domains
                    .ui
                    .state
                    .selected_genres
                    .iter()
                    .map(|g| g.api_name().to_string())
                    .collect();

                let search = state.domains.ui.state.search_query.as_str();
                let trimmed = search.trim();
                let search = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };

                let params = FilterRequestParams {
                    media_type: Some(match lib_type {
                        LibraryType::Movies => MediaTypeFilter::Movie,
                        LibraryType::Series => MediaTypeFilter::Series,
                    }),
                    genres: &genre_names,
                    decade: state.domains.ui.state.selected_decade,
                    explicit_year_range: None,
                    rating: None,
                    resolution: state.domains.ui.state.selected_resolution,
                    watch_status: state.domains.ui.state.selected_watch_status,
                    search,
                    sort: core_sort,
                    order: core_order,
                };
                let spec = build_filter_indices_request(params);
                let spec_hash = hash_filter_spec(&spec);
                let spec_for_request = spec.clone();
                let request_id = match state
                    .tab_manager
                    .get_tab_mut(TabId::Library(lib_id))
                {
                    Some(TabState::Library(tab)) => tab.begin_filter_request(),
                    _ => return DomainUpdateResult::task(Task::none()),
                };

                let task = Task::perform(
                    async move {
                        match api
                            .fetch_filtered_indices(
                                lib_id.to_uuid(),
                                &spec_for_request,
                            )
                            .await
                        {
                            Ok(positions) => {
                                LibraryUiMessage::ApplyFilteredPositions(
                                    lib_id, spec_hash, request_id, positions,
                                )
                            }
                            Err(e) => LibraryUiMessage::SortedIndexFailed(
                                lib_id,
                                request_id,
                                e.to_string(),
                            ),
                        }
                    },
                    |msg| DomainMessage::Ui(msg.into()),
                );
                DomainUpdateResult::task(task)
            } else {
                DomainUpdateResult::task(Task::none())
            }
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
            DomainUpdateResult::task(Task::done(DomainMessage::Ui(
                LibraryUiMessage::RequestFilteredPositions.into(),
            )))
        }
        LibraryUiMessage::ClearFilters => {
            bump_keep_alive(state);
            state.domains.ui.state.selected_genres.clear();
            state.domains.ui.state.selected_decade = None;
            state.domains.ui.state.selected_resolution = UiResolution::Any;
            state.domains.ui.state.selected_watch_status = UiWatchStatus::Any;
            DomainUpdateResult::task(Task::done(DomainMessage::Ui(
                LibraryUiMessage::RequestFilteredPositions.into(),
            )))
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
            let Some(TabState::Library(tab)) =
                state.tab_manager.get_tab_mut(TabId::Library(library_id))
            else {
                return DomainUpdateResult::task(Task::none());
            };
            if !tab.finish_filter_request(request_id) {
                return DomainUpdateResult::task(Task::none());
            }
            log::warn!("Sorted index fetch failed: {}", err);
            state.domains.ui.state.error_message =
                Some(format!("Unable to apply sort/filter: {}", err));
            DomainUpdateResult::task(Task::none())
        }
    }
}

#[cfg(test)]
mod filter_contract_tests {
    use super::*;
    use ferrex_model::LibraryId;
    use ferrex_player_api::testing::TestApiService;
    use futures::StreamExt;
    use std::sync::Arc;

    async fn outputs(task: Task<DomainMessage>) -> Vec<DomainMessage> {
        let mut messages = Vec::new();
        if let Some(mut stream) = iced_runtime::task::into_stream(task) {
            while let Some(action) = stream.next().await {
                if let iced_runtime::Action::Output(message) = action {
                    messages.push(message);
                }
            }
        }
        messages
    }

    #[tokio::test]
    async fn apply_and_clear_reach_server_indices_for_movies_and_series() {
        use crate::domains::ui::messages::UiMessage;
        for library_type in [LibraryType::Movies, LibraryType::Series] {
            let id = LibraryId::new();
            let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
            api.set_filtered_indices_response(vec![4, 2]);
            let mut state = State::new("http://127.0.0.1:9".into());
            state.api_service = api.clone();
            state.tab_manager.register_library(id, library_type);
            assert!(state.tab_manager.set_active_tab(TabId::Library(id)));
            state.domains.ui.state.selected_decade =
                Some(ferrex_core::player_prelude::UiDecade::Y1980s);
            let apply = outputs(
                update_library_ui(&mut state, LibraryUiMessage::ApplyFilters)
                    .task,
            )
            .await;
            assert!(matches!(
                apply.as_slice(),
                [DomainMessage::Ui(UiMessage::Library(
                    LibraryUiMessage::RequestFilteredPositions
                ))]
            ));
            let filtered = outputs(
                update_library_ui(
                    &mut state,
                    LibraryUiMessage::RequestFilteredPositions,
                )
                .task,
            )
            .await;
            assert!(
                matches!(filtered.as_slice(), [DomainMessage::Ui(UiMessage::Library(LibraryUiMessage::ApplyFilteredPositions(found, _, _, positions)))] if *found == id && positions == &[4,2])
            );
            let requests = api.filtered_indices_requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].0, id.to_uuid());
            let expected_type = match library_type {
                LibraryType::Movies => MediaTypeFilter::Movie,
                LibraryType::Series => MediaTypeFilter::Series,
            };
            assert_eq!(requests[0].1.media_type, Some(expected_type));
            assert_eq!(
                requests[0].1.year_range,
                Some(ferrex_core::api::types::filters::ScalarRange::new(
                    1980, 1989
                ))
            );
            let clear = outputs(
                update_library_ui(&mut state, LibraryUiMessage::ClearFilters)
                    .task,
            )
            .await;
            assert!(matches!(
                clear.as_slice(),
                [DomainMessage::Ui(UiMessage::Library(
                    LibraryUiMessage::RequestFilteredPositions
                ))]
            ));
            api.set_filtered_indices_response(vec![0, 1, 2, 3, 4]);
            let cleared = outputs(
                update_library_ui(
                    &mut state,
                    LibraryUiMessage::RequestFilteredPositions,
                )
                .task,
            )
            .await;
            assert!(
                matches!(cleared.as_slice(), [DomainMessage::Ui(UiMessage::Library(LibraryUiMessage::ApplyFilteredPositions(found, _, _, positions)))] if *found == id && positions == &[0,1,2,3,4]),
                "Clear must replace the old filtered result with current canonical positions"
            );
            let requests = api.filtered_indices_requests();
            assert_eq!(requests.len(), 2);
            assert!(requests[1].1.year_range.is_none());
            assert!(requests[1].1.genres.is_empty());
            assert_eq!(requests[1].1.media_type, Some(expected_type));
        }
    }
    #[tokio::test]
    async fn late_apply_reply_and_error_cannot_replace_a_newer_clear() {
        use crate::domains::ui::messages::UiMessage;
        let id = LibraryId::new();
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let mut state = State::new("http://127.0.0.1:9".into());
        state.api_service = api.clone();
        state.tab_manager.register_library(id, LibraryType::Series);
        state.tab_manager.set_active_tab(TabId::Library(id));
        api.set_filtered_indices_response(vec![1]);
        state.domains.ui.state.selected_decade =
            Some(ferrex_core::player_prelude::UiDecade::Y1980s);
        let mut older = outputs(
            update_library_ui(
                &mut state,
                LibraryUiMessage::RequestFilteredPositions,
            )
            .task,
        )
        .await;
        api.set_filtered_indices_response(vec![0, 1, 2]);
        let _ = update_library_ui(&mut state, LibraryUiMessage::ClearFilters);
        let mut newer = outputs(
            update_library_ui(
                &mut state,
                LibraryUiMessage::RequestFilteredPositions,
            )
            .task,
        )
        .await;
        let DomainMessage::Ui(UiMessage::Library(older)) = older.remove(0)
        else {
            panic!()
        };
        let older_request = match &older {
            LibraryUiMessage::ApplyFilteredPositions(_, _, request, _) => {
                *request
            }
            _ => panic!(),
        };
        let DomainMessage::Ui(UiMessage::Library(newer)) = newer.remove(0)
        else {
            panic!()
        };
        let _ = update_library_ui(&mut state, newer);
        let _ = update_library_ui(&mut state, older);
        let TabState::Library(tab) = state.tab_manager.active_tab() else {
            panic!()
        };
        assert_eq!(tab.cached_positions, Some(vec![0, 1, 2]));
        let _ = update_library_ui(
            &mut state,
            LibraryUiMessage::SortedIndexFailed(
                id,
                older_request,
                "older request failed".into(),
            ),
        );
        assert!(state.domains.ui.state.error_message.is_none());
    }
}
