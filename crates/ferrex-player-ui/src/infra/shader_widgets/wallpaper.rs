//! Paints a [`Wallpaper`] in the colors of a palette, on the graphics device.
//! So it follows each new color at once.

use bytemuck::{Pod, Zeroable};
use ferrex_design::{
    palette::{PAINTS, Palette, Rgb},
    wallpaper::{WIDE, Wallpaper},
};
use ferrex_player_kit::tokens;
use iced::{
    Color, Element, Length, Rectangle, Renderer,
    advanced::graphics::Viewport,
    mouse, wgpu,
    widget::shader::{Pipeline, Primitive, Program},
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

/// A wallpaper that covers its whole room. `shows` says how much of it shows
/// in front of the canvas, from 0 to 1.
pub fn wallpaper<'a, Message: 'a>(
    wallpaper: Arc<Wallpaper>,
    shows: f32,
) -> Element<'a, Message> {
    let palette = tokens::palette();
    let look = Look {
        canvas: color(palette.canvas, shows),
        seen: [1.0; 4],
        paints: paints(palette),
        ..Look::zeroed()
    };
    iced::widget::shader(Painting { wallpaper, look })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn color(Rgb([r, g, b]): Rgb, last: f32) -> [f32; 4] {
    let [r, g, b] = [r, g, b].map(|channel| f32::from(channel) / 255.0);
    [r, g, b, last]
}

type Paints = [[[f32; 4]; PAINTS]; 3];

/// The tones of a palette. They take long to find, so the last ones stay.
fn paints(palette: Palette) -> Paints {
    static LAST: Mutex<Option<(Palette, Paints)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    match *last {
        Some((of, paints)) if of == palette => paints,
        _ => {
            let tones = palette.paints();
            let paints = tones.map(|tones| tones.map(|tone| color(tone, 1.0)));
            *last = Some((palette, paints));
            paints
        }
    }
}

/// What the shader is told, in the words of `wallpaper.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Look {
    canvas: [f32; 4],
    seen: [f32; 4],
    paints: Paints,
    // Only the small, translucent treatment uses these. It shares the
    // existing wallpaper texture, palette and sampler, including on a change
    // of wallpaper while the user is browsing.
    accent: [f32; 4],
    fold: [f32; 4],
}

/// A borrowed sample of the wallpaper already in view. No decoding,
/// recoloring on the CPU or separate texture upload when the edge opens.
#[derive(Clone, Copy)]
pub(crate) struct Swatch<'a> {
    pub wallpaper: &'a Arc<Wallpaper>,
    pub shows: f32,
}

pub(crate) struct Ripple {
    pub accent: Color,
    pub width: f32,
    pub neck: f32,
    pub position: f32,
    pub phase: f32,
}

impl Swatch<'_> {
    pub(crate) fn draw(
        self,
        renderer: &mut Renderer,
        bounds: Rectangle,
        ripple: Ripple,
    ) {
        use iced_wgpu::primitive::Renderer as _;
        let palette = tokens::palette();
        let Color { r, g, b, a } = ripple.accent;
        let look = Look {
            canvas: color(palette.panel, self.shows),
            seen: [1.; 4],
            paints: paints(palette),
            accent: [r, g, b, a],
            fold: [ripple.width, ripple.neck, ripple.position, ripple.phase],
        };
        renderer.draw_primitive(
            bounds,
            Painted {
                wallpaper: self.wallpaper.clone(),
                look,
                place: AtomicUsize::new(usize::MAX),
            },
        );
    }
}

struct Painting {
    wallpaper: Arc<Wallpaper>,
    look: Look,
}

impl<Message> Program<Message> for Painting {
    type State = ();
    type Primitive = Painted;

    fn draw(&self, (): &(), _: mouse::Cursor, _: Rectangle) -> Painted {
        Painted {
            wallpaper: self.wallpaper.clone(),
            look: self.look,
            place: AtomicUsize::new(usize::MAX),
        }
    }
}

#[derive(Debug)]
struct Painted {
    wallpaper: Arc<Wallpaper>,
    look: Look,
    /// Which one of the frame it is.
    place: AtomicUsize,
}

/// What tells one wallpaper from another: its number, and how high it is.
type Name = (u32, usize);

