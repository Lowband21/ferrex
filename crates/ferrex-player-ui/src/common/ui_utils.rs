//! Common UI utility functions

use iced::Font;
use iced::widget::text;
pub use lucide_icons::Icon;

/// Helper function to create icon text with the default size (20px)
pub fn icon_text(icon: Icon) -> text::Text<'static> {
    icon_text_with_size(icon, 20.0)
}

/// Helper function to create icon text with a custom size
pub fn icon_text_with_size(icon: Icon, size: f32) -> text::Text<'static> {
    text(icon.unicode()).font(lucide_font()).size(size)
}

/// Get the lucide font
pub fn lucide_font() -> Font {
    Font::with_name("lucide")
}

/// Use the same font and shaping as the single-line label on screen.
pub(crate) fn label_width(label: &str, size: f32, font: Font) -> f32 {
    use iced::advanced::text::{Paragraph as _, Shaping, Text, Wrapping};
    iced::advanced::graphics::text::Paragraph::with_text(Text {
        content: label,
        bounds: iced::Size::new(f32::INFINITY, f32::INFINITY),
        size: size.into(),
        line_height: Default::default(),
        font,
        align_x: Default::default(),
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    })
    .min_bounds()
    .width
    .ceil()
}

pub(crate) fn elide_label(
    label: &str,
    width: f32,
    size: f32,
    font: Font,
) -> String {
    if label_width(label, size, font) <= width {
        return label.into();
    }
    let chars: Vec<_> = label.chars().collect();
    let (mut low, mut high) = (0, chars.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let candidate = format!("{}…", chars[..mid].iter().collect::<String>());
        if label_width(&candidate, size, font) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    format!("{}…", chars[..low].iter().collect::<String>())
}
