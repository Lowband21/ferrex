//! Playback section view
//!
//! Renders the playback settings section content including:
//! - Account subtitle defaults: Auto, On, or Off
//! - Seeking: Forward/backward seek amounts (coarse and fine)

use crate::domains::settings::subtitles::{self, Message};
use crate::domains::ui::settings_ui::SettingsUiMessage;
use ferrex_core::api::types::playback_defaults::SubtitleMode;
use iced::widget::{Space, button, column, container, row, text};
use iced::{Element, Length};

use crate::domains::ui::messages::UiMessage;
use crate::domains::ui::settings_ui::RuntimeConfigMessage;
use crate::domains::ui::theme::{self, MediaServerTheme};
use crate::domains::ui::widgets::setting_controls::{
    setting_row, setting_section, setting_slider_f64,
};
use crate::state::State;

/// Render the playback settings section
pub fn view_playback_section<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let config = &state.runtime_config;
    let fonts = state.domains.ui.state.size_provider.font;

    let mut content = column![super::super::section_title(state, "Playback")]
        .spacing(super::super::section_spacing(state))
        .padding(super::super::section_padding(state))
        .max_width(600);

    let preferences = &state.domains.settings.subtitles;
    content = content.push(setting_section(
        "Subtitles",
        Some("Saved for your account on this server"),
        fonts,
    ));
    let choices = [SubtitleMode::Auto, SubtitleMode::On, SubtitleMode::Off]
        .map(|choice| {
            button(text(subtitles::label(choice)).size(fonts.body))
                .width(Length::Fill)
                .padding([10, 16])
                .style(if subtitles::mode(state) == choice {
                    theme::Button::Primary.style()
                } else {
                    theme::Button::Secondary.style()
                })
                .on_press_maybe((!preferences.busy()).then(|| {
                    SettingsUiMessage::SubtitlePreference(Message::Select(
                        choice,
                    ))
                    .into()
                }))
                .into()
        });
    content = content.push(row(choices).spacing(8));
    content = content.push(text("Auto keeps subtitles off when audio in the library language is available; otherwise it enables matching subtitles. On uses matching subtitles whenever available. Off keeps them off.").size(fonts.caption).color(MediaServerTheme::TEXT_SECONDARY));
    if let Some(status) = preferences.status() {
        content = content.push(text(status).size(fonts.caption));
    }
    if let Some(error) = &preferences.error {
        content = content.push(
            text(error)
                .size(fonts.caption)
                .color(MediaServerTheme::ERROR),
        );
    }
    content = content.push(
        button(text("Refresh account preference").size(fonts.caption))
            .style(theme::Button::Text.style())
            .on_press_maybe((!preferences.busy()).then(|| {
                SettingsUiMessage::SubtitlePreference(Message::Refresh).into()
            })),
    );

    if let Some(panel) = crate::domains::settings::story::panel(state) {
        content = content
            .push(setting_section(
                "Story",
                Some("For your account on this server"),
                fonts,
            ))
            .push(
                text(panel.text)
                    .size(fonts.caption)
                    .color(MediaServerTheme::TEXT_SECONDARY),
            );
        if !panel.buttons.is_empty() {
            let mut actions = row![].spacing(8);
            for (_, label, message) in panel.buttons {
                actions = actions.push(
                    button(text(label).size(fonts.body))
                        .padding([10, 16])
                        .style(theme::Button::Secondary.style())
                        .on_press(UiMessage::from(SettingsUiMessage::Story(
                            message,
                        ))),
                );
            }
            content = content.push(actions);
        }
    }

    // ========== SEEKING ==========
    content = content.push(setting_section(
        "Seeking",
        Some("Skip amounts for keyboard shortcuts and controls"),
        fonts,
    ));

    // Coarse seek (arrow keys)
    content = content.push(
        column![
            iced::widget::text("Coarse Seek (Arrow Keys)")
                .size(fonts.caption)
                .color(MediaServerTheme::TEXT_SECONDARY),
            Space::new().height(4),
            setting_row(vec![
                setting_slider_f64(
                    "Forward",
                    config.seek_forward_coarse(),
                    5.0..=120.0,
                    "sec",
                    0,
                    |v| RuntimeConfigMessage::SeekForwardCoarse(v).into(),
                    fonts,
                ),
                setting_slider_f64(
                    "Backward",
                    config.seek_backward_coarse(),
                    5.0..=120.0,
                    "sec",
                    0,
                    |v| RuntimeConfigMessage::SeekBackwardCoarse(v).into(),
                    fonts,
                ),
            ]),
        ]
        .spacing(8),
    );

    content = content.push(Space::new().height(8));

    // Fine seek (shift + arrow keys)
    content = content.push(
        column![
            iced::widget::text("Fine Seek (Shift + Arrow Keys)")
                .size(fonts.caption)
                .color(MediaServerTheme::TEXT_SECONDARY),
            Space::new().height(4),
            setting_row(vec![
                setting_slider_f64(
                    "Forward",
                    config.seek_forward_fine(),
                    1.0..=60.0,
                    "sec",
                    0,
                    |v| RuntimeConfigMessage::SeekForwardFine(v).into(),
                    fonts,
                ),
                setting_slider_f64(
                    "Backward",
                    config.seek_backward_fine(),
                    1.0..=60.0,
                    "sec",
                    0,
                    |v| RuntimeConfigMessage::SeekBackwardFine(v).into(),
                    fonts,
                ),
            ]),
        ]
        .spacing(8),
    );

    container(content)
        .width(Length::Fill)
        .style(theme::Container::Default.style())
        .into()
}