/// What it takes to paint wallpapers.
struct Easel {
    pipeline: wgpu::RenderPipeline,
    ripple: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// Whether the target takes linear light.
    linear: bool,
    textures: HashMap<Name, Texture>,
    /// One for each wallpaper of a frame, in the order in which they come.
    places: Vec<Place>,
    /// How many of them the frame has so far.
    taken: usize,
}

struct Texture {
    view: wgpu::TextureView,
    /// For how many frames nobody has looked at it.
    unseen: u32,
}

struct Place {
    name: Name,
    look: wgpu::Buffer,
    group: wgpu::BindGroup,
}

/// How many frames a texture stays that nobody looks at. Another window may
/// draw many of them before the one with the texture draws again.
const PATIENCE: u32 = 240;

impl Pipeline for Easel {
    fn new(
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Wallpaper"),
                source: wgpu::ShaderSource::Wgsl(
                    include_str!("../shaders/wallpaper.wgsl").into(),
                ),
            });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Wallpaper"),
                entries: &[
                    entry(
                        0,
                        wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                    ),
                    entry(
                        1,
                        wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float {
                                filterable: true,
                            },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                    ),
                    entry(
                        2,
                        wgpu::BindingType::Sampler(
                            wgpu::SamplerBindingType::Filtering,
                        ),
                    ),
                ],
            });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Wallpaper"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Wallpaper"),
                bind_group_layouts: &[&layout],
                push_constant_ranges: &[],
            });
        let build = |fragment: &'static str, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Wallpaper"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        Self {
            pipeline: build("fs_main", None),
            ripple: build("fs_ripple", Some(wgpu::BlendState::ALPHA_BLENDING)),
            layout,
            sampler,
            linear: format.is_srgb()
                || iced_wgpu::graphics::color::GAMMA_CORRECTION,
            textures: HashMap::new(),
            places: Vec::new(),
            taken: 0,
        }
    }

    fn trim(&mut self) {
        self.places.truncate(self.taken.max(1));
        self.taken = 0;
        self.textures.retain(|_, texture| {
            texture.unseen += 1;
            texture.unseen <= PATIENCE
        });
    }
}

impl Texture {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        wallpaper: &Wallpaper,
    ) -> Self {
        let [width, height] =
            [wallpaper.wide(), wallpaper.high()].map(|size| size as u32);
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Wallpaper"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            wallpaper.points(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(2 * width),
                rows_per_image: Some(height),
            },
            size,
        );
        Self {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            unseen: 0,
        }
    }
}

impl Place {
    fn new(device: &wgpu::Device, easel: &Easel, name: Name) -> Self {
        let look = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Wallpaper"),
            size: size_of::<Look>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let entry =
            |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let view = &easel.textures[&name].view;
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Wallpaper"),
            layout: &easel.layout,
            entries: &[
                entry(0, look.as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(view)),
                entry(2, wgpu::BindingResource::Sampler(&easel.sampler)),
            ],
        });
        Self { name, look, group }
    }
}

impl Primitive for Painted {
    type Pipeline = Easel;

    fn prepare(
        &self,
        easel: &mut Easel,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        let name = (self.wallpaper.number(), self.wallpaper.high());
        let texture = easel
            .textures
            .entry(name)
            .or_insert_with(|| Texture::new(device, queue, &self.wallpaper));
        texture.unseen = 0;

        let at = easel.taken;
        easel.taken += 1;
        self.place.store(at, Ordering::Relaxed);
        if easel.places.get(at).is_none_or(|place| place.name != name) {
            let place = Place::new(device, easel, name);
            easel.places.truncate(at);
            easel.places.push(place);
        }

        // It covers the room, so some of it lies outside.
        let covers = (bounds.width / WIDE).max(bounds.height).max(1.0);
        let look = Look {
            seen: [
                bounds.width / (WIDE * covers),
                bounds.height / covers,
                if easel.linear { 1.0 } else { 0.0 },
                0.0,
            ],
            ..self.look
        };
        let buffer = &easel.places[at].look;
        queue.write_buffer(buffer, 0, bytemuck::bytes_of(&look));
    }

    fn draw(&self, easel: &Easel, pass: &mut wgpu::RenderPass<'_>) -> bool {
        let place = self.place.load(Ordering::Relaxed);
        if let Some(place) = easel.places.get(place) {
            pass.set_pipeline(if self.look.fold[0] > 0. {
                &easel.ripple
            } else {
                &easel.pipeline
            });
            pass.set_bind_group(0, &place.group, &[]);
            pass.draw(0..3, 0..1);
        }
        true
    }
}
