//! Opt-in GPU readback and timestamp probe for the production material pipeline.
//! Native card captures, not this diagnostic texture, establish visual fidelity.
use super::*;
use serde_json::json;

struct Probe {
    device: wgpu::Device,
    queue: wgpu::Queue,
    batch: PosterBatchState,
    atlas: wgpu::Texture,
    atlas_group: wgpu::BindGroup,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    colors: [[f32; 4]; 10],
}

impl Probe {
    async fn new() -> (Self, wgpu::AdapterInfo) {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .expect("Vulkan adapter with timestamp queries");
        let info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Artwork material validation"),
                required_features: wgpu::Features::TIMESTAMP_QUERY,
                ..Default::default()
            })
            .await
            .unwrap();
        let mut batch =
            PosterBatchState::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        let atlas_layout = Arc::new(device.create_bind_group_layout(
            &wgpu::BindGroupLayoutDescriptor {
                label: Some("Diagnostic atlas layout"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float {
                            filterable: true,
                        },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                }],
            },
        ));
        batch.ensure_pipeline_front(&device, atlas_layout.clone());
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Diagnostic atlas with hostile green neighbours"),
            size: wgpu::Extent3d {
                width: 2048,
                height: 2048,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_view = atlas.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let atlas_group =
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &atlas_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                }],
            });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_group =
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &batch.globals_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: batch.font_metrics_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: globals.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(
                            &batch.sampler,
                        ),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(
                            batch.font_atlas_view.as_ref().unwrap(),
                        ),
                    },
                ],
            });
        let probe = Self {
            device,
            queue,
            batch,
            atlas,
            atlas_group,
            globals,
            globals_group,
            colors: colors_in_use(),
        };
        probe.write_art(false);
        (probe, info)
    }

    /// The ground of the app, on which the artwork's reflection lies.
    fn ground(&self) -> [u8; 4] {
        let [r, g, b, a] = self.colors[4];
        Color::from_linear_rgba(r, g, b, a).into_rgba8()
    }

    fn write_art(&self, white: bool) {
        self.write_atlas(white, [0, 255, 0, 255]);
    }

    fn write_atlas(&self, white: bool, surround: [u8; 4]) {
        let mut pixels = surround.repeat(2048 * 2048);
        for y in 512..1024 {
            for x in 512..1536 {
                let p = &mut pixels[(y * 2048 + x) * 4..][..4];
                p.copy_from_slice(&if white {
                    [255; 4]
                } else {
                    [
                        40 + ((x - 512) * 120 / 1024) as u8,
                        12,
                        20 + ((y - 512) * 160 / 512) as u8,
                        255,
                    ]
                });
            }
        }
        self.queue.write_texture(
            self.atlas.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8192),
                rows_per_image: Some(2048),
            },
            self.atlas.size(),
        );
    }

    fn draw(
        &self,
        width: u32,
        height: u32,
        instances: &[PosterInstance],
        count: u32,
        read_pixels: bool,
    ) -> (Vec<u8>, Vec<f64>) {
        let globals = Globals {
            transform: [
                2.0 / width as f32,
                0.,
                0.,
                0.,
                0.,
                -2.0 / height as f32,
                0.,
                0.,
                0.,
                0.,
                1.,
                0.,
                -1.,
                1.,
                0.,
                1.,
            ],
            scale_factor: 1.,
            atlas_is_srgb: 1.,
            target_is_srgb: 1.,
            text_scale: 1.,
            colors: self.colors,
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        let buffer =
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(instances),
                    usage: wgpu::BufferUsages::VERTEX,
                });
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let queries = self.device.create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: wgpu::QueryType::Timestamp,
            count: count * 2,
        });
        let resolve = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: count as u64 * 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: count as u64 * 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pixel_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: width as u64 * height as u64 * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        assert_eq!(width % 64, 0, "readback row alignment");
        let mut encoder =
            self.device.create_command_encoder(&Default::default());
        for frame in 0..count {
            let mut pass =
                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Production reflected artwork cost"),
                    color_attachments: &[Some(
                        wgpu::RenderPassColorAttachment {
                            view: &view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        },
                    )],
                    timestamp_writes: Some(wgpu::RenderPassTimestampWrites {
                        query_set: &queries,
                        beginning_of_pass_write_index: Some(frame * 2),
                        end_of_pass_write_index: Some(frame * 2 + 1),
                    }),
                    ..Default::default()
                });
            pass.set_pipeline(
                self.batch.render_pipeline_artwork.as_ref().unwrap(),
            );
            pass.set_bind_group(0, &self.globals_group, &[]);
            pass.set_bind_group(1, &self.atlas_group, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..4, 0..instances.len() as u32);
        }
        encoder.resolve_query_set(&queries, 0..count * 2, &resolve, 0);
        encoder.copy_buffer_to_buffer(
            &resolve,
            0,
            &readback,
            0,
            count as u64 * 16,
        );
        if read_pixels {
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &pixel_buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: Some(height),
                    },
                },
                target.size(),
            );
        }
        self.queue.submit([encoder.finish()]);
        let data = self.map(&readback);
        let ticks: &[u64] = bytemuck::cast_slice(&data);
        let ms = ticks
            .chunks_exact(2)
            .map(|t| {
                (t[1] - t[0]) as f64 * self.queue.get_timestamp_period() as f64
                    / 1_000_000.
            })
            .collect();
        (
            if read_pixels {
                self.map(&pixel_buffer)
            } else {
                vec![]
            },
            ms,
        )
    }

    fn map(&self, buffer: &wgpu::Buffer) -> Vec<u8> {
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| sender.send(r).unwrap());
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .unwrap();
        receiver.recv().unwrap().unwrap();
        let result = buffer.slice(..).get_mapped_range().to_vec();
        buffer.unmap();
        result
    }
}

