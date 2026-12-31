//! Stereo levels share one 576-byte uniform. No queue or output handles cross
//! into the renderer. The pipeline and slots live on the active Iced device.
use super::{Preferences, Stereo};
use bytemuck::{Pod, Zeroable};
use futures::FutureExt;
use iced::{
    Color, Element, Length, Rectangle,
    advanced::graphics::Viewport,
    mouse, wgpu,
    widget::shader::{Pipeline, Primitive, Program},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// A failure belongs to the visualizer attached to this particular
/// decoder. A late frame must not dismiss the next track's panel.
#[derive(Clone, Debug, Default)]
pub(super) struct Health(Arc<AtomicBool>);

impl Health {
    pub(super) fn rejected(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub(super) fn reject(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Native wgpu returns a ready future for a popped scope. Decline a
/// delayed result as well. Never block the UI thread on the device.
/// Used only during creation, never around the per-frame upload.
fn checked<R>(device: &wgpu::Device, make: impl FnOnce() -> R) -> Option<R> {
    device.push_error_scope(wgpu::ErrorFilter::Internal);
    device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let value = make();
    let mut ok = true;
    for _ in 0..3 {
        ok &= matches!(device.pop_error_scope().now_or_never(), Some(None));
    }
    ok.then_some(value)
}

pub(super) fn view<'a, M: 'a>(
    levels: &Stereo,
    options: Preferences,
    height: impl Into<Length>,
    health: Health,
) -> Element<'a, M> {
    iced::widget::shader(Effect {
        levels: *levels,
        health,
        options,
    })
    .width(Length::Fill)
    .height(height)
    .into()
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    left: [f32; 64],
    right: [f32; 64],
    ramp: [[f32; 4]; 3],
    size: [f32; 2],
    mode: u32,
    grey: u32,
}

struct Effect {
    health: Health,
    levels: Stereo,
    options: Preferences,
}

impl<M> Program<M> for Effect {
    type State = ();
    type Primitive = Paint;

    fn draw(&self, (): &(), _: mouse::Cursor, bounds: Rectangle) -> Paint {
        let gain = self.options.sensitivity.gain();
        let adjust = |n: f32| {
            if n.is_finite() {
                (n * gain).clamp(0., 1.)
            } else {
                0.
            }
        };
        Paint {
            health: self.health.clone(),
            visible: bounds.width >= 1. && bounds.height >= 1.,
            slot: AtomicUsize::new(usize::MAX),
            uniforms: Uniforms {
                left: self.levels.left.map(adjust),
                right: self.levels.right.map(adjust),
                ramp: self.options.palette.colors(),
                size: [bounds.width, bounds.height],
                mode: self.options.effect as u32,
                grey: u32::from(
                    self.options.palette == super::Palette::Monochrome,
                ),
            },
        }
    }
}

#[derive(Debug)]
struct Paint {
    health: Health,
    visible: bool,
    slot: AtomicUsize,
    uniforms: Uniforms,
}

struct Brush(Option<Resources>);

impl Brush {
    fn usable(&self, health: &Health) -> Option<&Resources> {
        if self.0.is_none() {
            health.reject();
        }
        self.0.as_ref().filter(|_| !health.rejected())
    }
}

struct Resources {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    linear: bool,
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    used: usize,
}

const LABEL: Option<&str> = Some("Listening visualizer");

impl Pipeline for Brush {
    fn new(
        device: &wgpu::Device,
        _: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        Self(checked(device, || {
            let shader =
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: LABEL,
                    source: wgpu::ShaderSource::Wgsl(
                        include_str!("audioviz.wgsl").into(),
                    ),
                });
            let layout = device.create_bind_group_layout(
                &wgpu::BindGroupLayoutDescriptor {
                    label: LABEL,
                    entries: &[wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    }],
                },
            );
            let bindings = device.create_pipeline_layout(
                &wgpu::PipelineLayoutDescriptor {
                    label: LABEL,
                    bind_group_layouts: &[&layout],
                    push_constant_ranges: &[],
                },
            );
            let pipeline = device.create_render_pipeline(
                &wgpu::RenderPipelineDescriptor {
                    label: LABEL,
                    layout: Some(&bindings),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_main"),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview: None,
                    cache: None,
                },
            );
            Resources {
                pipeline,
                layout,
                slots: Vec::new(),
                used: 0,
                linear: format.is_srgb()
                    || iced_wgpu::graphics::color::GAMMA_CORRECTION,
            }
        }))
    }

    fn trim(&mut self) {
        let Some(resources) = self.0.as_mut() else {
            return;
        };
        // One slot per surface, reused across all effects.
        resources.slots.truncate(resources.used.max(1));
        resources.used = 0;
    }
}

impl Primitive for Paint {
    type Pipeline = Brush;

    fn prepare(
        &self,
        brush: &mut Brush,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _: &Rectangle,
        _: &Viewport,
    ) {
        if !self.visible {
            return;
        }
        let Some(brush) = brush.0.as_mut() else {
            self.health.reject();
            return;
        };
        let slot = brush.used;
        // Publish a slot only after the buffer and bind group exist.
        if slot == brush.slots.len() {
            let Some(pair) = checked(device, || {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: LABEL,
                    size: size_of::<Uniforms>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM
                        | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group =
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: LABEL,
                        layout: &brush.layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    });
                (buffer, group)
            }) else {
                self.health.reject();
                return;
            };
            brush.slots.push(pair);
        }
        brush.used += 1;
        self.slot.store(slot, Ordering::Relaxed);
        let mut uniforms = self.uniforms;
        if brush.linear {
            uniforms.ramp = uniforms
                .ramp
                .map(|[r, g, b, _]| Color::from_rgb(r, g, b).into_linear());
        }
        queue.write_buffer(
            &brush.slots[slot].0,
            0,
            bytemuck::bytes_of(&uniforms),
        );
    }

    fn draw(&self, brush: &Brush, pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(brush) = brush.usable(&self.health) else {
            return true;
        };
        if let Some((_, group)) =
            brush.slots.get(self.slot.load(Ordering::Relaxed))
        {
            pass.set_pipeline(&brush.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        true
    }
}

#[cfg(test)]
#[tokio::test]
#[ignore = "needs the isolated WGPU test adapter"]
async fn visualizer_rejects_a_pipeline_without_poisoning_the_player() {
    let instance = wgpu::Instance::default();
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions::default())
        .await
        .unwrap();
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .unwrap();
    // The visualizer writes floating-point colors with alpha blending.
    // A non-blendable integer surface must disable just this effect.
    let rejected = Brush::new(&device, &queue, wgpu::TextureFormat::R32Uint);
    assert!(rejected.0.is_none());
    let current = Health::default();
    let next = Health::default();
    assert!(rejected.usable(&current).is_none());
    assert!(current.rejected() && !next.rejected());
    let available =
        Brush::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
    assert!(available.usable(&next).is_some() && !next.rejected());
}
