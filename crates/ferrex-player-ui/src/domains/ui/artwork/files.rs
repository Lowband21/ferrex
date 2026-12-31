use super::*;
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use std::{
    io::{Cursor, Read},
    path::Path,
};
#[derive(Debug, Clone)]
pub struct LocalImage {
    pub id: Uuid,
    pub bytes: Arc<Vec<u8>>,
    pub preview: Handle,
}
pub async fn pick() -> Result<Option<LocalImage>, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_title("Choose artwork")
        .add_filter("Images", &["jpg", "jpeg", "png", "webp"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_owned();
    tokio::task::spawn_blocking(move || read(&path))
        .await
        .map_err(|_| "Couldn’t open this image.".to_string())?
        .map(Some)
}
fn read(path: &Path) -> Result<LocalImage, String> {
    let file =
        std::fs::File::open(path).map_err(|_| "Couldn’t open this image.")?;
    let mut bytes = vec![];
    file.take((ARTWORK_MAX_UPLOAD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "Couldn’t read this image.")?;
    if bytes.len() > ARTWORK_MAX_UPLOAD_BYTES {
        return Err("Choose an image smaller than 8 MiB.".into());
    }
    decode(bytes)
}
pub(in crate::domains::ui) fn decode(
    bytes: Vec<u8>,
) -> Result<LocalImage, String> {
    let bad = || "Choose a valid JPEG, PNG or WebP image.".to_string();
    let format = image::guess_format(&bytes).map_err(|_| bad())?;
    if !matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
    ) {
        return Err(bad());
    }
    let (w, h) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|_| bad())?;
    if w == 0
        || h == 0
        || w > 8192
        || h > 8192
        || u64::from(w) * u64::from(h) > 20_000_000
    {
        return Err(
            "Choose an image up to 20 megapixels and 8192 pixels per side."
                .into(),
        );
    }
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| bad())?;
    let orientation = decoder.orientation().map_err(|_| bad())?;
    let mut decoded =
        image::DynamicImage::from_decoder(decoder).map_err(|_| bad())?;
    decoded.apply_orientation(orientation);
    let preview = if decoded.width() > 1200 || decoded.height() > 1200 {
        decoded.thumbnail(1200, 1200)
    } else {
        decoded
    }
    .to_rgba8();
    Ok(LocalImage {
        id: Uuid::new_v4(),
        bytes: Arc::new(bytes),
        preview: Handle::from_rgba(
            preview.width(),
            preview.height(),
            preview.into_raw(),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_preview_uses_oriented_pixels_and_rejects_non_images() {
        let source = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(
            40,
            20,
            |x, _| {
                if x < 20 {
                    image::Rgb([240, 20, 10])
                } else {
                    image::Rgb([10, 30, 240])
                }
            },
        ));
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&source)
            .unwrap();
        let exif = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut oriented = jpeg[..2].to_vec();
        oriented.extend_from_slice(&[0xff, 0xe1]);
        oriented.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        oriented.extend_from_slice(exif);
        oriented.extend_from_slice(&jpeg[2..]);
        let local = decode(oriented.clone()).unwrap();
        assert_eq!(*local.bytes, oriented); // Upload original bytes; server owns normalization.
        let Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = local.preview
        else {
            panic!("decoded preview expected")
        };
        assert_eq!((width, height), (20, 40));
        let top = ((5 * width + 5) * 4) as usize;
        let bottom = ((35 * width + 5) * 4) as usize;
        assert!(pixels[top] > pixels[top + 2]);
        assert!(pixels[bottom + 2] > pixels[bottom]);
        assert!(decode(b"not an image".to_vec()).is_err());
    }
}
