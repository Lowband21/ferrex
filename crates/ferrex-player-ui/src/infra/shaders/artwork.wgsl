// One authorized atlas image, one draw, no derivative texture or readback.
// Sharp artwork and the reflection use the SAME cover crop. Only the reflected
// region runs the reflection blur. Wide headers keep a soft reading area
// beside the picture. Text, focus and interactive posters are separate draws.
// Out-of-image blur taps settle into the app's ground, never a repeated sky
// edge.
struct Globals {
    transform: mat4x4<f32>,
    scale_factor: f32,
    atlas_is_srgb: f32,
    target_is_srgb: f32,
    text_scale: f32,
    // The first five of the app's colors in linear light, see Globals in
    // batch_state.rs.
    lead: vec4<f32>,
    amount: vec4<f32>,
    words: vec4<f32>,
    faded: vec4<f32>,
    canvas: vec4<f32>,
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

// Keep enough of the source height for a face, even in shallow banners.
fn frame_width(size: vec2<f32>) -> f32 {
    return min(size.x, size.y * 2.6);
}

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
    var art_size = size * select(vec2<f32>(1.0, input.artwork.y), vec2<f32>(input.artwork.y, 1.0), horizontal);
    // A broad header shows a recognizable frame on the right instead of a
    // strip through the middle of a face. Its soft extension fills the left.
    if input.artwork.x > 2.5 { art_size.x = frame_width(size); }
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

// Exact sRGB transfer for declared material colors. The shared legacy gamma
// helpers are retained on sharp artwork; their 2.2 approximation crushes ink.
fn material_srgb_to_linear(color: vec3<f32>) -> vec3<f32> {
    return select(color / 12.92, pow((color + 0.055) / 1.055, vec3<f32>(2.4)), color > vec3<f32>(0.04045));
}
fn material_linear_to_srgb(color: vec3<f32>) -> vec3<f32> {
    return select(color * 12.92, 1.055 * pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055, color > vec3<f32>(0.0031308));
}

// A wide blur from the same crop. Filter a small grid of area samples and
// interpolate between them. Sliding a handful of distant taps across a huge
// banner leaves distinct copies of high-contrast edges behind the lettering.
fn area(input: ArtworkOutput, center: vec2<f32>, step: vec2<f32>) -> vec3<f32> {
    let other = vec2<f32>(step.x, -step.y);
    return 0.25 * (artwork_sample(center + step, input) + artwork_sample(center - step, input)
        + artwork_sample(center + other, input) + artwork_sample(center - other, input));
}

fn backdrop(input: ArtworkOutput, span: vec2<f32>) -> vec3<f32> {
    let width = frame_width(input.size) / max(input.size.x, 1.0);
    let frame = vec2<f32>(1.0 - (1.0 - input.local.x) / max(width, 0.000001), input.local.y);
    let start = max(input.artwork.w, 1.0 - width);
    let reveal = smoothstep(start, start + min(0.29, 0.55 * width), input.local.x);
    let sharp = artwork_sample(input.crop.xy + frame * span, input);
    if reveal >= 1.0 { return sharp; }

    let rows = clamp(round(0.24 / max(input.artwork.z, 0.001)), 3.0, 5.0);
    let grid = vec2<f32>(round(rows * 1.78), rows);
    let cell = clamp(input.local * grid - 0.5, vec2<f32>(0.0), grid - 1.0);
    let step = span / grid;
    let center = input.crop.xy + (floor(cell) + 0.5) * step;
    let weight = smoothstep(vec2<f32>(0.0), vec2<f32>(1.0), fract(cell));
    let dx = vec2<f32>(step.x, 0.0);
    let dy = vec2<f32>(0.0, step.y);
    let sample_step = step * 0.25;
    let top = mix(area(input, center, sample_step), area(input, center + dx, sample_step), weight.x);
    let bottom = mix(area(input, center + dy, sample_step), area(input, center + step, sample_step), weight.x);
    let blur = material_linear_to_srgb(mix(top, bottom, weight.y));
    let ink = material_linear_to_srgb(globals.canvas.rgb);
    let strength = 0.19 + 0.15 * smoothstep(0.1, 0.85, input.local.x) - 0.07 * input.local.y;
    let wash = material_srgb_to_linear(mix(ink, blur, strength));
    let luminance = dot(wash, vec3<f32>(0.2126, 0.7152, 0.0722));
    return mix(wash * (0.055 / max(luminance, 0.055)), sharp, reveal);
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
        else {
            // Approved037 adaptation: preserve source005's image-to-reading
            // proportion inside the held native bounds. This deliberately
            // stretches reflected image depth without changing sharp artwork.
            let reading_depth = (pos.y - art_size.y) / max(input.size.y - art_size.y, 1.0);
            local.y = 1.0 - reading_depth * (324.57 / 313.76);
        }
    }
    let uv_size = input.crop.zw - input.crop.xy;
    let uv = input.crop.xy + clamp(local, vec2<f32>(0.0), vec2<f32>(1.0)) * uv_size;
    var rgb = input.fallback;
    if input.crop.x >= 0.0 {
        if input.artwork.x > 2.5 {
            rgb = backdrop(input, uv_size);
        } else if reflected {
            // Equal-weight Gaussian disk samples, generated with a golden-angle
            // sequence. Unlike a sparse rectangular kernel these do not imprint
            // repeated horizontal/vertical edges on high-frequency artwork.
            let offsets = array<vec2<f32>, 64>(
                vec2<f32>(0.1252452, 0.0000000),
                vec2<f32>(-0.1605925, 0.1471159),
                vec2<f32>(0.0246801, -0.2812165),
                vec2<f32>(0.2040579, 0.2661575),
                vec2<f32>(-0.3760182, -0.0665123),
                vec2<f32>(0.3576892, -0.2275326),
                vec2<f32>(-0.1201484, 0.4469459),
                vec2<f32>(-0.2301237, -0.4430891),
                vec2<f32>(0.5014605, 0.1831326),
                vec2<f32>(-0.5240027, 0.2163007),
                vec2<f32>(0.2537429, -0.5422337),
                vec2<f32>(0.1883682, 0.6005475),
                vec2<f32>(-0.5703852, -0.3305499),
                vec2<f32>(0.6722904, -0.1478011),
                vec2<f32>(-0.4122602, 0.5863978),
                vec2<f32>(-0.0957071, -0.7385653),
                vec2<f32>(0.5904688, 0.4976478),
                vec2<f32>(-0.7986056, 0.0330248),
                vec2<f32>(0.5855212, -0.5826718),
                vec2<f32>(-0.0393791, 0.8516085),
                vec2<f32>(-0.5630387, -0.6747086),
                vec2<f32>(0.8967716, 0.1206594),
                vec2<f32>(-0.7640508, 0.5316067),
                vec2<f32>(0.2099649, -0.9333150),
                vec2<f32>(0.4884444, 0.8524006),
                vec2<f32>(-0.9604966, -0.3064246),
                vec2<f32>(0.9386246, -0.4336684),
                vec2<f32>(-0.4091413, 0.9776221),
                vec2<f32>(-0.3674508, -1.0216069),
                vec2<f32>(0.9840534, 0.5171909),
                vec2<f32>(-1.1002552, 0.2900237),
                vec2<f32>(0.6296257, -0.9792127),
                vec2<f32>(0.2016780, 1.1735063),
                vec2<f32>(-0.9625858, -0.7454806),
                vec2<f32>(1.2403331, -0.1027591),
                vec2<f32>(-0.8637820, 0.9337230),
                vec2<f32>(0.0063406, -1.2997515),
                vec2<f32>(0.8922364, 0.9835604),
                vec2<f32>(-1.3508278, -0.1251944),
                vec2<f32>(1.1038658, -0.8377948),
                vec2<f32>(-0.2533592, 1.3926861),
                vec2<f32>(-0.7701145, -1.2237889),
                vec2<f32>(1.4245166, 0.3904009),
                vec2<f32>(-1.3424881, 0.6889427),
                vec2<f32>(0.5359319, -1.4455844),
                vec2<f32>(0.5940336, 1.4592288),
                vec2<f32>(-1.4552407, -0.6896657),
                vec2<f32>(1.5734405, -0.4851085),
                vec2<f32>(-0.8515026, 1.4529382),
                vec2<f32>(-0.3617930, -1.6848070),
                vec2<f32>(1.4382554, 1.0216693),
                vec2<f32>(-1.7934191, 0.2235104),
                vec2<f32>(1.2009641, -1.4109420),
                vec2<f32>(0.0692902, 1.9000565),
                vec2<f32>(-1.3710124, -1.3912252),
                vec2<f32>(2.0067650, 0.1026072),
                vec2<f32>(-1.5963329, 1.3189698),
                vec2<f32>(0.2955298, -2.1182124),
                vec2<f32>(1.2564341, 1.8247310),
                vec2<f32>(-2.2455800, -0.5167027),
                vec2<f32>(2.0975966, -1.1884144),
                vec2<f32>(-0.7858277, 2.4223252),
                vec2<f32>(-1.1370122, -2.4927975),
                vec2<f32>(2.8677268, 1.2166361)
            );
            let radius = input.artwork.z * min(art_size.x, art_size.y);
            // The ground of the app, whatever color somebody chose for it.
            let ink = material_linear_to_srgb(globals.canvas.rgb);
            var blurred = vec3<f32>(0.0);
            if radius > 0.0 {
                let factor = 1.0 / max(art_size, vec2<f32>(1.0));
                let feather = max(radius / 6.0, 1.0) * factor;
                let step_uv = radius * factor;
                for (var tap = 0u; tap < 64u; tap += 1u) {
                    let tap_local = local + offsets[tap] * step_uv;
                    // The reflected image has finite extent. Clamping its
                    // coordinates here repeats bright boundary pixels into a
                    // gray floor; outside taps belong to the underlying ink.
                    let near = smoothstep(-feather, feather, tap_local);
                    let far = 1.0 - smoothstep(vec2<f32>(1.0) - feather, vec2<f32>(1.0) + feather, tap_local);
                    let weight = near.x * near.y * far.x * far.y;
                    if weight > 0.0 {
                        // Reference005 blurs display colors before applying its
                        // display-color veil. Averaging linear light instead
                        // pulls bright sky into a larger, cooler gray bloom.
                        let encoded = material_linear_to_srgb(artwork_sample(input.crop.xy + tap_local * uv_size, input));
                        blurred += mix(ink, encoded, weight);
                    } else {
                        blurred += ink;
                    }
                }
                blurred /= 64.0;
            } else {
                blurred = material_linear_to_srgb(artwork_sample(uv, input));
            }
            let depth = select((pos.y - art_size.y) / max(input.size.y - art_size.y, 1.0), (pos.x - art_size.x) / max(input.size.x - art_size.x, 1.0), horizontal);
            // Source005's ink/opacity/veil are display colors. Composite
            // them in that space, then return linear color to the batch. This
            // avoids turning a small artwork echo into a light gray surface.
            let d = clamp(depth, 0.0, 1.0);
            let veil = select(mix(0.64, 0.70, d / 0.52), mix(0.70, 0.88, (d - 0.52) / 0.48), d > 0.52);
            var display = mix(ink, blurred, 0.86 * (1.0 - veil));
            let edge_distance = select(pos.y - art_size.y, pos.x - art_size.x, horizontal);
            display = mix(display, material_linear_to_srgb(globals.words.rgb), 0.12 * clamp(1.0 - edge_distance, 0.0, 1.0));
            rgb = material_srgb_to_linear(display);
            // Keep 4.5:1 against the soft words, which are as light with every
            // color, even over white skies and title cards. Preserve hue and
            // leave the one-pixel highlight alone.
            let luminance = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
            if edge_distance >= 1.0 && luminance > 0.070 {
                rgb *= 0.070 / luminance;
            }
        } else {
            rgb = artwork_sample(uv, input);
        }
    }
    let distance = rounded_rect_sdf_aspect(input.local, input.radius / min(input.size.x, input.size.y), input.size.x / input.size.y);
    let coverage = 1.0 - smoothstep(0.0, max(fwidth(distance), 0.00001), distance);
    // The batch uses ALPHA_BLENDING (straight alpha).
    rgb = select(select(linear_to_srgb(rgb), material_linear_to_srgb(rgb), reflected), rgb, globals.target_is_srgb > 0.5);
    return vec4<f32>(rgb, coverage);
}
