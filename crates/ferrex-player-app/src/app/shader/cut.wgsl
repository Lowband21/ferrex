// The source is mpv's presentation target before Iced draws anything.
// UNORM already contains display codes. scRGB is linear with 1.0 = 80 nits.
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var linear_filter: sampler;
@group(0) @binding(2) var<uniform> settings: vec4<f32>;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4<f32>(uv * vec2(2., -2.) + vec2(-1., 1.), 0., 1.),
                  (uv - 0.5) * settings.xy + 0.5);
}

fn display(rgb: vec3<f32>) -> vec3<f32> {
    if settings.z == 0. { return rgb; }

    // Keep the ratios between channels in bright highlights. Match the
    // shoulder used when copying directly from the paused decoder.
    var light = max(rgb * settings.z, vec3(0.));
    let peak = max(light.r, max(light.g, light.b));
    if peak > 0.6 {
        let over = (peak - 0.6) / 0.4;
        light *= (0.6 + 0.4 * over / (1. + over)) / peak;
    }
    return select(1.055 * pow(light, vec3(1. / 2.4)) - 0.055, 12.92 * light,
                  light <= vec3(0.0031308));
}

@fragment
fn sample_picture(input: Vertex) -> @location(0) vec4<f32> {
    // Four bilinear taps cover a 4 × 4 footprint at UHD. Collapse to a
    // single point near native resolution to retain fine edges.
    let footprint = fwidth(input.uv);
    let pixel = 1. / vec2<f32>(textureDimensions(picture));
    let d = clamp(0.5 * footprint - pixel, vec2(0.), 0.25 * footprint);
    let e = vec2(d.x, -d.y);
    let rgb = textureSample(picture, linear_filter, input.uv - d).rgb
            + textureSample(picture, linear_filter, input.uv + d).rgb
            + textureSample(picture, linear_filter, input.uv - e).rgb
            + textureSample(picture, linear_filter, input.uv + e).rgb;
    return vec4(display(rgb * 0.25), 1.);
}
