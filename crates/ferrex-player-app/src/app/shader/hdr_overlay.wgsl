// SDR attachments perform the sRGB encoding with scale 1. HDR scRGB uses
// 1.0 = 80 nits, with reference white provided by the current output policy.
override ui_scale: f32 = 1.0;

@group(0) @binding(0)
var sdr_ui: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );

    var output: VertexOutput;
    output.position = vec4<f32>(positions[vertex_index], 0.0, 1.0);
    return output;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // Reading an sRGB texture automatically decodes RGB into linear light.
    // Iced's source RGB is already premultiplied, so scale RGB only and retain
    // alpha for the fixed-function premultiplied blend into the HDR target.
    let ui = textureLoad(sdr_ui, vec2<i32>(input.position.xy), 0);

    return vec4<f32>(ui.rgb * ui_scale, ui.a);
}

