//! How native Iced buttons show their role, a choice and the keyboard.
//!
//! The desktop takes its looks from the theme of the app. Television has looks
//! of its own, made to be read from the couch. Both are square.
use crate::{
    domains::ui::theme::{self, Button},
    infra::{
        design_tokens::{SizeProvider, SurfaceTokens},
        theme::{
            DEFAULT_ACCENT, accent,
            accent::{focus_on_slate, no_lighter_than},
        },
    },
};
use ferrex_player_kit::{Kit, color::mix, tone, word};
use iced::{Border, Color, Font, Theme, font::Weight, widget::button};

#[derive(Debug, Clone, Copy, Default)]
pub struct ControlState {
    /// Caller-managed keyboard or directional focus, independent of selection.
    pub focused: bool,
    /// An explicit retained choice, never inferred from hover or focus.
    pub selected: bool,
}

/// How much a control stands out.
///
/// A ground is rare, so that it says something. The one leading action has
/// it, the labelled ones beside that, and the choices in a form or a dialog.
/// A word that only helps has none until the pointer is on it, and neither
/// has one that opens a menu or a panel from a bar. The keyboard draws its
/// ring around them, on television the remote does, and what is open has the
/// accent. A sign on a picture has a soft shadow instead. In a bar lines part
/// the cells, and a line in the accent marks the chosen one.
#[derive(Debug, Clone, Copy)]
pub enum ControlRole {
    /// The one that most people came for, in copper.
    Primary,
    /// A labelled one beside it.
    Secondary,
    /// One that only helps, as a bare word or sign.
    Quiet,
}

impl ControlRole {
    /// The letters of its word, which are stronger on copper.
    pub fn font(self) -> Font {
        Kit::font(match self {
            Self::Primary => Weight::Semibold,
            Self::Secondary | Self::Quiet => Weight::Medium,
        })
    }
}

/// Opt-in presentation adapter. Native Button still owns pointer/press state;
/// pass no `on_press` message to disable it. This adds no keyboard handling,
/// global theme mutation, animation, or domain selection behavior.
#[derive(Debug, Clone, Copy)]
pub struct ControlStyle {
    surfaces: SurfaceTokens,
    scale: f32,
    couch: bool,
}

impl ControlStyle {
    /// The square controls of the desktop app.
    pub fn desktop(sizes: &SizeProvider) -> Self {
        Self {
            surfaces: SurfaceTokens::from_sizes(sizes),
            scale: sizes.scale,
            couch: false,
        }
    }

    /// The controls of television.
    pub fn couch(sizes: &SizeProvider) -> Self {
        Self {
            couch: true,
            ..Self::desktop(sizes)
        }
    }

    pub fn button(
        self,
        role: ControlRole,
        state: ControlState,
    ) -> impl Fn(&Theme, button::Status) -> button::Style + Copy {
        move |theme, status| {
            if self.couch {
                self.on_the_couch(role, state, status)
            } else {
                self.square(role, state, theme, status)
            }
        }
    }

    fn square(
        self,
        role: ControlRole,
        state: ControlState,
        theme: &Theme,
        status: button::Status,
    ) -> button::Style {
        let lead = matches!(role, ControlRole::Primary);
        let look = match role {
            ControlRole::Primary => Button::Primary,
            _ if state.selected => Button::Chosen,
            ControlRole::Secondary => Button::Secondary,
            ControlRole::Quiet => Button::Icon,
        };
        let style =
            theme::resolved_button_style(self.surfaces, look)(theme, status);
        if !state.focused || status == button::Status::Disabled {
            return style;
        }
        // The accent does not stand out from copper.
        let ring = if lead {
            word::text()
        } else {
            focus_on_slate(accent())
        };
        button::Style {
            border: Border {
                color: ring,
                width: 2.0 * self.scale,
                ..style.border
            },
            ..style
        }
    }

    fn on_the_couch(
        self,
        role: ControlRole,
        state: ControlState,
        status: button::Status,
    ) -> button::Style {
        let surfaces = self.surfaces;
        let focus = surfaces.focus(focus_on_slate(accent()));
        let disabled = status == button::Status::Disabled;
        let focused = state.focused && !disabled;
        let hot =
            matches!(status, button::Status::Hovered | button::Status::Pressed);
        if matches!(role, ControlRole::Quiet) {
            let strength = match (state.selected, status) {
                (_, button::Status::Disabled) => 0.0,
                (_, button::Status::Pressed) => 0.27,
                (true, button::Status::Hovered) => 0.23,
                (true, _) => 0.18,
                (false, button::Status::Hovered) => 0.09,
                (false, _) => 0.0,
            };
            return button::Style {
                background: (strength > 0.0)
                    .then(|| under_words(focus).scale_alpha(strength).into()),
                text_color: if disabled {
                    surfaces.secondary(word::soft()).scale_alpha(0.45)
                } else {
                    surfaces.primary(word::text())
                },
                border: Border {
                    color: if focused { focus } else { Color::TRANSPARENT },
                    width: if focused { 2.0 * self.scale } else { 0.0 },
                    radius: surfaces.control_radius(0.0).into(),
                },
                ..Default::default()
            };
        }

        let lead = matches!(role, ControlRole::Primary);
        let selected = state.selected && !lead;
        let plane = surfaces.surface(if selected {
            tone::selected()
        } else {
            tone::raised()
        });
        let fill = match status {
            button::Status::Disabled if lead => mix(plane, word::lead(), 0.2),
            button::Status::Hovered if lead => {
                mix(word::lead(), word::text(), 0.12)
            }
            button::Status::Pressed if lead => {
                mix(word::lead(), word::on_lead(), 0.08)
            }
            button::Status::Active if lead => word::lead(),
            button::Status::Hovered => {
                surfaces.surface_hover(mix(plane, word::text(), 0.08))
            }
            button::Status::Pressed => mix(plane, word::on_lead(), 0.45),
            button::Status::Active | button::Status::Disabled => plane,
        };
        let (line, width) = if focused {
            (if lead { word::on_lead() } else { focus }, 3.0)
        } else if disabled || (!lead && !hot && !selected) {
            (surfaces.border(tone::seam_strong()), 1.0)
        } else {
            (if lead { fill } else { focus }, 1.0)
        };
        button::Style {
            background: Some(fill.into()),
            text_color: if disabled {
                surfaces.secondary(word::soft())
            } else if lead {
                word::on_lead()
            } else {
                surfaces.primary(word::text())
            },
            border: Border {
                color: line,
                width: width * self.scale,
                radius: surfaces.control_radius(0.0).into(),
            },
            ..Default::default()
        }
    }
}