fn card(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    axis: f32,
    blur: f32,
) -> PosterInstance {
    let mut i = PosterInstance::zeroed();
    i.position_and_size = [x, y, w, h];
    i.radius_opacity_rotation_anim = [4., 1., 0., 1.];
    // Match the normal poster's half-texel inset, protecting adjacent artwork.
    i.atlas_uvs =
        [512.5 / 2048., 512.5 / 2048., 1535.5 / 2048., 1023.5 / 2048.];
    i.artwork = [axis, 0.5, blur, 0.];
    i
}

fn linear(v: u8) -> f64 {
    let c = v as f64 / 255.;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
fn luminance(p: &[u8]) -> f64 {
    linear(p[0]) * 0.2126 + linear(p[1]) * 0.7152 + linear(p[2]) * 0.0722
}

fn check_pixels(gpu: &Probe) -> (Vec<serde_json::Value>, f64, f64) {
    let mut checks = vec![];
    for axis in [1., 2.] {
        let (sharp, _) =
            gpu.draw(512, 512, &[card(0., 0., 512., 512., axis, 0.)], 1, true);
        let (blurred, _) = gpu.draw(
            512,
            512,
            &[card(0., 0., 512., 512., axis, 24. / 256.)],
            1,
            true,
        );
        // An intentional one-pixel glint also contains green. Vary
        // only the neighbouring atlas allocations, then compare every
        // output pixel to detect leakage even along that edge.
        gpu.write_atlas(false, [255, 0, 255, 255]);
        let (changed_neighbours, _) = gpu.draw(
            512,
            512,
            &[card(0., 0., 512., 512., axis, 24. / 256.)],
            1,
            true,
        );
        gpu.write_art(false);
        assert!(
            blurred == changed_neighbours,
            "sampling crossed a crop boundary on axis {axis}"
        );
        for y in 5..507 {
            for x in 5..507 {
                let n = (y * 512 + x) * 4;
                if (axis == 1. && y < 256) || (axis == 2. && x < 256) {
                    assert_eq!(
                        &sharp[n..n + 4],
                        &blurred[n..n + 4],
                        "blur must leave sharp art byte-identical"
                    );
                }
            }
        }
        // Asymmetric red/blue gradients must reverse on the selected axis.
        // The vertical reading surface stretches image depth. Both
        // axes mix the sampled *display* colour into the slate surface.
        for (x, y) in [(320usize, 320usize), (440, 440)] {
            let depth = (x as f64 + 0.5 - 256.) / 256.;
            let mirrored =
                (256.0 * (1.0 - depth * (324.57 / 313.76))).floor() as usize;
            let (sx, sy) = if axis == 1. {
                (x, mirrored)
            } else {
                (511 - x, y)
            };
            let veil = if depth <= 0.52 {
                0.64 + 0.06 * depth / 0.52
            } else {
                0.70 + 0.18 * (depth - 0.52) / 0.48
            };
            let src = (sy * 512 + sx) * 4;
            let dst = (y * 512 + x) * 4;
            for c in [0, 2] {
                let ink = f64::from(gpu.ground()[c]);
                let expected = ink
                    + (f64::from(sharp[src + c]) - ink) * 0.86 * (1. - veil);
                assert!(
                    (expected - f64::from(sharp[dst + c])).abs() <= 1.0,
                    "reflection must mirror the displayed crop on axis {axis} at ({x},{y}), expected {expected}, got {}",
                    sharp[dst + c]
                );
            }
        }
        checks.push(json!({"axis":axis,"sharp_pixels_unchanged":true,"crop_and_atlas_isolation":true,"mirror_verified":true}));
    }
    gpu.write_art(true);
    // Even a white title card must stay readable under collection names
    // and channel controls. Only the wide layout reveals a sharp right edge.
    for text_end in [0.54, 1.] {
        let mut banner = card(0., 0., 1024., 160., 3., 10. / 160.);
        banner.artwork[1] = 1.;
        banner.artwork[3] = text_end;
        let (pixels, _) = gpu.draw(1024, 160, &[banner], 1, true);
        gpu.write_atlas(true, [255, 0, 255, 255]);
        let (changed, _) = gpu.draw(1024, 160, &[banner], 1, true);
        assert!(pixels == changed, "a backdrop sampled neighbouring art");
        gpu.write_art(true);
        let stop = (text_end * 1024.) as usize;
        let brightest = (5..155)
            .flat_map(|y| (5..stop.min(1019)).map(move |x| (1024 * y + x) * 4))
            .map(|i| luminance(&pixels[i..i + 3]))
            .fold(0.0_f64, f64::max);
        let contrast =
            (luminance(&[179, 192, 194]) + 0.05) / (brightest + 0.05);
        assert!(contrast >= 4.5, "backdrop metadata contrast: {contrast}");
        if text_end < 1. {
            let i = (80 * 1024 + 990) * 4;
            assert!(luminance(&pixels[i..i + 3]) >= 0.98);
        }
        checks.push(json!({"axis":3, "text_end":text_end, "metadata_contrast":contrast}));
    }
    let (white, _) = gpu.draw(
        512,
        512,
        &[card(0., 0., 512., 512., 1., 24. / 256.)],
        1,
        true,
    );
    let max_luma = (258..507)
        .flat_map(|y| (5..507).map(move |x| (y * 512 + x) * 4))
        .map(|n| luminance(&white[n..n + 3]))
        .fold(0.0_f64, f64::max);
    let contrast = (luminance(&[179, 192, 194]) + 0.05) / (max_luma + 0.05);
    assert!(
        contrast >= 4.5,
        "bright artwork must preserve metadata contrast: {contrast}"
    );
    gpu.write_art(false);
    (checks, max_luma, contrast)
}

#[test]
#[ignore = "requires Vulkan with timestamp queries, software adapters allowed for pixels only"]
fn artwork_crop_and_contrast() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (mut gpu, adapter) = Probe::new().await;
        // On the ground that the app was drawn with, and on a chosen one.
        assert_eq!(gpu.ground(), [10, 17, 23, 255]);
        for ground in [[10, 17, 23], [26, 11, 21]] {
            let [r, g, b] = ground;
            gpu.colors[4] = Color::from_rgb8(r, g, b).into_linear();
            let (checks, max_luma, contrast) = check_pixels(&gpu);
            println!("Adapter {adapter:?}, ground {ground:?}, {checks:?}, brightest reading surface {max_luma}, metadata contrast {contrast}");
        }
    });
}

