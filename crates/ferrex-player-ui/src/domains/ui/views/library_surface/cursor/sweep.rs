//! One short GPU pass over each matching visible image or title. A pulse
//! shares its start time across cells, including newly composed placeholders.
use super::UiMessage;
use bytemuck::{Pod, Zeroable};
use iced::{
    Color, Element, Length, Rectangle,
    advanced::graphics::Viewport,
    mouse, wgpu,
    widget::{
        Stack,
        shader::{Pipeline, Primitive, Program},
    },
};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

pub(super) const DURATION: Duration = Duration::from_millis(720);

/// Present only in grouped grids. Keep the same widget tree for an idle
/// member and a glowing member, and leave every unrelated card untouched.
#[derive(Clone, Copy)]
pub(crate) struct Sweep(pub(super) Option<Pulse>);

#[derive(Clone, Copy)]
pub(crate) struct Pulse {
    pub(super) start: Instant,
    pub(super) accent: Color,
    pub(super) scale: f32,
    pub(super) reduced: bool,
}

pub(crate) fn artwork<'a>(
    content: Element<'a, UiMessage>,
    sweep: Option<Sweep>,
    corner: f32,
) -> Element<'a, UiMessage> {
    layer(content, sweep, corner, false)
}

pub(crate) fn title<'a>(
    content: Element<'a, UiMessage>,
    sweep: Option<Sweep>,
) -> Element<'a, UiMessage> {
    layer(content, sweep, 0., true)
}

fn layer<'a>(
    content: Element<'a, UiMessage>,
    sweep: Option<Sweep>,
    radius: f32,
    line: bool,
) -> Element<'a, UiMessage> {
    let Some(Sweep(pulse)) = sweep else {
        return content;
    };
    let mut stack = Stack::new().push(content);
    if let Some(sweep) = pulse {
        stack = stack.push(
            iced::widget::shader(Edge {
                sweep,
                radius,
                line,
            })
            .width(Length::Fill)
            .height(Length::Fill),
        );
    }
    stack.into()
}

struct Edge {
    sweep: Pulse,
    radius: f32,
    line: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    bounds: [f32; 4],
    color: [f32; 4],
    motion: [f32; 4],
}

impl Program<UiMessage> for Edge {
    type State = ();
    type Primitive = Paint;

    fn draw(&self, (): &(), _: mouse::Cursor, bounds: Rectangle) -> Paint {
        let t =
            self.sweep.start.elapsed().as_secs_f32() / DURATION.as_secs_f32();
        let color = self.sweep.accent;
        let reduced = self.sweep.reduced;
        Paint {
            visible: t < 1.,
            slot: AtomicUsize::new(usize::MAX),
            uniforms: Uniforms {
                bounds: [
                    bounds.width,
                    bounds.height,
                    self.radius,
                    self.sweep.scale,
                ],
                color: [color.r, color.g, color.b, 1.],
                motion: [
                    if reduced { 0.5 } else { t },
                    if self.line { 1. } else { 0. },
                    0.,
                    0.,
                ],
            },
        }
    }
}

#[derive(Debug)]
struct Paint {
    visible: bool,
    slot: AtomicUsize,
    uniforms: Uniforms,
}

struct Brush {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    linear: bool,
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    used: usize,
}

const LABEL: Option<&str> = Some("Browse group sweep");

impl Pipeline for Brush {
    fn new(
        device: &wgpu::Device,
        _: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: LABEL,
                source: wgpu::ShaderSource::Wgsl(
                    include_str!("sweep.wgsl").into(),
                ),
            });
        let layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
            });
        let bindings =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: LABEL,
                bind_group_layouts: &[&layout],
                push_constant_ranges: &[],
            });
        let pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
            });
        Self {
            pipeline,
            layout,
            slots: Vec::new(),
            used: 0,
            linear: format.is_srgb()
                || iced_wgpu::graphics::color::GAMMA_CORRECTION,
        }
    }

    fn trim(&mut self) {
        // One small uniform per simultaneous draw, never per catalog member.
        self.slots.truncate(self.used.max(1));
        self.used = 0;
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
        let slot = brush.used;
        brush.used += 1;
        self.slot.store(slot, Ordering::Relaxed);
        if slot == brush.slots.len() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: LABEL,
                size: size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: LABEL,
                layout: &brush.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            brush.slots.push((buffer, group));
        }
        let mut uniforms = self.uniforms;
        if brush.linear {
            let [r, g, b, _] = uniforms.color;
            uniforms.color = Color::from_rgb(r, g, b).into_linear();
        }
        queue.write_buffer(
            &brush.slots[slot].0,
            0,
            bytemuck::bytes_of(&uniforms),
        );
    }

    fn draw(&self, brush: &Brush, pass: &mut wgpu::RenderPass<'_>) -> bool {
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
