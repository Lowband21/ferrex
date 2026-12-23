//! Independent focus and selection for existing native buttons.
use crate::{
    domains::ui::theme::{self, Button, MediaServerTheme},
    infra::design_tokens::{SizeProvider, SurfaceTokens},
};
use iced::{Background, Border, Color, Shadow, Theme, widget::button};

#[derive(Debug, Clone, Copy, Default)]
pub struct ControlState {
    /// Caller-managed keyboard or directional focus, independent of selection.
    pub focused: bool,
    /// An explicit retained choice, never inferred from hover or focus.
    pub selected: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum ControlRole {
    Primary,
    Secondary,
    /// Transparent rest state for controls over a material surface.
    Quiet,
}

/// Opt-in presentation adapter. Native Button still owns pointer/press state;
/// pass no `on_press` message to disable it. This adds no keyboard handling,
/// global theme mutation, animation, or domain selection behavior.
#[derive(Debug, Clone, Copy)]
pub struct ControlStyle {
    surfaces: SurfaceTokens,
    scale: f32,
    contextual: bool,
    leading: Color,
}

impl ControlStyle {
    pub fn new(sizes: &SizeProvider) -> Self {
        Self {
            surfaces: SurfaceTokens::from_sizes(sizes),
            scale: sizes.scale,
            contextual: false,
            leading: COPPER,
        }
    }

    /// Approved 003/005 copper actions and quiet teal/plum contextual controls.
    /// Local to the consuming surface; does not promote study tokens globally.
    pub fn contextual(mut self) -> Self {
        self.contextual = true;
        self
    }

    /// Resolve a saved desktop accent once, along with the surface tokens.
    /// TV and the standalone design primitives keep their own palettes.
    pub(crate) fn desktop(sizes: &SizeProvider) -> Self {
        Self {
            leading: desktop_primary(sizes),
            ..Self::new(sizes).contextual()
        }
    }

    /// Quiet markers own selection decoration; the border belongs only to focus.
    pub fn quiet_marker(
        self,
        state: ControlState,
        accent: Color,
    ) -> impl Fn(&Theme, button::Status) -> button::Style + Copy {
        move |theme, status| {
            let mut style = self.button(
                ControlRole::Quiet,
                ControlState {
                    selected: false,
                    ..state
                },
            )(theme, status);
            if status != button::Status::Disabled {
                style.background = match status {
                    button::Status::Hovered => {
                        Some(accent.scale_alpha(0.10).into())
                    }
                    button::Status::Pressed => {
                        Some(accent.scale_alpha(0.18).into())
                    }
                    _ => None,
                };
                if state.focused {
                    style.border.color = accent;
                }
            }
            style
        }
    }

