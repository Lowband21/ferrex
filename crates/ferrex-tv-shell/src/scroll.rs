//! Retain one vertical TV document in native pixels. Its scrollable still
//! owns clipping, input, focus and measurement. Only the painted content is
//! reused for a translation. Backgrounds, the header and overlays stay live.
use iced_program::core::{
    Clipboard, Color, Event, Layout, Length, Rectangle, Renderer as _, Shell,
    Size, Theme, Vector, Widget, layout, mouse, overlay, renderer,
    widget::{Operation, Tree},
};
use iced_wgpu::{
    Renderer,
    graphics::Viewport,
    primitive::{Pipeline, Primitive, Renderer as _},
};
use std::cell::RefCell;

type Element<'a, M> = iced_program::core::Element<'a, M, Theme, Renderer>;

const SIZE: Size<u32> = Size::new(1920, 1920);
const LABEL: Option<&str> = Some("Ferrex vertical scroll cache");

struct Retained {
    renderer: Renderer,
    image: wgpu::TextureView,
    viewport: Viewport,
    format: wgpu::TextureFormat,
    region: Option<Rectangle>,

    used: bool,
    paints: usize,
    hits: usize,
}

thread_local! {
    static CACHE: RefCell<Option<Retained>> = const { RefCell::new(None) };
}

pub(crate) fn install(
    renderer: Renderer,
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) {
    let image = device
        .create_texture(&wgpu::TextureDescriptor {
            label: LABEL,
            size: wgpu::Extent3d {
                width: SIZE.width,
                height: SIZE.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default());
    CACHE.set(Some(Retained {
        renderer,
        format,
        image,
        region: None,

        used: false,
        paints: 0,
        hits: 0,
        viewport: Viewport::with_physical_size(SIZE, 1.0),
    }));
}

pub(crate) fn remove() {
    if let Some(old) = CACHE.take() {
        log::debug!(
            "TV scroll cache: {} paints and {} translations",
            old.paints,
            old.hits
        );
    }
}

/// Discard the retained pixels when focus, media, artwork or style changes.
pub fn invalidate() {
    CACHE.with_borrow_mut(|slot| {
        if let Some(backing) = slot.as_mut() {
            backing.region = None;
        }
    });
}

pub(crate) fn begin_frame() {
    CACHE.with_borrow_mut(|slot| {
        if let Some(backing) = slot.as_mut() {
            backing.used = false;
        }
    });
}

/// Additional rows to lay out below the visible page.
pub fn overscan() -> f32 {
    CACHE.with_borrow(|slot| {
        if slot.is_some() {
            SIZE.height as f32 - super::SIZE.height
        } else {
            0.
        }
    })
}

pub fn layer<'a, M: 'a>(content: Element<'a, M>) -> Element<'a, M> {
    Element::new(Body { content })
}

struct Body<'a, M> {
    content: Element<'a, M>,
}

impl<M> Widget<M, Theme, Renderer> for Body<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        )
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        op: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            renderer,
            op,
        );
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        )
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let draw = |destination: &mut Renderer, area: &Rectangle| {
            self.content.as_widget().draw(
                &tree.children[0],
                destination,
                theme,
                style,
                layout,
                cursor,
                area,
            );
        };
        CACHE.with_borrow_mut(|slot| {
            let Some(backing) = slot.as_mut() else {
                return draw(renderer, viewport);
            };
            if backing.used
                || viewport.x < 0.
                || viewport.x + viewport.width > SIZE.width as f32
                || viewport.height > SIZE.height as f32
            {
                return draw(renderer, viewport);
            }
            backing.used = true;
            let fits = cursor.position().is_none()
                && backing.region.is_some_and(|r| {
                    viewport.y >= r.y
                        && viewport.y + viewport.height <= r.y + r.height
                        && viewport.x >= r.x
                        && viewport.x + viewport.width <= r.x + r.width
                });
            if !fits {
                let height = SIZE.height as f32;
                let region = Rectangle {
                    x: 0.0,
                    y: (viewport.y - (height - viewport.height) * 0.25)
                        .floor()
                        .max(0.0),
                    width: SIZE.width as f32,
                    height,
                };
                backing.renderer.reset(Rectangle { y: 0., ..region });
                backing
                    .renderer
                    .with_translation(Vector::new(0., -region.y), |r| {
                        draw(r, &region)
                    });
                backing.renderer.present(
                    Some(Color::TRANSPARENT),
                    backing.format,
                    &backing.image,
                    &backing.viewport,
                );
                backing.region = Some(region);
                backing.paints += 1;
            } else {
                backing.hits += 1;
            }
            let region = backing.region.expect("painted or reused region");
            if cursor.position().is_some() {
                backing.region = None;
            }
            // Iced applies the scroll transform to these bounds. The texture
            // origin advances independently, in whole physical pixels.
            renderer.draw_primitive(
                *viewport,
                Slice {
                    image: backing.image.clone(),
                    uv: [
                        (viewport.x - region.x) / region.width,
                        (viewport.y - region.y).round() / region.height,
                        viewport.width / region.width,
                        viewport.height / region.height,
                    ],
                },
            );
        });
    }
}

#[derive(Debug)]
struct Slice {
    image: wgpu::TextureView,
    uv: [f32; 4],
}

struct Brush {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    placement: wgpu::Buffer,
    binding: Option<wgpu::BindGroup>,
}

impl Pipeline for Brush {
    fn new(
        device: &wgpu::Device,
        _: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let module =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: LABEL,
                source: wgpu::ShaderSource::Wgsl(
                    r#"
                struct Vertex {
                    @builtin(position) clip: vec4f,
                    @location(0) uv: vec2f,
                }
                @group(0) @binding(0) var<uniform> placement: vec4f;
                @group(0) @binding(1) var img: texture_2d<f32>;
                @group(0) @binding(2) var filter_img: sampler;
                @vertex fn vertex(@builtin(vertex_index) i: u32) -> Vertex {
                    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
                    return Vertex(vec4f(p * vec2f(2, -2) + vec2f(-1, 1), 0, 1),
                                  placement.xy + p * placement.zw);
                }
                @fragment fn fragment(v: Vertex) -> @location(0) vec4f {
                    return textureSample(img, filter_img, v.uv);
                }
            "#
                    .into(),
                ),
            });
        let pipeline =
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
                        blend: Some(
                            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                        ),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            });
        let placement = device.create_buffer(&wgpu::BufferDescriptor {
            label: LABEL,
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            placement,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor::default()),
            binding: None,
        }
    }
    fn trim(&mut self) {
        self.binding = None;
    }
}

impl Primitive for Slice {
    type Pipeline = Brush;
    fn prepare(
        &self,
        brush: &mut Brush,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _: &Rectangle,
        _: &Viewport,
    ) {
        queue.write_buffer(
            &brush.placement,
            0,
            self.uv.map(f32::to_ne_bytes).as_flattened(),
        );
        brush.binding =
            Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: LABEL,
                layout: &brush.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: brush.placement.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(
                            &self.image,
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(
                            &brush.sampler,
                        ),
                    },
                ],
            }));
    }
    fn draw(&self, brush: &Brush, pass: &mut wgpu::RenderPass<'_>) -> bool {
        pass.set_pipeline(&brush.pipeline);
        pass.set_bind_group(
            0,
            brush.binding.as_ref().expect("prepared layer"),
            &[],
        );
        pass.draw(0..3, 0..1);
        true
    }
}
