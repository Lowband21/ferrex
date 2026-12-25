//! Display section view
//!
//! Renders the display settings section with unified scaling controls:
//! - Scale preset buttons (Compact, Default, Large, Huge, TV)
//! - Custom scale slider with on_release (0.5x - 3.0x)
//! - Manual numeric entry for precise values
//! - Poster quality settings for library and detail views

use iced::widget::{Space, column, container, scrollable, text};
use iced::{Element, Length};

use crate::domains::settings::sections::display::messages::DisplayMessage;
use crate::domains::ui::messages::UiMessage;
use crate::domains::ui::settings_ui::SettingsUiMessage;
use crate::domains::ui::theme::{self, MediaServerTheme};
use crate::domains::ui::widgets::setting_controls::{
    scale_preset_buttons, scale_slider, setting_dropdown, setting_row,
    setting_section, setting_slider,
};
use crate::state::State;
use ferrex_core::player_prelude::UserScale;
use ferrex_model::PosterSize;

/// Render the display settings section
pub fn view_display_section<'a>(state: &'a State) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let fonts = sizes.font;
    let display_state = &state.domains.settings.display;
    let desktop = !state.interface_mode.is_tenfoot();
    let scaling_ctx = &state.domains.ui.state.scaling_context;
    let user_scale = scaling_ctx.user_scale;
    let preview_scale = state.domains.ui.state.scale_slider_preview;
    let scale_text = &state.domains.ui.state.scale_text_input;

    let mut content = column![]
        .spacing(super::super::section_spacing(state))
        .padding(super::super::section_padding(state))
        .max_width(if desktop { sizes.scale(700.) } else { 700. });

    // Header
    content = content.push(super::super::section_title(state, "Display"));

    if desktop {
        use crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id;
        let reduced = display_state.reduce_poster_motion;
        let message: UiMessage = SettingsUiMessage::Display(
            DisplayMessage::SetReducePosterMotion(!reduced),
        )
        .into();
        let toggle = iced::widget::toggler(reduced)
            .label("Reduce poster motion")
            .text_size(fonts.body)
            .size(sizes.scale(22.))
            .spacing(sizes.spacing.md)
            .on_toggle(move |v| {
                SettingsUiMessage::Display(
                    DisplayMessage::SetReducePosterMotion(v),
                )
                .into()
            });
        content=content.push(column![
            keyboard_action_with_id(container(toggle).padding(sizes.spacing.xs),message,sizes.scale,"display-reduce-poster-motion"),
            container(text("Show artwork and poster menus immediately, without fades or flips.")
                 .size(fonts.caption)
                 .color(MediaServerTheme::TEXT_SECONDARY)).padding([0.,sizes.spacing.xs])
        ].spacing(sizes.spacing.xs));
    }

    // Interface Scale section
    content = content.push(setting_section(
        "Interface Scale",
        Some("Adjust the size of all UI elements including text"),
        fonts,
    ));

    // Scale preset buttons
    if desktop {
        content = content.push(desktop_presets(sizes, user_scale));
    } else {
        content = content.push(scale_preset_buttons(
            user_scale,
            |preset| SettingsUiMessage::SetScalePreset(preset).into(),
            fonts,
        ));
    }

    if !desktop {
        content = content.push(Space::new().height(12));
    }

    // Scale slider with on_release behavior (only applies when released)
    content = content.push(scale_slider(
        "Fine Tune",
        user_scale,
        preview_scale,
        0.5..=3.0,
        |v| SettingsUiMessage::ScaleSliderPreview(v).into(),
        |v| SettingsUiMessage::SetUserScale(UserScale::Custom(v)).into(),
        |s| SettingsUiMessage::ScaleTextInput(s).into(),
        scale_text,
        fonts,
    ));

    if !desktop {
        content = content.push(Space::new().height(24));
    }

    // Library Grid section
    content = content.push(setting_section(
        "Library Grid",
        Some("Poster spacing and layout for grid views"),
        fonts,
    ));
    content = content.push(setting_slider(
        "Poster gap",
        display_state.grid_poster_gap,
        0.0..=80.0,
        "scaled units",
        1,
        |value| {
            SettingsUiMessage::Display(DisplayMessage::SetGridPosterGap(
                format!("{value:.1}"),
            ))
            .into()
        },
        fonts,
    ));

    if !desktop {
        content = content.push(Space::new().height(24));
    }

    // Scrollbar section
    content = content.push(setting_section(
        "Scrollbars",
        Some("Adjust minimum scrollbar thumb size for easier grabbing"),
        fonts,
    ));
    content = content.push(setting_slider(
        "Minimum thumb length",
        display_state.scrollbar_scroller_min_length_px,
        2.0..=120.0,
        "px",
        0,
        |value| {
            SettingsUiMessage::Display(
                DisplayMessage::SetScrollbarScrollerMinLength(format!(
                    "{value:.0}"
                )),
            )
            .into()
        },
        fonts,
    ));

    if !desktop {
        content = content.push(Space::new().height(24));
    }

    // Poster Quality section
    content = content.push(setting_section(
        "Poster Quality",
        Some("Image quality for posters in different contexts"),
        fonts,
    ));

    content = content.push(setting_row(vec![
        setting_dropdown(
            "Library Grid",
            &PosterSize::ALL,
            display_state.library_poster_quality,
            |q| {
                SettingsUiMessage::Display(
                    DisplayMessage::SetLibraryPosterQuality(q),
                )
                .into()
            },
            fonts,
        ),
        setting_dropdown(
            "Detail View",
            &PosterSize::ALL,
            display_state.detail_poster_quality,
            |q| {
                SettingsUiMessage::Display(
                    DisplayMessage::SetDetailPosterQuality(q),
                )
                .into()
            },
            fonts,
        ),
    ]));

    // Wrap in scrollable container
    let scrollable_content = scrollable(content)
        .id(crate::domains::settings::workspace::DISPLAY_SETTINGS_SCROLL_ID)
        .height(Length::Fill)
        .style(|theme, status| {
            let mut style = scrollable::default(theme, status);
            style.container.background =
                Some(iced::Background::Color(MediaServerTheme::SURFACE_DIM));
            style
        });

    container(scrollable_content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::Container::Default.style())
        .into()
}

