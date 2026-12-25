//! The app's own typeface, in every weight.

use std::sync::{Arc, Once};

use iced::advanced::graphics::text::cosmic_text::fontdb::{
    FaceInfo, Source, Weight,
};
use iced::advanced::graphics::text::font_system;

static INTER: &[u8] = include_bytes!("../../../design/assets/fonts/Inter.ttf");

/// Brings Inter, which every text of the app is written in. Call it before
/// anything is drawn.
///
/// Inter is one file whose weight can be set, and the text engine knows it as
/// a regular face only. For any other weight it prefers a typeface of the
/// machine that has exactly this weight, so strong words looked different on
/// every machine. An entry for each weight keeps them in Inter.
pub fn bring() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let mut fonts = font_system().write().expect("write the font system");
        let faces = fonts.raw().db_mut();
        for id in faces.load_font_source(Source::Binary(Arc::new(INTER))) {
            let Some(regular) = faces.face(id).cloned() else {
                continue;
            };
            for weight in (100..=900).step_by(100).map(Weight) {
                if weight != regular.weight {
                    faces.push_face_info(FaceInfo {
                        weight,
                        ..regular.clone()
                    });
                }
            }
        }
    });
}
