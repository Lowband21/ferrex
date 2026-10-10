@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var picture_sampler: sampler;
@group(0) @binding(2) var<uniform> delta: vec4<f32>;
struct Vertex { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs_main(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = array<vec2<f32>,6>(vec2(0,0),vec2(1,0),vec2(0,1),vec2(0,1),vec2(1,0),vec2(1,1))[index];
    return Vertex(vec4(uv*vec2(2,-2)+vec2(-1,1),0,1),uv);
}
@fragment fn fs_main(v: Vertex) -> @location(0) vec4<f32> {
    var value = vec4(0.0);
    var weight = 0.0;
    for(var i = -8; i <= 8; i += 1) {
        let x = f32(i)/8.0;
        let w = exp(-4.5*x*x);
        value += textureSample(picture,picture_sampler,v.uv+delta.xy*x)*w;
        weight += w;
    }
    return value/weight;
}
