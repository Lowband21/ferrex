//! Stateless paint and card-button geometry from the approved 023/022 sources.
//! Callers own messages, eligibility, focus IDs, keyboard wrapping and layout.
//! Control accents are resolved by callers, independently of background accent.
//!
//! This extraction preserves the sources' mixed scale behavior: card extents,
//! content and border scale, while card padding and menu/filter/dialog paint
//! metrics stay unscaled. Geometry corrections require a separate change.
use iced::{
    Alignment, Border, Color, Theme,
    widget::{Button, button, canvas, container, row, text, text_input},
};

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
        let label = row![
            canvas(SourceActionIcon { action })
                .width(16.0 * scale)
                .height(16.0 * scale),
            text(label.into()).size(16.0 * scale)
        ]
        .spacing(8.0 * scale)
        .align_y(Alignment::Center);
        button(label)
            .width(width * scale)
            .height(38.0 * scale)
            .padding([8, 12])
            .style(move |_, status| {
                let disabled = status == button::Status::Disabled;
                let hot = is_hot(status);
                button::Style {
                    background: Some(
                        (if disabled {
                            base.scale_alpha(0.35)
                        } else if hot {
                            crate::infra::theme::lighten(base, 0.04)
                        } else {
                            base
                        })
                        .into(),
                    ),
                    text_color: if disabled {
                        MUTED.scale_alpha(0.45)
                    } else {
                        WHITE
                    },
                    border: Border {
                        color: LINE,
                        width: scale,
                        radius: (2.0 * scale).into(),
                    },
                    ..Default::default()
                }
            })
    }

    pub fn menu_heading(
        self,
    ) -> impl Fn(&Theme, button::Status) -> button::Style + Copy {
        move |_, status| button::Style {
            background: is_hot(status)
                .then_some(Color::from_rgba8(133, 198, 200, 0.08).into()),
            text_color: WHITE,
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
            let hot = is_hot(status);
            button::Style {
                background: Some(
                    Color::from_rgb8(
                        if hot { 30 } else { 25 },
                        if hot { 61 } else { 51 },
                        if hot { 67 } else { 57 },
                    )
                    .into(),
                ),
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

#[derive(Debug, Clone, Copy)]
struct SourceActionIcon {
    action: SourceCardAction,
}

impl<Message> canvas::Program<Message> for SourceActionIcon {
    type State = ();

    fn draw(
        &self,
        _: &Self::State,
        renderer: &iced::Renderer,
        _: &Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        use canvas::{Frame, Path, Stroke};
        use iced::Point;

        let mut frame = Frame::new(renderer, bounds.size());
        frame.scale(bounds.width / 16.0);
        match self.action {
            SourceCardAction::Play => frame.fill(
                &Path::new(|p| {
                    p.move_to(Point::new(3.0, 0.0));
                    p.line_to(Point::new(3.0, 16.0));
                    p.line_to(Point::new(15.0, 8.0));
                    p.close();
                }),
                WHITE,
            ),
            SourceCardAction::Details => {
                frame.stroke(
                    &Path::circle(Point::new(8.0, 8.0), 7.1),
                    Stroke::default().with_color(MUTED).with_width(0.9),
                );
                frame.stroke(
                    &Path::line(Point::new(8.0, 7.1), Point::new(8.0, 11.6)),
                    Stroke::default().with_color(WHITE).with_width(1.3),
                );
                frame.fill(&Path::circle(Point::new(8.0, 4.5), 0.65), WHITE);
            }
        }
        vec![frame.into_geometry()]
    }
}

fn is_hot(status: button::Status) -> bool {
    matches!(status, button::Status::Hovered | button::Status::Pressed)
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
                radius: 0.0.into(),
            },
            ..Default::default()
        }
    }
}
