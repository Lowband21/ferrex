//! Resolved semantic surface values for opt-in desktop component adapters.
//! Missing values retain each component's existing appearance. This does not
//! replace application settings, the global theme, or poster shader colors.
use super::SizeProvider;
use ferrex_design::Platform;
use iced::Color;

pub const SURFACE_COLORS: &[&str] = &[
    "color.accent",
    "color.background",
    "color.surface",
    "color.text.primary",
    "color.text.secondary",
    "color.focus",
];
pub const SURFACE_RADII: &[&str] = &["radius.card", "radius.control"];

#[derive(Debug, Clone, Copy, Default)]
pub struct SurfaceTokens {
    background: Option<Color>,
    surface: Option<Color>,
    primary: Option<Color>,
    secondary: Option<Color>,
    focus: Option<Color>,
    card_radius: Option<f32>,
    control_radius: Option<f32>,
}

impl SurfaceTokens {
    pub fn from_sizes(sizes: &SizeProvider) -> Self {
        let Some(design) = sizes
            .design
            .as_ref()
            .filter(|design| design.platform == Platform::Desktop)
        else {
            return Self::default();
        };
        let color = |key| {
            design
                .color(key)
                .map(|c| Color::from_rgba(c[0], c[1], c[2], c[3]))
        };
        Self {
            background: color("color.background"),
            surface: color("color.surface"),
            primary: color("color.text.primary"),
            secondary: color("color.text.secondary"),
            focus: color("color.focus").or_else(|| color("color.accent")),
            card_radius: design
                .dimension("radius.card")
                .map(|v| v * sizes.scale),
            control_radius: design
                .dimension("radius.control")
                .map(|v| v * sizes.scale),
        }
    }
    pub fn background(self, fallback: Color) -> Color {
        self.background.unwrap_or(fallback)
    }
    pub fn surface(self, fallback: Color) -> Color {
        self.surface.unwrap_or(fallback)
    }
    pub fn primary(self, fallback: Color) -> Color {
        self.primary.unwrap_or(fallback)
    }
    pub fn primary_override(self) -> Option<Color> {
        self.primary
    }
    pub fn secondary(self, fallback: Color) -> Color {
        self.secondary.unwrap_or(fallback)
    }
    pub fn focus(self, fallback: Color) -> Color {
        self.focus.unwrap_or(fallback)
    }
    pub fn card_radius(self, fallback: f32) -> f32 {
        self.card_radius.unwrap_or(fallback)
    }
    pub fn control_radius(self, fallback: f32) -> f32 {
        self.control_radius.unwrap_or(fallback)
    }
    pub fn backdrop(self, fallback: Color, opacity: f32) -> Color {
        self.background
            .map(|mut color| {
                color.a *= opacity;
                color
            })
            .unwrap_or(fallback)
    }
    pub fn surface_hover(self, fallback: Color) -> Color {
        self.surface
            .map(|base| mix(base, self.primary.unwrap_or(Color::WHITE), 0.08))
            .unwrap_or(fallback)
    }
    pub fn border(self, fallback: Color) -> Color {
        self.surface
            .map(|base| mix(base, self.secondary.unwrap_or(Color::WHITE), 0.28))
            .unwrap_or(fallback)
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
