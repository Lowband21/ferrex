//! Bounded, transient derivatives of already-authorized card artwork.
//! Source sampling occurs in the image loader; blur occurs on a blocking worker.
use ferrex_model::ImageRequest;
use iced::widget::image::Handle;
use image::{RgbaImage, imageops};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, mpsc},
};

const SOURCES: usize = 64;
const DERIVATIVES: usize = 128;
const EDGE: u32 = 96;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Key {
    request: ImageRequest,
    token: String,
    epoch: u64,
    // Sixteenth-step aspect buckets avoid a texture for every resize pixel.
    aspect: u16,
    sideways: bool,
}
#[derive(Debug)]
struct Source {
    request: ImageRequest,
    token: String,
    epoch: u64,
    pixels: Arc<RgbaImage>,
}
#[derive(Debug, Default)]
pub(super) struct ReflectionCache {
    sources: VecDeque<Source>,
    images: VecDeque<(Key, Option<Handle>)>,
}
pub(super) enum Request {
    Ready(Handle),
    Build(Key, Arc<RgbaImage>),
    Pending,
}

/// The native view thread is not necessarily entered into a Tokio runtime.
/// One owned worker and a bounded queue keep decoration work off that thread.
#[derive(Debug, Clone)]
pub(super) struct Worker(Option<mpsc::SyncSender<(Key, Arc<RgbaImage>)>>);

impl Worker {
    pub fn new(
        cache: Arc<Mutex<ReflectionCache>>,
        wake: tokio::sync::mpsc::UnboundedSender<()>,
    ) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<(Key, Arc<RgbaImage>)>(2);
        let started = std::thread::Builder::new()
            .name("art-reflections".into())
            .spawn(move || {
                while let Ok((key, pixels)) = receiver.recv() {
                    let handle = derive(&key, &pixels);
                    if let Ok(mut cache) = cache.lock() {
                        cache.finish(key, handle);
                    }
                    let _ = wake.send(());
                }
            });
        match started {
            Ok(_) => Self(Some(sender)),
            Err(error) => {
                log::warn!("Artwork reflection worker unavailable: {error}");
                Self(None)
            }
        }
    }

    pub fn submit(&self, key: Key, pixels: Arc<RgbaImage>) -> bool {
        self.0
            .as_ref()
            .is_some_and(|sender| sender.try_send((key, pixels)).is_ok())
    }
}

impl ReflectionCache {
    pub fn clear(&mut self) {
        self.sources.clear();
        self.images.clear();
    }
    pub fn source(
        &mut self,
        request: ImageRequest,
        token: String,
        epoch: u64,
        rgba: &RgbaImage,
    ) {
        self.sources.retain(|s| s.request != request);
        self.images.retain(|(k, _)| {
            k.request != request || (k.token == token && k.epoch == epoch)
        });
        while self.sources.len() >= SOURCES {
            self.sources.pop_front();
        }
        let scale =
            (EDGE as f32 / rgba.width().max(rgba.height()) as f32).min(1.0);
        let pixels = imageops::resize(
            rgba,
            (rgba.width() as f32 * scale).max(1.0) as u32,
            (rgba.height() as f32 * scale).max(1.0) as u32,
            imageops::FilterType::Triangle,
        );
        self.sources.push_back(Source {
            request,
            token,
            epoch,
            pixels: Arc::new(pixels),
        });
    }
    pub fn request(
        &mut self,
        request: &ImageRequest,
        token: &str,
        epoch: u64,
        aspect: f32,
        sideways: bool,
    ) -> Request {
        let key = Key {
            request: request.clone(),
            token: token.into(),
            epoch,
            aspect: (aspect * 16.0).round().clamp(4.0, 128.0) as u16,
            sideways,
        };
        if let Some(index) = self.images.iter().position(|(k, _)| *k == key) {
            let entry = self.images.remove(index).unwrap();
            let result = entry
                .1
                .clone()
                .map(Request::Ready)
                .unwrap_or(Request::Pending);
            self.images.push_back(entry);
            return result;
        }
        if self.images.iter().filter(|(_, h)| h.is_none()).count() >= 2 {
            return Request::Pending;
        }
        let Some(source) = self.sources.iter().find(|s| {
            s.request == *request && s.token == token && s.epoch == epoch
        }) else {
            return Request::Pending;
        };
        let pixels = source.pixels.clone();
        while self.images.len() >= DERIVATIVES {
            self.images.pop_front();
        }
        self.images.push_back((key.clone(), None));
        Request::Build(key, pixels)
    }
    pub fn finish(&mut self, key: Key, handle: Handle) {
        // Revocation clears the pending key; late work cannot insert it again.
        if let Some((_, value)) =
            self.images.iter_mut().find(|(k, _)| *k == key)
        {
            *value = Some(handle);
        }
    }
    pub fn discard(&mut self, key: &Key) {
        self.images.retain(|(pending, _)| pending != key);
    }
}

