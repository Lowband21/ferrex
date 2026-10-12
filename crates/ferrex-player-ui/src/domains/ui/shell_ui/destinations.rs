use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::{
        metadata::demand_planner::DemandSnapshot,
        ui::{
            channels, collections,
            tabs::{self, TabId, TabState},
            types::ViewState,
            update_handlers::{
                home_tab::{
                    emit_initial_all_tab_snapshots_combined, init_all_tab_view,
                },
                virtual_carousel_helpers,
            },
            utils::bump_keep_alive,
        },
    },
    infra::constants::layout,
    state::State,
};
use ferrex_core::player_prelude::{LibraryId, PosterSize};
use iced::{
    Task,
    widget::{operation::scroll_to, scrollable::AbsoluteOffset},
};

use super::{Destination, Scope};

/// Derive primary context without keeping another active route value.
pub(crate) fn active(state: &State) -> Option<Destination> {
    match state.domains.ui.state.view {
        ViewState::Channels => Some(Destination::Channels),
        ViewState::Library
        | ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. }
        | ViewState::EpisodeDetail { .. }
        | ViewState::CollectionDetail { .. } => {
            Some(state.domains.ui.state.scope.into())
        }
        _ => None,
    }
}

/// Helper to build a demand snapshot for a library tab
fn build_library_demand_snapshot(
    state: &State,
    lib_state: &tabs::state::LibraryTabState,
    prefetch_rows: usize,
    poster_size: PosterSize,
) -> DemandSnapshot {
    let mut visible_ids: Vec<uuid::Uuid> = Vec::new();
    let vr = lib_state.grid_state.visible_range.clone();
    if let Some(slice) = lib_state.cached_index_ids.get(vr) {
        visible_ids.extend(slice.iter().copied().filter_map(|id| {
            crate::domains::ui::utils::primary_poster_iid_for_library_media(
                state,
                lib_state.library_type,
                id,
            )
        }));
    }

    let pr = lib_state.grid_state.get_preload_range(prefetch_rows);
    let mut prefetch_ids: Vec<uuid::Uuid> = Vec::new();
    if let Some(slice) = lib_state.cached_index_ids.get(pr) {
        prefetch_ids.extend(slice.iter().copied().filter_map(|id| {
            crate::domains::ui::utils::primary_poster_iid_for_library_media(
                state,
                lib_state.library_type,
                id,
            )
        }));
    }
    prefetch_ids.retain(|id| !visible_ids.contains(id));

    let br = lib_state.grid_state.get_background_range(
        prefetch_rows,
        layout::virtual_grid::BACKGROUND_ROWS_BELOW,
    );
    let mut background_ids: Vec<uuid::Uuid> = Vec::new();
    if let Some(slice) = lib_state.cached_index_ids.get(br) {
        background_ids.extend(slice.iter().copied().filter_map(|id| {
            crate::domains::ui::utils::primary_poster_iid_for_library_media(
                state,
                lib_state.library_type,
                id,
            )
        }));
    }
    background_ids
        .retain(|id| !visible_ids.contains(id) && !prefetch_ids.contains(id));

    DemandSnapshot {
        visible_ids,
        prefetch_ids,
        background_ids,
        timestamp: std::time::Instant::now(),
        context: None,
        poster_size,
    }
}

/// Helper to restore scroll position for a library tab
fn restore_library_tab_scroll(
    state: &State,
    library_id: LibraryId,
) -> Task<DomainMessage> {
    if let Some(TabState::Library(lib_state)) =
        state.tab_manager.get_tab(TabId::Library(library_id))
    {
        let scroll_position = lib_state.grid_state.scroll_position;
        let scrollable_id = lib_state.grid_state.scrollable_id.clone();
        log::debug!(
            "Restoring scroll position {} for library {}",
            scroll_position,
            library_id
        );
        scroll_to::<DomainMessage>(
            scrollable_id,
            AbsoluteOffset {
                x: 0.0,
                y: scroll_position,
            },
        )
    } else {
        Task::none()
    }
}

