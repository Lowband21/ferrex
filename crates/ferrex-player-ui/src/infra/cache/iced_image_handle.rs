use ferrex_core::player_prelude::ImageRequest;
use ferrex_model::ImageSize;
use iced::widget::image::Handle;

/// Convert encoded image bytes into an `iced::widget::image::Handle` that is cheap
/// to (re)upload into the atlas.
///
/// Why:
/// - `Handle::from_bytes` keeps compressed bytes in RAM and defers decoding until
///   Iced needs to rasterize for the atlas.
/// - When the atlas trims/evicts (common during fast scrolling / big grids),
///   Iced may have to decode again on the next upload, causing stutter.
/// - `Handle::from_rgba` stores already-decoded RGBA pixels, so future atlas
///   uploads become a straight memcpy (no repeated decode work).
///
/// The returned `u64` is the estimated resident size in bytes for RAM budgeting.
pub fn handle_from_encoded_bytes(
    request: &ImageRequest,
    bytes: Vec<u8>,
) -> (Handle, u64) {
    if SINGLE_CONTEXT {
        return tv_image(&bytes);
    }
    let encoded_len = bytes.len();

    // Keep backdrops as encoded bytes by default: they can be large enough that
    // decoding eagerly can blow up RAM (and they are far less churn-heavy than
    // poster grids). Posters/thumbnails/profiles are small and heavily reused.
    let should_decode = match request.size {
        ImageSize::Poster(_)
        | ImageSize::Thumbnail(_)
        | ImageSize::Profile(_) => true,
        ImageSize::Backdrop(_) => false,
    };

    if !should_decode {
        return (Handle::from_bytes(bytes), encoded_len as u64);
    }

    match image::load_from_memory(&bytes) {
        Ok(decoded) => {
            let rgba = decoded.into_rgba8();
            let (width, height) = rgba.dimensions();
            let raw = rgba.into_raw();
            let estimated_bytes = raw.len();

            let handle = Handle::from_rgba(width, height, raw);
            (handle, estimated_bytes as u64)
        }
        Err(e) => {
            // Fall back to lazy decode if we cannot decode here (e.g. uncommon
            // formats). This preserves existing behavior instead of failing the
            // image load path.
            log::debug!(
                "image decode failed; using encoded bytes handle (iid={}, size={:?}, bytes={}, err={})",
                request.iid,
                request.size,
                encoded_len,
                e
            );
            (Handle::from_bytes(bytes), encoded_len as u64)
        }
    }
}

// SDL owns one context on the event thread. Iced uploads encoded images
// and RGBA images of 2 MiB or more on a background thread. Do all decoding
// in our image tasks, then hand Iced a bounded, synchronously uploaded image.
// A 16:9 background can still use 960 x 540. Portrait covers get 540 x 960.
const SINGLE_CONTEXT: bool = cfg!(all(
    feature = "tv-shell",
    not(feature = "desktop-integration")
));

pub(crate) fn lazy_or_tv_image(bytes: Vec<u8>) -> Handle {
    if SINGLE_CONTEXT {
        return tv_image(&bytes).0;
    }
    Handle::from_bytes(bytes)
}

fn tv_image(bytes: &[u8]) -> (Handle, u64) {
    use image::{ImageReader, Limits};
    use std::io::Cursor;
    let decode = || {
        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        reader.decode().ok()
    };
    match decode() {
        Some(image) => tv_pixels(image),
        None => (Handle::from_rgba(1, 1, vec![0; 4]), 4),
    }
}

pub(crate) fn tv_pixels(image: image::DynamicImage) -> (Handle, u64) {
    let (w, h) = (image.width(), image.height());
    let image = if u64::from(w) * u64::from(h) < 512 * 1024 {
        image
    } else if w >= h {
        image.thumbnail(960, 540)
    } else {
        image.thumbnail(540, 960)
    };
    let (w, h) = (image.width(), image.height());
    let bytes = image.into_rgba8().into_raw();
    let len = bytes.len() as u64;
    (Handle::from_rgba(w, h, bytes), len)
}

#[cfg(test)]
mod tv_tests {
    use super::*;

    #[test]
    fn uploads_stay_on_the_display_thread() {
        for (w, h) in [
            (1920, 1080),
            (800, 1200),
            (1024, 512),
            (512, 1024),
            (185, 278),
        ] {
            let (handle, len) = tv_pixels(image::DynamicImage::new_rgba8(w, h));
            let Handle::Rgba { width, height, .. } = handle else {
                panic!("must decode before drawing")
            };
            assert_eq!(len, u64::from(width) * u64::from(height) * 4);
            assert!(len < 2 * 1024 * 1024);
            if w == 185 {
                assert_eq!((width, height), (w, h));
            }
        }
        assert_eq!(tv_image(b"invalid").1, 4);
    }
}

#[cfg(test)]
mod tests {
    use super::handle_from_encoded_bytes;
    use ferrex_core::player_prelude::ImageRequest;
    use ferrex_model::image::{ImageSize, PosterSize};
    use image::ImageEncoder;
    use image::codecs::png::PngEncoder;
    use uuid::Uuid;

    #[test]
    fn posters_decode_to_rgba_for_ram_residency() {
        // 2x1 RGBA image: two pixels (red, green)
        let width = 2u32;
        let height = 1u32;
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
        ];

        let mut encoded = Vec::new();
        let encoder = PngEncoder::new(&mut encoded);
        encoder
            .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
            .expect("encode png");

        let request =
            ImageRequest::new(Uuid::nil(), ImageSize::Poster(PosterSize::W185));

        let (_handle, estimated_bytes) =
            handle_from_encoded_bytes(&request, encoded);

        assert_eq!(estimated_bytes, (width * height * 4) as u64);
    }
}
