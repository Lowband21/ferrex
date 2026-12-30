//! A low-to-high frequency display for the current decoder. The native
//! audio output owns the clock, including pause, seek and track changes.
use iced::{Element, Length, Point, Size, widget::canvas};

pub(super) fn view<'a, M: 'a>(
    levels: &'a [f32],
    window_height: f32,
) -> Element<'a, M> {
    canvas(Bands(levels))
        .width(Length::Fill)
        .height((window_height * 0.33).clamp(80., 284.))
        .into()
}

struct Bands<'a>(&'a [f32]);

impl<M> canvas::Program<M> for Bands<'_> {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        if self.0.is_empty() || bounds.width < 1. || bounds.height < 8. {
            return Vec::new();
        }
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let accent = crate::domains::ui::theme::design_accent();
        let step = bounds.width / self.0.len() as f32;
        let width = (step * 0.76).min(28.);
        let height = bounds.height - 4.;
        for (i, level) in self.0.iter().copied().enumerate() {
            let x = step * i as f32 + (step - width) * 0.5;
            let bar = |top: f32, h: f32| {
                canvas::Path::rounded_rectangle(
                    Point::new(x, top),
                    Size::new(width, h),
                    (width.min(h) * 0.24).into(),
                )
            };
            frame.fill(&bar(2., height), accent.scale_alpha(0.065));
            let h = height * level.clamp(0., 1.);
            if h > 0. {
                let y = height - h + 2.;
                frame.fill(&bar(y, h), accent.scale_alpha(0.54 + 0.4 * level));
                frame.fill(&bar(y, h.min(3.)), accent);
            }
        }
        vec![frame.into_geometry()]
    }
}
