//! User settings views
//!
//! This module provides views for user settings management.
//!
//! ## Architecture
//!
//! There are two view systems:
//! - **Legacy**: feature-gated via `legacy` module
//! - **Unified**: `view_unified_settings` - uses sidebar with `SettingsSection` enum
//!
//! The unified view is the new architecture with a sidebar for navigation.

use iced::Element;

use crate::{
    domains::{
        settings::state::SettingsSection,
        ui::{messages::UiMessage, views::admin::view_library_management},
    },
    state::State,
};

pub mod device_management;
pub mod sections;
mod server_playback;
pub mod sidebar;
pub mod workspace;

/// Match the settings shell's existing height breakpoint in design units;
/// compositor DPI has already been applied to these logical window bounds.
pub(super) fn compact_height(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && state
            .domains
            .ui
            .state
            .size_provider
            .viewport(state.window_size.width, state.window_size.height)
            .design_height
            < 500.0
}

fn heading() -> iced::Font {
    iced::Font {
        weight: iced::font::Weight::Semibold,
        ..iced::Font::with_name("Inter")
    }
}

pub(super) fn section_title(
    state: &State,
    label: &'static str,
) -> Element<'static, UiMessage> {
    if compact_height(state) {
        iced::widget::Space::new().height(0).into()
    } else {
        iced::widget::text(label)
            .font(heading())
            .size(state.domains.ui.state.size_provider.font.title_lg)
            .color(crate::domains::ui::theme::MediaServerTheme::TEXT_PRIMARY)
            .into()
    }
}

pub(super) fn section_spacing(state: &State) -> f32 {
    if compact_height(state) {
        state.domains.ui.state.size_provider.spacing.sm
    } else {
        state.domains.ui.state.size_provider.spacing.lg
    }
}

pub(super) fn section_padding(state: &State) -> f32 {
    if compact_height(state) {
        state.domains.ui.state.size_provider.spacing.sm
    } else {
        state.domains.ui.state.size_provider.scale(20.)
    }
}

#[cfg(feature = "legacy-settings")]
pub mod legacy;

// =============================================================================
// Unified Settings View (New Architecture)
// =============================================================================

/// Render the unified settings view with sidebar navigation
///
/// This is the new settings architecture that uses a sidebar for navigation
/// between sections. Each section is rendered by its corresponding view function
/// in the `sections` module.
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn view_unified_settings<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let current_section = state.domains.settings.current_section;

    // Render the content for the current section
    let content = match current_section {
        SettingsSection::Profile => workspace::view(state),
        SettingsSection::Playback => sections::view_playback_section(state),
        SettingsSection::Display => sections::view_display_section(state),
        SettingsSection::Theme => sections::view_theme_section(state),
        SettingsSection::Performance => {
            sections::view_performance_section(state)
        }
        SettingsSection::Security => sections::view_security_section(state),
        SettingsSection::Devices => workspace::view(state),
        SettingsSection::Libraries => view_library_management(state), //sections::view_libraries_section(state),
        SettingsSection::Users => workspace::view(state),
        SettingsSection::Server => workspace::view(state),
    };

    let background =
        sidebar::build_settings_layout(state, current_section, content);
    let confirmation = workspace::confirmation(state)
        .or_else(|| crate::domains::ui::views::admin::scan_confirmation(state));
    let browser_open = confirmation.is_none()
        && current_section == SettingsSection::Libraries
        && state.domains.library.state.library_form_data.is_some()
        && state.domains.library.state.media_root_browser.visible;
    let modal = confirmation.or_else(|| {
        browser_open.then(|| {
            crate::domains::ui::views::admin::view_media_root_browser(state)
        })
    });
    crate::domains::ui::widgets::modal_scope::optional_modal_scope(
        background,
        modal,
        move |key, modifiers, repeat, composing| {
            use crate::domains::settings::workspace::Message;
            use iced::keyboard::{Key, key::Named};
            if repeat
                || composing
                || modifiers.control()
                || modifiers.alt()
                || modifiers.logo()
            {
                return None;
            }
            if browser_open {
                return matches!(key, Key::Named(Named::Escape)).then(|| {
                    crate::domains::ui::settings_ui::SettingsUiMessage::LibraryMediaRoot(
                        crate::domains::library::media_root_browser::Message::Close,
                    ).into()
                });
            }
            if let Some((target, preview)) =
                crate::domains::settings::scan_intents::controls::preview(state)
            {
                use crate::domains::settings::scan_intents::controls::Message as ScanMessage;
                let message = match key {
                    Key::Named(Named::Escape) => {
                        ScanMessage::CancelPrepareScan(target.clone(), preview)
                    }
                    Key::Named(Named::Tab) => ScanMessage::TraversePreview(
                        target.clone(),
                        preview,
                        modifiers.shift(),
                    ),
                    _ => return None,
                };
                return Some(crate::domains::ui::settings_ui::SettingsUiMessage::Workspace(Message::Scan(message)).into());
            }
            let message = match key {
                Key::Named(Named::Escape) => Message::Cancel,
                Key::Named(Named::Tab) => Message::ModalNext,
                Key::Named(Named::Enter | Named::Space) => {
                    Message::ModalActivate
                }
                _ => return None,
            };
            Some(
                crate::domains::ui::settings_ui::SettingsUiMessage::Workspace(
                    message,
                )
                .into(),
            )
        },
    )
}
