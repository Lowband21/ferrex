// One authorized atlas image, one draw, no derivative texture or readback.
// Sharp artwork and the reflection use the SAME cover crop. Only the reflected
// region runs the blur; text, focus and interactive posters are separate draws.
// Out-of-image blur taps settle into source005 ink, never a repeated sky edge.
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

// Exact sRGB transfer for declared material colors. The shared legacy gamma
// helpers are retained on sharp artwork; their 2.2 approximation crushes ink.
fn material_srgb_to_linear(color: vec3<f32>) -> vec3<f32> {
    return select(color / 12.92, pow((color + 0.055) / 1.055, vec3<f32>(2.4)), color > vec3<f32>(0.04045));
}
fn material_linear_to_srgb(color: vec3<f32>) -> vec3<f32> {
    return select(color * 12.92, 1.055 * pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055, color > vec3<f32>(0.0031308));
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
        if reflected {
            // Equal-weight Gaussian disk samples, generated with a golden-angle
            // sequence. Unlike a sparse rectangular kernel these do not imprint
            // repeated horizontal/vertical edges on high-frequency artwork.
            let offsets = array<vec2<f32>, 128>(
                vec2<f32>(0.0884748, 0.0000000),
                vec2<f32>(-0.1132189, 0.1037178),
                vec2<f32>(0.0173643, -0.1978573),
                vec2<f32>(0.1432729, 0.1868742),
                vec2<f32>(-0.2634513, -0.0466008),
                vec2<f32>(0.2500684, -0.1590731),
                vec2<f32>(-0.0838132, 0.3117809),
                vec2<f32>(-0.1601684, -0.3083944),
                vec2<f32>(0.3482182, 0.1271687),
                vec2<f32>(-0.3630156, 0.1498476),
                vec2<f32>(0.1753636, -0.3747419),
                vec2<f32>(0.1298623, 0.4140215),
                vec2<f32>(-0.3922371, -0.2273094),
                vec2<f32>(0.4611222, -0.1013764),
                vec2<f32>(-0.2820216, 0.4011467),
                vec2<f32>(-0.0652948, -0.5038756),
                vec2<f32>(0.4017220, 0.3385717),
                vec2<f32>(-0.5417818, 0.0224044),
                vec2<f32>(0.3960647, -0.3941373),
                vec2<f32>(-0.0265575, 0.5743299),
                vec2<f32>(-0.3785495, -0.4536288),
                vec2<f32>(0.6010250, 0.0808671),
                vec2<f32>(-0.5104119, 0.3551313),
                vec2<f32>(0.1397954, -0.6214046),
                vec2<f32>(0.3240907, 0.5655816),
                vec2<f32>(-0.6350503, -0.2025984),
                vec2<f32>(0.6183270, -0.2856828),
                vec2<f32>(-0.2685124, 0.6415966),
                vec2<f32>(-0.2402165, -0.6678632),
                vec2<f32>(0.6407374, 0.3367536),
                vec2<f32>(-0.7134350, 0.1880592),
                vec2<f32>(0.4065195, -0.6322313),
                vec2<f32>(0.1296373, 0.7543223),
                vec2<f32>(-0.6159055, -0.4769919),
                vec2<f32>(0.7898453, -0.0654371),
                vec2<f32>(-0.5473410, 0.5916596),
                vec2<f32>(0.0039972, -0.8193696),
                vec2<f32>(0.5594673, 0.6167310),
                vec2<f32>(-0.8423118, -0.0780653),
                vec2<f32>(0.6843254, -0.5193786),
                vec2<f32>(-0.1561146, 0.8581440),
                vec2<f32>(-0.4715204, -0.7492931),
                vec2<f32>(0.8663995, 0.2374442),
                vec2<f32>(-0.8108149, 0.4160968),
                vec2<f32>(0.3213091, -0.8666762),
                vec2<f32>(0.3533885, 0.8680901),
                vec2<f32>(-0.8586416, -0.4069263),
                vec2<f32>(0.9203430, -0.2837516),
                vec2<f32>(-0.4934798, 0.8420357),
                vec2<f32>(-0.2076155, -0.9668294),
                vec2<f32>(0.8166744, 0.5801272),
                vec2<f32>(-1.0068434, 0.1254810),
                vec2<f32>(0.6660064, -0.7824517),
                vec2<f32>(0.0379161, 1.0397234),
                vec2<f32>(-0.7393419, -0.7502421),
                vec2<f32>(1.0648582, 0.0544469),
                vec2<f32>(-0.8319529, 0.6874009),
                vec2<f32>(0.1509162, -1.0816928),
                vec2<f32>(0.6267664, 0.9102587),
                vec2<f32>(-1.0897339, -0.2507452),
                vec2<f32>(0.9842879, -0.5576582),
                vec2<f32>(-0.3531384, 1.0885541),
                vec2<f32>(-0.4803775, -1.0531846),
                vec2<f32>(1.0777971, 0.4572565),
                vec2<f32>(-1.1161158, 0.3953053),
                vec2<f32>(0.5622236, -1.0571812),
                vec2<f32>(0.3029006, 1.1722787),
                vec2<f32>(-1.0265025, -0.6671330),
                vec2<f32>(1.2209075, -0.2036975),
                vec2<f32>(-0.7710546, 0.9856377),
                vec2<f32>(-0.0983018, -1.2612801),
                vec2<f32>(0.9345460, 0.8730424),
                vec2<f32>(-1.2927240, -0.0126130),
                vec2<f32>(0.9721410, -0.8732703),
                vec2<f32>(-0.1283102, 1.3146230),
                vec2<f32>(-0.8019378, -1.0673940),
                vec2<f32>(1.3264220, 0.2479951),
                vec2<f32>(-1.1578512, 0.7207597),
                vec2<f32>(0.3708213, -1.3276320),
                vec2<f32>(0.6300304, 1.2425758),
                vec2<f32>(-1.3178347, -0.4958961),
                vec2<f32>(1.3206524, -0.5301256),
                vec2<f32>(-0.6222879, 1.2966856),
                vec2<f32>(-0.4214993, -1.3911939),
                vec2<f32>(1.2639176, 0.7490333),
                vec2<f32>(-1.4533485, 0.3046809),
                vec2<f32>(0.8751447, -1.2193422),
                vec2<f32>(0.1802702, 1.5063065),
                vec2<f32>(-1.1628512, -0.9996180),
                vec2<f32>(1.5493062, -0.0489325),
                vec2<f32>(-1.1214417, 1.0944163),
                vec2<f32>(0.0886082, -1.5816398),
                vec2<f32>(1.0140884, 1.2396047),
                vec2<f32>(-1.6026585, -0.2315764),
                vec2<f32>(1.3531059, -0.9219947),
                vec2<f32>(-0.3791543, 1.6117762),
                vec2<f32>(-0.8183346, -1.4609634),
                vec2<f32>(1.6084731, 0.5304918),
                vec2<f32>(-1.5622244, 0.7033740),
                vec2<f32>(0.6847189, -1.5922978),
                vec2<f32>(0.5774365, 1.6559757),
                vec2<f32>(-1.5628679, -0.8409607),
                vec2<f32>(1.7413553, -0.4408915),
                vec2<f32>(-0.9983555, 1.5198686),
                vec2<f32>(-0.2941384, -1.8175649),
                vec2<f32>(1.4630493, 1.1560781),
                vec2<f32>(-1.8838857, 0.1375840),
                vec2<f32>(1.3133706, -1.3922171),
                vec2<f32>(-0.0283893, 1.9396973),
                vec2<f32>(-1.3072251, -1.4695855),
                vec2<f32>(1.9845046, 0.2034701),
                vec2<f32>(-1.6242492, 1.2079545),
                vec2<f32>(0.3874899, -2.0179772),
                vec2<f32>(1.0942860, 1.7771611),
                vec2<f32>(-2.0400134, -0.5805397),
                vec2<f32>(1.9285609, -0.9660517),
                vec2<f32>(-0.7831715, 2.0508557),
                vec2<f32>(-0.8229547, -2.0794364),
                vec2<f32>(2.0513176, 0.9967813),
                vec2<f32>(-2.2321465, 0.6644171),
                vec2<f32>(1.2244211, -2.0432933),
                vec2<f32>(0.4892658, 2.3918769),
                vec2<f32>(-2.0310981, -1.4728221),
                vec2<f32>(2.5707801, -0.2949499),
                vec2<f32>(-1.7588948, 2.0260364),
                vec2<f32>(-0.0748862, -2.8046160),
                vec2<f32>(2.0723786, 2.1443827),
                vec2<f32>(-3.3240564, -0.2024948)
            );
            let radius = input.artwork.z * min(art_size.x, art_size.y);
            var blurred = vec3<f32>(0.0);
            if radius > 0.0 {
                for (var tap = 0u; tap < 128u; tap += 1u) {
                    let tap_local = local + offsets[tap] * radius / max(art_size, vec2<f32>(1.0));
                    // The reflected image has finite extent. Clamping its
                    // coordinates here repeats bright boundary pixels into a
                    // gray floor; outside taps belong to the underlying ink.
                    let feather = vec2<f32>(max(radius / 6.0, 1.0)) / max(art_size, vec2<f32>(1.0));
                    let near = smoothstep(-feather, feather, tap_local);
                    let far = 1.0 - smoothstep(vec2<f32>(1.0) - feather, vec2<f32>(1.0) + feather, tap_local);
                    let weight = near.x * near.y * far.x * far.y;
                    let ink = vec3<f32>(10.0, 17.0, 23.0) / 255.0;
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
                blurred /= 128.0;
            } else {
                blurred = material_linear_to_srgb(artwork_sample(uv, input));
            }
            let depth = select((pos.y - art_size.y) / max(input.size.y - art_size.y, 1.0), (pos.x - art_size.x) / max(input.size.x - art_size.x, 1.0), horizontal);
            // Source005's ink/opacity/veil are display colors. Composite
            // them in that space, then return linear color to the batch. This
            // avoids turning a small artwork echo into a light gray surface.
            let ink = vec3<f32>(10.0, 17.0, 23.0) / 255.0;
            let d = clamp(depth, 0.0, 1.0);
            let veil = select(mix(0.64, 0.70, d / 0.52), mix(0.70, 0.88, (d - 0.52) / 0.48), d > 0.52);
            var display = mix(ink, blurred, 0.86 * (1.0 - veil));
            let edge_distance = select(pos.y - art_size.y, pos.x - art_size.x, horizontal);
            display = mix(display, vec3<f32>(220.0, 232.0, 231.0) / 255.0, 0.12 * clamp(1.0 - edge_distance, 0.0, 1.0));
            rgb = material_srgb_to_linear(display);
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
