//! Approved Appearance025 and exceptional publication028 composition.
use crate::{domains::ui::messages::UiMessage, state::State};
use iced::widget::{Space, button, column, container, row, text};
use iced::{Element, Length};

/// Approved Appearance025: hue applies independently; pattern stays staged.
pub(super) fn view<'a>(state: &'a State) -> Element<'a, UiMessage> {
    iced::widget::responsive(move |bounds| section(state, bounds.width))
        .height(Length::Shrink)
        .into()
}

fn section<'a>(
    state: &'a State,
    available_width: f32,
) -> Element<'a, UiMessage> {
    use crate::domains::settings::sections::theme::background::{
        COLOR_ID, Message, Phase, REGENERATE_ID,
    };
    use iced::widget::{image, slider};
    use iced::{Background, Border, Color, ContentFit};
    const COPY: Color = Color::from_rgb8(242, 242, 235);
    const MUTED: Color = Color::from_rgb8(179, 192, 194);
    let bg = &state.background;
    let requested_scale = state.domains.ui.state.size_provider.scale;
    let scale = if requested_scale.is_finite() && requested_scale > 0.0 {
        requested_scale
    } else {
        1.0
    };
    let action = |label: &'static str,
                  message: Message,
                  enabled: bool,
                  primary: bool,
                  id: &'static str|
     -> Element<'a, UiMessage> {
        let ui = message.ui();
        let preset = match id {
            "background-blue" => Some(0),
            "background-violet" => Some(14564),
            "background-rose" => Some(27307),
            _ => None,
        };
        let quiet =
            matches!(id, "appearance-background-reset" | "background-close");
        let close = id == "background-close";
        let copy = if enabled {
            COPY
        } else {
            Color::from_rgb8(102, 119, 123)
        };
        let dot = |turn: u16, size: f32| {
            container(Space::new().width(size * scale).height(size * scale))
                .style(move |_| container::Style {
                    background: Some(Background::Color(background_chip(turn))),
                    border: Border {
                        color: Color::from_rgb8(117, 146, 155),
                        width: if size == 18.0 { scale } else { 0.0 },
                        radius: (size * scale).into(),
                    },
                    ..Default::default()
                })
        };
        let label: Element<'a, UiMessage> = if id == COLOR_ID {
            row![
                dot(bg.hue.turn, 18.0),
                text(label).size(14.0 * scale).color(copy),
                Space::new().width(Length::Fill),
                text("⌄").size(14.0 * scale).color(copy)
            ]
            .spacing(12.0 * scale)
            .align_y(iced::Alignment::Center)
            .into()
        } else if let Some(turn) = preset {
            row![
                dot(turn, 12.0),
                text(label).size(13.0 * scale).color(copy),
                text("✓").size(13.0 * scale).color(if primary {
                    copy
                } else {
                    Color::TRANSPARENT
                })
            ]
            .spacing(6.0 * scale)
            .align_y(iced::Alignment::Center)
            .into()
        } else {
            text(label)
                .size(if close { 20.0 * scale } else { 14.0 * scale })
                .color(copy)
                .into()
        };
        let mut control = button(label)
            .padding(if close {
                [2.0 * scale, 7.0 * scale]
            } else if preset.is_some() {
                [6.0 * scale, 8.0 * scale]
            } else if quiet {
                [7.0 * scale, 10.0 * scale]
            } else {
                [9.0 * scale, 15.0 * scale]
            })
            .height(if close {
                28.0 * scale
            } else if preset.is_some() {
                36.0 * scale
            } else {
                40.0 * scale
            })
            .style(move |_, status| {
                let hovered = matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
                let disabled = status == button::Status::Disabled;
                button::Style {
                    background: Some(Background::Color(if disabled {
                        Color::from_rgb8(16, 23, 29)
                    } else if preset.is_some() || quiet {
                        if hovered {
                            Color::from_rgb8(25, 51, 57)
                        } else {
                            Color::TRANSPARENT
                        }
                    } else if primary {
                        if hovered {
                            Color::from_rgb8(45, 112, 121)
                        } else {
                            Color::from_rgb8(37, 95, 103)
                        }
                    } else if hovered {
                        Color::from_rgb8(25, 51, 57)
                    } else {
                        Color::from_rgb8(17, 27, 35)
                    })),
                    text_color: copy,
                    border: Border {
                        color: if disabled {
                            Color::from_rgb8(36, 51, 58)
                        } else if preset.is_some() {
                            if primary {
                                Color::from_rgb8(83, 110, 120)
                            } else {
                                Color::TRANSPARENT
                            }
                        } else if quiet {
                            Color::TRANSPARENT
                        } else if primary {
                            Color::from_rgb8(57, 123, 131)
                        } else {
                            Color::from_rgb8(41, 60, 68)
                        },
                        width: scale,
                        radius: (4.0 * scale).into(),
                    },
                    ..Default::default()
                }
            });
        if id == COLOR_ID {
            control = control.width(156.0 * scale);
        }
        if enabled {
            control = control.on_press(ui.clone());
        }
        let element = if enabled {
            crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                control, ui, scale, id,
            )
        } else {
            control.into()
        };
        container(element).id(id).into()
    };
    // The settings scroller supplies the real content width. Compare logical
    // dimensions, then scale the approved composition without shrinking text.
    let available = (available_width - 16.0 * scale).max(0.0);
    let stacked = available / scale < 750.0;
    let has_candidate = bg
        .candidate
        .as_ref()
        .and_then(|c| c.pair.as_ref())
        .is_some();
    let paired = has_candidate && available >= 650.0 * scale;
    let preview_width = if stacked {
        available.min(if paired { 580.0 * scale } else { 340.0 * scale })
    } else {
        (available - 324.0 * scale)
            .max(200.0 * scale)
            .min(580.0 * scale)
    };
    let single_width = if paired {
        (preview_width - 16.0 * scale) / 2.0
    } else {
        preview_width.min(340.0 * scale)
    };
    let preview = |label: &'static str,
                   pair: &crate::infra::background::Pair,
                   width: f32|
     -> Element<'a, UiMessage> {
        column![
            text(label).size(13.0 * scale).color(MUTED),
            container(
                image(pair.normal.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(ContentFit::Cover)
            )
            .width(width)
            .height(width * 2.0 / 3.0)
            .style(move |_| container::Style {
                border: Border {
                    color: Color::from_rgb8(41, 60, 68),
                    width: scale,
                    radius: (4.0 * scale).into()
                },
                ..Default::default()
            })
        ]
        .spacing(7.0 * scale)
        .into()
    };
    let unresolved = matches!(bg.phase, Phase::Uncertain | Phase::Checking);
    let current = preview(
        if unresolved {
            "Current preview"
        } else {
            "Current background"
        },
        &bg.selected,
        if has_candidate {
            single_width
        } else {
            preview_width
        },
    );
    let previews: Element<'a, UiMessage> = if let Some(candidate) =
        bg.candidate.as_ref().and_then(|c| c.pair.as_ref())
    {
        let new = preview("New pattern", candidate, single_width);
        if !paired {
            column![current, new].spacing(16.0 * scale).into()
        } else {
            row![current, new].spacing(16.0 * scale).into()
        }
    } else {
        current
    };
    let editing_enabled = bg.editable();
    let mut controls = column![
        text("Background accent").size(14.0 * scale).color(MUTED),
        row![
            action(
                bg.hue_name(),
                Message::OpenColor,
                editing_enabled,
                false,
                COLOR_ID
            ),
            action(
                "Reset blue",
                Message::SetHue(0),
                editing_enabled,
                false,
                "appearance-background-reset"
            )
        ]
        .spacing(8.0 * scale),
        text("Color changes keep your pattern. Updates immediately.")
            .size(13.0 * scale)
            .color(MUTED)
    ]
    .spacing(10.0 * scale)
    .width(Length::Fill);
    if bg.editor {
        let mut presets = row![].spacing(8.0 * scale);
        for (label, turn, id) in [
            ("Blue", 0, "background-blue"),
            ("Violet", 14564, "background-violet"),
            ("Rose", 27307, "background-rose"),
        ] {
            presets = presets.push(action(
                label,
                Message::SetHue(turn),
                true,
                bg.hue.turn == turn,
                id,
            ));
        }
        let editor = column![
            row![
                text("Background hue").size(14.0 * scale).color(COPY),
                Space::new().width(Length::Fill),
                action(
                    "×",
                    Message::CloseColor,
                    true,
                    false,
                    "background-close"
                )
            ]
            .align_y(iced::Alignment::Center),
            column![presets, Space::new().height(8.0 * scale)],
            row![
                text("Hue").size(13.0 * scale).color(MUTED),
                Space::new().width(Length::Fill),
                text(format!("{:.0}°", bg.hue_degrees()))
                    .size(13.0 * scale)
                    .color(MUTED)
            ],
            iced::widget::stack![
                container(
                    container(
                        Space::new().width(Length::Fill).height(8.0 * scale)
                    )
                    .style(move |_| container::Style {
                        background: Some(background_hue_rail()),
                        border: Border {
                            radius: (6.0 * scale).into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                )
                .width(Length::Fill)
                .height(24.0 * scale)
                .center_y(24.0 * scale),
                slider(0.0..=359.0, bg.hue_degrees(), |degrees| {
                    Message::SetHue(
                        (((degrees - 190.0).rem_euclid(360.0) * 65536.0 / 360.0)
                            .round() as u32
                            % 65536) as u16,
                    )
                    .ui()
                })
                .step(1.0)
                .height(24.0 * scale)
                .style(move |_, _| slider::Style {
                    rail: slider::Rail {
                        backgrounds: (
                            Color::TRANSPARENT.into(),
                            Color::TRANSPARENT.into()
                        ),
                        width: 8.0 * scale,
                        border: Border::default()
                    },
                    handle: slider::Handle {
                        shape: slider::HandleShape::Circle {
                            radius: 9.5 * scale
                        },
                        background: Color::from_rgb8(25, 51, 57).into(),
                        border_width: 2.0 * scale,
                        border_color: Color::from_rgb8(234, 244, 244)
                    }
                })
            ],
            text("Cloud brightness and color strength stay fixed.")
                .size(13.0 * scale)
                .color(MUTED)
        ]
        .spacing(12.0 * scale);
        controls = controls.push(
            container(editor)
                .padding(15.0 * scale)
                .max_width(400.0 * scale)
                .style(move |_| container::Style {
                    background: Some(Background::Color(Color::from_rgb8(
                        17, 27, 35,
                    ))),
                    border: Border {
                        color: Color::from_rgb8(64, 90, 101),
                        width: scale,
                        radius: (4.0 * scale).into(),
                    },
                    shadow: iced::Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.47),
                        offset: iced::Vector::new(0.0, 12.0 * scale),
                        blur_radius: 30.0 * scale,
                    },
                    ..Default::default()
                }),
        );
    }
    if let Some(error) = &bg.color_error {
        controls = controls.push(text(error).size(13.0 * scale).color(MUTED));
    }
    controls = controls.push(Space::new().height(8.0 * scale));
    let status = if !bg.loaded && bg.error.is_some() {
        "Couldn’t load the saved background."
    } else if !bg.loaded {
        "Loading background…"
    } else {
        match bg.phase {
            Phase::Idle => "",
            Phase::Generating => "Generating a new pattern…",
            Phase::Coloring => "Updating color…",
            Phase::Ready => "New pattern ready.",
            Phase::GenerationError => "Couldn’t generate a new pattern.",
            Phase::Applying => "Using the new background…",
            Phase::ApplyError => "Couldn’t use this background.",
            Phase::Uncertain => "The saved result needs checking",
            Phase::Checking => "Checking the saved result…",
        }
    };
    if !status.is_empty() {
        let label = text(status).size(14.0 * scale).color(
            if matches!(
                bg.phase,
                Phase::GenerationError | Phase::ApplyError | Phase::Uncertain
            ) {
                Color::from_rgb8(223, 176, 160)
            } else {
                COPY
            },
        );
        let status: Element<'a, UiMessage> = if bg.phase == Phase::Checking {
            row![
                iced::widget::canvas(CheckingMarker)
                    .width(10.0 * scale)
                    .height(10.0 * scale),
                label
            ]
            .spacing(10.0 * scale)
            .align_y(iced::Alignment::Center)
            .into()
        } else {
            label.into()
        };
        controls = controls.push(status);
    }
    let detail = if !bg.loaded && bg.error.is_some() {
        "Your bundled background preview is shown. Restart the player to try loading again."
    } else {
        match bg.phase {
            Phase::Generating => "Your current background stays in place.",
            Phase::GenerationError => "Your current background is kept.",
            Phase::Applying => {
                "The current background stays until this succeeds."
            }
            Phase::ApplyError => {
                "Your current background is kept. The new pattern is still here to try again."
            }
            Phase::Uncertain => {
                "Your current preview is unchanged. Try again to check the saved result."
            }
            Phase::Checking => "Your current preview stays on screen.",
            _ => "",
        }
    };
    if !detail.is_empty() {
        controls = controls.push(text(detail).size(13.0 * scale).color(MUTED));
    }
    if !unresolved {
        if let Some(error) = &bg.error {
            controls =
                controls.push(text(error).size(13.0 * scale).color(MUTED));
        }
    }
    let actions: Element<'a, UiMessage> = match bg.phase {
        Phase::Ready => row![
            action(
                "Use background",
                Message::Use,
                bg.can_use(),
                true,
                "background-use"
            ),
            action(
                "Cancel",
                Message::Cancel,
                bg.can_cancel(),
                false,
                "background-cancel"
            )
        ]
        .spacing(10.0 * scale)
        .into(),
        Phase::Generating | Phase::Coloring if bg.candidate.is_some() => {
            action(
                "Cancel generation",
                Message::Cancel,
                bg.can_cancel(),
                false,
                "background-cancel",
            )
        }
        Phase::GenerationError
        | Phase::ApplyError
        | Phase::Uncertain
        | Phase::Checking => row![
            action(
                "Try again",
                Message::Retry,
                bg.phase != Phase::Checking,
                matches!(
                    bg.phase,
                    Phase::Uncertain | Phase::Checking | Phase::ApplyError
                ),
                "background-retry"
            ),
            action(
                if bg.phase == Phase::GenerationError {
                    "Dismiss"
                } else {
                    "Cancel"
                },
                Message::Cancel,
                bg.can_cancel(),
                false,
                "background-cancel"
            )
        ]
        .spacing(10.0 * scale)
        .into(),
        Phase::Applying => row![
            action(
                "Use background",
                Message::Use,
                false,
                true,
                "background-use"
            ),
            action(
                "Cancel",
                Message::Cancel,
                false,
                false,
                "background-cancel"
            )
        ]
        .spacing(10.0 * scale)
        .into(),
        _ => action(
            "Regenerate background",
            Message::Regenerate,
            editing_enabled,
            false,
            REGENERATE_ID,
        ),
    };
    if bg.phase == Phase::Ready {
        controls = controls.push(text("Try another color on both previews, or keep the current pattern.").size(13.0 * scale).color(MUTED));
    }
    controls = controls.push(actions);
    let body: Element<'a, UiMessage> = if stacked {
        column![previews, controls].spacing(24.0 * scale).into()
    } else {
        row![previews, controls]
            .spacing(24.0 * scale)
            .align_y(iced::Alignment::Start)
            .into()
    };
    let mut section = column![
        column![
            text("Background").size(20.0 * scale).color(COPY),
            container(Space::new().width(Length::Fill).height(1.0 * scale))
                .style(move |_| container::Style {
                    background: Some(Background::Color(Color::from_rgb8(
                        41, 60, 68
                    ))),
                    ..Default::default()
                })
        ]
        .spacing(8.0 * scale),
        text(
            "One pattern across Home, Browse, Collections, Channels and Search."
        )
        .size(14.0 * scale)
        .color(MUTED),
        body
    ]
    .spacing(18.0 * scale);
    if bg.candidate.is_some() {
        section = section.push(text(if unresolved { "The new pattern may already be saved. Try again checks the same pattern." } else { "Keep the current pattern until you choose Use background. Cancel discards only the new pattern." }).size(13.0 * scale).color(MUTED));
    }
    container(section)
        .padding([12.0 * scale, 8.0 * scale])
        .width(Length::Fill)
        .into()
}

