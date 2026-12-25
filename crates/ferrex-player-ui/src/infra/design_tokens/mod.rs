//! Design tokens for consistent, scalable UI sizing
//!
//! This module provides a comprehensive design token system for UI scaling.
//! All dimensions, fonts, spacing, and timing values flow through these tokens.
//!
//! ## Architecture
//!
//! - `ScalingContext` - UI scale configuration with optional per-view override
//! - `SizeProvider` - Central aggregator for all scaled token values
//! - Token modules - Semantic definitions for fonts, spacing, icons, animations
//! - `ScalePreset` - Named configurations for common use cases
//!
//! ## Usage
//!
//! ```rust,ignore
//! // Access via UI state
//! let font_size = state.domains.ui.state.size_provider.font.body;
//! let spacing = state.domains.ui.state.size_provider.spacing.md;
//!
//! // Quick scaling for arbitrary values
//! let scaled_value = state.domains.ui.state.size_provider.scale(100.0);
//! ```

pub mod animation;
pub mod fonts;
pub mod generated;
pub mod icons;
pub mod presets;
pub mod spacing;
pub mod surfaces;
pub mod viewport;

pub use animation::AnimationTokens;
pub use fonts::FontTokens;
pub use icons::IconTokens;
pub use presets::ScalePreset;
pub use spacing::SpacingTokens;
pub use surfaces::SurfaceTokens;
pub use viewport::ViewportBudget;

/// Scaling context for UI elements
///
/// The effective scale is the user_scale value clamped to [0.5, 3.0],
/// unless `view_override` is set, which takes precedence.
///
/// Note: System DPI scale is handled by Iced/winit at the rendering level,
/// so it's not included here to avoid double-scaling on HiDPI displays.
#[derive(Debug, Clone, Copy)]
pub struct ScalingContext {
    /// User preference scale (0.5 to 3.0)
    pub user_scale: f32,
    /// Optional per-view override (None = use user_scale, Some = override)
    pub view_override: Option<f32>,
}

impl ScalingContext {
    /// Create a new default scaling context (scale at 1.0)
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder: set user preference scale
    #[must_use]
    pub fn with_user_scale(mut self, scale: f32) -> Self {
        self.user_scale = scale;
        self
    }

    /// Builder: set a per-view override that bypasses user scale
    #[must_use]
    pub fn with_override(mut self, scale: f32) -> Self {
        self.view_override = Some(scale);
        self
    }

    /// Clear any view override
    #[must_use]
    pub fn without_override(mut self) -> Self {
        self.view_override = None;
        self
    }

    /// Compute effective scale
    ///
    /// If `view_override` is set, returns that value (clamped).
    /// Otherwise, returns user_scale clamped to [0.5, 3.0].
    pub fn effective_scale(&self) -> f32 {
        if let Some(override_scale) = self.view_override {
            return override_scale.clamp(0.5, 3.0);
        }
        self.user_scale.clamp(0.5, 3.0)
    }

    /// Create from a named preset
    pub fn from_preset(preset: ScalePreset) -> Self {
        Self::new().with_user_scale(preset.scale_factor())
    }

    /// Update user scale in place (for settings changes)
    pub fn set_user_scale(&mut self, scale: f32) {
        self.user_scale = scale;
    }
}

impl Default for ScalingContext {
    fn default() -> Self {
        Self {
            user_scale: 1.0,
            view_override: None,
        }
    }
}

/// Central size provider - the main interface for views
///
/// Provides pre-computed token values for the current scale, avoiding repeated
/// calculations during rendering.
///
/// ## Usage
///
/// Access via `state.domains.ui.state.size_provider`:
///
/// ```rust,ignore
/// // Font sizes
/// text("Title").size(size_provider.font.title)
///
/// // Spacing
/// column![...].spacing(size_provider.spacing.md)
///
/// // Arbitrary scaling
/// .width(Length::Fixed(size_provider.scale(200.0)))
/// ```
///
/// ## Extension
///
/// Add new token categories as fields (e.g., `pub shadows: ShadowTokens`).
#[derive(Debug, Clone)]
pub struct SizeProvider {
    /// Validated preview overrides, in logical units before user scaling.
    pub design: Option<std::sync::Arc<ferrex_design::ResolvedDesignBundle>>,
    /// The effective scale factor
    pub scale: f32,
    /// The source context (for debugging/logging)
    pub context: ScalingContext,
    /// Font size tokens
    pub font: FontTokens,
    /// Spacing tokens
    pub spacing: SpacingTokens,
    /// Icon size tokens
    pub icon: IconTokens,
    /// Animation duration tokens
    pub animation: AnimationTokens,
}

impl SizeProvider {
    /// Create a new size provider from a scaling context
    pub fn new(context: ScalingContext) -> Self {
        let scale = context.effective_scale();
        Self {
            design: None,
            scale,
            context,
            font: FontTokens::scaled(scale),
            spacing: SpacingTokens::scaled(scale),
            icon: IconTokens::scaled(scale),
            animation: AnimationTokens::scaled(scale),
        }
    }

