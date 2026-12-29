// A rounded inset stroke keeps the outline for focus and selection clear.
// Wide titles use the bottom of their own measured text box.
struct Sweep {
    bounds: vec4f, // local size, corner radius, scale
    color: vec4f,
    motion: vec4f, // phase, underline
}
@group(0) @binding(0) var<uniform> sweep: Sweep;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

@fragment
fn fs_main(v: Vertex) -> @location(0) vec4f {
    let size = sweep.bounds.xy;
    let scale = max(sweep.bounds.w, 0.5);
    let t = sweep.motion.x;
    let pt = size * v.uv;
    let x = v.uv.x + 0.16 * (v.uv.y - 0.5);
    let light = 1.0 - smoothstep(0.0, 0.31, abs(x - (1.65 * t - 0.30)));
    let fade = 1.0 - smoothstep(0.62, 1.0, t);
    var coverage: f32;
    if sweep.motion.y > 0.5 {
        coverage = (1.0 - smoothstep(1.5, 2.2, (size.y - pt.y) / scale))
            * (1.0 - smoothstep(0.80, 0.91, v.uv.x));
    } else {
        let r = min(max(sweep.bounds.z - 3.25 * scale, 0.0), min(size.x, size.y) * 0.5);
        let q = abs(pt - size * 0.5) - size * 0.5 + vec2f(r + 3.25 * scale);
        let d = abs(length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r);
        coverage = 1.0 - smoothstep(0.8 * scale, 1.9 * scale, d);
    }
    return vec4f(mix(sweep.color.rgb, vec3f(1.0), light),
        coverage * fade * (0.81 + 0.19 * light));
}