/// Source025 chip colors; custom hues use its fixed HSL saturation/lightness.
fn background_chip(turn: u16) -> iced::Color {
    use iced::Color;
    match turn {
        0 => Color::from_rgb8(37, 99, 115),
        14564 => Color::from_rgb8(116, 101, 143),
        27307 => Color::from_rgb8(140, 104, 118),
        _ => {
            let hue = (190.0 + f32::from(turn) * 360.0 / 65536.0)
                .rem_euclid(360.0)
                / 60.0;
            let chroma = (1.0_f32 - (2.0_f32 * 0.4 - 1.0).abs()) * 0.36;
            let x = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
            let (r, g, b) = match hue as u8 {
                0 => (chroma, x, 0.0),
                1 => (x, chroma, 0.0),
                2 => (0.0, chroma, x),
                3 => (0.0, x, chroma),
                4 => (x, 0.0, chroma),
                _ => (chroma, 0.0, x),
            };
            let m = 0.4 - chroma / 2.0;
            Color::from_rgb(r + m, g + m, b + m)
        }
    }
}

/// One continuous source025 rail beneath the native slider's transparent rails.
fn background_hue_rail() -> iced::Background {
    let mut gradient = iced::gradient::Linear::new(iced::Radians::PI / 2.0);
    for (index, (r, g, b)) in [
        (199, 110, 110),
        (199, 191, 110),
        (110, 199, 126),
        (110, 188, 199),
        (132, 110, 199),
        (199, 110, 166),
        (199, 110, 110),
    ]
    .into_iter()
    .enumerate()
    {
        gradient = gradient
            .add_stop(index as f32 / 6.0, iced::Color::from_rgb8(r, g, b));
    }
    iced::Background::Gradient(gradient.into())
}

/// Source028's small static progress ring; no timer or new interaction state.
struct CheckingMarker;
impl iced::widget::canvas::Program<UiMessage> for CheckingMarker {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::advanced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas::{Frame, Path, Stroke};
        let mut frame = Frame::new(renderer, bounds.size());
        frame.scale(bounds.width / 10.0);
        frame.stroke(
            &Path::circle(iced::Point::new(5.0, 5.0), 4.0),
            Stroke::default()
                .with_color(iced::Color::from_rgb8(133, 198, 200))
                .with_width(2.0),
        );
        let right = Path::new(|path| {
            for index in 0..=8 {
                let angle = -std::f32::consts::FRAC_PI_4
                    + index as f32 * std::f32::consts::FRAC_PI_2 / 8.0;
                let point = iced::Point::new(
                    5.0 + 4.0 * angle.cos(),
                    5.0 + 4.0 * angle.sin(),
                );
                if index == 0 {
                    path.move_to(point);
                } else {
                    path.line_to(point);
                }
            }
        });
        frame.stroke(
            &right,
            Stroke::default()
                .with_color(iced::Color::from_rgb8(41, 60, 68))
                .with_width(2.0),
        );
        vec![frame.into_geometry()]
    }
}
