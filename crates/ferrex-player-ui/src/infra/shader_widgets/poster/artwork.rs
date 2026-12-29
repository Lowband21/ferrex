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
    /// Keep a calm reading area on the left, then reveal the picture at
    /// its original proportions. A value of 1 softens the entire surface.
    Backdrop {
        text_end: f32,
    },
}

#[derive(Debug, Clone)]
pub struct ReflectedArtwork {
    pub handle: Handle,
    pub id: u64,
    pub axis: ReflectionAxis,
    /// The editor's crop in normalized source coordinates, before cover-fit.
    pub crop: Option<Rectangle>,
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
        let (axis, split, side, text_end) = match self.axis {
            ReflectionAxis::Below => (
                1.0,
                self.extent / bounds.height.max(1.),
                self.extent.min(bounds.width),
                0.0,
            ),
            ReflectionAxis::Beside => (
                2.0,
                self.extent / bounds.width.max(1.),
                self.extent.min(bounds.height),
                0.0,
            ),
            ReflectionAxis::Backdrop { text_end } => {
                (3.0, 1.0, bounds.width.min(bounds.height), text_end)
            }
        };
        PosterPrimitive {
            id: self.id,
            handle: self.handle.clone(),
            artwork: [
                axis,
                split.clamp(0.0, 1.0),
                self.blur_radius / side.max(1.0),
                text_end,
            ],
            artwork_crop: self.crop,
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
