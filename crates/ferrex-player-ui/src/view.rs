//! Root-level view composition

use crate::common::messages::DomainMessage;
use crate::domains::ui::interaction_ui::InteractionMessage;
use crate::domains::ui::theme;
use crate::domains::ui::types::ViewState;
use crate::domains::ui::views::admin::{
    view_admin_dashboard, view_admin_users,
    view_library_maintenance_confirmation, view_library_management,
};
use crate::domains::ui::views::auth::view_auth;
use crate::domains::ui::views::collection_save::view_collection_save;
use crate::domains::ui::views::collections::view_collection_detail;
#[cfg(test)]
use crate::domains::ui::views::detail::DetailTheaterPlateRect;
use crate::domains::ui::views::detail::{
    DetailArtAspect, DetailLayoutInput, DetailTheaterPlateLayout,
    solve_detail_layout,
};
use crate::domains::ui::views::header::view_header;
use crate::domains::ui::views::library::view_library;
use crate::domains::ui::views::movies::view_movie_detail;
use crate::domains::ui::views::settings::view_unified_settings;
use crate::domains::ui::views::tenfoot::{
    detail::{is_tenfoot_detail_route, view_tenfoot_detail},
    home::view_tenfoot_home,
    player_overlay::{
        view_loading_status as view_tenfoot_loading_status,
        view_player as view_tenfoot_player,
    },
};
use crate::domains::ui::views::tv::{
    view_episode_detail, view_season_detail, view_series_detail,
};
use crate::domains::ui::views::{view_loading_video, view_video_error};
use crate::domains::ui::widgets::BackgroundEffect;
use crate::domains::{player, ui};
use crate::infra::shader_widgets::background::{
    TheaterPlateGeometry, TheaterPlateScene,
};
use crate::state::State;
use ferrex_core::player_prelude::{
    EpisodeSize, ImageRequest, ImageSize, Media, MediaID, TheaterPlateColor,
    TheaterPlateViewport, theater_plate_backdrop_size_for_viewport,
};
use iced::widget::{Space, Stack, button, column, container, scrollable, text};
use iced::{Element, Font, Length, Theme};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view(
    state: &State,
    window_id: iced::window::Id,
) -> Element<'_, DomainMessage, Theme, iced::Renderer> {
    container(view_content(state, window_id))
        .id(crate::common::input_focus::scope_id(
            window_id,
            state.focus.input_generation(),
        ))
        .into()
}