/// Commit a primary destination using retained feature state.
/// Playback cancellation is performed by the shell entry before this reducer.
pub(super) fn select(
    state: &mut State,
    destination: Destination,
) -> DomainUpdateResult {
    state.domains.ui.state.collection_return = None;
    let scope = match destination {
        Destination::Home => Scope::Home,
        Destination::BrowseAll => Scope::BrowseAll,
        Destination::Browse(id) => Scope::Library(id),
        Destination::Collections => Scope::Collections,
        Destination::Channels => {
            state.domains.ui.state.view = ViewState::Channels;
            return channels::activate(state);
        }
    };
    // 1. State guard - prevent redundant work
    let current_scope = match state.domains.ui.state.scope {
        Scope::Home => Scope::Home,
        Scope::BrowseAll => Scope::BrowseAll,
        Scope::Collections => Scope::Collections,
        Scope::Library(id)
            if state.domains.ui.state.current_library_id == Some(id) =>
        {
            Scope::Library(id)
        }
        Scope::Library(_) => Scope::Home,
    };

    // Channels and detail views retain their originating library scope.
    // Selecting that tab must still return to its library view.
    if scope == current_scope
        && matches!(state.domains.ui.state.view, ViewState::Library)
    {
        log::debug!("SelectScope: Already in {:?}, short-circuiting", scope);
        return DomainUpdateResult::task(Task::none());
    }

    if scope == Scope::Home && super::super::home_rows::runtime::managed(state) {
        super::super::home_rows::runtime::start_visit(state);
    }
    crate::domains::ui::library_ui::query_state::capture(state);
    state.domains.ui.state.scope = scope;
    state.domains.ui.state.current_library_id = scope.lib_id();
    state.domains.ui.state.view = ViewState::Library;

    // 3. Tab management with scroll restoration
    let tab_id = scope.to_tab_id();
    let scaled_layout = &state.domains.ui.state.scaled_layout;
    state.tab_manager.set_active_tab_with_scroll(
        tab_id,
        &mut state.domains.ui.state.scroll_manager,
        state.window_size.width,
        scaled_layout,
    );
    crate::domains::ui::library_ui::query_state::project(state);

    // 4. Scope-specific initialization
    let mut tasks = vec![
        crate::domains::ui::views::library_surface::load_preferences(state),
    ];
    let mut events = vec![];

    match scope {
        Scope::BrowseAll => {
            crate::domains::ui::library_ui::all_libraries::invalidate(state);
            use crate::domains::ui::views::library_surface::{
                SurfaceId, retained_mut,
            };
            let surface = retained_mut(state).surface_mut(SurfaceId::BrowseAll);
            tasks.push(scroll_to::<DomainMessage>(
                surface.scroll_id.clone(),
                AbsoluteOffset {
                    x: 0.0,
                    y: surface.scroll_y,
                },
            ));
            bump_keep_alive(state);
        }
        Scope::Home => {
            log::info!("Scope changed to Curated (Home libraries)");

            // Initialize Home tab view
            init_all_tab_view(state);
            emit_initial_all_tab_snapshots_combined(state);

            // Build focus order for Home view
            let ordered = tabs::ordered_keys_for_home(state);
            if let Some(TabState::Home(all_state)) =
                state.tab_manager.get_tab_mut(TabId::Home)
            {
                all_state.focus.ordered_keys = ordered;
                if all_state.focus.active_carousel.is_none() {
                    all_state.focus.active_carousel =
                        all_state.focus.ordered_keys.first().cloned();
                }
                // Sync carousel keyboard focus
                if let Some(key) = all_state.focus.active_carousel.clone() {
                    state
                        .domains
                        .ui
                        .state
                        .carousel_focus
                        .set_keyboard_active(Some(key));
                }
            }

            // Restore carousel scroll positions
            let restore_task = virtual_carousel_helpers::
                restore_all_tab_carousel_scroll_positions(state)
                .map(DomainMessage::Ui);
            tasks.push(restore_task);

            // Sync the background's deterministic noise anchoring to the current Home scroll inputs.
            // - Vertical offset comes from the Home view's main scrollable
            // - Horizontal offset comes from the active carousel (if any), using persisted state when available
            let (home_scroll_y, active_carousel_key) =
                match state.tab_manager.get_tab(TabId::Home) {
                    Some(TabState::Home(all_state)) => (
                        all_state.focus.scroll_y,
                        all_state.focus.active_carousel.clone(),
                    ),
                    _ => (0.0, None),
                };
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_vertical_scroll_px(home_scroll_y);
            if let Some(key) = active_carousel_key
                && let Some(saved) = state
                    .domains
                    .ui
                    .state
                    .scroll_manager
                    .get_carousel_scroll(&key)
            {
                state
                    .domains
                    .ui
                    .state
                    .background_shader_state
                    .set_horizontal_scroll_px(saved.scroll_x);
            } else {
                state
                    .domains
                    .ui
                    .state
                    .background_shader_state
                    .set_horizontal_scroll_px(0.0);
            }

            // Emit cross-domain event
            events.push(CrossDomainEvent::LibrarySelectHome);

            // Keep UI alive for poster fetching
            bump_keep_alive(state);
        }

        Scope::Collections => {
            log::info!("Scope changed to Collections");

            tasks.push(collections::ensure_collections_loaded(state));
            tasks.push(collections::restore_collections_scroll(state));

            let restored_y = state
                .domains
                .ui
                .state
                .scroll_manager
                .get_tab_scroll(&TabId::Collections)
                .map(|s| s.position)
                .unwrap_or(0.0);
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_horizontal_scroll_px(0.0);
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_vertical_scroll_px(restored_y);
        }

        Scope::Library(lib_id) => {
            log::info!("Scope changed to Library({})", lib_id);

            // Emit demand snapshot for visible items
            if let Some(handle) =
                state.domains.metadata.state.planner_handle.as_ref()
                && let Some(TabState::Library(lib_state)) =
                    state.tab_manager.get_tab(TabId::Library(lib_id))
            {
                let prefetch_rows = state.runtime_config.prefetch_rows_above();
                let poster_size =
                    state.domains.settings.display.library_poster_quality;
                let snapshot = build_library_demand_snapshot(
                    state,
                    lib_state,
                    prefetch_rows,
                    poster_size,
                );
                handle.send(snapshot);
            }

            // Restore tab scroll position
            let scroll_task = restore_library_tab_scroll(state, lib_id);
            tasks.push(scroll_task);

            // Sync background offsets immediately, since programmatic `scroll_to` restores
            // do not necessarily emit `on_scroll` viewport callbacks.
            let tab_id = TabId::Library(lib_id);
            let restored_y = state
                .domains
                .ui
                .state
                .scroll_manager
                .get_tab_scroll(&tab_id)
                .map(|s| s.position)
                .unwrap_or(0.0);
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_horizontal_scroll_px(0.0);
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_vertical_scroll_px(restored_y);

            // Emit cross-domain event
            events.push(CrossDomainEvent::LibrarySelected(lib_id));
        }
    }

    // 5. Refresh active tab content
    state.tab_manager.refresh_active_tab();
    if let Some(id) = scope.lib_id() {
        tasks.push(crate::domains::ui::library_ui::query_state::reapply(
            state, id,
        ));
    }

    // 6. Trigger view model update for media-backed tabs.
    if !matches!(scope, Scope::Collections | Scope::BrowseAll) {
        tasks.push(Task::done(DomainMessage::Ui(
            crate::domains::ui::view_model_ui::ViewModelMessage::UpdateViewModelFilters.into()
        )));
    }

    // 7. Log diagnostic
    log::trace!(
        "SelectScope completed: tab={:?}, events={:?}",
        tab_id,
        events
    );

    DomainUpdateResult::with_events(Task::batch(tasks), events)
}
