//! The application draws mpv before the SDR controls layer. The embedded
//! player can render into a private attachment and copy it into a bounded
//! part of the window. Clear only that part of the controls layer at the
//! mini player's normal stacking position. Popovers drawn later still win.
use iced::{
    Rectangle,
    advanced::graphics::Viewport,
    mouse, wgpu,
    widget::shader::{Pipeline, Primitive, Program},
};
use std::sync::Mutex;

/// The picture requested by the main window for the next composition.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Picture {
    Full,
    Hidden,
    Inset(Rectangle),
}

static MAIN: Mutex<Picture> = Mutex::new(Picture::Full);

pub(crate) fn begin_main(browsing: bool) {
    // Fail closed while the browser is being laid out. A hidden pane, a
    // permission screen, or a modal that replaces the tree draws no inset.
    *MAIN.lock().unwrap_or_else(|e| e.into_inner()) = if browsing {
        Picture::Hidden
    } else {
        Picture::Full
    };
}

/// Read only for the primary surface. The host rechecks the physical bounds.
pub fn main_picture() -> Picture {
    *MAIN.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) struct Aperture;

impl Program<crate::common::messages::DomainMessage> for Aperture {
    type State = ();
    type Primitive = Clear;

    fn draw(&self, _: &(), _: mouse::Cursor, bounds: Rectangle) -> Clear {
        let mut picture = MAIN.lock().unwrap_or_else(|e| e.into_inner());
        if *picture != Picture::Full {
            *picture = Picture::Inset(bounds);
        }
        Clear
    }
}

#[derive(Debug)]
pub(super) struct Clear;

pub(super) struct Brush(wgpu::RenderPipeline);

const LABEL: Option<&str> = Some("Ferrex mini player");

impl Pipeline for Brush {
    fn new(
        device: &wgpu::Device,
        _: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: LABEL,
            source: wgpu::ShaderSource::Wgsl(
                r#"
                @vertex fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
                    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
                    return vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1);
                }
                @fragment fn fragment() -> @location(0) vec4f {
                    return vec4f(0);
                }
                "#.into(),
            ),
        });
        Self(
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: LABEL,
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vertex"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fragment"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            }),
        )
    }

    fn trim(&mut self) {}
}

impl Primitive for Clear {
    type Pipeline = Brush;
    fn prepare(
        &self,
        _: &mut Brush,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: &Rectangle,
        _: &Viewport,
    ) {
    }

    fn draw(&self, brush: &Brush, pass: &mut wgpu::RenderPass<'_>) -> bool {
        pass.set_pipeline(&brush.0);
        pass.draw(0..3, 0..1);
        true
    }
}