fn view_content(
    state: &State,
    window_id: iced::window::Id,
) -> Element<'_, DomainMessage> {
    if state.endpoint.retiring {
        let sizes = &state.domains.ui.state.size_provider;
        let mut content = column![
            text(if state.endpoint.draining() {
                "Changing server…"
            } else {
                "Connecting…"
            })
            .size(sizes.scale_font(28.0))
        ]
        .spacing(16.0 * sizes.scale);
        if let Some(error) = state
            .endpoint
            .error
            .as_deref()
            .filter(|error| !error.trim().is_empty())
        {
            content = content.push(text(error).size(sizes.scale_font(22.0)));
        }
        return container(content)
            .padding(32.0 * sizes.scale)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into();
    }

    if state.interface_mode.is_tenfoot()
        && state
            .windows
            .get(crate::domains::ui::windows::WindowKind::Main)
            == Some(window_id)
        && crate::domains::ui::views::tenfoot::access::server_editing(state)
    {
        return crate::domains::ui::views::tenfoot::access::view(state);
    }
    // Rendering also checks the deadline; queued timer cleanup cannot extend
    // the offline browsing allowance or expose a previous account's content.
    if state.is_authenticated
        && state.content_access.as_ref().is_none_or(|snapshot| {
            !snapshot.is_current_at(ferrex_model::chrono::Utc::now())
                || !matches!(&state.domains.auth.state.auth_flow,
                    ferrex_player_auth::types::AuthenticationFlow::Authenticated { user, .. }
                    if user.id == snapshot.account_id)
        })
    {
        return container(column![
            text("Reconnecting to your library…"),
            button(text("Sign out"))
                .on_press(DomainMessage::Auth(ferrex_player_auth::messages::AuthMessage::Logout))
                .style(theme::Button::Secondary.style()),
        ].spacing(16).align_x(iced::Alignment::Center))
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into();
    }

    // Dedicated Search window content
    if state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Search)
        .is_some_and(|id| id == window_id)
    {
        let content = if state.interface_mode.is_tenfoot() {
            crate::domains::ui::views::tenfoot::search::view(state)
        } else {
            crate::domains::ui::views::components::view_search_window(state)
        };
        return if state.interface_mode.is_tenfoot() {
            crate::domains::ui::shell_ui::remote_scope::search(state, content)
        } else {
            content
        };
    }
    if state.windows.is_player_overlay_window(window_id) {
        // A dedicated native-root overlay renders no library shell, header, or
        // background scene. Its surface consists solely of player controls,
        // status plates, and the transparent native-video slot region.
        return crate::domains::ui::channels::with_player_recovery(
            state,
            view_player(state, Some(window_id)).map(DomainMessage::Player),
        );
    }
    // debug timing disabled in tests to simplify renderer unification
    // Check for first-run setup
    // Check authentication state
    if !state.is_authenticated {
        let auth_content = if state.interface_mode.is_tenfoot() {
            crate::domains::ui::views::tenfoot::access::view(state)
        } else {
            view_auth(
                state,
                &state.domains.auth.state.auth_flow,
                state.domains.auth.state.user_permissions.as_ref(),
            )
            .map(DomainMessage::from)
        };

        // Extend the background shader to auth views with a simple gradient
        let mut bg_shader = state
            .domains
            .ui
            .state
            .background_shader_state
            .build_shader(&state.domains.ui.state.view);

        bg_shader = bg_shader.effect(BackgroundEffect::Gradient);

        let bg_shader_element: Element<ui::messages::UiMessage> =
            bg_shader.into();
        let bg_shader_mapped: Element<DomainMessage> =
            bg_shader_element.map(DomainMessage::from);

        return Stack::new()
            .push(bg_shader_mapped)
            .push(auth_content)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }

    // Get the view content. In 10-foot mode, authenticated shell-like
    // views converge on the TV Home surface while detail/player paths keep
    // their dedicated routes.
    let tenfoot_home_active =
        crate::domains::ui::views::tenfoot::is_home(state);
    let tenfoot_detail_active = is_tenfoot_detail_route(state);
    let content = if tenfoot_home_active {
        view_tenfoot_home(state).map(DomainMessage::from)
    } else if tenfoot_detail_active {
        view_tenfoot_detail(state).map(DomainMessage::from)
    } else if let Some(route) = crate::domains::ui::views::tenfoot::route(state)
        .filter(|route| {
            matches!(
                route,
                crate::domains::ui::views::tenfoot::Route::Browse(_)
                    | crate::domains::ui::views::tenfoot::Route::Collections
                    | crate::domains::ui::views::tenfoot::Route::Collection(_)
                    | crate::domains::ui::views::tenfoot::Route::Channels
                    | crate::domains::ui::views::tenfoot::Route::Search
                    | crate::domains::ui::views::tenfoot::Route::Settings
                    | crate::domains::ui::views::tenfoot::Route::Management(_)
            )
        })
    {
        use crate::domains::ui::views::tenfoot::{self, Route};
        match route {
            Route::Browse(_) => {
                tenfoot::browse::view(state).map(DomainMessage::from)
            }
            Route::Collections => {
                tenfoot::collections::view(state).map(DomainMessage::from)
            }
            Route::Collection(id) => {
                tenfoot::collections::detail(state, id).map(DomainMessage::from)
            }
            Route::Search => tenfoot::search::view(state),
            Route::Channels => tenfoot::channels::view(state),
            Route::Settings | Route::Management(_) => {
                tenfoot::settings::view(state)
            }
            _ => unreachable!(),
        }
    } else {
        match &state.domains.ui.state.view {
            ViewState::Library => view_library(state).map(DomainMessage::from),
            ViewState::Search(_) => {
                crate::domains::ui::search_sessions::view::view(state)
            }
            ViewState::LibraryManagement => {
                view_library_management(state).map(DomainMessage::from)
            }
            ViewState::AdminDashboard => {
                view_admin_dashboard(state).map(DomainMessage::from)
            }
            ViewState::AdminUsers => {
                view_admin_users(state).map(DomainMessage::from)
            }
            ViewState::Player => {
                view_player(state, None).map(DomainMessage::Player)
            }
            ViewState::LoadingVideo { url } => {
                if state.interface_mode.is_tenfoot() {
                    view_tenfoot_loading_status(url).map(DomainMessage::Player)
                } else {
                    view_loading_video(state, url).map(DomainMessage::from)
                }
            }
            ViewState::VideoError { message } => {
                view_video_error(message).map(DomainMessage::from)
            }
            ViewState::MovieDetail { movie_id, .. } => {
                view_movie_detail(state, *movie_id).map(DomainMessage::from)
            }
            ViewState::SeriesDetail { series_id, .. } => {
                view_series_detail(state, *series_id).map(DomainMessage::from)
            }
            ViewState::SeasonDetail {
                series_id,
                season_id,
                ..
            } => view_season_detail(state, series_id, season_id)
                .map(DomainMessage::from),
            ViewState::EpisodeDetail { episode_id, .. } => {
                view_episode_detail(state, episode_id).map(DomainMessage::from)
            }
            ViewState::Channels => crate::domains::ui::channels::view(state)
                .map(DomainMessage::from),
            ViewState::CollectionDetail { collection_id } => {
                view_collection_detail(state, *collection_id)
                    .map(DomainMessage::from)
            }
            ViewState::UserSettings => {
                view_unified_settings(state).map(DomainMessage::from)
            }
        }
    };

    let content = if matches!(
        state.domains.ui.state.view,
        ViewState::Player | ViewState::LoadingVideo { .. } | ViewState::VideoError { .. }
    ) {
        crate::domains::ui::channels::with_player_recovery(state, content)
    } else {
        content
    };

    let content = if state.interface_mode.is_tenfoot() {
        match state.domains.ui.state.view {
            ViewState::Search(_) => {
                crate::domains::ui::shell_ui::remote_scope::search(
                    state, content,
                )
            }
            ViewState::Channels => {
                let content =
                    crate::domains::ui::channels::with_playback_recovery(
                        state, content,
                    );
                crate::domains::ui::shell_ui::remote_scope::channels(
                    state, content,
                )
            }
            _ => content,
        }
    } else {
        content
    };

    // Pair preview composes below all production search/Save overlays.
    let content = if !state.interface_mode.is_tenfoot()
        && state.ordinary_playback.retry_available()
    {
        column![
            container(column![
                text("The playback action is not confirmed."),
                button("Retry original action").on_press(DomainMessage::Ui(
                    crate::domains::ui::playback_ui::PlaybackMessage::Ordinary(
                        crate::domains::ui::playback_ui::ordinary::Message::Retry,
                    ).into(),
                )),
            ].spacing(8)).padding(12),
            content,
        ].into()
    } else {
        content
    };
    let content = if state.interface_mode.is_tenfoot() {
        if let Some(notice) = state
            .domains
            .ui
            .state
            .tenfoot_shell
            .notice
            .as_deref()
            .filter(|notice| !notice.trim().is_empty())
        {
            column![container(column![text(notice).size(state.domains.ui.state.size_provider.scale_font(24.0)),
                button("Dismiss").on_press(DomainMessage::Ui(crate::domains::ui::shell_ui::UiShellMessage::TenFoot(
                    crate::domains::ui::shell_ui::tenfoot::Message::DismissNotice).into()))].spacing(12)).padding(24), content].into()
        } else {
            content
        }
    } else {
        content
    };
    let content = crate::domains::ui::views::pair::compose(state, content);
    let content = crate::domains::ui::views::collection_continuation::compose(
        state, content,
    );

    let content =
        crate::domains::ui::views::atmosphere::compose(state, content);

    let content = if !state.interface_mode.is_tenfoot()
        && crate::domains::ui::shell_ui::tenfoot::editor_active(state)
    {
        column![
            container(button("Return to couch view").on_press(DomainMessage::Ui(
                crate::domains::ui::shell_ui::UiShellMessage::ReturnFromDesktopEditor.into(),
            ))).padding(12).width(Length::Fill),
            content,
        ].into()
    } else {
        content
    };

    // Add the shared shell header whenever the active surface needs a top bar.
    // 10-foot home/detail routes are rendered through dedicated TV surfaces, but
    // they still use the same header container so the runtime mode switch stays
    // available without exposing settings/admin/profile controls.
    let should_show_header = state.domains.ui.state.view.has_header();
    let content_with_header = if should_show_header {
        let header = view_header(state).map(|message| {
            if crate::domains::settings::sections::theme::background::on_appearance(state)
                && state.background.editor
                && matches!(message, ui::messages::UiMessage::Shell(crate::domains::ui::shell_ui::UiShellMessage::NavigateBack))
            { DomainMessage::Ui(crate::domains::settings::sections::theme::background::Message::CloseColor.ui()) }
            else { DomainMessage::from(message) }
        });

        // Wrap header in a container with opaque background
        let header_container = container(header)
            .width(Length::Fill)
            .style(theme::Container::Header.style());

        let controls_bar: Option<Element<DomainMessage>> = None;

        // Check if this is a desktop detail view that needs scrollable content.
        // 10-foot home/detail surfaces own their scroll state internally so TV
        // focus restoration and Theater Plate scroll tracking remain intact.
        let scrollable_content = if tenfoot_home_active || tenfoot_detail_active
        {
            content
        } else {
            match &state.domains.ui.state.view {
                ViewState::MovieDetail { .. }
                | ViewState::SeriesDetail { .. }
                | ViewState::SeasonDetail { .. }
                | ViewState::EpisodeDetail { .. } => {
                    // Wrap content in scrollable for detail views
                    scrollable(content)
                        .id(crate::domains::ui::views::detail::desktop_detail_scrollable_id())
                        .on_scroll(|viewport| {
                            DomainMessage::Ui(
                                InteractionMessage::DetailViewScrolled(
                                    viewport,
                                )
                                .into(),
                            )
                        })
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into()
                }
                _ => {
                    // Library and other views already have their own scrollable
                    content
                }
            }
        };

        // Build a Stack so header (and optional controls bar) always renders on top of content
        let has_controls = controls_bar.is_some();
        let mut top_bars = column![header_container];
        if let Some(controls) = controls_bar {
            top_bars = top_bars.push(controls);
        }

        // Offset content downward by the height of the header + optional controls bar
        let top_padding =
            crate::domains::ui::views::header::actual_height(state)
                + if has_controls {
                    crate::infra::constants::layout::header::HEIGHT
                } else {
                    0.0
                };
        let content_with_offset = column![
            Space::new().height(Length::Fixed(top_padding)),
            scrollable_content,
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        Stack::new()
            // Base layer: main content (offset and effectively shrunk by top bars height)
            .push(content_with_offset)
            // Top layer: header + optional controls bar; overlay ensures it draws last
            .push(top_bars)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        content
    };

    // Use ViewState helper methods for cleaner logic
    let static_background = matches!(
        state.domains.ui.state.view,
        ui::types::ViewState::Library
            | ui::types::ViewState::CollectionDetail { .. }
            | ui::types::ViewState::Channels
            | ui::types::ViewState::Search(_)
            | ui::types::ViewState::UserSettings
    );
    let result = if static_background {
        Stack::new()
            .push(crate::infra::background::view::layer::<DomainMessage>(
                &state.background.selected,
                false,
            ))
            .push(content_with_header)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else if state.domains.ui.state.view.has_background() {
        // Note: Theme colors and backdrops are now handled in the update function
        // when view changes occur, updating state.background_shader_state

        // Create background shader from persistent state
        let mut bg_shader = state
            .domains
            .ui
            .state
            .background_shader_state
            .build_shader(&state.domains.ui.state.view);

        if let Some(context) = detail_theater_plate_context(state) {
            let source_request = context.source.request.as_ref();
            let visual_handle = source_request
                .filter(|_| {
                    context.source.role == TheaterPlateImageRole::Visual
                })
                .and_then(|request| state.image_service.get(request));
            let cache_key = source_request
                .map(theater_plate_cache_key)
                .unwrap_or_else(|| theater_plate_fallback_cache_key(state));
            let scene = source_request
                .and_then(|request| {
                    state.image_service.get_theater_plate_analysis(request)
                })
                .map(|analysis| {
                    TheaterPlateScene::from_analysis(cache_key, &analysis)
                })
                .unwrap_or_else(|| {
                    TheaterPlateScene::missing_backdrop_from_colors(
                        cache_key ^ 0x7a45_706c_6174_6521,
                        context.viewport,
                        context.source.poster_color,
                        context.source.theme_color,
                        context.source.default_color,
                    )
                })
                .with_geometry(theater_plate_geometry_from_layout(
                    context.layout,
                    if visual_handle.is_some() {
                        context.layout.backdrop_opacity
                    } else {
                        0.0
                    },
                ));

            bg_shader = bg_shader
                .effect(BackgroundEffect::TheaterPlate)
                .theater_plate(scene)
                .header_offset(context.header_height)
                .backdrop_aspect_mode(
                    state
                        .domains
                        .ui
                        .state
                        .background_shader_state
                        .backdrop_aspect_mode,
                );

            if let Some(handle) = visual_handle {
                bg_shader = bg_shader.backdrop(handle);
            }
        } else {
            bg_shader = bg_shader.effect(BackgroundEffect::Gradient);
        }
        // Create a stack with background as base layer
        // Convert bg_shader to Element first, then map from ui::Message to DomainMessage
        let bg_shader_element: Element<ui::messages::UiMessage> =
            bg_shader.into();
        let bg_shader_mapped: Element<DomainMessage> =
            bg_shader_element.map(DomainMessage::from);

        Stack::new()
            .push(bg_shader_mapped)
            .push(content_with_header)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        // For player view, no background
        content_with_header
    };

    let layered = {
        #[cfg(feature = "debug-cache-overlay")]
        {
            let overlay =
                crate::domains::ui::views::cache_debug_overlay::view_cache_debug_overlay(state);
            Stack::new()
                .push(result)
                .push(overlay.map(DomainMessage::from))
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        }

        #[cfg(not(feature = "debug-cache-overlay"))]
        {
            result
        }
    };

    let with_search_overlay =
        if state.domains.search.state.presentation.is_overlay() {
            if let Some(overlay) = if state.interface_mode.is_tenfoot() {
                Some(crate::domains::ui::views::tenfoot::search::view(state))
            } else {
                crate::domains::ui::views::components::view_search_overlay(
                    state,
                )
            } {
                let overlay = if state.interface_mode.is_tenfoot() {
                    crate::domains::ui::shell_ui::remote_scope::search(
                        state, overlay,
                    )
                } else {
                    overlay
                };
                Stack::new()
                    .push(layered)
                    .push(overlay)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            } else {
                layered
            }
        } else {
            layered
        };

    let with_maintenance_confirmation =
        if let Some(overlay) = view_library_maintenance_confirmation(state) {
            Stack::new()
                .push(with_search_overlay)
                .push(overlay.map(DomainMessage::from))
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            with_search_overlay
        };

    let with_collection_save =
        if let Some(overlay) = view_collection_save(state) {
            Stack::new()
                .push(with_maintenance_confirmation)
                .push(overlay.map(DomainMessage::from))
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            with_maintenance_confirmation
        };

    let with_collection_save = compose_browse_save(state, with_collection_save);
    let with_collection_save = if state.interface_mode.is_tenfoot()
        && state.domains.ui.state.tenfoot_shell.confirm_sign_out
    {
        crate::domains::ui::shell_ui::tenfoot::sign_out_view(
            state,
            with_collection_save,
        )
    } else {
        with_collection_save
    };

    // Overlay toast notifications if any are active
    if state.domains.ui.state.toast_manager.has_toasts() {
        let toast_overlay =
            crate::domains::ui::views::toast_overlay::view_toast_overlay(state);
        Stack::new()
            .push(with_collection_save)
            .push(toast_overlay.map(DomainMessage::from))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        with_collection_save
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TheaterPlateImageRole {
    Visual,
    AmbientOnly,
}

#[derive(Debug, Clone)]
struct TheaterPlateSource {
    request: Option<ImageRequest>,
    role: TheaterPlateImageRole,
    poster_color: Option<TheaterPlateColor>,
    theme_color: Option<TheaterPlateColor>,
    default_color: TheaterPlateColor,
}

#[derive(Debug, Clone)]
struct DetailTheaterPlateContext {
    layout: DetailTheaterPlateLayout,
    header_height: f32,
    viewport: TheaterPlateViewport,
    source: TheaterPlateSource,
}

fn detail_theater_plate_context(
    state: &State,
) -> Option<DetailTheaterPlateContext> {
    let view = &state.domains.ui.state.view;
    let aspect = match view {
        ViewState::EpisodeDetail { .. } => DetailArtAspect::Still,
        ViewState::MovieDetail { .. }
        | ViewState::SeriesDetail { .. }
        | ViewState::SeasonDetail { .. } => DetailArtAspect::Poster,
        _ => return None,
    };

    let viewport = TheaterPlateViewport::from_logical_size(
        state.window_size.width,
        state.window_size.height,
    );
    let layout_plan = solve_detail_layout(
        DetailLayoutInput::from_runtime(
            state.window_size.width,
            state.window_size.height,
            detail_theater_plate_header_height(state, view),
            state.interface_mode,
            &state.domains.ui.state.size_provider,
            &state.domains.ui.state.scaled_layout,
        )
        .with_hero_art_aspect(aspect),
    );
    let layout = layout_plan.theater_plate_layout(
        state.domains.ui.state.background_shader_state.scroll_offset,
    );

    Some(DetailTheaterPlateContext {
        layout,
        header_height: detail_theater_plate_header_height(state, view),
        viewport,
        source: theater_plate_source_for_view(state, view, viewport),
    })
}

fn detail_theater_plate_header_height(state: &State, view: &ViewState) -> f32 {
    if state.interface_mode.is_tenfoot() && view.has_header() {
        crate::domains::ui::views::tenfoot::header_height(state)
    } else {
        view.header_height().unwrap_or(0.0)
    }
}

fn theater_plate_source_for_view(
    state: &State,
    view: &ViewState,
    viewport: TheaterPlateViewport,
) -> TheaterPlateSource {
    let backdrop_size = theater_plate_backdrop_size_for_viewport(viewport);
    let detail_poster_size =
        state.domains.settings.display.detail_poster_quality;
    let mut source = TheaterPlateSource {
        request: None,
        role: TheaterPlateImageRole::AmbientOnly,
        poster_color: None,
        theme_color: None,
        default_color: theater_plate_color_from_iced(
            state.domains.ui.state.background_shader_state.primary_color,
        )
        .unwrap_or(TheaterPlateColor::DEFAULT_STAGE),
    };

    match view {
        ViewState::MovieDetail { movie_id, .. } => {
            if let Ok(Media::Movie(movie)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Movie(*movie_id))
            {
                source.theme_color = movie
                    .theme_color
                    .as_deref()
                    .and_then(TheaterPlateColor::from_hex);
                if let Some(iid) = movie.details.primary_backdrop_iid {
                    source.request =
                        Some(ImageRequest::new(iid, backdrop_size));
                    source.role = TheaterPlateImageRole::Visual;
                } else if let Some(iid) = movie.details.primary_poster_iid {
                    source.request = Some(ImageRequest::new(
                        iid,
                        ImageSize::Poster(detail_poster_size),
                    ));
                    source.role = TheaterPlateImageRole::AmbientOnly;
                }
            }
        }
        ViewState::SeriesDetail { series_id, .. } => {
            if let Ok(Media::Series(series)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Series(*series_id))
            {
                source.theme_color = series
                    .theme_color
                    .as_deref()
                    .and_then(TheaterPlateColor::from_hex);
                if let Some(iid) = series.details.primary_backdrop_iid {
                    source.request =
                        Some(ImageRequest::new(iid, backdrop_size));
                    source.role = TheaterPlateImageRole::Visual;
                } else if let Some(iid) = series.details.primary_poster_iid {
                    source.request = Some(ImageRequest::new(
                        iid,
                        ImageSize::Poster(detail_poster_size),
                    ));
                    source.role = TheaterPlateImageRole::AmbientOnly;
                }
            }
        }
        ViewState::SeasonDetail {
            series_id,
            season_id,
            ..
        } => {
            if let Ok(Media::Season(season)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Season(*season_id))
            {
                source.theme_color = season
                    .theme_color
                    .as_deref()
                    .and_then(TheaterPlateColor::from_hex);
                if let Some(iid) = season.details.primary_poster_iid {
                    source.request = Some(ImageRequest::new(
                        iid,
                        ImageSize::Poster(detail_poster_size),
                    ));
                    source.role = TheaterPlateImageRole::AmbientOnly;
                }
            }
            if let Ok(Media::Series(series)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Series(*series_id))
            {
                source.theme_color = source.theme_color.or_else(|| {
                    series
                        .theme_color
                        .as_deref()
                        .and_then(TheaterPlateColor::from_hex)
                });
                if let Some(iid) = series.details.primary_backdrop_iid {
                    source.request =
                        Some(ImageRequest::new(iid, backdrop_size));
                    source.role = TheaterPlateImageRole::Visual;
                }
            }
        }
        ViewState::EpisodeDetail { episode_id, .. } => {
            if let Ok(Media::Episode(episode)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Episode(*episode_id))
            {
                if let Some(iid) = episode.details.primary_still_iid {
                    source.request = Some(ImageRequest::new(
                        iid,
                        ImageSize::Thumbnail(EpisodeSize::W512),
                    ));
                    source.role = TheaterPlateImageRole::Visual;
                }
                if let Ok(Media::Season(season)) = state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&MediaID::Season(episode.season_id))
                {
                    source.theme_color = season
                        .theme_color
                        .as_deref()
                        .and_then(TheaterPlateColor::from_hex);
                    if source.request.is_none()
                        && let Some(iid) = season.details.primary_poster_iid
                    {
                        source.request = Some(ImageRequest::new(
                            iid,
                            ImageSize::Poster(detail_poster_size),
                        ));
                        source.role = TheaterPlateImageRole::AmbientOnly;
                    }
                }
                if let Ok(Media::Series(series)) = state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&MediaID::Series(episode.series_id))
                {
                    source.theme_color = source.theme_color.or_else(|| {
                        series
                            .theme_color
                            .as_deref()
                            .and_then(TheaterPlateColor::from_hex)
                    });
                    if source.request.is_none()
                        && let Some(iid) = series.details.primary_poster_iid
                    {
                        source.request = Some(ImageRequest::new(
                            iid,
                            ImageSize::Poster(detail_poster_size),
                        ));
                        source.role = TheaterPlateImageRole::AmbientOnly;
                    }
                }
            }
        }
        _ => {}
    }

    source.poster_color = source.theme_color.or_else(|| {
        theater_plate_color_from_iced(
            state
                .domains
                .ui
                .state
                .background_shader_state
                .secondary_color,
        )
    });
    source
}

fn theater_plate_geometry_from_layout(
    layout: DetailTheaterPlateLayout,
    backdrop_opacity: f32,
) -> TheaterPlateGeometry {
    let center = layout.plate_rect.center();
    let half = layout.plate_rect.half_size();
    TheaterPlateGeometry {
        focused_plate: [center[0], center[1], half[0], half[1]],
        plate_mask: [
            layout.plate_opacity,
            layout.plate_radius_px,
            layout.plate_feather_px,
            layout.side_falloff,
        ],
        scrim_masks: [
            layout.scrim_opacity,
            layout.scrim_rect.y,
            layout.scrim_rect.bottom(),
            layout.side_falloff,
        ],
        hero_art_rect: [
            layout.hero_art_rect.x,
            layout.hero_art_rect.y,
            layout.hero_art_rect.width,
            layout.hero_art_rect.height,
        ],
        ambient_opacity_scale: layout.ambient_opacity_scale,
        vignette_opacity: layout.vignette_opacity,
        grain_opacity_scale: layout.grain_opacity_scale,
        backdrop_opacity,
    }
}

fn theater_plate_color_from_iced(
    color: iced::Color,
) -> Option<TheaterPlateColor> {
    if !color.r.is_finite() || !color.g.is_finite() || !color.b.is_finite() {
        return None;
    }

    Some(TheaterPlateColor::rgb(
        (color.r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (color.b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ))
}

fn theater_plate_fallback_cache_key(state: &State) -> u64 {
    let mut hasher = DefaultHasher::new();
    "theater-plate-fallback".hash(&mut hasher);
    format!("{:?}", state.domains.ui.state.view).hash(&mut hasher);
    if let Some(color) = theater_plate_color_from_iced(
        state.domains.ui.state.background_shader_state.primary_color,
    ) {
        color.hash(&mut hasher);
    }
    hasher.finish()
}

fn theater_plate_cache_key(request: &ImageRequest) -> u64 {
    let mut hasher = DefaultHasher::new();
    request.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        infra::constants::layout::header::HEIGHT as HEADER_HEIGHT,
        state::InterfaceMode,
    };
    use ferrex_core::player_prelude::MovieID;
    use uuid::Uuid;

    fn detail_state(interface_mode: InterfaceMode) -> State {
        let mut state = State::new_with_interface_mode(
            "http://localhost:9".to_string(),
            interface_mode,
        );
        state.is_authenticated = true;
        state.window_size = iced::Size::new(1_280.0, 720.0);
        state.domains.ui.state.view = ViewState::MovieDetail {
            movie_id: MovieID(Uuid::from_u128(1)),
            backdrop_handle: None,
        };
        state
    }

    #[test]
    fn theater_plate_geometry_maps_hero_art_rect_to_uniforms() {
        let layout = DetailTheaterPlateLayout {
            content_rect: DetailTheaterPlateRect {
                x: 0.08,
                y: 0.12,
                width: 0.72,
                height: 0.44,
            },
            plate_rect: DetailTheaterPlateRect {
                x: 0.32,
                y: 0.18,
                width: 0.48,
                height: 0.30,
            },
            scrim_rect: DetailTheaterPlateRect {
                x: 0.0,
                y: 0.08,
                width: 1.0,
                height: 0.52,
            },
            hero_art_rect: DetailTheaterPlateRect {
                x: 0.11,
                y: 0.16,
                width: 0.20,
                height: 0.50,
            },
            plate_opacity: 0.5,
            plate_radius_px: 48.0,
            plate_feather_px: 116.0,
            scrim_opacity: 0.54,
            top_feather_uv: 0.12,
            bottom_feather_uv: 0.34,
            side_falloff: 0.38,
            ambient_opacity_scale: 0.9,
            vignette_opacity: 0.48,
            grain_opacity_scale: 1.0,
            backdrop_opacity: 0.8,
        };

        let geometry = theater_plate_geometry_from_layout(layout, 0.25);
        assert_eq!(geometry.hero_art_rect, [0.11, 0.16, 0.20, 0.50]);

        let scene = TheaterPlateScene::fallback_from_colors(
            7,
            iced::Color::from_rgb(0.1, 0.2, 0.3),
            iced::Color::from_rgb(0.4, 0.3, 0.2),
        )
        .with_geometry(geometry);

        assert_eq!(scene.uniforms.hero_art_rect, [0.11, 0.16, 0.20, 0.50]);
        assert_eq!(scene.uniforms.transition[1], 0.25);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tenfoot_theater_plate_uses_visible_header_geometry() {
        let state = detail_state(InterfaceMode::TenFoot);
        let context = detail_theater_plate_context(&state)
            .expect("theater plate context");
        let expected_header_y = HEADER_HEIGHT / state.window_size.height;

        assert_eq!(context.header_height, HEADER_HEIGHT);
        assert!(
            (context.layout.scrim_rect.y - expected_header_y).abs() < 0.001
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tenfoot_theater_plate_tracks_detail_scroll_offset() {
        let mut state = detail_state(InterfaceMode::TenFoot);
        let base = detail_theater_plate_context(&state).expect("base context");

        state
            .domains
            .ui
            .state
            .background_shader_state
            .set_vertical_scroll_px(160.0);
        let scrolled =
            detail_theater_plate_context(&state).expect("scrolled context");

        assert!(
            scrolled.layout.content_rect.y < base.layout.content_rect.y,
            "scrolled Theater Plate content rect should follow 10-foot detail content"
        );
        let expected_header_y = HEADER_HEIGHT / state.window_size.height;
        assert!(
            (scrolled.layout.scrim_rect.y - expected_header_y).abs() < 0.001
        );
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
fn view_player(
    state: &State,
    native_host_window: Option<iced::window::Id>,
) -> Element<'_, player::messages::PlayerMessage> {
    if state.interface_mode.is_tenfoot() {
        view_tenfoot_player(state, native_host_window)
    } else {
        state.domains.player.state.view_with_scale(
            native_host_window,
            state.domains.ui.state.size_provider.scale,
        )
    }
}

/// Get the lucide font
pub fn lucide_font() -> Font {
    Font::with_name("lucide")
}

fn compose_browse_save<'a>(
    state: &'a State,
    background: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let Some(content) = ui::collections::view::browse_save_view(state) else {
        return background;
    };
    let surfaces = crate::infra::design_tokens::SurfaceTokens::from_sizes(
        &state.domains.ui.state.size_provider,
    );
    let panel = container(content.map(DomainMessage::from)).style(
        ui::views::components::primitives::SourceControlPaint::browse_naming_panel,
    );
    let content: Element<'_, DomainMessage> = container(panel)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(state.domains.ui.state.size_provider.spacing.md)
        .style(theme::resolved_modal_backdrop(surfaces))
        .into();
    // Native Stack creates a renderer layer for its second child. Keep the
    // opted-in naming surface above the caller's batched artwork primitives;
    // modal_scope continues to own exactly the same input/focus isolation.
    let content = Stack::new()
        .push(Space::new().width(Length::Fill).height(Length::Fill))
        .push(content);
    ui::widgets::modal_scope(
        background,
        content,
        |key, modifiers, repeat, composing| {
            ui::collections::view::browse_save_key(
                state, key, modifiers, repeat, composing,
            )
            .map(|message| DomainMessage::Ui(message.into()))
        },
    )
}
