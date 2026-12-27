//! Sharp artwork and its reflected reading surface share one atlas allocation.
//!
//! This decoration has no input or retained image state. The view supplies the
//! current authorized handle; the normal poster batch owns upload and eviction.
use super::{
    PosterFace, animation::PosterAnimationType, ensure_batch_registration,
    primitive::PosterPrimitive,
};
use crate::domains::ui::messages::UiMessage;
use iced::{
    Color, Rectangle,
    advanced::mouse,
    widget::{image::Handle, shader::Program},
};

#[derive(Debug, Clone, Copy)]
pub enum ReflectionAxis {
    Below,
    Beside,
}

#[derive(Debug, Clone)]
pub struct ReflectedArtwork {
    pub handle: Handle,
    pub id: u64,
    pub axis: ReflectionAxis,
    /// Height of sharp artwork for Below, width for Beside, in logical pixels.
    pub extent: f32,
    pub blur_radius: f32,
    /// How round the card is that it fills.
    pub corner: f32,
    pub fallback: Color,
}

impl Program<UiMessage> for ReflectedArtwork {
    type State = ();
    type Primitive = PosterPrimitive;

    fn draw(
        &self,
        _: &(),
        _: mouse::Cursor,
        bounds: Rectangle,
    ) -> PosterPrimitive {
        ensure_batch_registration();
        let (axis, length, cross) = match self.axis {
            ReflectionAxis::Below => (1.0, bounds.height, bounds.width),
            ReflectionAxis::Beside => (2.0, bounds.width, bounds.height),
        };
        PosterPrimitive {
            id: self.id,
            handle: self.handle.clone(),
            artwork: [
                axis,
                (self.extent / length.max(1.0)).clamp(0.0, 1.0),
                self.blur_radius / self.extent.min(cross).max(1.0),
                0.0,
            ],
            radius: self.corner,
            animation: PosterAnimationType::None,
            load_time: None,
            opacity: 1.0,
            theme_color: self.fallback,
            animated_bounds: None,
            is_hovered: false,
            hover_scale_enabled: false,
            mouse_position: None,
            progress: None,
            progress_color: Color::TRANSPARENT,
            rotation_override: None,
            face: PosterFace::Front,
            menu: Default::default(),
            title: None,
            meta: None,
        }
    }
}
