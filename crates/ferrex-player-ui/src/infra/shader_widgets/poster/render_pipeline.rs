use crate::{
    domains::ui::menu::MenuButton,
    infra::shader_widgets::poster::{
        Instant, PosterFace,
        animation::{self, PosterAnimationType, calculate_animation_state},
        batch_state::{self, PosterInstance},
        font_atlas::{pack_meta, pack_title},
    },
};

use iced::{Color, Point, Rectangle, wgpu};
use iced_wgpu::AtlasRegion;

use std::{collections::HashMap, sync::Arc};

use bytemuck::{Pod, Zeroable};

const ATLAS_SIZE: f32 = 2048.0;

/// Global uniform data (viewport transform)
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct Globals {
    pub(crate) transform: [f32; 16], // 4x4 matrix = 64 bytes
    pub(crate) scale_factor: f32,    // 4 bytes
    pub(crate) atlas_is_srgb: f32,   // 4 bytes
    pub(crate) target_is_srgb: f32,  // 4 bytes
    pub(crate) _padding: [f32; 5], // Padding to make total 96 bytes (20 bytes padding)
}

/// Instance data for each poster
/// Packed into vec4s to reduce vertex attribute count
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct Instance {
    // vec4: position.xy, size.xy
    pub(crate) position_and_size: [f32; 4],
    // vec4: radius, opacity, rotation_y, animation_progress
    pub(crate) radius_opacity_rotation_anim: [f32; 4],
    // vec4: theme_color.rgb, z_depth
    pub(crate) theme_color_zdepth: [f32; 4],
    // vec4: scale, shadow_intensity, border_glow, animation_type
    pub(crate) scale_shadow_glow_type: [f32; 4],
    // vec4: is_hovered, show_overlay, show_border, progress
    pub(crate) hover_overlay_border_progress: [f32; 4],
    // vec4: mouse_position.xy, selected row, desktop menu interaction
    pub(crate) mouse_pos_and_padding: [f32; 4],
    // vec4: progress_color.rgb, unused
    pub(crate) progress_color_and_padding: [f32; 4],
    // vec4: atlas_uv_min.xy, atlas_uv_max.xy
    pub(crate) atlas_uvs: [f32; 4],
    // i32: atlas texture layer index (flat)
    pub(crate) atlas_layer: i32,
    // padding to keep 16-byte alignment and conservative stride
    pub(crate) _pad_atlas_layer: [i32; 3],
}

/// Pipeline state (immutable after creation)
#[allow(dead_code)]
pub(crate) struct Pipeline {
    pub(crate) render_pipeline: wgpu::RenderPipeline,
    pub(crate) atlas_bind_group_layout: Arc<wgpu::BindGroupLayout>,
    pub(crate) globals_bind_group_layout: Arc<wgpu::BindGroupLayout>,
    pub(crate) sampler: Arc<wgpu::Sampler>,
}

/// Per-primitive render data
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub(crate) struct PrimitiveData {
    pub(crate) instance_buffer: wgpu::Buffer,
}

/// Batched render data for all primitives in a frame
#[allow(dead_code)]
pub(crate) struct BatchedData {
    pub(crate) instance_buffer: Option<wgpu::Buffer>,
    pub(crate) instances: Vec<Instance>, // Accumulate instances across prepare calls
}

/// Shared state for all posters
///
/// Batching Strategy:
/// - Multiple prepare_batched calls accumulate instances
/// - Single render call draws all instances at once
/// - Instances are cleared after render for next frame
#[derive(Default)]
#[allow(dead_code)]
pub(crate) struct State {
    // Globals buffer and bind group (shared by all)
    pub(crate) globals_buffer: Option<wgpu::Buffer>,
    pub(crate) globals_bind_group: Option<wgpu::BindGroup>,
    // Per-primitive data for current frame
    pub(crate) primitive_data: HashMap<usize, PrimitiveData>,
    // Batched data for current frame
    //batch: BatchedData,
    // Track which primitives we've seen this frame
    //prepared_primitives: HashSet<usize>,
}

