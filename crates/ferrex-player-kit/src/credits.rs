//! Credits are available offline, even on a server without a provider key.
use iced::{
    Element,
    widget::{column, container, image, text},
};
use std::sync::LazyLock;

static TMDB: LazyLock<image::Handle> = LazyLock::new(|| {
    image::Handle::from_bytes(
        &include_bytes!("../../../design/assets/credits/tmdb.png")[..],
    )
});

/// Shared between the desktop player, TV layout and server console.
pub fn metadata<'a, Message: 'a>(scale: f32) -> Element<'a, Message> {
    let mark = image(TMDB.clone())
        .width(124.0 * scale)
        .height(16.1 * scale);
    container(
        column![
            text("Metadata credits").size(16.0 * scale),
            mark,
            text("This product uses the TMDB API but is not endorsed or certified by TMDB.")
                .size(14.0 * scale),
        ]
        .spacing(10.0 * scale),
    )
    .padding(16.0 * scale)
    .into()
}