    /// Resolve supported semantic sizes while keeping user scale independent.
    pub fn with_design(
        mut self,
        design: std::sync::Arc<ferrex_design::ResolvedDesignBundle>,
    ) -> Self {
        let font = |name: &str, current: f32| {
            design
                .dimension(name)
                .map(|v| (v * self.scale).round().max(FontTokens::MIN_SIZE))
                .unwrap_or(current)
        };
        self.font.display = font("font.size.display", self.font.display);
        self.font.title_lg = font("font.size.title_lg", self.font.title_lg);
        self.font.title = font("font.size.title", self.font.title);
        self.font.subtitle = font("font.size.subtitle", self.font.subtitle);
        self.font.body_lg = font("font.size.body_lg", self.font.body_lg);
        self.font.body = font("font.size.body", self.font.body);
        self.font.caption = font("font.size.caption", self.font.caption);
        self.font.small = font("font.size.small", self.font.small);
        self.font.micro = font("font.size.micro", self.font.micro);
        let spacing = |name: &str, current: f32| {
            design
                .dimension(name)
                .map(|v| v * self.scale)
                .unwrap_or(current)
        };
        self.spacing.xs = spacing("space.xs", self.spacing.xs);
        self.spacing.sm = spacing("space.sm", self.spacing.sm);
        self.spacing.md = spacing("space.md", self.spacing.md);
        self.spacing.lg = spacing("space.lg", self.spacing.lg);
        self.spacing.xl = spacing("space.xl", self.spacing.xl);
        self.spacing.xxl = spacing("space.xxl", self.spacing.xxl);
        self.design = Some(design);
        self
    }

    /// Create from a named preset
    pub fn from_preset(preset: ScalePreset) -> Self {
        Self::new(ScalingContext::from_preset(preset))
    }

    /// The square components at the same text scale, with the saved accent.
    pub fn kit(&self) -> ferrex_player_kit::Kit {
        ferrex_player_kit::Kit::new(self.scale)
    }

    /// Measure Iced logical bounds for responsive composition. System DPI has
    /// already been applied by Iced; only explicit user scale is removed here.
    pub fn viewport(&self, width: f32, height: f32) -> ViewportBudget {
        ViewportBudget::new(width, height, self.scale)
    }

    /// Quick scale helper for arbitrary f32 values
    #[inline]
    pub fn scale(&self, value: f32) -> f32 {
        value * self.scale
    }

    /// Scale a font size value, with 8px minimum
    #[inline]
    pub fn scale_font(&self, value: f32) -> f32 {
        (value * self.scale).round().max(8.0)
    }

    /// Scale and round to nearest integer
    #[inline]
    pub fn scale_int(&self, value: i32) -> i32 {
        ((value as f32) * self.scale).round() as i32
    }

    /// Check if currently at default scale (1.0)
    #[inline]
    pub fn is_default_scale(&self) -> bool {
        (self.scale - 1.0).abs() < 0.001
    }
}

impl Default for SizeProvider {
    fn default() -> Self {
        Self::new(ScalingContext::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_scale_is_one() {
        let provider = SizeProvider::default();
        assert!((provider.scale - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_user_scale_affects_effective() {
        let context = ScalingContext::new().with_user_scale(1.5);
        assert!((context.effective_scale() - 1.5).abs() < 0.001);
    }

    #[test]
    fn test_user_scale_is_effective() {
        let context = ScalingContext::new().with_user_scale(1.2);
        assert!((context.effective_scale() - 1.2).abs() < 0.001);
    }

    #[test]
    fn test_override_takes_precedence() {
        let context = ScalingContext::new()
            .with_user_scale(0.5)
            .with_override(1.0);
        assert!((context.effective_scale() - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_scale_clamping() {
        let too_small = ScalingContext::new().with_user_scale(0.1);
        assert!((too_small.effective_scale() - 0.5).abs() < 0.001);

        let too_large = ScalingContext::new().with_user_scale(10.0);
        assert!((too_large.effective_scale() - 3.0).abs() < 0.001);
    }

    #[test]
    fn test_font_minimum() {
        let provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(0.5));
        // Even at 0.5 scale, a 10px font should floor to 8px
        assert!(provider.scale_font(10.0) >= 8.0);
    }
}

#[cfg(test)]
mod shipped_tests {
    use super::{FontTokens, SpacingTokens};
    use ferrex_design::{DesignBundle, Platform};

    /// Desktop typography and spacing equal design/tokens/shipped.json, the
    /// source the generated constants come from (zero visual diff, D3).
    #[test]
    fn compiled_tokens_match_the_shipped_bundle() {
        let bundle = DesignBundle::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../design/tokens/shipped.json"
        ))
        .unwrap();
        for platform in [Platform::Desktop, Platform::DesktopTenfoot] {
            let shipped = bundle.resolve(platform).unwrap();
            let font = FontTokens::BASE;
            let space = SpacingTokens::BASE;
            for (name, compiled) in [
                ("font.size.display", font.display),
                ("font.size.title_lg", font.title_lg),
                ("font.size.title", font.title),
                ("font.size.subtitle", font.subtitle),
                ("font.size.body_lg", font.body_lg),
                ("font.size.body", font.body),
                ("font.size.caption", font.caption),
                ("font.size.small", font.small),
                ("font.size.micro", font.micro),
                ("font.size.min", FontTokens::MIN_SIZE),
                ("space.xs", space.xs),
                ("space.sm", space.sm),
                ("space.md", space.md),
                ("space.lg", space.lg),
                ("space.xl", space.xl),
                ("space.xxl", space.xxl),
            ] {
                assert_eq!(
                    shipped.dimension(name),
                    Some(compiled),
                    "{platform:?} {name}"
                );
            }
        }
    }
}