impl Pipeline {
    #[cfg_attr(
        any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ),
        profiling::function
    )]
    #[allow(unused)]
    pub(crate) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Self {
        log::debug!("Creating rounded image shader provider");

        // Load shader (front provider): concatenate shared helpers + poster shader.
        let shader_src = format!(
            "{}\n{}",
            include_str!("../../shaders/common.wgsl"),
            include_str!("../../shaders/poster.wgsl")
        );

        let shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Rounded Image Shader"),
                source: wgpu::ShaderSource::Wgsl(shader_src.into()),
            });

        // Create globals bind group layout (includes sampler)
        log::debug!("Creating globals bind group layout");
        let globals_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Rounded Image Globals"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX
                            | wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: Some(
                                std::num::NonZeroU64::new(96).unwrap(),
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(
                            wgpu::SamplerBindingType::Filtering,
                        ),
                        count: None,
                    },
                ],
            });

        // Create atlas bind group layout to match iced's atlas exactly
        let atlas_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("iced_wgpu::image texture atlas layout"),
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
            });

        // Create provider layout
        let pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Rounded Image Pipeline Layout"),
                bind_group_layouts: &[
                    &globals_bind_group_layout,
                    &atlas_bind_group_layout,
                ],
                push_constant_ranges: &[],
            });

        // Create vertex buffer layout for instance data
        let vertex_buffer_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                // position_and_size: vec4
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // radius_opacity_rotation_anim: vec4
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // theme_color_zdepth: vec4
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // scale_shadow_glow_type: vec4
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // hover_overlay_border_progress: vec4
                wgpu::VertexAttribute {
                    offset: 64,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // mouse_pos_and_padding: vec4
                wgpu::VertexAttribute {
                    offset: 80,
                    shader_location: 5,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // progress_color_and_padding: vec4
                wgpu::VertexAttribute {
                    offset: 96,
                    shader_location: 6,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // atlas_uvs: vec4
                wgpu::VertexAttribute {
                    offset: 112,
                    shader_location: 7,
                    format: wgpu::VertexFormat::Float32x4,
                },
                // atlas_layer: i32
                wgpu::VertexAttribute {
                    offset: 128,
                    shader_location: 8,
                    format: wgpu::VertexFormat::Sint32,
                },
            ],
        };

        // Create render provider
        let render_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Rounded Image Pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[vertex_buffer_layout],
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
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    unclipped_depth: false,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: 1,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview: None,
                cache: None,
            });

        // Create sampler
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Rounded Image Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Pipeline {
            render_pipeline,
            atlas_bind_group_layout: Arc::new(atlas_bind_group_layout),
            globals_bind_group_layout: Arc::new(globals_bind_group_layout),
            sampler: Arc::new(sampler),
        }
    }
}

pub(super) fn poster_position_and_size(
    bounds: &Rectangle,
    animated_bounds: Option<&animation::AnimatedPosterBounds>,
) -> ([f32; 2], [f32; 2]) {
    if let Some(animated_bounds) = animated_bounds {
        let (offset_x, offset_y) = animated_bounds.poster_offset();
        let (poster_width, poster_height) = animated_bounds.poster_size();
        return (
            [bounds.x + offset_x, bounds.y + offset_y],
            [poster_width, poster_height],
        );
    }

    let border_padding = 3.0;
    let poster_x = bounds.x + border_padding;
    let poster_y = bounds.y + border_padding;
    let poster_width = bounds.width - (border_padding * 2.0);
    let poster_height = bounds.height - (border_padding * 2.0);
    ([poster_x, poster_y], [poster_width, poster_height])
}