pub(super) fn derive(key: &Key, pixels: &RgbaImage) -> Handle {
    let aspect = key.aspect as f32 / 16.0;
    let source_aspect = pixels.width() as f32 / pixels.height() as f32;
    let (w, h) = if source_aspect > aspect {
        (
            (pixels.height() as f32 * aspect).round() as u32,
            pixels.height(),
        )
    } else {
        (
            pixels.width(),
            (pixels.width() as f32 / aspect).round() as u32,
        )
    };
    let (w, h) = (w.clamp(1, pixels.width()), h.clamp(1, pixels.height()));
    let x = (pixels.width() - w) / 2;
    let y = (pixels.height() - h) / 2;
    let reflected = if key.sideways {
        let band = (w / 3).max(1);
        let crop =
            imageops::crop_imm(pixels, x + w - band, y, band, h).to_image();
        imageops::flip_horizontal(&crop)
    } else {
        let band = (h / 3).max(1);
        let crop =
            imageops::crop_imm(pixels, x, y + h - band, w, band).to_image();
        imageops::flip_vertical(&crop)
    };
    let enlarged = imageops::resize(
        &reflected,
        EDGE,
        EDGE,
        imageops::FilterType::Triangle,
    );
    let mut blurred = imageops::blur(&enlarged, 9.0);
    for (x, y, pixel) in blurred.enumerate_pixels_mut() {
        let distance = if key.sideways { x } else { y };
        let strength = 0.48 - 0.36 * distance as f32 / (EDGE - 1) as f32;
        for (channel, base) in [38.0, 40.0, 51.0].into_iter().enumerate() {
            pixel[channel] = (base * (1.0 - strength)
                + pixel[channel] as f32 * strength)
                as u8;
        }
        // Keep saturated reflections, but cap bright artwork in linear light.
        // Even a white source must leave the default secondary copy readable.
        let linear = [pixel[0], pixel[1], pixel[2]].map(|c| {
            let c = c as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        let luminance =
            linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
        if luminance > 0.07 {
            for (channel, value) in linear.into_iter().enumerate() {
                let value = value * 0.07 / luminance;
                let srgb = if value <= 0.0031308 {
                    value * 12.92
                } else {
                    1.055 * value.powf(1.0 / 2.4) - 0.055
                };
                pixel[channel] = (srgb * 255.0) as u8;
            }
        }
        pixel[3] = 255;
    }
    Handle::from_rgba(EDGE, EDGE, blurred.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bright_artwork_preserves_secondary_text_contrast() {
        fn luminance(rgb: &[u8]) -> f64 {
            rgb.iter()
                .take(3)
                .zip([0.2126, 0.7152, 0.0722])
                .map(|(c, weight)| {
                    let c = *c as f64 / 255.0;
                    weight
                        * if c <= 0.04045 {
                            c / 12.92
                        } else {
                            ((c + 0.055) / 1.055).powf(2.4)
                        }
                })
                .sum()
        }
        let foreground = luminance(&[179, 192, 194]);
        let pixels = RgbaImage::from_pixel(96, 64, image::Rgba([255; 4]));
        for sideways in [false, true] {
            let key = Key {
                request: ImageRequest::new(
                    uuid::Uuid::new_v4(),
                    ferrex_model::ImageSize::backdrop(),
                ),
                token: "bright".into(),
                epoch: 0,
                aspect: 24,
                sideways,
            };
            let Handle::Rgba { pixels, .. } = derive(&key, &pixels) else {
                panic!("reflection must be an in-memory derivative")
            };
            assert!(
                pixels.chunks_exact(4).all(|pixel| (foreground + 0.05)
                    / (luminance(pixel) + 0.05)
                    >= 4.5)
            );
        }
    }
    #[test]
    fn revocation_and_source_replacement_reject_late_derivatives() {
        let request = ImageRequest::new(
            uuid::Uuid::new_v4(),
            ferrex_model::ImageSize::backdrop(),
        );
        let mut cache = ReflectionCache::default();
        let pixels =
            RgbaImage::from_pixel(8, 8, image::Rgba([240, 80, 20, 255]));
        cache.source(request.clone(), "old".into(), 1, &pixels);
        let Request::Build(old, sample) =
            cache.request(&request, "old", 1, 2.0, false)
        else {
            panic!("must derive")
        };
        cache.clear();
        cache.finish(old.clone(), derive(&old, &sample));
        assert!(cache.images.is_empty());
        cache.source(request.clone(), "new".into(), 2, &pixels);
        assert!(matches!(
            cache.request(&request, "old", 1, 2.0, false),
            Request::Pending
        ));
        let Request::Build(new, _) =
            cache.request(&request, "new", 2, 2.0, false)
        else {
            panic!("new authority must derive")
        };
        cache.finish(old.clone(), derive(&old, &sample));
        assert!(matches!(
            cache.request(&request, "new", 2, 2.0, false),
            Request::Pending
        ));
        cache.finish(new.clone(), derive(&new, &sample));
        assert!(matches!(
            cache.request(&request, "new", 2, 2.0, false),
            Request::Ready(_)
        ));
    }
}
