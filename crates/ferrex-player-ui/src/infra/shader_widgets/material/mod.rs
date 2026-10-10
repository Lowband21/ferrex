//! Explicit atmosphere material. All surfaces sample one source in window space;
//! foreground widgets remain ordinary sharp, interactive Iced children.
mod renderer;

use iced::{Color, Rectangle, mouse, widget::shader::Program};
pub use renderer::{MaterialPipeline, MaterialPrimitive};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);

static NEXT_SOURCE: AtomicU64 = AtomicU64::new(1);

/// Immutable, bounded atmosphere pixels. Create once when the source changes,
/// never in a view function. No media authority or private artwork cache lives here.
#[derive(Debug, Clone)]
pub struct AtmosphereSource(Arc<Source>);
#[derive(Debug)]
struct Source {
    id: u64,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}
impl AtmosphereSource {
    /// Decode an explicitly supplied atmosphere asset during source loading.
    /// Views only clone the returned handle; they must not decode per frame.
    pub fn from_encoded(bytes: &[u8]) -> Option<Self> {
        Self::from_rgba(image::load_from_memory(bytes).ok()?.into_rgba8())
    }

    pub fn from_rgba(image: image::RgbaImage) -> Option<Self> {
        if image.width() == 0 || image.height() == 0 {
            return None;
        }
        // Bound upload/blur memory. Decode and source selection belong to the caller.
        let image = if image.width().max(image.height()) > 1024 {
            image::DynamicImage::ImageRgba8(image)
                .resize(1024, 1024, image::imageops::FilterType::Triangle)
                .into_rgba8()
        } else {
            image
        };
        Some(Self(Arc::new(Source {
            id: NEXT_SOURCE.fetch_add(1, Ordering::Relaxed),
            width: image.width(),
            height: image.height(),
            pixels: image.into_raw(),
        })))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MaterialStyle {
    pub tint: Color,
    pub base: Color,
    pub artwork_opacity: f32,
    /// Logical pixels; renderer converts to source-space sampling distance.
    pub blur_radius: f32,
}
impl MaterialStyle {
    pub fn atmosphere() -> Self {
        Self {
            tint: Color::TRANSPARENT,
            base: Color::from_rgb8(10, 17, 23),
            artwork_opacity: 0.22,
            blur_radius: 0.0,
        }
    }
    pub fn history(scale: f32) -> Self {
        Self {
            tint: Color::from_rgba8(17, 27, 35, 0.84),
            blur_radius: 16.0 * scale,
            ..Self::atmosphere()
        }
    }
    pub fn search(scale: f32) -> Self {
        Self {
            tint: Color::from_rgba8(25, 51, 57, 0.68),
            blur_radius: 16.0 * scale,
            ..Self::atmosphere()
        }
    }
}

/// A decoration only: no input, animation clock or child ownership.
#[derive(Debug, Clone)]
pub struct AtmosphereMaterial {
    pub source: Option<AtmosphereSource>,
    /// Full atmosphere rectangle in window logical coordinates, shared by cards.
    pub scene: Rectangle,
    pub style: MaterialStyle,
}
/// Stable identity per native widget tree, including separate windows. It keeps
/// uniform buffers independent even when two surfaces have identical geometry.
#[derive(Debug)]
pub struct MaterialState {
    id: u64,
}
impl Default for MaterialState {
    fn default() -> Self {
        Self {
            id: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
        }
    }
}
impl<Message> Program<Message> for AtmosphereMaterial {
    type State = MaterialState;
    type Primitive = MaterialPrimitive;
    fn draw(
        &self,
        state: &MaterialState,
        _: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        MaterialPrimitive::new(self.clone(), state.id)
    }
}
