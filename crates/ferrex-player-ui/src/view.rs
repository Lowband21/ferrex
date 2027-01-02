//! Root-level view composition

use crate::common::messages::DomainMessage;
use crate::domains::ui::interaction_ui::InteractionMessage;
use crate::domains::ui::theme;
use crate::domains::ui::types::ViewState;
use crate::domains::ui::views::auth::view_auth;
use crate::domains::ui::views::collections::view_collection_detail;
#[cfg(test)]
use crate::domains::ui::views::detail::DetailTheaterPlateRect;
use crate::domains::ui::views::detail::{
    DetailArtAspect, DetailTheaterPlateLayout, layout_for_state,
};
use crate::domains::ui::views::header::{view_header, view_tenfoot_sidebar};
use crate::domains::ui::views::library::view_library;
use crate::domains::ui::views::movies::view_movie_detail;
use crate::domains::ui::views::settings;
use crate::domains::ui::views::tenfoot::{
    self,
    detail::{is_tenfoot_detail_route, view_with_reports},
    home::view_tenfoot_home,
    player_overlay::{
        view_loading_status as view_tenfoot_loading_status,
        view_player as view_tenfoot_player,
    },
};
use crate::domains::ui::views::tv::{
    view_episode_detail, view_season_detail, view_series_detail,
};
use crate::domains::ui::views::view_loading_video;
use crate::domains::ui::widgets::BackgroundEffect;
use crate::domains::{player, ui};
use crate::infra::shader_widgets::background::{
    TheaterPlateGeometry, TheaterPlateScene,
};
use crate::infra::wallpaper;
use crate::state::State;
use ferrex_core::player_prelude::{
    EpisodeSize, ImageRequest, ImageSize, Media, MediaID, TheaterPlateColor,
    TheaterPlateViewport, theater_plate_backdrop_size_for_viewport,
};
use ferrex_player_kit::loading;
use ferrex_player_playback::view::{
    PlaybackSurfaceStatus, playback_status_overlay_at_scale,
};
use iced::widget::{Space, Stack, column, container, row, scrollable, text};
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
    if state
        .windows
        .get_kind(window_id)
        .unwrap_or(ui::windows::WindowKind::Main)
        == ui::windows::WindowKind::Main
    {
        // Keep the primary surface private between a logout or an output
        // change and retirement of its last presented video frame.
        let hidden = state.domains.player.state.has_internal_session()
            && !matches!(
                state.domains.ui.state.view,
                ui::types::ViewState::Player
            );
        ui::playback_ui::picture::begin_main(
            hidden || ui::playback_ui::background::active(state),
        );
    }
    let mut detail = None;
    let content = crate::remote::controller::wrap(
        state,
        view_content(state, window_id, &mut detail),
        window_id,
    );
    let kind = state
        .windows
        .get_kind(window_id)
        .unwrap_or(ui::windows::WindowKind::Main);
    let content = if kind == ui::windows::WindowKind::Main {
        ui::playback_ui::orders::overlay(state, content)
    } else {
        content
    };
    container(ui::feedback_ui::alerts::window(
        state, kind, content, detail,
    ))
    .id(crate::common::input_focus::scope_id(
        window_id,
        state.focus.input_generation(),
    ))
    .into()
}