/// Helper function to create an instance from image data
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub(crate) fn create_batch_instance(
    atlas_region: Option<AtlasRegion>,
    bounds: &Rectangle,
    radius: f32,
    animation: PosterAnimationType,
    load_time: Option<&Instant>,
    opacity: f32,
    theme_color: Color,
    animated_bounds: Option<&animation::AnimatedPosterBounds>,
    is_hovered: bool,
    hover_progress: f32,
    hover_scale_enabled: bool,
    mouse_position: Option<Point>,
    progress: Option<f32>,
    progress_color: Color,
    rotation_override: Option<f32>,
    _face: PosterFace,
    selected_menu_button: Option<MenuButton>,
    title: Option<&str>,
    meta: Option<&str>,
) -> batch_state::PosterInstance {
    let has_atlas_region = atlas_region.is_some();

    // Extract UV coordinates and layer from the atlas entry
    let (mut uv_min, mut uv_max, layer) = if let Some(region) = atlas_region {
        (region.uv_min, region.uv_max, region.layer)
    } else {
        // Use out-of-range UVs to signal placeholder/invalid to the shader.
        ([-1.0, -1.0], [-1.0, -1.0], 0)
    };

    // Apply a half-texel inset to avoid sampling neighboring atlas allocations when
    // using linear filtering.
    if uv_min[0] >= 0.0
        && uv_min[1] >= 0.0
        && uv_max[0] <= 1.0
        && uv_max[1] <= 1.0
    {
        let half_texel = 0.5 / ATLAS_SIZE;
        uv_min[0] += half_texel;
        uv_min[1] += half_texel;
        uv_max[0] -= half_texel;
        uv_max[1] -= half_texel;
    }

    // Calculate animation state
    let hover_scale = animated_bounds.map(|b| b.hover_scale).unwrap_or(1.05);

    let (
        actual_opacity,
        rotation_y,
        animation_progress,
        z_depth,
        scale,
        shadow_intensity,
        border_glow,
    ) = if let Some(rot) = rotation_override {
        (
            opacity,
            rot,
            (rot / std::f32::consts::PI).clamp(0.0, 1.0),
            0.0,
            1.0,
            0.4,
            0.0,
        )
    } else if matches!(animation, PosterAnimationType::None) && has_atlas_region
    {
        calculate_animation_state(
            PosterAnimationType::None,
            std::time::Duration::ZERO,
            opacity,
            hover_scale,
        )
    } else if let Some(load_time) = load_time {
        let elapsed = load_time.elapsed();
        let animation = match animation {
            PosterAnimationType::Flip {
                total_duration,
                emerge_end,
                flip_end,
                rise_end,
            } => {
                if elapsed > total_duration {
                    PosterAnimationType::None
                } else {
                    PosterAnimationType::Flip {
                        total_duration,
                        emerge_end,
                        flip_end,
                        rise_end,
                    }
                }
            }
            anim => anim,
        };

        calculate_animation_state(animation, elapsed, opacity, hover_scale)
    } else {
        (
            0.7_f32,
            std::f32::consts::PI,
            0.0f32,
            -10.0f32,
            1.0f32,
            0.0f32,
            0.0f32,
        )
    };

    // Calculate visible poster position and size inside the reserved layout bounds.
    let (poster_position, poster_size) =
        poster_position_and_size(bounds, animated_bounds);

    // Calculate overlay state
    let animation_complete = match animation {
        PosterAnimationType::None => true,
        PosterAnimationType::PlaceholderSunken => true,
        _ => animation_progress >= 0.999,
    };

    let show_overlay = if is_hovered && animation_complete {
        1.0
    } else {
        0.0
    };
    let show_border = 1.0; // Always show border

    // Apply hover scale with smooth transition
    // Hover scale should be independent of flip animation state
    let hover_scale = animated_bounds.map(|b| b.hover_scale).unwrap_or(1.05);
    let hover_progress = if hover_scale_enabled {
        hover_progress
    } else {
        0.0
    };
    let hover_contribution = 1.0 + (hover_scale - 1.0) * hover_progress;

    let effective_scale = if animation_complete {
        // After animation, just use hover contribution
        hover_contribution
    } else {
        // During animation, use the larger of animation scale or hover contribution
        // This ensures hover scale is maintained during flips triggered while hovered
        scale.max(hover_contribution)
    };

    let selected_menu_button = selected_menu_button
        .map(|button| button.shader_index() as f32)
        .unwrap_or(-1.0);

    // Calculate mouse position
    let mouse_pos_normalized = if let Some(mouse_pos) = mouse_position {
        let scaled_poster_width = poster_size[0] * effective_scale;
        let scaled_poster_height = poster_size[1] * effective_scale;
        let widget_to_poster_offset_x = poster_position[0]
            - bounds.x
            - (scaled_poster_width - poster_size[0]) / 2.0;
        let widget_to_poster_offset_y = poster_position[1]
            - bounds.y
            - (scaled_poster_height - poster_size[1]) / 2.0;
        let mouse_x_relative = mouse_pos.x - widget_to_poster_offset_x;
        let mouse_y_relative = mouse_pos.y - widget_to_poster_offset_y;
        let norm_x = mouse_x_relative / scaled_poster_width;
        let norm_y = mouse_y_relative / scaled_poster_height;

        if (-0.01..=1.01).contains(&norm_x) && (-0.01..=1.01).contains(&norm_y)
        {
            [norm_x.clamp(0.0, 1.0), norm_y.clamp(0.0, 1.0)]
        } else {
            [-1.0, -1.0]
        }
    } else {
        [-1.0, -1.0]
    };

    // Create instance data
    // Convert colors to linear once to avoid redundant conversions
    let [theme_r, theme_g, theme_b, _] = theme_color.into_linear();
    let [prog_r, prog_g, prog_b, _] = progress_color.into_linear();

    // Pack title and meta text for GPU
    let (title_chars, title_len) =
        title.map(pack_title).unwrap_or(([0xFFFFFFFF; 6], 0));
    let (meta_chars, meta_len) =
        meta.map(pack_meta).unwrap_or(([0xFFFFFFFF; 4], 0));
    let text_zone_height = animated_bounds
        .map(|bounds| bounds.text_zone_height())
        .unwrap_or(0.0);

    PosterInstance {
        position_and_size: [
            poster_position[0],
            poster_position[1],
            poster_size[0],
            poster_size[1],
        ],
        radius_opacity_rotation_anim: [
            radius,
            actual_opacity,
            rotation_y,
            animation_progress,
        ],
        theme_color_zdepth: [theme_r, theme_g, theme_b, z_depth],
        scale_shadow_glow_type: [
            effective_scale,
            shadow_intensity,
            border_glow,
            animation.as_u32() as f32,
        ],
        hover_overlay_border_progress: [
            if is_hovered { 1.0 } else { 0.0 },
            show_overlay,
            show_border,
            progress.unwrap_or(-1.0),
        ],
        mouse_pos_and_padding: [
            mouse_pos_normalized[0],
            mouse_pos_normalized[1],
            selected_menu_button,
            0.0,
        ],
        progress_color_and_padding: [prog_r, prog_g, prog_b, 0.0],
        atlas_uvs: [uv_min[0], uv_min[1], uv_max[0], uv_max[1]],
        atlas_layer: layer as i32,
        _pad_atlas_layer: [0, 0, 0],
        title_chars,
        meta_chars,
        text_params: [title_len as f32, meta_len as f32, text_zone_height, 0.0],
        artwork: [0.0; 4],
    }
}

