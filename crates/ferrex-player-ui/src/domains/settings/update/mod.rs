//! Desktop settings update adapter.
//!
//! `ferrex-player-settings` owns the UI-agnostic reducers. This module maps the
//! reducer effects to desktop tasks, cross-domain events, and runtime UI caches.

use crate::{
    common::messages::{CrossDomainEvent, DomainMessage, DomainUpdateResult},
    domains::{
        auth::types::AuthenticationFlow,
        settings::{
            messages::SettingsMessage, sections::theme::ThemeMessage,
            shared_look,
        },
    },
    infra::{
        constants::layout::calculations::ScaledLayout,
        design_tokens::{ScalingContext, SizeProvider},
        shader_widgets::poster,
        theme::use_palette,
    },
    state::State,
};
use ferrex_design::palette::Colors;
use ferrex_player_api::auth::AutoLoginScope;
use ferrex_player_settings::update::{
    SettingsEffect, SettingsUpdate, SettingsUpdateContext, SettingsUpdateTarget,
};
use iced::Task;

/// Main settings update handler.
pub fn update_settings(
    state: &mut State,
    message: SettingsMessage,
) -> DomainUpdateResult {
    let persist = matches!(
        &message,
        SettingsMessage::SetUserScale(_)
            | SettingsMessage::SetScalePreset(_)
            | SettingsMessage::Display(_)
            | SettingsMessage::Playback(_)
            | SettingsMessage::Theme(
                ThemeMessage::Choose(_)
                    | ThemeMessage::Wallpaper(_)
                    | ThemeMessage::Keep
            )
    );
    let theme = matches!(&message, SettingsMessage::Theme(_));
    let before = state.domains.settings.theme;
    if let SettingsMessage::AutoLoginToggled(result) = &message {
        sync_auto_login_auth_state(state, result);
    }

    let pin_policy = (&state.domains.auth.state.pin_policy).into();
    let update = {
        let settings = &mut state.domains.settings;
        ferrex_player_settings::update::update_settings(
            SettingsUpdateTarget {
                current_section: &mut settings.current_section,
                security: &mut settings.security,
                preferences: &mut settings.preferences,
                playback: &mut settings.playback,
                display: &mut settings.display,
                theme: &mut settings.theme,
            },
            message,
            SettingsUpdateContext { pin_policy },
        )
    };

    let mut result = apply_settings_update(state, update);
    match (theme, persist) {
        (true, true) => {
            let sent = shared_look::chosen(state, before);
            result.task = Task::batch([result.task, sent]);
        }
        (true, false) => shared_look::tried(state, before),
        _ => {}
    }
    if persist {
        let saved = super::persistence::save(state);
        super::persistence::record_save(
            &mut state.domains.settings.preferences.error,
            saved,
            super::persistence::APPLIED_NOT_SAVED,
        );
    }
    result
}

fn apply_settings_update(
    state: &mut State,
    update: SettingsUpdate,
) -> DomainUpdateResult {
    let mut tasks = Vec::new();
    let mut events = Vec::new();

    for effect in update.effects {
        match effect {
            SettingsEffect::CheckUserHasPin => {
                tasks.push(check_user_has_pin_task(state));
            }
            SettingsEffect::ToggleAutoLogin { enabled } => {
                tasks.push(toggle_auto_login_task(state, enabled));
            }
            SettingsEffect::AuthCommandRequested(command) => {
                events.push(CrossDomainEvent::AuthCommandRequested(command));
            }
            SettingsEffect::ApplyUserScale(user_scale) => {
                apply_user_scale_runtime(state, user_scale.scale_factor());
            }
            SettingsEffect::ApplyScalePreset(preset) => {
                apply_scale_preset_runtime(state, preset);
            }
            SettingsEffect::RefreshGridLayout => refresh_grid_layout(state),
            SettingsEffect::ApplyColors(colors) => apply_colors(state, colors),
        }
    }

    let task = if tasks.is_empty() {
        Task::none()
    } else {
        Task::batch(tasks)
    };

    DomainUpdateResult::with_events(task, events)
}

/// Draws the app in these colors from the next frame on.
pub(super) fn apply_colors(state: &mut State, colors: Colors) {
    use_palette(colors.into());
    state
        .domains
        .ui
        .state
        .background_shader_state
        .take_palette();
}

fn check_user_has_pin_task(state: &State) -> Task<DomainMessage> {
    let auth_service = state.domains.auth.state.auth_service.clone();
    Task::perform(
        async move {
            let maybe_user =
                auth_service.get_current_user().await.ok().flatten();
            if let Some(user) = maybe_user {
                auth_service
                    .check_device_auth(user.id)
                    .await
                    .map(|status| status.has_pin)
                    .unwrap_or(false)
            } else {
                false
            }
        },
        |has_pin| {
            DomainMessage::Settings(SettingsMessage::UserHasPinResult(has_pin))
        },
    )
}

fn toggle_auto_login_task(state: &State, enabled: bool) -> Task<DomainMessage> {
    let auth_service = state.domains.settings.auth_service.clone();
    Task::perform(
        async move {
            auth_service
                .set_auto_login_scope(enabled, AutoLoginScope::UserDefault)
                .await
                .map_err(|error| error.to_string())?;
            auth_service
                .set_auto_login_scope(enabled, AutoLoginScope::DeviceOnly)
                .await
                .map_err(|error| error.to_string())?;
            Ok(enabled)
        },
        |result| {
            DomainMessage::Settings(SettingsMessage::AutoLoginToggled(result))
        },
    )
}