    pub fn button(
        self,
        role: ControlRole,
        state: ControlState,
    ) -> impl Fn(&Theme, button::Status) -> button::Style + Copy {
        move |theme, status| {
            let primary = matches!(role, ControlRole::Primary);
            if matches!(role, ControlRole::Quiet) {
                let disabled = status == button::Status::Disabled;
                let hot = matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
                return button::Style {
                    background: (!disabled && (hot || state.selected))
                        .then_some(
                            self.surfaces
                                .focus(FOCUS)
                                .scale_alpha(match (state.selected, status) {
                                    (_, button::Status::Pressed) => 0.27,
                                    (true, button::Status::Hovered) => 0.23,
                                    (true, _) => 0.18,
                                    _ => 0.09,
                                })
                                .into(),
                        ),
                    text_color: if disabled {
                        self.surfaces.secondary(MUTED).scale_alpha(0.45)
                    } else {
                        self.surfaces.primary(WHITE)
                    },
                    border: Border {
                        color: if state.focused && !disabled {
                            self.surfaces.focus(FOCUS)
                        } else {
                            Color::TRANSPARENT
                        },
                        width: if state.focused && !disabled {
                            2.0 * self.scale
                        } else {
                            0.0
                        },
                        radius: self
                            .surfaces
                            .control_radius(2.0 * self.scale)
                            .into(),
                    },
                    ..Default::default()
                };
            }

            let mut style = if self.contextual {
                let emphasized = primary || state.selected;
                button::Style {
                    background: Some(Background::Color(if emphasized {
                        self.leading
                    } else {
                        self.surfaces.surface(PLANE)
                    })),
                    text_color: if emphasized {
                        INK
                    } else {
                        self.surfaces.primary(WHITE)
                    },
                    border: Border {
                        color: if emphasized {
                            self.leading
                        } else {
                            self.surfaces.border(LINE)
                        },
                        width: self.scale,
                        radius: self
                            .surfaces
                            .control_radius(6.0 * self.scale)
                            .into(),
                    },
                    ..Default::default()
                }
            } else {
                let mut style = theme::resolved_button_style(
                    self.surfaces,
                    if primary {
                        Button::Primary
                    } else {
                        Button::Secondary
                    },
                )(theme, status);
                style.border.radius =
                    self.surfaces.control_radius(8.0 * self.scale).into();
                if state.selected && !primary {
                    let base = match style.background {
                        Some(Background::Color(color)) => color,
                        _ => self.surfaces.surface(MediaServerTheme::CARD_BG),
                    };
                    // Tint the resolved surface so selection keeps the current
                    // theme and its hover/press tone. HSL darkening can clamp
                    // saturated accents to black and erase that distinction.
                    style.background = Some(Background::Color(mix(
                        base,
                        self.surfaces.focus(crate::infra::theme::accent()),
                        0.22,
                    )));
                }
                style
            };

            // Disabled always wins, including over stale caller focus. Dim the
            // surface as well as copy so a disabled primary never looks ready.
            if status == button::Status::Disabled {
                let neutral = self.surfaces.surface(if self.contextual {
                    PLANE
                } else {
                    MediaServerTheme::CARD_BG
                });
                if let Some(Background::Color(color)) = style.background {
                    style.background =
                        Some(Background::Color(mix(neutral, color, 0.2)));
                }
                style.text_color =
                    self.surfaces.secondary(if self.contextual {
                        MUTED
                    } else {
                        MediaServerTheme::TEXT_SECONDARY
                    });
                style.border.color = self.surfaces.border(if self.contextual {
                    LINE
                } else {
                    MediaServerTheme::BORDER_COLOR
                });
                style.border.width = self.scale;
                style.shadow = Shadow::default();
                return style;
            }

            if self.contextual
                && let Some(Background::Color(color)) = style.background
            {
                if primary || state.selected {
                    let fill = action_fill(color, status);
                    style.background = Some(fill.into());
                    style.border.color = fill;
                    style.text_color = action_foreground(fill);
                } else {
                    style.background = Some(
                        match status {
                            button::Status::Hovered => self
                                .surfaces
                                .surface_hover(mix(color, WHITE, 0.08)),
                            button::Status::Pressed => mix(color, INK, 0.45),
                            _ => color,
                        }
                        .into(),
                    );
                    if matches!(
                        status,
                        button::Status::Hovered | button::Status::Pressed
                    ) {
                        style.border.color = self.surfaces.focus(FOCUS);
                    }
                }
            }
            if state.focused {
                let ring = self.surfaces.focus(if self.contextual {
                    FOCUS
                } else {
                    MediaServerTheme::TEXT_PRIMARY
                });
                style.border.color = match style.background {
                    Some(Background::Color(fill))
                        if self.contextual
                            && (primary || state.selected)
                            && ring.relative_contrast(fill) < 3.0 =>
                    {
                        action_foreground(fill)
                    }
                    _ => ring,
                };
                style.border.width = 3.0 * self.scale;
            }
            style
        }
    }
}

// Matches the existing production Search workspace's approved material roles.
const INK: Color = Color::from_rgb8(10, 17, 23);
const PLANE: Color = Color::from_rgb8(38, 40, 51);
const WHITE: Color = Color::from_rgb8(242, 242, 235);
const MUTED: Color = Color::from_rgb8(179, 192, 194);
const FOCUS: Color = Color::from_rgb8(133, 198, 200);
const LINE: Color = Color::from_rgb8(56, 80, 90);
pub(crate) const COPPER: Color = Color::from_rgb8(183, 122, 83);

pub(crate) fn desktop_primary(sizes: &SizeProvider) -> Color {
    // Study tokens style focus separately from the leading action.
    if sizes.design.is_some() {
        return COPPER;
    }
    desktop_fill(theme::design_accent())
}

fn desktop_fill(accent: Color) -> Color {
    if crate::infra::theme::accent::is_default(accent) {
        COPPER
    } else {
        accent
    }
}

fn mix(base: Color, target: Color, amount: f32) -> Color {
    Color::from_rgba(
        base.r + (target.r - base.r) * amount,
        base.g + (target.g - base.g) * amount,
        base.b + (target.b - base.b) * amount,
        base.a,
    )
}

/// Keep a dark label on copper through the full press cycle. Custom saved
/// colors are resolved against the actual fill, including during interaction.
pub(crate) fn action_foreground(fill: Color) -> Color {
    if INK.relative_contrast(fill) >= 4.5 {
        INK
    } else {
        theme::accent_foreground(fill)
    }
}

pub(crate) fn action_fill(base: Color, status: button::Status) -> Color {
    match status {
        button::Status::Hovered => mix(base, WHITE, 0.12),
        button::Status::Pressed => mix(base, INK, 0.08),
        _ => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_reserves_copper_for_the_default_palette() {
        use crate::infra::theme::accent::DEFAULT_ACCENT;
        assert_eq!(desktop_fill(DEFAULT_ACCENT), COPPER);
        let dark = Color::from_rgb8(29, 55, 63);
        assert_eq!(desktop_fill(dark), dark);
        let mut controls =
            ControlStyle::new(&SizeProvider::default()).contextual();
        controls.leading = dark;
        for status in [
            button::Status::Active,
            button::Status::Hovered,
            button::Status::Pressed,
        ] {
            let paint = controls.button(
                ControlRole::Primary,
                ControlState {
                    focused: true,
                    selected: false,
                },
            )(&Theme::Dark, status);
            let Some(Background::Color(fill)) = paint.background else {
                panic!()
            };
            assert_eq!(fill, action_fill(dark, status));
            assert!(paint.text_color.relative_contrast(fill) >= 4.5);
            assert!(paint.border.color.relative_contrast(fill) >= 3.);
        }
    }
    #[test]
    fn primary_label_stays_readable_when_pressed_and_hovered() {
        use button::Status::{Active, Hovered, Pressed};
        let fill = |status| action_fill(COPPER, status);
        assert_ne!(fill(Active), fill(Hovered));
        assert_ne!(fill(Hovered), fill(Pressed));
        for base in [
            COPPER,
            Color::BLACK,
            Color::WHITE,
            Color::from_rgb8(30, 95, 152),
        ] {
            for status in [Active, Hovered, Pressed] {
                let background = action_fill(base, status);
                assert!(
                    action_foreground(background).relative_contrast(background)
                        >= 4.5
                );
            }
        }
    }
}
