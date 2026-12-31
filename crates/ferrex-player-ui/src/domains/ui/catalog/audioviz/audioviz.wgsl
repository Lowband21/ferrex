// Derived from Lowband21/bevy_audioviz @ fe903b499b31cbfb13d05635300e09d51b3cdebe
// Copyright (c) 2023 Lowband. See LICENSE.bevy_audioviz for MIT terms.
// Widget-local coordinates, y down. A vec4 stride keeps both 64-bin arrays
// portable in uniform address space even without native scalar block layout.
struct Analysis {
    left: array<vec4<f32>, 16>,
    right: array<vec4<f32>, 16>,
    ramp: array<vec4<f32>, 3>,
    size: vec2<f32>,
    mode: u32,
    grey: u32,
}
@group(0) @binding(0) var<uniform> data: Analysis;

struct Vertex {
    @builtin(position) point: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4<f32>(uv * vec2(2., -2.) + vec2(-1., 1.), 0., 1.), uv);
}

const PI = 3.14159265359;
const BLACK = vec4(0., 0., 0., 1.);

fn stereo(t: f32, right: bool) -> f32 {
    let i = u32(clamp(t * 64., 0., 63.));
    let l = data.left[i/4u][i%4u];
    let r = data.right[i/4u][i%4u];
    return select(l, r, right);
}

fn mixdown(i: u32) -> f32 {
    return (data.left[i/4u][i%4u] + data.right[i/4u][i%4u]) * 0.5;
}

fn tint(energy: f32, intensity: f32) -> vec4<f32> {
    if data.grey != 0u { return vec4(vec3(energy), 1.); }
    let t = clamp(intensity, 0., 1.) * 2.;
    if t > 1. { return mix(data.ramp[1], data.ramp[2], t - 1.); }
    return mix(data.ramp[0], data.ramp[1], t);
}

fn cross2(a: vec2<f32>, b: vec2<f32>) -> f32 {
    return a.x * b.y - a.y * b.x;
}

// Each sector is one triangle between two adjacent bins and the centre.
// The final sector joins bin zero. Avoid a division at coincident edges.
fn vertex_at(i: u32) -> vec2<f32> {
    let angle = f32(i) * (2. * PI / 64.);
    return vec2(cos(angle), sin(angle)) * (0.1 + 0.2 * mixdown(i));
}

@fragment fn fs_main(input: Vertex) -> @location(0) vec4<f32> {
    let uv = clamp(input.uv, vec2(0.), vec2(1.));
    let p = uv - vec2(0.5);
    let gradient = 1.2 - 0.8 * uv.y;
    let size = max(data.size, vec2(1.));
    // Keep the original width units at normal aspect ratios. Bound them
    // for wide listening panes so both outer lobes stay in the viewport.
    let xy = p * size / min(size.x, size.y * 1.6);
    switch data.mode {
        case 0u: {
            let n = mixdown(min(u32(64. * uv.x), 63u));
            if 1. - uv.y > n * 0.8 { return BLACK; }
            return tint(n, n * gradient);
        }
        case 1u: {
            let angle = atan2(max(abs(xy.x), 0.0000001), -xy.y) / PI;
            let n = stereo(angle, p.x > 0.);
            let radius = 0.1 + 0.15 * n;
            let t = length(xy) / radius;
            if t >= 1. { return BLACK; }
            return tint(n, n * (1. - t));
        }
        case 2u: {
            let n = stereo(abs(p.x) * 2., p.x >= 0.);
            let dot_x = (floor(uv.x * 128.) + 0.5) / 128.;
            let delta = (uv - vec2(dot_x, 0.6 - n * 0.2)) * size;
            let radius = (0.8 * n + 0.2) * size.x / 256.;
            let coverage = clamp(radius + 0.5 - length(delta), 0., 1.);
            return mix(BLACK, tint(n, n), coverage);
        }
        case 3u: {
            let n = stereo(abs(p.x) * 2., p.x > 0.);
            let edge = abs(p.y) - 0.1 * n;
            // Give sub-pixel contours a stable edge on small windows.
            let aa = max(0.001, 0.65 / size.y);
            if edge > aa { return BLACK; }
            let glow = select(exp(-10. * abs(p.y)), 1., edge >= -aa);
            return mix(BLACK, tint(n, n), mix(0.1, 0.8, n) * glow);
        }
        default: {
            var angle = 0.;
            if dot(xy, xy) > 0. { angle = atan2(xy.y, xy.x); }
            let i = u32(floor(fract(angle / (2. * PI)) * 64.)) % 64u;
            let a = vertex_at(i);
            let b = vertex_at((i + 1u) % 64u);
            if cross2(b - a, xy - a) < 0. { return BLACK; }
            let n = mixdown(i);
            return tint(n, n * gradient);
        }
    }
}