#[test]
#[ignore = "requires a physical Vulkan GPU with timestamp queries"]
fn gpu_artwork_crop_contrast_and_cost() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (gpu, adapter) = Probe::new().await;
        assert_ne!(
            adapter.device_type,
            wgpu::DeviceType::Cpu,
            "GPU cost must not be reported from software rasterization"
        );
        let (checks,max_luma,contrast) = check_pixels(&gpu);
        let mut costs = vec![];
        for (width, height, rows) in [(2560u32, 1440u32, 2u32), (3840, 2160, 3)] {
            for blur in [0., 24. / 360.] {
                let cards: Vec<_> = (0..rows).flat_map(|y| (0..4).map(move |x| card(x as f32 * width as f32 / 4., y as f32 * 720., width as f32 / 4., 720., 1., blur))).collect();
                let (_, samples) = gpu.draw(width, height, &cards, 80, false);
                let mut settled: Vec<_> = samples.into_iter().skip(10).collect();
                settled.sort_by(f64::total_cmp);
                costs.push(json!({"width":width,"height":height,"cards":cards.len(),"blur":blur>0.,"samples":settled.len(),"median_ms":settled[settled.len()/2],"p95_ms":settled[settled.len()*95/100]}));
            }
        }
        let report = json!({"adapter":format!("{adapter:?}"),"pixel_checks":checks,"bright_art_max_luminance":max_luma,"muted_text_min_contrast":contrast,"gpu_pass_cost":costs,"scope":"Production material shader and instance layout; hardware timestamps exclude CPU upload, text, posters, compositor and presentation. Single shared diagnostic atlas. Native card captures are separate visual evidence."});
        println!("{report}");
        if let Some(path) = std::env::var_os("FERREX_GPU_ARTWORK_REPORT") { std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap(); }
    });
}
