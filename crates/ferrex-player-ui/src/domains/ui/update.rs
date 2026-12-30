use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::{
        background_ui::update_background_ui, feedback_ui::update_feedback_ui,
        header_ui::update_header_ui, interaction_ui::update_interaction_ui,
        library_ui::update_library_ui, menu::poster_menu_update,
        messages::UiMessage,
        motion_controller::messages::MotionMessage as KineticMotionMessage,
        playback_ui::update_playback_ui, settings_ui::update_settings_ui,
        shell_ui::update_shell_ui,
        update_handlers::handle_virtual_carousel_message,
        update_handlers::home_focus, view_model_ui::update_view_model_ui,
        views::virtual_carousel::VirtualCarouselMessage as VCM,
        window_ui::update_window_ui,
    },
    state::State,
};

use iced::Task;
use std::time::Instant;

pub fn update_ui(state: &mut State, message: UiMessage) -> DomainUpdateResult {
    if state.domains.ui.state.artwork.editor.is_none()
        && matches!(
            &message,
            UiMessage::Collections(
                super::collections::CollectionsMessage::Refresh
                    | super::collections::CollectionsMessage::Retry
            ) | UiMessage::Channels(super::channels::ChannelsMessage::Refresh)
                | UiMessage::Channels(
                    super::channels::ChannelsMessage::Personal(
                        super::channels::authoring::personal::Message::Refresh
                        | super::channels::authoring::personal::Message::Load
                    )
                )
        )
    {
        if matches!(&message, UiMessage::Channels(_)) {
            super::channels::programme_art::refresh(state);
        }
        let _ = super::artwork::update(state, super::artwork::Message::Reload);
    }
    // Collection save learns the session before any update or delivered result (I2).
    super::bulk_watch::synchronize(state);
    let connections = super::connections::synchronize(state);
    let synced = super::collection_save::sync_account(state);
    super::sharing::synchronize(state);
    let channel_changed =
        matches!(&message, UiMessage::Channels(_) | UiMessage::Sharing(_));
    let mut result = update_ui_inner(state, message);
    super::sharing::synchronize(state);
    result.task = Task::batch([
        synced.task,
        connections,
        super::connections::synchronize(state),
        result.task,
        super::artwork::synchronize(state),
        super::channels::programme_art::synchronize(state, channel_changed),
    ]);
    super::bulk_watch::synchronize(state);
    result.events.extend(synced.events);
    result
}
fn update_ui_inner(
    state: &mut State,
    message: UiMessage,
) -> DomainUpdateResult {
    if matches!(
        message,
        UiMessage::Shell(super::shell_ui::UiShellMessage::NavigateBack)
    ) {
        if state.domains.ui.state.connections.active() {
            return super::connections::update(
                state,
                super::connections::Message::Back,
            );
        }
        if state.domains.player.state.story.open
            && matches!(
                state.domains.ui.state.view,
                super::types::ViewState::Player
            )
        {
            return crate::domains::player::update::update_player(
                state,
                crate::domains::player::messages::PlayerMessage::NavigateBack,
            );
        }
        if super::catalog::handles_back(state) {
            return super::catalog::back(state);
        }
        if state.domains.player.state.untitled.is_some()
            && matches!(
                state.domains.ui.state.view,
                super::types::ViewState::VideoError { .. }
            )
        {
            return crate::domains::player::update::update_player(
                state,
                crate::domains::player::messages::PlayerMessage::NavigateBack,
            );
        }
    }
    if state.domains.ui.state.sharing.is_some()
        && matches!(
            &message,
            UiMessage::Shell(super::shell_ui::UiShellMessage::NavigateBack)
        )
    {
        return super::sharing::update(state, super::sharing::Message::Close);
    }
    if let Some(selection) = super::bulk_watch::intercept(state, &message) {
        return super::bulk_watch::update(state, selection);
    }
    // What the window says of itself passes by the artwork editor. It loses
    // the focus to the file chooser, and gets it back.
    if state.domains.ui.state.artwork.editor.is_some()
        && let UiMessage::Shell(shell) = &message
        && !super::artwork::remote::routes_input(shell)
    {
        if !super::artwork::remote::active(state) {
            return super::artwork::update(
                state,
                super::artwork::Message::Close,
            );
        }
        // Only an explicit Back can dismiss a field or offer to discard its
        // pending changes.
        return if matches!(shell, super::shell_ui::UiShellMessage::NavigateBack)
        {
            super::artwork::remote::back(state)
        } else {
            DomainUpdateResult::task(Task::none())
        };
    }
    super::views::tenfoot::components::navigation::capture_action(
        state, &message,
    );
    if let UiMessage::CollectionSave(
        super::collection_save::CollectionSaveMessage::OpenFromPoster(
            media,
            poster,
        ),
    ) = &message
        && let Some(super::views::tenfoot::Route::Browse(library_id)) =
            super::views::tenfoot::route(state)
    {
        let key = super::views::library_surface::MediaKey {
            library_id,
            media_id: *media,
        };
        if *poster == super::views::tenfoot::browse::poster_key(key)
            && !state.domains.ui.state.collection_save.is_busy()
        {
            let request = super::library_ui::browse_actions::Message::Start(
                key,
                super::library_ui::browse_actions::Action::Save,
            );
            super::views::tenfoot::components::navigation::capture_action(
                state,
                &UiMessage::Library(
                    super::library_ui::LibraryUiMessage::BrowseAction(
                        request.clone(),
                    ),
                ),
            );
            return super::library_ui::browse_actions::update(state, request);
        }
    }
    match message {
        UiMessage::Remote(message) => {
            DomainUpdateResult::task(crate::remote::update(state, message))
        }
        UiMessage::FrameTick(now) => update_frame_tick(state, now),
        UiMessage::Shell(shell_msg) => update_shell_ui(state, shell_msg),
        UiMessage::Interaction(interaction_msg) => {
            update_interaction_ui(state, interaction_msg)
        }
        UiMessage::Library(library_msg) => {
            update_library_ui(state, library_msg)
        }
        UiMessage::Feedback(feedback_msg) => {
            update_feedback_ui(state, feedback_msg)
        }
        UiMessage::Channels(msg) => super::channels::update(state, msg),
        UiMessage::Artwork(msg) => super::artwork::update(state, msg),
        UiMessage::Sharing(msg) => super::sharing::update(state, msg),
        UiMessage::Catalog(msg) => super::catalog::update(state, msg),
        UiMessage::Cut(msg) => crate::domains::player::cut::update(state, msg),
        UiMessage::Story(msg) => {
            crate::domains::player::story::update(state, msg)
        }
        UiMessage::BulkWatch(msg) => super::bulk_watch::update(state, msg),
        UiMessage::Connections(msg) => super::connections::update(state, msg),
        UiMessage::Exploration(msg) => super::exploration::update(state, msg),
        UiMessage::SearchSession(msg) => {
            super::search_sessions::update(state, msg)
        }
        UiMessage::CollectionSave(msg) => {
            super::collection_save::update(state, msg)
        }
        UiMessage::Collections(collections_msg) => {
            crate::domains::ui::collections::update_collections_ui(
                state,
                collections_msg,
            )
        }
        UiMessage::Window(window_msg) => update_window_ui(state, window_msg),
        UiMessage::Header(header_msg) => update_header_ui(state, header_msg),
        UiMessage::VirtualCarousel(vc_msg) => DomainUpdateResult::task(
            handle_virtual_carousel_message(state, vc_msg)
                .map(DomainMessage::Ui),
        ),
        UiMessage::TenFootHome(tenfoot_msg) => {
            crate::domains::ui::views::tenfoot::home::update_tenfoot_home(
                state,
                tenfoot_msg,
            )
        }
        UiMessage::TenFootDetail(tenfoot_msg) => {
            crate::domains::ui::views::tenfoot::detail::update_tenfoot_detail(
                state,
                tenfoot_msg,
            )
        }
        UiMessage::Background(background_msg) => {
            update_background_ui(state, background_msg)
        }
        UiMessage::PosterMenu(menu_msg) => poster_menu_update(state, menu_msg),
        UiMessage::ViewModels(view_model_msg) => {
            update_view_model_ui(state, view_model_msg)
        }
        UiMessage::Playback(play_msg) => update_playback_ui(state, play_msg),
        UiMessage::DetailActivate(tap) => {
            super::views::detail::page::activate(state, *tap)
        }
        #[cfg(feature = "debug-cache-overlay")]
        UiMessage::CacheOverlayTick => {
            let image_service = state.image_service.clone();
            let disk_cache = state.disk_image_cache.clone();
            let ram_max_bytes =
                state.runtime_config.image_cache_ram_max_bytes();
            let disk_max_bytes =
                state.runtime_config.image_cache_disk_max_bytes();
            let disk_ttl_days =
                state.runtime_config.image_cache_disk_ttl_days();

            let task = Task::perform(
                crate::domains::ui::views::cache_debug_overlay::sample_cache_overlay(
                    image_service,
                    disk_cache,
                    ram_max_bytes,
                    disk_max_bytes,
                    disk_ttl_days,
                ),
                UiMessage::CacheOverlayUpdated,
            )
            .map(DomainMessage::Ui);
            DomainUpdateResult::task(task)
        }
        #[cfg(feature = "debug-cache-overlay")]
        UiMessage::CacheOverlayUpdated(sample) => {
            state.domains.ui.state.cache_overlay_sample = Some(sample);
            DomainUpdateResult::task(Task::none())
        }
        UiMessage::NoOp => DomainUpdateResult::task(Task::none()),
        UiMessage::Settings(settings_ui_message) => {
            update_settings_ui(state, settings_ui_message)
        }
    }
}

