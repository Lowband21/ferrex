//! Last subtitle change wins. Only a changed rectangle crosses the two
//! threads. No mpv-owned allocation survives the callback.
use crate::packet::Overlay;

/// A replacement for the previously visible subtitle image.
#[derive(Debug)]
pub enum Subtitle {
    /// No subtitle is visible.
    Clear,
    /// Straight-alpha RGBA in the 1920 by 1080 presentation plane.
    Image {
        /// Left, top, width and height in plane pixels.
        rect: [u32; 4],
        /// Tightly packed from top to bottom. No row padding.
        pixels: Vec<u8>,
    },
}

impl Subtitle {
    pub(super) fn copy(image: Option<Overlay<'_>>) -> Self {
        let Some(image) = image else {
            return Self::Clear;
        };
        let (x, y) = image.origin;
        let (w, h) = image.size;
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for row in image.rows() {
            unpack(row, &mut pixels);
        }
        Self::Image {
            rect: [x, y, w, h],
            pixels,
        }
    }
}

// libass and bitmap subtitles both pass through mpv's premultiplied BGRA
// compositor. Iced accepts unassociated colour; passing the source through
// unchanged would swap red and blue and darken antialiased text twice.
fn unpack(row: &[u8], out: &mut Vec<u8>) {
    for px in row.chunks_exact(4) {
        let a = u32::from(px[3]);
        if a == 0 {
            out.extend_from_slice(&[0; 4]);
        } else {
            let straight =
                |v: u8| ((u32::from(v) * 255 + a / 2) / a).min(255) as u8;
            out.extend_from_slice(&[
                straight(px[2]),
                straight(px[1]),
                straight(px[0]),
                px[3],
            ]);
        }
    }
}

#[test]
fn clear_opaque_and_translucent_are_distinct() {
    let mut data = Vec::new();
    unpack(&[91, 2, 3, 0, 20, 40, 60, 255, 32, 64, 128, 128], &mut data);
    assert_eq!(data, [0, 0, 0, 0, 60, 40, 20, 255, 255, 128, 64, 128]);
    assert!(matches!(Subtitle::copy(None), Subtitle::Clear));
}
