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
    // Accent and coverage of a sample. The full wallpaper ignores these.
    accent: vec4f,
    // Tab width, grip offset, progress down the track and age of the wave.
    fold: vec4f,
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

fn tint(found: vec2f) -> vec3f {
    let color = (255.0 * found.g - 128.0) / 127.0;
    let first = paint(0u, found.r);
    let other = paint(select(2u, 1u, color > 0.0), found.r);
    return mix(first, other, min(abs(color), 1.0));
}

@fragment
fn fs_main(point: Point) -> @location(0) vec4<f32> {
    let place = 0.5 + (point.place - 0.5) * look.seen.xy;
    let found = textureSample(wallpaper, between, place).rg;
    let painted = tint(found);
    let shown = mix(look.canvas.rgb, painted, look.canvas.a);
    let grainy = max(shown + grain(point.position.xy), vec3<f32>(0.0));
    return vec4<f32>(select(grainy, linear(grainy), look.seen.z > 0.5), 1.0);
}

// The wallpaper bends in one shallow wave as the thumb opens. Use its
// light and color channels together, just as on the page. No moving type,
// repeating clock or screen-sized second pass.
@fragment
fn fs_ripple(point: Point) -> @location(0) vec4f {
    let width = look.fold.x;
    let grip = look.fold.y;
    let progress = look.fold.z;
    let t = look.fold.w;
    let p = vec2f((1.0 - point.place.x) * width, (point.place.y - 0.5) * 70.0);

    // Fade the sample into the existing vector rim, including where the grip
    // curves toward an end of the scrollbar.
    let neck = pow(max(0.0, 1.0 - p.x / 32.0), 3.0);
    let side = abs(p.y - grip * neck) - mix(35.0, 9.0, neck);
    let corner = length(max(vec2f(p.x - width + 17.0, abs(p.y) - 18.0), vec2f(0.0))) - 17.0;
    let inset = min(p.x, -max(side, corner));
    let mask = smoothstep(1.2, 6.0, inset);

    // Follow a continuous strip of the actual painting while scrubbing.
    // A broad crest and a narrower trailing edge displace that grain once.
    let weave = sin(0.09 * p.y + 0.031 * p.x + 4.0 * progress);
    let bend = 8.0 * weave + 2.4 * sin(0.17 * p.y - 0.04 * p.x);
    let radius = length(vec2f(p.x, (p.y - grip) * 1.18)) + bend;
    let front = radius - mix(-16.0, width + 32.0, t);
    let envelope = smoothstep(0.0, 0.16, t) * (1.0 - smoothstep(0.68, 1.0, t));
    let crest = (1.0 - smoothstep(0.0, 24.0, abs(front))) * envelope;
    let edge = (1.0 - smoothstep(0.0, 6.0, abs(front + 11.0))) * envelope;
    let warp = vec2f(0.65 * bend - 10.0 * crest, 6.0 * weave + 3.0 * crest);
    let place = vec2f(0.73, 0.16 + 0.68 * progress) +
        (vec2f(-p.x, p.y) + warp) * vec2f(0.0021, 0.00315);

    // The moving crest can fit several texels into a screen pixel. Filter
    // across that pixel's warped footprint so fine grain doesn't sparkle.
    let dx = dpdx(place);
    let dy = dpdy(place);
    let a = 0.375 * dx + 0.125 * dy;
    let b = 0.125 * dx - 0.375 * dy;
    let source = 0.25 * (
        textureSample(wallpaper, between, place - a).rg +
        textureSample(wallpaper, between, place + a).rg +
        textureSample(wallpaper, between, place - b).rg +
        textureSample(wallpaper, between, place + b).rg);

    // Keep the strongest contrast near the grip, away from the count.
    let margin = smoothstep(0.58, 1.0, point.place.x);
    let relief = (source.r - 0.28) * (0.35 + 0.22 * margin);
    // Let the crest catch more light at the lip. The smaller type in the
    // middle keeps the same contrast as the rest of the wallpaper.
    let lip = max(smoothstep(21.0, 29.0, abs(p.y)), smoothstep(0.80, 1.0, point.place.x));
    let water = 0.19 + margin * 0.23 + relief +
        (0.15 + 0.11 * lip) * crest + (0.065 + 0.21 * lip) * edge;
    let dark = mix(look.canvas.rgb, tint(source), 0.28);
    let shade = mix(dark, look.accent.rgb, clamp(water, 0.06, 0.65));
    let rgb = max(shade + grain(point.position.xy), vec3f(0.0));
    let opacity = min(1.0, 1.5 * look.canvas.a) * look.accent.a * mask;
    return vec4f(select(rgb, linear(rgb), look.seen.z > 0.5), opacity);
}
