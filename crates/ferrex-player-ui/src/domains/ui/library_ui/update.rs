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

fn loaded_page(
    state: &mut State,
    library: Option<ferrex_core::player_prelude::LibraryId>,
    request: uuid::Uuid,
    authority: crate::common::messages::ContentTaskAuthority,
    page: Result<
        ferrex_player_api::catalog_indices::BrowsePage,
        ferrex_player_api::catalog_indices::IndexReadError,
    >,
) -> DomainUpdateResult {
    let (result, first) = match page {
        Ok(page) => (Ok(page.index), page.first_cards),
        Err(error) => (Err(error), None),
    };
    let stale = super::all_libraries::newer_policy(&result, &authority);
    let loaded = match library {
        Some(id) => {
            super::scoped_indices::loaded(state, id, request, authority, result)
        }
        None => super::all_libraries::loaded(state, request, authority, result),
    };
    if let Some(cards) = first {
        super::super::views::library_surface::card_summaries::install_first(
            state, request, cards,
        );
    }
    DomainUpdateResult::task(Task::batch([stale, loaded]))
}

pub fn update_library_ui(
    state: &mut State,
    message: LibraryUiMessage,
) -> DomainUpdateResult {
    let result = match message {
        LibraryUiMessage::IndexRetry(retry) => DomainUpdateResult::task(super::index_retry::ready(state, retry)),
        LibraryUiMessage::HomeRows(value) => DomainUpdateResult::task(super::super::home_rows::runtime::update(state, value)),
        LibraryUiMessage::HomeAction(value) => return super::super::home_rows::actions::update(state, value),
        LibraryUiMessage::BrowseAction(value) => return super::browse_actions::update(state, value),
        LibraryUiMessage::CatalogueBootstrap(value) => DomainUpdateResult::task(crate::domains::ui::views::library_surface::catalogue_bootstrap::update(state, value)),
        LibraryUiMessage::ScopedIndexLoaded(id, request, authority, result) => {
            loaded_page(state, Some(id), request, authority, result)
        }
        LibraryUiMessage::CardSummaries(value) => {
            let summaries = crate::domains::ui::views::library_surface::card_summaries::update(state, value);
            let presentation = crate::domains::ui::collections::presentation_changed(state);
            DomainUpdateResult::task(Task::batch([summaries, presentation]))
        },
        LibraryUiMessage::BrowseControls(message) => {
            return crate::domains::ui::views::browse_controls::update(
                state, message,
            );
        }
        LibraryUiMessage::RetryAllLibraryReference(media) => {
            DomainUpdateResult::task(super::all_libraries::hydration::retry(
                state, media,
            ))
        }
        LibraryUiMessage::AllLibraryReferencesLoaded(flight, result) => {
            DomainUpdateResult::task(super::all_libraries::hydration::loaded(
                state, flight, result,
            ))
        }
        LibraryUiMessage::RetryAllLibraries => {
            DomainUpdateResult::task(super::all_libraries::retry(state))
        }
        LibraryUiMessage::AllLibrariesLoaded(request, authority, result) => {
            loaded_page(state, None, request, authority, result)
        }
        LibraryUiMessage::BeginBrowseSave => {
            let Some(capture) = query_state::capture_browse_save(state) else {
                return DomainUpdateResult::task(Task::none());
            };
            // Capture and authoring run in one reducer turn: no queued message
            // can substitute a newer draft or another account between them.
            return crate::domains::ui::collections::update_collections_ui(state,
                crate::domains::ui::collections::CollectionsMessage::BeginBrowseSave(capture.input));
        }
        LibraryUiMessage::ViewPreferencesLoaded(request, generation, result) => {
            use crate::domains::ui::views::library_surface::PreferenceLoadState;
            let surfaces = crate::domains::ui::views::library_surface::retained_mut(state);
            if !matches!(surfaces.preference_load, PreferenceLoadState::Pending { request: pending, generation: captured } if pending == request && captured == generation) {
                return DomainUpdateResult::task(Task::none());
            }
            surfaces.preference_load = PreferenceLoadState::Ready;
            if generation == surfaces.preference_generation {
                match result {
                    Ok(preferences) => surfaces.preferences = preferences,
                    Err(error) => {
                        surfaces.preference_error = Some(error.clone());
                        surfaces.preference_load = PreferenceLoadState::Failed(error);
                    }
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
            let folder = state.domains.settings.folder.clone();
            let scroll =
                crate::domains::ui::views::library_surface::change_browse_mode(
                    state, id, mode,
                );
            let surfaces =
                crate::domains::ui::views::library_surface::retained_mut(state);
            surfaces.preferences.set(id, mode);
            surfaces.surface_mut(id);
            surfaces.preference_load = crate::domains::ui::views::library_surface::PreferenceLoadState::Ready;
            surfaces.preference_generation += 1;
            let generation = surfaces.preference_generation;
            let preferences = surfaces.preferences.clone();
            let sequence=crate::domains::ui::views::library_surface::preferences::next_write();
            DomainUpdateResult::task(Task::batch([scroll,Task::perform(crate::domains::ui::views::library_surface::preferences::save(folder,preferences,sequence), move|result|crate::common::messages::DomainMessage::Ui(LibraryUiMessage::ViewPreferencesSaved(generation,result).into()))]))
        }
        LibraryUiMessage::Cursor(message) => DomainUpdateResult::task(
            crate::domains::ui::views::library_surface::cursor::update(state, message),
        ),
        LibraryUiMessage::SurfaceScrolled(id, viewport) => {
            crate::domains::ui::views::library_surface::retained_mut(state)
                .surface_mut(id)
                .scrolled(viewport);
            DomainUpdateResult::task(Task::none())
        }
        LibraryUiMessage::SetSortBy(sort_by) => {
            if state.domains.ui.state.sort_by == sort_by {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.sort_order = sort_by.default_order();
            bump_keep_alive(state);
            if state.domains.ui.state.scope
                == crate::domains::ui::shell_ui::Scope::BrowseAll
            {
                state.domains.ui.state.sort_by = sort_by;
                return DomainUpdateResult::task(super::all_libraries::submit(
                    state, false,
                ));
            }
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
                let prefetch_rows = layout::virtual_grid::PREFETCH_ROWS_ABOVE;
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
        LibraryUiMessage::SetSortOrder(order) => {
            if state.domains.ui.state.sort_order == order {
                return DomainUpdateResult::task(Task::none());
            }
            update_library_ui(state, LibraryUiMessage::ToggleSortOrder)
        }
        LibraryUiMessage::ToggleSortOrder => {
            if state.domains.ui.state.scope
                == crate::domains::ui::shell_ui::Scope::BrowseAll
            {
                state.domains.ui.state.sort_order =
                    match state.domains.ui.state.sort_order {
                        SortOrder::Ascending => SortOrder::Descending,
                        SortOrder::Descending => SortOrder::Ascending,
                    };
                return DomainUpdateResult::task(super::all_libraries::submit(
                    state, false,
                ));
            }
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
                let prefetch_rows = layout::virtual_grid::PREFETCH_ROWS_ABOVE;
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
                if !lib_state.query.in_flight.as_ref().is_some_and(|pending| {
                    pending.request == request_id
                        && ferrex_core::query::filtering::hash_filter_spec(
                            &pending.filters,
                        ) == cache_key
                }) {
                    return DomainUpdateResult::task(Task::none());
                }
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
                let accepted = lib_state.query.in_flight.take();
                if !lib_state
                    .apply_sorted_positions(&positions, Some(cache_key))
                {
                    lib_state.query.needs_reapply = true;
                    return DomainUpdateResult::task(Task::none());
                }
                lib_state.query.applied = accepted;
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
                        layout::virtual_grid::PREFETCH_ROWS_ABOVE;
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
        LibraryUiMessage::ToggleFilterContentRating(label) => {
            let ratings = &mut state.domains.ui.state.selected_content_ratings;
            if let Some(index) = ratings.iter().position(|r| r == label) {
                ratings.remove(index);
            } else {
                ratings.push(label.to_owned());
                ratings.sort_unstable();
            }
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
            state.domains.ui.state.selected_content_ratings.clear();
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
            tab.query.in_flight = None;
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
            Some(ferrex_player_api::testing::stubs::api::access_receipt(
                ferrex_core::domain::content_access::ContentAccessSnapshot {
                    account_id,
                    server_id: uuid::Uuid::new_v4(),
                    policy_revision: 1,
                    corpus_revision: 1,
                    permitted_library_ids: vec![id],
                    verified_at: now,
                    expires_at: now + chrono::Duration::hours(1),
                },
            ));
        crate::connection::testing::bind(&mut state);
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
        ferrex_player_api::testing::stubs::api::edit_receipt(
            state.content_access.as_mut().unwrap(),
            |a| a.policy_revision += 1,
        );
        crate::connection::testing::bind(&mut state);
        let _ = update_library_ui(&mut state, reply);
        let TabState::Library(tab) = state.tab_manager.active_tab() else {
            panic!()
        };
        assert_eq!(tab.cached_positions, Some(vec![0, 1, 2]));
    }
    #[tokio::test]
    async fn browse_save_captures_only_installed_query_and_original_caller() {
        use crate::domains::ui::{shell_ui::Scope, types::ViewState};
        use ferrex_core::player_prelude::Library;
        let (mut state, api, id) = fixture(LibraryType::Movies).await;
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.user_permissions =
            Some(ferrex_core::domain::users::rbac::UserPermissions {
                user_id: state.content_access.as_ref().unwrap().account_id,
                ..Default::default()
            });
        state.domains.ui.state.scope = Scope::Library(id);
        state.domains.ui.state.view = ViewState::Library;
        state.domains.ui.state.current_library_id = Some(id);
        api.set_filtered_indices_response(vec![]);
        drop(update_library_ui(
            &mut state,
            LibraryUiMessage::SetFilterDecade(UiDecade::Y1980s),
        ));
        let response = output(
            update_library_ui(&mut state, LibraryUiMessage::ApplyFilters).task,
        )
        .await;
        assert!(query_state::capture_browse_save(&state).is_none());
        // A successful HTTP reply without a hydrated repository did not install a view.
        drop(update_library_ui(&mut state, response));
        assert!(query_state::capture_browse_save(&state).is_none());
        let library = Library {
            id,
            name: "Applied query fixture".into(),
            library_type: LibraryType::Movies,
            paths: vec![],
            scan_interval_minutes: 60,
            last_scan: None,
            enabled: true,
            auto_scan: false,
            watch_for_changes: false,
            analyze_on_scan: false,
            max_retry_attempts: 3,
            movie_ref_batch_size: Default::default(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            media: None,
        };
        *state.media_repo.write() = Some(
            ferrex_player_repository::MediaRepo::new(
                rkyv::to_bytes::<rkyv::rancor::Error>(&vec![library]).unwrap(),
            )
            .unwrap(),
        );
        let response = output(
            update_library_ui(&mut state, LibraryUiMessage::ApplyFilters).task,
        )
        .await;
        let mut wrong_hash = response.clone();
        if let LibraryUiMessage::ApplyFilteredPositions(_, hash, _, _) =
            &mut wrong_hash
        {
            *hash ^= 1;
        }
        drop(update_library_ui(&mut state, wrong_hash));
        assert!(query_state::capture_browse_save(&state).is_none());
        drop(update_library_ui(&mut state, response));
        let accepted =
            query_state::capture_browse_save(&state).expect("installed query");
        assert!(accepted.authority.is_current(&state));
        drop(update_library_ui(
            &mut state,
            LibraryUiMessage::SetFilterDecade(UiDecade::Y1990s),
        ));
        let pending = output(
            update_library_ui(&mut state, LibraryUiMessage::ApplyFilters).task,
        )
        .await;
        let LibraryUiMessage::ApplyFilteredPositions(_, _, request, _) =
            pending
        else {
            panic!()
        };
        for fail in [false, true] {
            if fail {
                drop(update_library_ui(
                    &mut state,
                    LibraryUiMessage::SortedIndexFailed(
                        id,
                        request,
                        "fixture failure".into(),
                    ),
                ));
            }
            let captured = query_state::capture_browse_save(&state)
                .expect("old view still installed");
            assert_eq!(captured.request, accepted.request);
            let ferrex_player_api::collection_authoring::BrowseCollectionInput::LibraryControls { library_id, filters } = captured.input else { panic!() };
            assert_eq!(library_id, id);
            assert_eq!(
                filters.year_range,
                Some(ferrex_core::api::types::ScalarRange::new(1980, 1989))
            );
        }
        // The captured origin names the Library root frame it was taken on.
        assert_eq!(
            accepted.origin.caller,
            state.domains.ui.state.navigation.caller()
        );
        assert_eq!(state.domains.ui.state.scope, Scope::Library(id));
        state.api_service = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        crate::connection::testing::bind(&mut state);
        assert!(
            query_state::capture_browse_save(&state).is_none(),
            "API replacement must fence captured query"
        );
    }
}