/// A preset is a persistent choice. It keeps the same focus target when
/// changing the scale wraps the buttons onto another line.
fn desktop_presets(
    sizes: &crate::infra::design_tokens::SizeProvider,
    current: f32,
) -> Element<'static, UiMessage> {
    use crate::{
        domains::ui::{
            views::components::primitives::{
                ControlRole, ControlState, ControlStyle,
            },
            widgets::keyboard_action::keyboard_action_with_id,
        },
        infra::design_tokens::ScalePreset,
    };
    use iced::widget::{button, row};
    let mut presets = row![].spacing(sizes.spacing.sm);
    for &preset in ScalePreset::ALL {
        let selected = (current - preset.scale_factor()).abs() < 0.01;
        let message: UiMessage =
            SettingsUiMessage::SetScalePreset(preset).into();
        let label = text(preset.display_name()).size(sizes.font.body);
        let mut value = row![]
            .spacing(sizes.spacing.xs)
            .align_y(iced::Alignment::Center);
        if selected {
            value = value.push(crate::common::ui_utils::icon_text_with_size(
                lucide_icons::Icon::Check,
                sizes.font.caption,
            ));
        }
        value = value.push(
            text(format!("{:.0}%", 100. * preset.scale_factor()))
                .size(sizes.font.caption),
        );
        let content = column![
            if selected {
                label.font(super::super::heading())
            } else {
                label
            },
            value,
        ]
        .spacing(sizes.spacing.xs)
        .align_x(iced::Alignment::Center);
        let control = button(container(content).center_x(Length::Fill))
            .width(sizes.scale(116.))
            .padding(sizes.spacing.sm)
            .style(ControlStyle::desktop(sizes).button(
                ControlRole::Secondary,
                ControlState {
                    selected,
                    focused: false,
                },
            ))
            .on_press(message.clone());
        presets = presets.push(keyboard_action_with_id(
            control,
            message,
            sizes.scale,
            format!("display-scale-{preset:?}"),
        ));
    }
    presets.wrap().into()
}