fn apply_user_scale_runtime(state: &mut State, user_scale: f32) {
    state
        .domains
        .ui
        .state
        .scaling_context
        .set_user_scale(user_scale);
    refresh_scaled_runtime(state);
}

fn apply_scale_preset_runtime(
    state: &mut State,
    preset: ferrex_player_settings::ScalePreset,
) {
    state.domains.ui.state.scaling_context =
        ScalingContext::from_preset(preset);
    refresh_scaled_runtime(state);
}

pub fn refresh_scaled_runtime(state: &mut State) {
    let effective_scale =
        state.domains.ui.state.scaling_context.effective_scale();
    let poster_gap = state.domains.settings.display.grid_poster_gap;
    let design = state.design_preview.as_ref().and_then(|p| p.bundle.clone());
    let mut sizes = SizeProvider::new(state.domains.ui.state.scaling_context);
    if let Some(bundle) = design.as_ref() {
        sizes = sizes.with_design(bundle.clone());
    }
    state.domains.ui.state.size_provider = sizes;
    state.domains.ui.state.scaled_layout = ScaledLayout::with_design(
        effective_scale,
        poster_gap,
        design.as_deref(),
    );
    // Poster text uses its existing SDF atlas; only its runtime scale changes.
    let text_scale = state.domains.ui.state.size_provider.font.caption
        / crate::infra::design_tokens::FontTokens::BASE.caption;
    poster::set_text_scale(if design.is_some() {
        text_scale
    } else {
        effective_scale
    });
    refresh_grid_instances(state);
    refresh_carousel_instances(state);
}

pub(crate) fn refresh_grid_layout(state: &mut State) {
    let effective_scale =
        state.domains.ui.state.scaling_context.effective_scale();
    let poster_gap = state.domains.settings.display.grid_poster_gap;
    state.domains.ui.state.scaled_layout = ScaledLayout::with_design(
        effective_scale,
        poster_gap,
        state
            .design_preview
            .as_ref()
            .and_then(|p| p.bundle.as_deref()),
    );
    refresh_grid_instances(state);
}

fn refresh_grid_instances(state: &mut State) {
    for tab_id in state.tab_manager.tab_ids() {
        if let Some(tab) = state.tab_manager.get_tab_mut(tab_id)
            && let Some(grid_state) = tab.grid_state_mut()
        {
            grid_state.update_for_scale(&state.domains.ui.state.scaled_layout);
        }
    }
}

fn refresh_carousel_instances(state: &mut State) {
    use crate::domains::ui::views::{
        detail::{DetailArtAspect, DetailRailCardVariant, layout_for_state},
        virtual_carousel::types::CarouselKey,
    };
    let layout = state.domains.ui.state.scaled_layout;
    let design_active = state
        .design_preview
        .as_ref()
        .is_some_and(|p| p.bundle.is_some());
    let detail = layout_for_state(state, DetailArtAspect::Poster);
    let home_width =
        crate::domains::ui::home_rows::runtime::rail_viewport(state);
    for key in state.domains.ui.state.carousel_registry.keys() {
        if let Some(carousel) =
            state.domains.ui.state.carousel_registry.get_mut(&key)
        {
            // Preview geometry and virtualized strides must move together.
            // Keep the ordinary runtime's existing layout behavior untouched.
            if design_active {
                let variant = match key {
                    CarouselKey::DetailCast { .. } => {
                        Some(DetailRailCardVariant::Profile)
                    }
                    CarouselKey::ShowSeasons(_)
                    | CarouselKey::DetailRelated { .. } => {
                        Some(DetailRailCardVariant::Poster)
                    }
                    CarouselKey::SeasonEpisodes(_)
                    | CarouselKey::DetailSeriesEpisodes(_)
                    | CarouselKey::DetailEpisodeSiblings(_) => {
                        Some(DetailRailCardVariant::StillWide)
                    }
                    _ => None,
                };
                if let Some(variant) = variant {
                    let metrics = detail.rail.metrics_for(variant);
                    carousel.item_width = metrics.card_width;
                    carousel.item_spacing = metrics.gap;
                } else if matches!(
                    key,
                    CarouselKey::AllMovies
                        | CarouselKey::AllSeries
                        | CarouselKey::LibraryMovies(_)
                        | CarouselKey::LibrarySeries(_)
                ) {
                    carousel.item_width = layout.container_width;
                    carousel.item_spacing = layout.poster_gap;
                }
            }
            let width = if matches!(key, CarouselKey::HomeRow(_)) {
                home_width
            } else {
                state.window_size.width.max(1.0)
            };
            carousel.update_dimensions(width);
        }
    }
    crate::domains::ui::home_rows::runtime::initialize(state);
}

fn sync_auto_login_auth_state(
    state: &mut State,
    result: &Result<bool, String>,
) {
    if let Ok(enabled) = result {
        state.domains.auth.state.auto_login_enabled = *enabled;
        if let AuthenticationFlow::EnteringCredentials {
            remember_device, ..
        } = &mut state.domains.auth.state.auth_flow
        {
            *remember_device = *enabled;
        }
    }
}
