//! The same bounded, orientation-aware decoder handles uploads, embedded
//! pictures and local artwork. Derivatives contain no original EXIF data.
use crate::api::types::artwork::ARTWORK_MAX_UPLOAD_BYTES;
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

pub fn normalize_artwork(
    bytes: &[u8],
) -> Result<(Vec<u8>, u32, u32), &'static str> {
    fitted_artwork(bytes, 2048)
}

/// The same for a picture that somebody needs only so small. `longest` is what
/// its longer side has at most.
pub fn fitted_artwork(
    bytes: &[u8],
    longest: u32,
) -> Result<(Vec<u8>, u32, u32), &'static str> {
    if bytes.len() > ARTWORK_MAX_UPLOAD_BYTES {
        return Err("artwork_invalid_size");
    }
    let format =
        image::guess_format(bytes).map_err(|_| "artwork_invalid_image")?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err("artwork_unsupported_image");
    }
    let dimensions = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| "artwork_invalid_image")?;
    if dimensions.0 == 0
        || dimensions.1 == 0
        || dimensions.0 > 8192
        || dimensions.1 > 8192
        || u64::from(dimensions.0) * u64::from(dimensions.1) > 20_000_000
    {
        return Err("artwork_image_dimensions");
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder =
        reader.into_decoder().map_err(|_| "artwork_invalid_image")?;
    let orientation =
        decoder.orientation().map_err(|_| "artwork_invalid_image")?;
    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| "artwork_invalid_image")?;
    decoded.apply_orientation(orientation);
    let normalized = if decoded.width().max(decoded.height()) > longest {
        decoded.thumbnail(longest, longest)
    } else {
        decoded
    }
    .to_rgb8();
    let (width, height) = normalized.dimensions();
    let mut output = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 88)
        .encode_image(&normalized)
        .map_err(|_| "artwork_processing_failed")?;
    if output.len() > ARTWORK_MAX_UPLOAD_BYTES {
        return Err("artwork_processed_size");
    }
    Ok((output, width, height))
}
