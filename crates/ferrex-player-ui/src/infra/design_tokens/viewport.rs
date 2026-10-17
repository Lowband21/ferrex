//! Available logical geometry and the corresponding unscaled design budget.
//! Use `design_width`/`design_height` for composition decisions and logical
//! bounds for widget limits. Never apply the compositor's DPI multiplier here.

/// Measured space after Iced has converted the physical window to logical units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportBudget {
    /// Width available to widgets in Iced logical units.
    pub width: f32,
    /// Height available to widgets in Iced logical units.
    pub height: f32,
    /// Width available to a composition at its base user scale.
    pub design_width: f32,
    /// Height available to a composition at its base user scale.
    pub design_height: f32,
}

impl ViewportBudget {
    pub(super) fn new(width: f32, height: f32, user_scale: f32) -> Self {
        let width = width.max(1.0);
        let height = height.max(1.0);
        let scale = user_scale.clamp(0.5, 3.0);
        Self {
            width,
            height,
            design_width: width / scale,
            design_height: height / scale,
        }
    }
}