/// The accent of a ground that words lie on. It is at most as light as the
/// one that comes with the app, which is made for them.
fn under_words(accent: Color) -> Color {
    no_lighter_than(accent, DEFAULT_ACCENT.relative_luminance())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Background;

    /// Every look of a control, with the tone of what it lies on.
    fn looks() -> Vec<(String, button::Style, Color)> {
        let sizes = SizeProvider::default();
        let mut looks = Vec::new();
        for (name, controls) in [
            ("desktop", ControlStyle::desktop(&sizes)),
            ("couch", ControlStyle::couch(&sizes)),
        ] {
            for role in [
                ControlRole::Primary,
                ControlRole::Secondary,
                ControlRole::Quiet,
            ] {
                for status in [
                    button::Status::Active,
                    button::Status::Hovered,
                    button::Status::Pressed,
                ] {
                    for selected in [false, true] {
                        let state = ControlState {
                            focused: true,
                            selected,
                        };
                        let style =
                            controls.button(role, state)(&Theme::Dark, status);
                        let fill = match style.background {
                            Some(Background::Color(fill)) => mix(
                                tone::panel(),
                                Color { a: 1.0, ..fill },
                                fill.a,
                            ),
                            _ => tone::panel(),
                        };
                        looks.push((
                            format!("{name} {role:?} {status:?} {selected}"),
                            style,
                            fill,
                        ));
                    }
                }
            }
        }
        looks
    }

    #[test]
    fn the_word_on_a_control_is_readable_in_every_state() {
        for (look, style, fill) in looks() {
            assert!(style.text_color.relative_contrast(fill) >= 4.5, "{look}");
        }
    }

    #[test]
    fn the_keyboard_is_visible_on_a_control_in_every_state() {
        for (look, style, fill) in looks() {
            let ring = style.border.color;
            assert!(style.border.width >= 2.0, "{look}");
            // It lies between the control and what is around it.
            let beside = [fill, tone::panel()]
                .map(|tone| ring.relative_contrast(tone))
                .into_iter()
                .fold(0.0, f32::max);
            assert!(beside >= 3.0, "{look}");
        }
    }

    #[test]
    fn what_only_helps_has_a_ground_only_while_it_is_pointed_at() {
        let sizes = SizeProvider::default();
        for controls in
            [ControlStyle::desktop(&sizes), ControlStyle::couch(&sizes)]
        {
            let look =
                controls.button(ControlRole::Quiet, ControlState::default());
            let rests = look(&Theme::Dark, button::Status::Active);
            assert_eq!(rests.background, None);
            assert_eq!(rests.border.width, 0.0);
            let pointed = look(&Theme::Dark, button::Status::Hovered);
            assert!(pointed.background.is_some());
        }
    }

    #[test]
    fn a_choice_is_as_clear_with_every_accent_as_with_the_first() {
        let ground = |plane, accent, strength| {
            mix(plane, under_words(focus_on_slate(accent)), strength)
        };
        for accent in [
            Color::WHITE,
            Color::BLACK,
            Color::from_rgb8(0, 0, 255),
            Color::from_rgb8(255, 240, 0),
        ] {
            for plane in [tone::panel(), tone::raised(), tone::selected()] {
                let [words, first] = [accent, DEFAULT_ACCENT].map(|accent| {
                    word::text().relative_contrast(ground(plane, accent, 0.27))
                });
                assert!(words >= first, "{accent:?} {plane:?}");
                let chosen = ground(plane, accent, 0.18);
                assert!(chosen.relative_contrast(plane) >= 1.25);
            }
        }
    }

    #[test]
    fn copper_leads_and_never_marks_a_choice() {
        let sizes = SizeProvider::default();
        let copper = Some(Background::Color(word::lead()));
        for controls in
            [ControlStyle::desktop(&sizes), ControlStyle::couch(&sizes)]
        {
            let fill = |role, selected| {
                let state = ControlState {
                    focused: false,
                    selected,
                };
                controls.button(role, state)(
                    &Theme::Dark,
                    button::Status::Active,
                )
                .background
            };
            assert_eq!(fill(ControlRole::Primary, false), copper);
            for role in [ControlRole::Secondary, ControlRole::Quiet] {
                assert_ne!(fill(role, true), copper);
                assert_ne!(fill(role, true), fill(role, false));
            }
        }
    }
}
