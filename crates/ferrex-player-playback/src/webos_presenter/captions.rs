//! A transparent Iced layer above the exported picture. Keep a single
//! decoded handle across redraws and resize it with the host slot.
use ferrex_player_mpv::webos::{Output, Subtitle};
use iced::{
    Element, Length, Rectangle, Size,
    advanced::{
        Layout, Widget,
        image::{Handle, Image, Renderer as _},
        layout, mouse, renderer,
        widget::Tree,
    },
};
use std::cell::RefCell;

struct Visible {
    rect: [u32; 4],
    handle: Handle,
}

#[derive(Default)]
pub(crate) struct Captions(RefCell<Option<Visible>>);

struct Layer<'a> {
    output: &'a Output,
    state: &'a Captions,
}

type Controls<'a, T> =
    Element<'a, crate::PlayerMessage, T, iced_wgpu::Renderer>;

impl Captions {
    pub(crate) fn place<'a, T: 'a>(
        &'a self,
        slot: Controls<'a, T>,
        output: Option<&'a Output>,
    ) -> Controls<'a, T> {
        let Some(output) = output else {
            return slot;
        };
        let layer: Controls<'a, T> = Element::new(Layer {
            output,
            state: self,
        });
        iced::widget::stack![slot, layer].into()
    }
}

fn bounds(slot: Rectangle, [x, y, w, h]: [u32; 4]) -> Rectangle {
    let sx = slot.width / 1920.;
    let sy = slot.height / 1080.;
    Rectangle {
        x: slot.x + x as f32 * sx,
        y: slot.y + y as f32 * sy,
        width: w as f32 * sx,
        height: h as f32 * sy,
    }
}

impl<Theme> Widget<crate::PlayerMessage, Theme, iced_wgpu::Renderer>
    for Layer<'_>
{
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn layout(
        &mut self,
        _: &mut Tree,
        _: &iced_wgpu::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }
    fn draw(
        &self,
        _: &Tree,
        renderer: &mut iced_wgpu::Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let mut current = self.state.0.borrow_mut();
        if let Some(update) = self.output.take_subtitle() {
            *current = match update {
                Subtitle::Clear => None,
                Subtitle::Image { rect, pixels } => Some(Visible {
                    rect,
                    handle: Handle::from_rgba(rect[2], rect[3], pixels),
                }),
            };
        }
        if let Some(image) = current.as_ref()
            && let Some(clip) = layout.bounds().intersection(viewport)
        {
            let rect = bounds(layout.bounds(), image.rect);
            renderer.draw_image(Image::new(image.handle.clone()), rect, clip);
        }
    }
}

#[test]
fn caption_tracks_position_and_scale_of_the_video_slot() {
    let slot = Rectangle {
        x: 90.,
        y: 33.,
        width: 960.,
        height: 540.,
    };
    assert_eq!(
        bounds(slot, [100, 900, 800, 100]),
        Rectangle {
            x: 140.,
            y: 483.,
            width: 400.,
            height: 50.
        }
    );
}
