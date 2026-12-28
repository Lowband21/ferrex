// Paints a wallpaper in the colors of a palette. The wallpaper itself says only
// how bright each point is and which of the three colors it takes.

struct Look {
    // The color behind it, and how much of the wallpaper shows.
    canvas: vec4<f32>,
    // Which part of it is seen, across and down. The third number is 1 where
    // the target takes linear light.
    seen: vec4<f32>,
    // Tones from black to light, for the first, the second and the third color.
    paints: array<array<vec4<f32>, 17>, 3>,
}

@group(0) @binding(0) var<uniform> look: Look;
@group(0) @binding(1) var wallpaper: texture_2d<f32>;
@group(0) @binding(2) var between: sampler;

struct Point {
    @builtin(position) position: vec4<f32>,
    @location(0) place: vec2<f32>,
}

// One triangle, so large that it covers the whole room.
@vertex
fn vs_main(@builtin(vertex_index) corner: u32) -> Point {
    let place = 2.0 * vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    var point: Point;
    point.position = vec4<f32>(2.0 * place.x - 1.0, 1.0 - 2.0 * place.y, 0.0, 1.0);
    point.place = place;
    return point;
}

fn paint(color: u32, bright: f32) -> vec3<f32> {
    let tone = 16.0 * bright;
    let darker = min(u32(tone), 15u);
    let one = look.paints[color][darker].rgb;
    let next = look.paints[color][darker + 1u].rgb;
    return mix(one, next, tone - f32(darker));
}

// Hides the steps from one dark tone to the next.
fn grain(at: vec2<f32>) -> f32 {
    let along = dot(at, vec2<f32>(0.06711056, 0.00583715));
    return (fract(52.9829189 * fract(along)) - 0.5) / 255.0;
}

fn linear(color: vec3<f32>) -> vec3<f32> {
    let dark = color / 12.92;
    let light = pow((color + 0.055) / 1.055, vec3<f32>(2.4));
    return select(light, dark, color <= vec3<f32>(0.04045));
}

@fragment
fn fs_main(point: Point) -> @location(0) vec4<f32> {
    let place = 0.5 + (point.place - 0.5) * look.seen.xy;
    let found = textureSample(wallpaper, between, place).rg;
    let color = (255.0 * found.g - 128.0) / 127.0;
    let first = paint(0u, found.r);
    let other = paint(select(2u, 1u, color > 0.0), found.r);
    let painted = mix(first, other, min(abs(color), 1.0));
    let shown = mix(look.canvas.rgb, painted, look.canvas.a);
    let grainy = max(shown + grain(point.position.xy), vec3<f32>(0.0));
    return vec4<f32>(select(grainy, linear(grainy), look.seen.z > 0.5), 1.0);
}
