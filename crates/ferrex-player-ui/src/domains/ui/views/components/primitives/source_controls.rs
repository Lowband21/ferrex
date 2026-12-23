//! Stateless paint and card-button geometry from the approved 023/022 sources.
//! Callers own messages, eligibility, focus IDs, keyboard wrapping and layout.
//! Control accents are resolved by callers, independently of background accent.
use super::control::{action_fill, action_foreground};
use crate::common::ui_utils::icon_text_with_size;
use iced::{
    Alignment, Border, Color, Theme,
    widget::{Button, button, container, row, text, text_input},
};
use lucide_icons::Icon;

#[derive(Debug, Clone, Copy)]
pub enum SourceCardAction {
    Play,
    Details,
}

#[derive(Debug, Clone, Copy)]
pub struct SourceControlPaint {
    pub scale: f32,
    pub focus_accent: Color,
    /// Default source copper is #B77A53; callers resolve custom control accents.
    pub card_primary_fill: Color,
}

impl SourceControlPaint {
    /// Native button without a message or ID. Wrap enabled actions with the
    /// existing keyboard_action and retain the caller's exact focus container.
    pub fn card_button<'a, Message: 'a>(
        self,
        action: SourceCardAction,
        label: impl Into<String>,
    ) -> Button<'a, Message> {
        let scale = self.normalized_scale();
        let base = match action {
            SourceCardAction::Play => self.card_primary_fill,
            SourceCardAction::Details => Color::from_rgb8(27, 52, 60),
        };
        let width = match action {
            SourceCardAction::Play => 92.0,
            SourceCardAction::Details => 114.0,
        };
        let icon = match action {
            SourceCardAction::Play => Icon::Play,
            SourceCardAction::Details => Icon::Info,
        };
        // Both label and icon inherit the foreground of this exact fill.
        let label = row![
            icon_text_with_size(icon, 16. * scale),
            text(label.into())
                .font(iced::Font::with_name("Inter"))
                .size(16. * scale)
                .wrapping(text::Wrapping::None)
        ]
        .spacing(8.0 * scale)
        .align_y(Alignment::Center);
        button(container(label).center(iced::Length::Fill))
            .width(width * scale)
            .height(38.0 * scale)
            .padding([6. * scale, 10. * scale])
            .style(move |_, status| {
                let disabled = status == button::Status::Disabled;
                let primary = matches!(action, SourceCardAction::Play);
                let fill = action_fill(base, status);
                button::Style {
                    background: Some(
                        if disabled {
                            base.scale_alpha(0.35)
                        } else {
                            fill
                        }
                        .into(),
                    ),
                    text_color: if disabled {
                        MUTED.scale_alpha(0.45)
                    } else if primary {
                        action_foreground(fill)
                    } else {
                        WHITE
                    },
                    border: Border {
                        color: if primary && !disabled { fill } else { LINE },
                        width: scale,
                        radius: (6.0 * scale).into(),
                    },
                    ..Default::default()
                }
            })
    }

    pub fn menu_heading(
        self,
    ) -> impl Fn(&Theme, button::Status) -> button::Style + Copy {
        move |_, status| button::Style {
            background: match status {
                button::Status::Hovered => {
                    Some(self.focus_accent.scale_alpha(0.10).into())
                }
                button::Status::Pressed => {
                    Some(self.focus_accent.scale_alpha(0.2).into())
                }
                _ => None,
            },
            text_color: if status == button::Status::Disabled {
                MUTED.scale_alpha(0.45)
            } else {
                WHITE
            },
            border: Border {
                radius: 2.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    pub fn filter_input(
        self,
    ) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + Copy {
        let focus = self.focus_accent;
        move |_, status| text_input::Style {
            background: Color::from_rgb8(17, 27, 35).into(),
            border: Border {
                color: if matches!(status, text_input::Status::Focused { .. }) {
                    focus
                } else {
                    Color::from_rgb8(41, 60, 68)
                },
                width: 1.0,
                radius: 3.0.into(),
            },
            icon: MUTED,
            placeholder: MUTED,
            value: WHITE,
            selection: focus,
        }
    }

    pub fn dialog_action(
        self,
        emphasized_border: bool,
    ) -> impl Fn(&Theme, button::Status) -> button::Style + Copy {
        let focus = self.focus_accent;
        move |_, status| {
            let disabled = status == button::Status::Disabled;
            let base = Color::from_rgb8(25, 51, 57);
            button::Style {
                background: Some(action_fill(base, status).into()),
                text_color: WHITE.scale_alpha(if disabled {
                    0.45
                } else {
                    1.0
                }),
                border: Border {
                    color: if emphasized_border { focus } else { LINE }
                        .scale_alpha(if disabled { 0.35 } else { 1.0 }),
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            }
        }
    }

    pub fn dialog_input(
        self,
    ) -> impl Fn(&Theme, text_input::Status) -> text_input::Style + Copy {
        let focus = self.focus_accent;
        move |_, status| text_input::Style {
            background: Color::from_rgb8(10, 17, 23).into(),
            border: Border {
                color: if matches!(status, text_input::Status::Focused { .. }) {
                    focus
                } else {
                    LINE
                },
                width: 1.0,
                radius: 4.0.into(),
            },
            icon: MUTED,
            placeholder: MUTED,
            value: WHITE,
            selection: focus,
        }
    }

    fn normalized_scale(self) -> f32 {
        if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            1.0
        }
    }
}

const WHITE: Color = Color::from_rgb8(242, 242, 235);
const MUTED: Color = Color::from_rgb8(179, 192, 194);
const LINE: Color = Color::from_rgb8(82, 101, 107);

impl SourceControlPaint {
    /// Opt-in approved022 naming wrapper. Other modals keep their existing paint.
    pub fn browse_naming_panel(_: &Theme) -> container::Style {
        container::Style {
            text_color: Some(WHITE),
            background: Some(Color::from_rgb8(17, 27, 35).into()),
            border: Border {
                color: Color::from_rgb8(41, 60, 68),
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}
