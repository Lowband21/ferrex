// One authorized atlas image, one draw, no derivative texture or readback.
// Sharp artwork and the reflection use the SAME cover crop. Only the reflected
// region runs the blur; text, focus and interactive posters are separate draws.
struct Globals {
    transform: mat4x4<f32>,
    scale_factor: f32,
    atlas_is_srgb: f32,
    target_is_srgb: f32,
    text_scale: f32,
    padding: vec4<f32>,
}
struct ArtworkInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) position_and_size: vec4<f32>,
    @location(1) radius_opacity_rotation_anim: vec4<f32>,
    @location(2) theme_color_zdepth: vec4<f32>,
    @location(7) atlas_uvs: vec4<f32>,
    @location(8) atlas_layer: i32,
    @location(13) artwork: vec4<f32>, // axis, split fraction, relative blur radius
}
struct ArtworkOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) size: vec2<f32>,
    @location(2) @interpolate(flat) crop: vec4<f32>,
    @location(3) @interpolate(flat) layer: i32,
    @location(4) @interpolate(flat) artwork: vec4<f32>,
    @location(5) @interpolate(flat) fallback: vec3<f32>,
    @location(6) @interpolate(flat) radius: f32,
}
@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(1) @binding(0) var atlas_texture: texture_2d_array<f32>;

@vertex
fn vs_artwork(input: ArtworkInput) -> ArtworkOutput {
    var out: ArtworkOutput;
    let local = vec2<f32>(f32(input.vertex_index & 1u), f32((input.vertex_index >> 1u) & 1u));
    let size = input.position_and_size.zw;
    out.position = globals.transform * vec4<f32>((input.position_and_size.xy + local * size) * globals.scale_factor, 0.0, 1.0);
    out.local = local;
    out.size = size;
    out.layer = input.atlas_layer;
    out.artwork = input.artwork;
    out.fallback = input.theme_color_zdepth.xyz;
    out.radius = input.radius_opacity_rotation_anim.x;
    let horizontal = input.artwork.x > 1.5;
    let art_size = size * select(vec2<f32>(1.0, input.artwork.y), vec2<f32>(input.artwork.y, 1.0), horizontal);
    // Atlas UVs already include the normal half-texel allocation inset.
    let source_size = input.atlas_uvs.zw - input.atlas_uvs.xy;
    let ratio = (art_size.x / max(art_size.y, 1.0)) / max(source_size.x / max(source_size.y, 0.000001), 0.000001);
    let cover = select(vec2<f32>(ratio, 1.0), vec2<f32>(1.0, 1.0 / ratio), ratio > 1.0);
    let middle = (input.atlas_uvs.xy + input.atlas_uvs.zw) * 0.5;
    let half_crop = source_size * cover * 0.5;
    out.crop = vec4<f32>(middle - half_crop, middle + half_crop);
    // Preserve the normal invalid-UV placeholder signal.
    if input.atlas_uvs.x < 0.0 { out.crop = input.atlas_uvs; }
    return out;
}

fn artwork_sample(uv: vec2<f32>, input: ArtworkOutput) -> vec3<f32> {
    // Clamp EVERY tap to the displayed crop, never adjacent atlas allocations.
    let sampled = textureSampleLevel(atlas_texture, atlas_sampler, clamp(uv, input.crop.xy, input.crop.zw), input.layer, 0.0);
    let linear = select(srgb_to_linear(sampled.rgb), sampled.rgb, globals.atlas_is_srgb > 0.5);
    return mix(input.fallback, linear, sampled.a);
}