/// Helper function to create an instance from image data
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn create_placeholder_instance(
    bounds: &Rectangle,
    radius: f32,
    theme_color: Color,
    animated_bounds: Option<&animation::AnimatedPosterBounds>,
    progress: Option<f32>,
    progress_color: Color,
    _face: PosterFace,
    selected_menu_button: Option<MenuButton>,
    title: Option<&str>,
    meta: Option<&str>,
) -> batch_state::PosterInstance {
    let selected_menu_button = selected_menu_button
        .map(|button| button.shader_index() as f32)
        .unwrap_or(-1.0);

    let (
        actual_opacity,
        rotation_y,
        animation_progress,
        z_depth,
        scale,
        shadow_intensity,
        border_glow,
    ) = (
        0.7_f32,
        std::f32::consts::PI,
        0.0f32,
        -10.0f32,
        1.0f32,
        0.0f32,
        0.0f32,
    );

    // Calculate visible poster position and size inside the reserved layout bounds.
    let (poster_position, poster_size) =
        poster_position_and_size(bounds, animated_bounds);

    let show_overlay = 0.0;
    let show_border = 1.0; // Always show border

    // Create instance data
    // Convert colors to linear once to avoid redundant conversions
    let [theme_r, theme_g, theme_b, _] = theme_color.into_linear();
    let [prog_r, prog_g, prog_b, _] = progress_color.into_linear();
    // Artwork residency must not decide whether a title can be identified.
    // The same reserved caption zone is available while an upload is deferred.
    let (title_chars, title_len) =
        title.map(pack_title).unwrap_or(([0xFFFFFFFF; 6], 0));
    let (meta_chars, meta_len) =
        meta.map(pack_meta).unwrap_or(([0xFFFFFFFF; 4], 0));
    let text_zone_height = animated_bounds
        .map(|bounds| bounds.text_zone_height())
        .unwrap_or(0.0);

    PosterInstance {
        position_and_size: [
            poster_position[0],
            poster_position[1],
            poster_size[0],
            poster_size[1],
        ],
        radius_opacity_rotation_anim: [
            radius,
            actual_opacity,
            rotation_y,
            animation_progress,
        ],
        theme_color_zdepth: [theme_r, theme_g, theme_b, z_depth],
        scale_shadow_glow_type: [scale, shadow_intensity, border_glow, 0.0],
        hover_overlay_border_progress: [
            0.0,
            show_overlay,
            show_border,
            progress.unwrap_or(-1.0),
        ],
        mouse_pos_and_padding: [0.0, 0.0, selected_menu_button, 0.0],
        progress_color_and_padding: [prog_r, prog_g, prog_b, 0.0],
        atlas_uvs: [-1.0, -1.0, -1.0, -1.0],
        atlas_layer: 0,
        _pad_atlas_layer: [0, 0, 0],
        title_chars,
        meta_chars,
        text_params: [title_len as f32, meta_len as f32, text_zone_height, 0.0],
        artwork: [0.0; 4],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atlas_region() -> AtlasRegion {
        AtlasRegion {
            uv_min: [0.1, 0.2],
            uv_max: [0.3, 0.4],
            layer: 2,
        }
    }

    fn bounds() -> Rectangle {
        Rectangle {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 150.0,
        }
    }

    #[test]
    fn no_animation_with_atlas_region_renders_front_texture_without_load_time()
    {
        let instance = create_batch_instance(
            Some(atlas_region()),
            &bounds(),
            8.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            None,
            false,
            0.0,
            true,
            None,
            None,
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            None,
            None,
        );

        assert_eq!(instance.radius_opacity_rotation_anim[1], 1.0);
        assert_eq!(instance.radius_opacity_rotation_anim[2], 0.0);
        assert_eq!(instance.radius_opacity_rotation_anim[3], 1.0);
        assert_eq!(instance.theme_color_zdepth[3], 0.0);
        assert_eq!(instance.atlas_layer, 2);
        assert!(instance.atlas_uvs.iter().all(|uv| *uv >= 0.0));
    }

    #[test]
    fn no_animation_without_atlas_region_still_uses_placeholder_state() {
        let instance = create_batch_instance(
            None,
            &bounds(),
            8.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            None,
            false,
            0.0,
            true,
            None,
            None,
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            None,
            None,
        );

        assert_eq!(instance.radius_opacity_rotation_anim[1], 0.7);
        assert_eq!(
            instance.radius_opacity_rotation_anim[2],
            std::f32::consts::PI
        );
        assert_eq!(instance.radius_opacity_rotation_anim[3], 0.0);
        assert_eq!(instance.theme_color_zdepth[3], -10.0);
        assert!(instance.atlas_uvs.iter().all(|uv| *uv < 0.0));
    }

    #[test]
    fn hover_scale_can_be_disabled_while_hover_overlay_stays_active() {
        let config = animation::AnimationConfig {
            hover_scale: 1.2,
            ..animation::AnimationConfig::default()
        };
        let animated_bounds = animation::AnimatedPosterBounds::new_with_config(
            100.0, 150.0, &config,
        );
        let (layout_width, layout_height) = animated_bounds.layout_bounds();
        let layout = Rectangle {
            x: 0.0,
            y: 0.0,
            width: layout_width,
            height: layout_height,
        };
        let (offset_x, offset_y) = animated_bounds.poster_offset();

        let instance = create_batch_instance(
            Some(atlas_region()),
            &layout,
            8.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            true,
            1.0,
            false,
            Some(Point::new(offset_x + 50.0, offset_y + 75.0)),
            None,
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            None,
            None,
        );

        assert!((instance.scale_shadow_glow_type[0] - 1.0).abs() < 0.0001);
        assert_eq!(instance.hover_overlay_border_progress[0], 1.0);
        assert_eq!(instance.hover_overlay_border_progress[1], 1.0);
        assert_eq!(instance.mouse_pos_and_padding[0], 0.5);
        assert_eq!(instance.mouse_pos_and_padding[1], 0.5);
    }

    #[test]
    fn hover_scale_enabled_uses_hover_progress() {
        let config = animation::AnimationConfig {
            hover_scale: 1.2,
            ..animation::AnimationConfig::default()
        };
        let animated_bounds = animation::AnimatedPosterBounds::new_with_config(
            100.0, 150.0, &config,
        );

        let instance = create_batch_instance(
            Some(atlas_region()),
            &bounds(),
            8.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            true,
            1.0,
            true,
            None,
            None,
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            None,
            None,
        );

        assert!(
            (instance.scale_shadow_glow_type[0] - config.hover_scale).abs()
                < 0.0001
        );
        assert_eq!(instance.hover_overlay_border_progress[0], 1.0);
        assert_eq!(instance.hover_overlay_border_progress[1], 1.0);
    }

    #[test]
    fn text_reserved_bounds_keep_visible_poster_above_shader_text_zone() {
        let animated_bounds =
            animation::AnimatedPosterBounds::new(100.0, 150.0)
                .without_effect_padding()
                .with_text_zone_height(50.0);
        let (layout_width, layout_height) = animated_bounds.layout_bounds();
        let layout = Rectangle {
            x: 10.0,
            y: 20.0,
            width: layout_width,
            height: layout_height,
        };

        let instance = create_batch_instance(
            Some(atlas_region()),
            &layout,
            8.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            false,
            0.0,
            true,
            None,
            None,
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            Some("Title"),
            Some("2024"),
        );

        assert_eq!(instance.position_and_size[0], layout.x);
        assert_eq!(instance.position_and_size[1], layout.y);
        assert_eq!(instance.position_and_size[2], 100.0);
        assert_eq!(instance.position_and_size[3], 150.0);
        assert_eq!(instance.text_params[2], 50.0);
    }

    #[test]
    fn effect_and_text_reserved_bounds_offset_poster_but_not_text_height() {
        let animated_bounds =
            animation::AnimatedPosterBounds::new(100.0, 150.0)
                .with_text_zone_height(50.0);
        let (layout_width, layout_height) = animated_bounds.layout_bounds();
        let layout = Rectangle {
            x: 10.0,
            y: 20.0,
            width: layout_width,
            height: layout_height,
        };
        let (offset_x, offset_y) = animated_bounds.poster_offset();

        let instance = create_batch_instance(
            Some(atlas_region()),
            &layout,
            8.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            false,
            0.0,
            true,
            None,
            None,
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            Some("Title"),
            None,
        );

        assert_eq!(instance.position_and_size[0], layout.x + offset_x);
        assert_eq!(instance.position_and_size[1], layout.y + offset_y);
        assert_eq!(instance.position_and_size[2], 100.0);
        assert_eq!(instance.position_and_size[3], 150.0);
        assert_eq!(instance.text_params[2], 50.0);
    }

    #[test]
    fn placeholders_preserve_captions_inside_reserved_layout() {
        let animated_bounds =
            animation::AnimatedPosterBounds::new(100.0, 150.0)
                .with_text_zone_height(50.0);
        let (layout_width, layout_height) = animated_bounds.layout_bounds();
        let layout = Rectangle {
            x: 10.0,
            y: 20.0,
            width: layout_width,
            height: layout_height,
        };
        let (offset_x, offset_y) = animated_bounds.poster_offset();

        let instance = create_placeholder_instance(
            &layout,
            8.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            None,
            Color::WHITE,
            PosterFace::Front,
            None,
            Some("The Relay"),
            Some("S02E03"),
        );

        assert_eq!(instance.position_and_size[0], layout.x + offset_x);
        assert_eq!(instance.position_and_size[1], layout.y + offset_y);
        assert_eq!(instance.position_and_size[2], 100.0);
        assert_eq!(instance.position_and_size[3], 150.0);
        assert_eq!(instance.text_params, [9.0, 6.0, 50.0, 0.0]);
        assert_eq!(instance.title_chars, pack_title("The Relay").0);
        assert_eq!(instance.meta_chars, pack_meta("S02E03").0);
        assert!(instance.atlas_uvs.iter().all(|uv| *uv < 0.0));
    }

    #[derive(Debug, Clone, Copy)]
    struct TestRect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    }

    impl TestRect {
        fn right(self) -> f32 {
            self.x + self.width
        }

        fn bottom(self) -> f32 {
            self.y + self.height
        }

        fn contains(self, other: Self, tolerance: f32) -> bool {
            other.x >= self.x - tolerance
                && other.y >= self.y - tolerance
                && other.right() <= self.right() + tolerance
                && other.bottom() <= self.bottom() + tolerance
        }

        fn from_layout(layout: &Rectangle) -> Self {
            Self {
                x: layout.x,
                y: layout.y,
                width: layout.width,
                height: layout.height,
            }
        }
    }

    fn scaled_poster_rect(instance: &PosterInstance) -> TestRect {
        let [x, y, width, height] = instance.position_and_size;
        let scale = instance.scale_shadow_glow_type[0];
        let scaled_width = width * scale;
        let scaled_height = height * scale;
        TestRect {
            x: x - (scaled_width - width) / 2.0,
            y: y - (scaled_height - height) / 2.0,
            width: scaled_width,
            height: scaled_height,
        }
    }

    fn scaled_text_rect(instance: &PosterInstance) -> Option<TestRect> {
        let text_zone_height = instance.text_params[2];
        if text_zone_height <= 0.0 {
            return None;
        }

        let poster_rect = scaled_poster_rect(instance);
        Some(TestRect {
            x: poster_rect.x,
            y: poster_rect.bottom(),
            width: poster_rect.width,
            height: text_zone_height,
        })
    }

    fn assert_rect_inside(label: &str, outer: TestRect, inner: TestRect) {
        assert!(
            outer.contains(inner, 0.01),
            "{label} escaped clip: outer={outer:?} inner={inner:?}"
        );
    }

    #[test]
    fn clipping_regression_keeps_scaled_faces_inside_rail_clips() {
        let config = animation::AnimationConfig {
            hover_scale: 1.16,
            ..animation::AnimationConfig::default()
        };
        let animated_bounds = animation::AnimatedPosterBounds::new_with_config(
            160.0, 240.0, &config,
        )
        .with_text_zone_height(54.0);
        let (layout_width, layout_height) = animated_bounds.layout_bounds();
        let rail_gap = 18.0;
        let first_layout = Rectangle {
            x: 24.0,
            y: 12.0,
            width: layout_width,
            height: layout_height,
        };
        let second_layout = Rectangle {
            x: 24.0,
            y: first_layout.y + layout_height + rail_gap,
            width: layout_width,
            height: layout_height,
        };
        let first_clip = TestRect::from_layout(&Rectangle {
            x: 0.0,
            y: 0.0,
            width: 900.0,
            height: layout_height + 24.0,
        });
        let second_clip = TestRect::from_layout(&Rectangle {
            x: 0.0,
            y: layout_height + rail_gap,
            width: 900.0,
            height: layout_height + 24.0,
        });

        let hovered_front = create_batch_instance(
            Some(atlas_region()),
            &first_layout,
            12.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            true,
            1.0,
            true,
            None,
            Some(0.4),
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            Some("Hover Scale Lattice"),
            Some("2024"),
        );
        let back_menu = create_batch_instance(
            Some(atlas_region()),
            &second_layout,
            12.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            false,
            0.0,
            true,
            None,
            None,
            Color::WHITE,
            Some(std::f32::consts::PI),
            PosterFace::Back,
            Some(MenuButton::Details),
            Some("Back Face Grove"),
            Some("TV-14"),
        );

        assert!(hovered_front.scale_shadow_glow_type[0] > 1.0);
        assert_eq!(hovered_front.radius_opacity_rotation_anim[2], 0.0);
        assert_eq!(
            back_menu.radius_opacity_rotation_anim[2],
            std::f32::consts::PI
        );
        assert_eq!(
            back_menu.mouse_pos_and_padding[2],
            MenuButton::Details.shader_index() as f32
        );

        assert_rect_inside(
            "hovered poster",
            first_clip,
            scaled_poster_rect(&hovered_front),
        );
        assert_rect_inside(
            "hovered shader text",
            first_clip,
            scaled_text_rect(&hovered_front).expect("text zone"),
        );
        assert_rect_inside(
            "back-face poster",
            second_clip,
            scaled_poster_rect(&back_menu),
        );
        assert_rect_inside(
            "back-face shader text",
            second_clip,
            scaled_text_rect(&back_menu).expect("text zone"),
        );
    }

    #[test]
    fn clipping_regression_handles_nested_scroll_art_edges() {
        let animated_bounds =
            animation::AnimatedPosterBounds::new(132.0, 198.0)
                .with_text_zone_height(44.0);
        let (layout_width, layout_height) = animated_bounds.layout_bounds();
        let vertical_viewport_clip = TestRect {
            x: 0.0,
            y: 96.0,
            width: 1280.0,
            height: 560.0,
        };
        let horizontal_rail_clip = TestRect {
            x: 36.0,
            y: 360.0,
            width: 760.0,
            height: layout_height,
        };
        let nested_clip = TestRect {
            x: horizontal_rail_clip.x.max(vertical_viewport_clip.x),
            y: horizontal_rail_clip.y.max(vertical_viewport_clip.y),
            width: horizontal_rail_clip
                .right()
                .min(vertical_viewport_clip.right())
                - horizontal_rail_clip.x.max(vertical_viewport_clip.x),
            height: horizontal_rail_clip
                .bottom()
                .min(vertical_viewport_clip.bottom())
                - horizontal_rail_clip.y.max(vertical_viewport_clip.y),
        };
        let layout = Rectangle {
            x: horizontal_rail_clip.x + 16.0,
            y: horizontal_rail_clip.y,
            width: layout_width,
            height: layout_height,
        };

        let missing_art = create_placeholder_instance(
            &layout,
            10.0,
            Color::from_rgb(0.25, 0.2, 0.18),
            Some(&animated_bounds),
            None,
            Color::WHITE,
            PosterFace::Back,
            Some(MenuButton::Watched),
            None,
            None,
        );
        assert!(missing_art.atlas_uvs.iter().all(|uv| *uv < 0.0));
        assert_eq!(
            missing_art.mouse_pos_and_padding[2],
            MenuButton::Watched.shader_index() as f32
        );
        assert_rect_inside(
            "missing-art placeholder",
            nested_clip,
            scaled_poster_rect(&missing_art),
        );

        let low_quality_region = AtlasRegion {
            uv_min: [0.0001, 0.0001],
            uv_max: [0.012, 0.018],
            layer: 0,
        };
        let low_quality = create_batch_instance(
            Some(low_quality_region),
            &layout,
            10.0,
            PosterAnimationType::None,
            None,
            1.0,
            Color::from_rgb(0.2, 0.3, 0.4),
            Some(&animated_bounds),
            false,
            0.0,
            true,
            None,
            None,
            Color::WHITE,
            None,
            PosterFace::Front,
            None,
            Some("Low Bitrate Key Art"),
            Some("2024"),
        );

        assert!(low_quality.atlas_uvs[0] > 0.0);
        assert!(low_quality.atlas_uvs[1] > 0.0);
        assert!(low_quality.atlas_uvs[2] > low_quality.atlas_uvs[0]);
        assert!(low_quality.atlas_uvs[3] > low_quality.atlas_uvs[1]);
        assert_rect_inside(
            "low-quality poster",
            nested_clip,
            scaled_poster_rect(&low_quality),
        );
        assert_rect_inside(
            "low-quality shader text",
            nested_clip,
            scaled_text_rect(&low_quality).expect("text zone"),
        );
    }
}
