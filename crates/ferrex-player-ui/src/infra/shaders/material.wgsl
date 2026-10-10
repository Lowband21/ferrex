struct Globals {
    bounds: vec4<f32>,
    viewport_scene: vec4<f32>, // viewport logical size, scene origin
    scene_source: vec4<f32>, // scene size, source size
    tint: vec4<f32>,
    base: vec4<f32>,
    options: vec4<f32>, // artwork opacity, unused
}
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var picture_sampler: sampler;
struct Vertex { @builtin(position) position: vec4<f32>, @location(0) pixel: vec2<f32> }
@vertex fn vs_main(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = array<vec2<f32>,6>(vec2(0,0),vec2(1,0),vec2(0,1),vec2(0,1),vec2(1,0),vec2(1,1))[index];
    let pixel = g.bounds.xy + uv * g.bounds.zw;
    return Vertex(vec4(uv * vec2(2,-2) + vec2(-1,1),0,1),pixel);
}
// Penpot's surface opacity is authored in display (sRGB) space. Filter/blur
// textures in linear space, then reproduce that compositing and emit linear
// output for Iced's sRGB render target.
fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(max(c,vec3(0.0)),vec3(1.0/2.4)) - 0.055, c*12.92, c <= vec3(0.0031308));
}
fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((max(c,vec3(0.0))+0.055)/1.055,vec3(2.4)),c/12.92,c <= vec3(0.04045));
}
@fragment fn fs_main(v: Vertex) -> @location(0) vec4<f32> {
    let cover = max(g.scene_source.x/g.scene_source.z, g.scene_source.y/g.scene_source.w);
    let extent = g.scene_source.zw * cover;
    let uv = (v.pixel - g.viewport_scene.zw - (g.scene_source.xy - extent)*0.5)/extent;
    let art = textureSample(picture,picture_sampler,uv);
    let backdrop = mix(to_srgb(g.base.rgb), to_srgb(art.rgb), clamp(g.options.x * art.a,0.0,1.0));
    return vec4(to_linear(mix(backdrop,to_srgb(g.tint.rgb),g.tint.a)),1.0);
}