fn view_content<'a>(
    state: &'a State,
    window_id: iced::window::Id,
    detail: &mut Option<Vec<ui::feedback_ui::alerts::Alert>>,
) -> Element<'a, DomainMessage> {
    if state.endpoint.draining() {
        let sizes = &state.domains.ui.state.size_provider;
        let error = state.endpoint.error.as_deref();
        let error = error.filter(|error| !error.trim().is_empty());
        if !state.interface_mode.is_tenfoot() {
            let detail = error.unwrap_or("This takes a moment.");
            return loading(&sizes.kit(), "Changing server", detail).into();
        }
        let mut content =
            column![text("Changing server…").size(sizes.scale_font(28.0))]
                .spacing(16.0 * sizes.scale);
        if let Some(error) = error {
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
    if state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
        == Some(window_id)
    {
        if let Some(device) = ui::catalog::downloads::panel(state) {
            return device;
        }
        if ui::catalog::downloads::offline_player(state) {
            return ui::catalog::overlay(state, view_player(state, None));
        }
        if let Some(button) = ui::catalog::downloads::outage_button(state) {
            let base = if state.interface_mode.is_tenfoot() {
                crate::domains::ui::views::tenfoot::access::view(state)
            } else if crate::domains::ui::views::auth::access_error_shown(state)
            {
                crate::domains::ui::views::auth::view_access_error(state)
            } else if !state.is_authenticated {
                view_auth(state)
            } else {
                return Stack::new()
                    .push(view_signed_in_or_away(state, window_id, detail))
                    .push(button)
                    .into();
            };
            return Stack::new().push(base).push(button).into();
        }
    }
    view_signed_in_or_away(state, window_id, detail)
}

fn view_signed_in_or_away<'a>(
    state: &'a State,
    window_id: iced::window::Id,
    detail: &mut Option<Vec<ui::feedback_ui::alerts::Alert>>,
) -> Element<'a, DomainMessage> {
    // The access-error path: the lifecycle refused access or cannot show it
    // (a lapse, a clock mismatch), so no content is drawn; its view and
    // recovery actions show instead (D6).
    if crate::domains::ui::views::auth::access_error_shown(state) {
        return if state.interface_mode.is_tenfoot()
            && state
                .windows
                .get(crate::domains::ui::windows::WindowKind::Main)
                == Some(window_id)
        {
            crate::domains::ui::views::tenfoot::access::view(state)
        } else {
            crate::domains::ui::views::auth::view_access_error(state)
        };
    }

    if state
        .windows
        .get(crate::domains::ui::windows::WindowKind::Main)
        == Some(window_id)
        && let Some(finder) =
            crate::domains::ui::playback_ui::ordinary::finder::view(state)
    {
        return finder;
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
            crate::domains::player::cut::overlay(
                state,
                Some(window_id),
                ui::catalog::overlay(
                    state,
                    view_player(state, Some(window_id)),
                ),
            ),
        );
    }
    // debug timing disabled in tests to simplify renderer unification
    // Check for first-run setup
    // Check authentication state
    if !state.is_authenticated {
        let auth_content = if state.interface_mode.is_tenfoot() {
            crate::domains::ui::views::tenfoot::access::view(state)
        } else {
            view_auth(state)
        };

        return Stack::new()
            .push(wallpaper::behind(state))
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
        view_with_reports(state, detail).map(DomainMessage::from)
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
            )
        })
    {
        use tenfoot::Route;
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
            Route::Settings => tenfoot::settings::view(state),
            _ => unreachable!(),
        }
    } else {
        match &state.domains.ui.state.view {
            ViewState::Library => view_library(state).map(DomainMessage::from),
            ViewState::Search(_) => {
                crate::domains::ui::search_sessions::view::view(state)
            }
            ViewState::Player => crate::domains::player::cut::overlay(
                state,
                None,
                ui::catalog::overlay(state, view_player(state, None)),
            ),
            ViewState::LoadingVideo { url } => {
                let loading = if state.interface_mode.is_tenfoot() {
                    view_tenfoot_loading_status(url).map(DomainMessage::Player)
                } else {
                    view_loading_video(state, url).map(DomainMessage::from)
                };
                crate::domains::player::cut::overlay(state, None, loading)
            }
            ViewState::VideoError { message, leaves } => {
                use crate::domains::ui::views::error;
                if state.interface_mode.is_tenfoot() {
                    error::couch_video_error(state, message, *leaves)
                } else {
                    error::desktop_video_error(
                        &state.domains.ui.state.size_provider,
                        message,
                        state.domains.player.state.offer(),
                    )
                }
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
                settings::view(state).map(DomainMessage::from)
            }
            ViewState::Console => crate::domains::console::view(state),
        }
    };

    let content = crate::domains::ui::catalog::with_shelves(state, content);

    let content = if matches!(
        state.domains.ui.state.view,
        ViewState::Player
            | ViewState::LoadingVideo { .. }
            | ViewState::VideoError { .. }
    ) {
        crate::domains::ui::channels::with_player_recovery(state, content)
    } else {
        content
    };

    let content = if let Some(editor) =
        crate::domains::ui::shell_ui::remote_scope::visibility(state)
    {
        editor
    } else if state.interface_mode.is_tenfoot() {
        match state.domains.ui.state.view {
            ViewState::Search(_) => {
                crate::domains::ui::shell_ui::remote_scope::search(
                    state, content,
                )
            }
            ViewState::Channels => {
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
    let content = crate::domains::ui::views::pair::compose(state, content);
    let content = crate::domains::ui::views::collection_continuation::compose(
        state, content,
    );

    let content =
        crate::domains::ui::views::atmosphere::compose(state, content);

    let content_with_header = if state.domains.ui.state.view.has_header()
        && !state.interface_mode.is_tenfoot()
    {
        let header = view_header(state).map(DomainMessage::from);

        // Wrap header in a container with opaque background
        let header_container = container(header)
            .width(Length::Fill)
            .style(theme::Container::Header.style());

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
                    use crate::domains::ui::views::detail;
                    // Wrap content in scrollable for detail views
                    let page = scrollable(content)
                        .id(detail::desktop_detail_scrollable_id())
                        .on_scroll(|viewport| {
                            DomainMessage::Ui(
                                InteractionMessage::DetailViewScrolled(
                                    viewport,
                                )
                                .into(),
                            )
                        })
                        .width(Length::Fill)
                        .height(Length::Fill);
                    container(page).style(detail::ground).into()
                }
                _ => {
                    // Library and other views already have their own scrollable
                    content
                }
            }
        };

        if crate::domains::ui::views::browse_controls::active(state) {
            // Let the shared header claim its measured one or two rows in the
            // same layout pass that assigns the remaining height to results.
            column![header_container, scrollable_content]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            let top_padding =
                crate::domains::ui::views::header::actual_height(state);
            let content_with_offset = column![
                Space::new().height(Length::Fixed(top_padding)),
                scrollable_content,
            ]
            .width(Length::Fill)
            .height(Length::Fill);

            Stack::new()
                .push(content_with_offset)
                .push(header_container)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        }
    } else {
        content
    };
    let content_with_header =
        ui::playback_ui::background::compose(state, content_with_header);

    // Use ViewState helper methods for cleaner logic
    let result = if ui::views::tenfoot::NATIVE_TV
        && matches!(
            state.domains.ui.state.view,
            ViewState::MovieDetail { .. }
                | ViewState::SeriesDetail { .. }
                | ViewState::EpisodeDetail { .. }
                | ViewState::SeasonDetail { .. }
        ) {
        // Keep the page's hero and gradients. A second animated backdrop
        // beneath the detail page misses the C6H's frame budget.
        content_with_header
    } else if wallpaper::is_behind(&state.domains.ui.state.view) {
        Stack::new()
            .push(wallpaper::behind(state))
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

    let with_search_overlay = if tenfoot::sidebar_visible(state) {
        row![
            view_tenfoot_sidebar(state).map(DomainMessage::from),
            with_search_overlay
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        with_search_overlay
    };

    let with_collection_save =
        ui::views::collection_save::compose(state, with_search_overlay);
    let with_collection_save =
        ui::collections::view::compose(state, with_collection_save);
    let with_collection_save =
        ui::home_rows::placement::compose(state, with_collection_save);
    let with_collection_save =
        ui::bulk_watch::compose(state, with_collection_save);
    let with_collection_save =
        ui::connections::compose(state, with_collection_save);
    if state.interface_mode.is_tenfoot()
        && state.domains.ui.state.tenfoot_shell.confirm_sign_out
    {
        crate::domains::ui::shell_ui::tenfoot::sign_out_view(
            state,
            with_collection_save,
        )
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

    let width = if state.interface_mode.is_tenfoot() {
        tenfoot::content_width(state)
    } else {
        state.window_size.width
    };
    let viewport = TheaterPlateViewport::from_logical_size(
        width,
        state.window_size.height,
    );
    let layout_plan = layout_for_state(state, aspect);
    let layout = layout_plan.theater_plate_layout(
        state.domains.ui.state.background_shader_state.scroll_offset,
    );

    Some(DetailTheaterPlateContext {
        layout,
        header_height: crate::domains::ui::views::header::detail_height(state),
        viewport,
        source: theater_plate_source_for_view(state, view, viewport),
    })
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
    use crate::state::InterfaceMode;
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
    async fn detail_body_and_backdrop_use_the_same_scaled_header() {
        use crate::domains::ui::views::detail::DetailComposition;
        use crate::infra::design_tokens::{ScalingContext, SizeProvider};
        for scale in [1.0, 1.25, 1.5] {
            let mut state = detail_state(InterfaceMode::Desktop);
            state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            state.window_size = iced::Size::new(1280. * scale, 620. * scale);
            let plan = layout_for_state(&state, DetailArtAspect::Poster);
            let context = detail_theater_plate_context(&state).unwrap();
            assert_eq!(context.header_height, 64. * scale);
            assert_eq!(plan.available_height, 556. * scale);
            assert_eq!(plan.composition, DetailComposition::CompactLandscape);
            assert_eq!(context.layout, plan.theater_plate_layout(0.));
            state.window_size.height = 625. * scale;
            assert_eq!(
                layout_for_state(&state, DetailArtAspect::Poster).composition,
                DetailComposition::BalancedDesktop
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tenfoot_theater_plate_leaves_space_for_sidebar_only() {
        let state = detail_state(InterfaceMode::TenFoot);
        let context = detail_theater_plate_context(&state).unwrap();
        assert_eq!(context.header_height, 0.);
        assert!(context.layout.scrim_rect.y.abs() < 0.001);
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
        assert_eq!(scrolled.layout.scrim_rect.y, base.layout.scrim_rect.y);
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
) -> Element<'_, DomainMessage> {
    let native_host_window = if ui::views::tenfoot::NATIVE_TV {
        state
            .windows
            .get(crate::domains::ui::windows::WindowKind::Main)
    } else {
        native_host_window
    };
    if state.interface_mode.is_tenfoot() {
        view_tenfoot_player(state, native_host_window)
            .map(DomainMessage::Player)
    } else if player::view::starts_soon(state) {
        let scale = state.domains.ui.state.size_provider.scale;
        playback_status_overlay_at_scale(PlaybackSurfaceStatus::Loading, scale)
            .map(DomainMessage::Player)
    } else {
        state.domains.player.state.view_with_actions(
            native_host_window,
            state.domains.ui.state.size_provider.scale,
            crate::remote::party::transport(state),
            DomainMessage::Player,
            |size| {
                ui::channels::broadcast::transport(state, size)
                    .or_else(|| player::cut::controls_row(state, size))
            },
        )
    }
}

/// Get the lucide font
pub fn lucide_font() -> Font {
    Font::with_name("lucide")
}