fn update_frame_tick(state: &mut State, now: Instant) -> DomainUpdateResult {
    let mut tasks: Vec<Task<DomainMessage>> = Vec::new();
    let mut events = Vec::new();

    // ========== KINETIC GRID SCROLLING ==========
    if state.domains.ui.state.motion_controller.is_active() {
        let task = crate::domains::ui::motion_controller::update::update(
            state,
            KineticMotionMessage::Tick(now),
        )
        .map(DomainMessage::Ui);
        tasks.push(task);
    }

    // ========== HOME TAB VERTICAL FOCUS ANIMATION ==========
    let in_all_curated = !state.interface_mode.is_tenfoot()
        && !state.domains.search.state.presentation.is_open()
        && matches!(
            state.domains.ui.state.scope,
            crate::domains::ui::shell_ui::Scope::Home
        )
        && matches!(
            state.tab_manager.active_tab_id(),
            crate::domains::ui::tabs::TabId::Home
        );
    if in_all_curated
        && let Some(crate::domains::ui::tabs::TabState::Home(all_state)) = state
            .tab_manager
            .get_tab(crate::domains::ui::tabs::TabId::Home)
        && super::home_rows::runtime::active(state)
        && all_state.focus.vertical_animator.needs_frame()
    {
        tasks.push(
            home_focus::handle_home_focus_tick(state, now)
                .map(DomainMessage::Ui),
        );
    }

    // ========== CAROUSEL MOTION (HORIZONTAL + SNAPPING) ==========
    if super::update_handlers::moving_carousels(state)
        .next()
        .is_some()
    {
        tasks.push(
            handle_virtual_carousel_message(state, VCM::MotionTick(now))
                .map(DomainMessage::Ui),
        );
    }

    // ========== BACKGROUND + POSTER MENU TRANSITIONS ==========
    // When keep-alive is active, or any transitions are running, tick transitions.
    // `update_background_ui` further gates work internally.
    let poster_anim_active = super::menu::needs_animation_frame(
        now,
        state.domains.ui.state.poster_anim_active_until,
        state.domains.ui.state.poster_menu_states.values(),
    );

    let shader_state = &state.domains.ui.state.background_shader_state;
    let transitions_active = shader_state.color_transitions.is_transitioning()
        || shader_state.backdrop_transitions.is_transitioning()
        || shader_state.gradient_transitions.is_transitioning();

    if poster_anim_active || transitions_active {
        let res = update_background_ui(
            state,
            crate::domains::ui::background_ui::BackgroundMessage::UpdateTransitions,
        );
        tasks.push(res.task);
        events.extend(res.events);
    }

    // FrameTick also functions as a minimal keep-alive: even if no work is required
    // during this particular frame, the message itself keeps the UI repainting.
    DomainUpdateResult::with_events(Task::batch(tasks), events)
}