@fragment
fn fs_artwork(input: ArtworkOutput) -> @location(0) vec4<f32> {
    let horizontal = input.artwork.x > 1.5;
    let art_size = input.size * select(vec2<f32>(1.0, input.artwork.y), vec2<f32>(input.artwork.y, 1.0), horizontal);
    let pos = input.local * input.size;
    let reflected = select(pos.y > art_size.y, pos.x > art_size.x, horizontal);
    var local = pos / max(art_size, vec2<f32>(1.0));
    if reflected {
        if horizontal { local.x = 2.0 - local.x; }
        else { local.y = 2.0 - local.y; }
    }
    let uv_size = input.crop.zw - input.crop.xy;
    let uv = input.crop.xy + clamp(local, vec2<f32>(0.0), vec2<f32>(1.0)) * uv_size;
    var rgb = input.fallback;
    if input.crop.x >= 0.0 {
        if reflected {
            // Equal-weight Gaussian disk samples, generated with a golden-angle
            // sequence. Unlike a sparse rectangular kernel these do not imprint
            // repeated horizontal/vertical edges on high-frequency artwork.
            let offsets = array<vec2<f32>, 64>(
                vec2<f32>(0.1246149, 0.0000000),
                vec2<f32>(-0.1597780, 0.1463697),
                vec2<f32>(0.0245539, -0.2797786),
                vec2<f32>(0.2030060, 0.2647854),
                vec2<f32>(-0.3740635, -0.0661666),
                vec2<f32>(0.3558139, -0.2263397),
                vec2<f32>(-0.1195129, 0.4445822),
                vec2<f32>(-0.2288958, -0.4407250),
                vec2<f32>(0.4987605, 0.1821465),
                vec2<f32>(-0.5211551, 0.2151253),
                vec2<f32>(0.2523509, -0.5392592),
                vec2<f32>(0.1873248, 0.5972211),
                vec2<f32>(-0.5671947, -0.3287009),
                vec2<f32>(0.6684916, -0.1469660),
                vec2<f32>(-0.4099067, 0.5830500),
                vec2<f32>(-0.0951549, -0.7343041),
                vec2<f32>(0.5870251, 0.4947454),
                vec2<f32>(-0.7938961, 0.0328301),
                vec2<f32>(0.5820289, -0.5791965),
                vec2<f32>(-0.0391414, 0.8464696),
                vec2<f32>(-0.5596003, -0.6705882),
                vec2<f32>(0.8912276, 0.1199134),
                vec2<f32>(-0.7592674, 0.5282785),
                vec2<f32>(0.2086333, -0.9273958),
                vec2<f32>(0.4853051, 0.8469221),
                vec2<f32>(-0.9542380, -0.3044280),
                vec2<f32>(0.9324216, -0.4308024),
                vec2<f32>(-0.4063978, 0.9710667),
                vec2<f32>(-0.3649496, -1.0146528),
                vec2<f32>(0.9772502, 0.5136153),
                vec2<f32>(-1.0925258, 0.2879863),
                vec2<f32>(0.6251286, -0.9722186),
                vec2<f32>(0.2002125, 1.1649793),
                vec2<f32>(-0.9554658, -0.7399665),
                vec2<f32>(1.2309877, -0.1019848),
                vec2<f32>(-0.8571476, 0.9265514),
                vec2<f32>(0.0062909, -1.2895673),
                vec2<f32>(0.8850983, 0.9756917),
                vec2<f32>(-1.3397837, -0.1241709),
                vec2<f32>(1.0946339, -0.8307881),
                vec2<f32>(-0.2511893, 1.3807588),
                vec2<f32>(-0.7633527, -1.2130438),
                vec2<f32>(1.4116774, 0.3868823),
                vec2<f32>(-1.3300502, 0.6825598),
                vec2<f32>(0.5308200, -1.4317958),
                vec2<f32>(0.5881902, 1.4448747),
                vec2<f32>(-1.4404499, -0.6826561),
                vec2<f32>(1.5568814, -0.4800032),
                vec2<f32>(-0.8422012, 1.4370671),
                vec2<f32>(-0.3576798, -1.6656523),
                vec2<f32>(1.4211834, 1.0095421),
                vec2<f32>(-1.7711124, 0.2207303),
                vec2<f32>(1.1852449, -1.3924744),
                vec2<f32>(0.0683310, 1.8737537),
                vec2<f32>(-1.3508175, -1.3707327),
                vec2<f32>(1.9750781, 0.1009871),
                vec2<f32>(-1.5690608, 1.2964362),
                vec2<f32>(0.2900016, -2.0785886),
                vec2<f32>(1.2302876, 1.7867583),
                vec2<f32>(-2.1924310, -0.5044732),
                vec2<f32>(2.0392432, -1.1553536),
                vec2<f32>(-0.7587093, 2.3387322),
                vec2<f32>(-1.0829722, -2.3743196),
                vec2<f32>(2.6142660, 1.1091051)
            );
            let radius = input.artwork.z * min(art_size.x, art_size.y);
            let step = uv_size * radius / max(art_size, vec2<f32>(1.0));
            var blurred = vec3<f32>(0.0);
            if radius > 0.0 {
                for (var tap = 0u; tap < 64u; tap += 1u) {
                    blurred += artwork_sample(uv + offsets[tap] * step, input);
                }
                blurred /= 64.0;
            } else {
                blurred = artwork_sample(uv, input);
            }
            let depth = select((pos.y - art_size.y) / max(input.size.y - art_size.y, 1.0), (pos.x - art_size.x) / max(input.size.x - art_size.x, 1.0), horizontal);
            // Linear-light veil preserves the artwork's hue without allowing
            // bright source pixels to compromise small metadata contrast.
            rgb = mix(vec3<f32>(0.003, 0.006, 0.009), blurred, mix(0.16, 0.045, clamp(depth, 0.0, 1.0)));
            let luminance = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            rgb *= min(1.0, 0.055 / max(luminance, 0.000001));
        } else {
            rgb = artwork_sample(uv, input);
        }
    }
    let distance = rounded_rect_sdf_aspect(input.local, input.radius / min(input.size.x, input.size.y), input.size.x / input.size.y);
    let coverage = 1.0 - smoothstep(0.0, max(fwidth(distance), 0.00001), distance);
    // The batch uses ALPHA_BLENDING (straight alpha).
    rgb = select(linear_to_srgb(rgb), rgb, globals.target_is_srgb > 0.5);
    return vec4<f32>(rgb, coverage);
}
