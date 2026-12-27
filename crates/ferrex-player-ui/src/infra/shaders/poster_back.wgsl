// Back-face poster shader with glassy menu buttons
// Renders a frosted glass effect with vertical button column

struct Globals {
    transform: mat4x4<f32>,
    scale_factor: f32,
    atlas_is_srgb: f32,
    target_is_srgb: f32,
    text_scale: f32,
    _padding4: vec4<f32>,
}

struct VertexInput {
    @builtin(vertex_index) vertex_index: u32,
    @location(0) position_and_size: vec4<f32>,
    @location(1) radius_opacity_rotation_anim: vec4<f32>,
    @location(2) theme_color_zdepth: vec4<f32>,
    @location(3) scale_shadow_glow_type: vec4<f32>,
    @location(4) hover_overlay_border_progress: vec4<f32>,
    @location(5) mouse_pos_and_padding: vec4<f32>,
    @location(6) progress_color_and_padding: vec4<f32>,
    @location(7) atlas_uvs: vec4<f32>,
    @location(8) atlas_layer: i32,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) tex_coord: vec2<f32>,
    @location(1) corner_radius_normalized: f32,
    @location(2) opacity: f32,
    @location(3) theme_color: vec3<f32>,
    @location(4) local_pos: vec2<f32>,
    @location(5) layer: f32,
    @location(6) mouse_pos: vec2<f32>,
    @location(7) aspect_ratio: f32,
    @location(8) progress_color: vec3<f32>,
    @location(9) selected_button: f32,
    @location(10) @interpolate(flat) desktop: f32,
    @location(11) @interpolate(flat) unavailable: u32,
}

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(0) @binding(2) var font_atlas: texture_2d<f32>;
// x: advance, y: padded left bearing, normalized to atlas glyph size.
@group(0) @binding(3) var<uniform> glyph_metrics: array<vec4<f32>, 72>;
@group(1) @binding(0) var atlas_texture: texture_2d_array<f32>;

// ============================================================================
// Font Atlas Configuration
// These must match the values in font_atlas.rs
// ============================================================================
const FONT_ATLAS_WIDTH: f32 = 1024.0;
const FONT_ATLAS_HEIGHT: f32 = 512.0;  // 6 rows * 80px = 480 → 512
const FONT_GLYPH_SIZE: f32 = 64.0;
const FONT_SDF_PADDING: f32 = 8.0;
const FONT_CELL_SIZE: f32 = 80.0;  // 64 + 8*2
const FONT_GLYPHS_PER_ROW: i32 = 12; // floor(1024 / 80) = 12

// Character set: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 .-:!?'&,"
// Index mapping (see font_atlas.rs for authoritative mapping):
// A-Z: 0-25, a-z: 26-51, 0-9: 52-61, space: 62, punctuation: 63-70
// Get UV coordinates for a glyph from the font atlas
fn get_glyph_uv(glyph_index: i32) -> vec4<f32> {
    let col = glyph_index % FONT_GLYPHS_PER_ROW;
    let row = glyph_index / FONT_GLYPHS_PER_ROW;

    let cell_u = f32(col) * FONT_CELL_SIZE / FONT_ATLAS_WIDTH;
    let cell_v = f32(row) * FONT_CELL_SIZE / FONT_ATLAS_HEIGHT;
    let cell_size_u = FONT_CELL_SIZE / FONT_ATLAS_WIDTH;
    let cell_size_v = FONT_CELL_SIZE / FONT_ATLAS_HEIGHT;

    return vec4<f32>(cell_u, cell_v, cell_u + cell_size_u, cell_v + cell_size_v);
}

// Sample the SDF font atlas and return the distance field value
fn sample_font_sdf(uv: vec2<f32>) -> f32 {
    let sample = textureSample(font_atlas, atlas_sampler, uv);
    // SDF is stored in all channels (grayscale), 0.5 = edge
    return sample.r;
}

// Render a single character from the font atlas
// Returns coverage (0-1)
// aspect: poster width/height ratio (used to correct for non-square coordinates)
fn render_char(pos: vec2<f32>, char_pos: vec2<f32>, glyph_index: i32, char_scale: f32, aspect: f32) -> f32 {
    let glyph_uv = get_glyph_uv(glyph_index);

    // Calculate local position within the character cell
    // Apply aspect ratio correction to X to maintain proper character proportions
    let local = vec2<f32>(
        (pos.x - char_pos.x) * aspect / char_scale,
        (pos.y - char_pos.y) / char_scale
    );

    // Map to UV space (centered in cell)
    let uv = vec2<f32>(
        mix(glyph_uv.x, glyph_uv.z, local.x - glyph_metrics[glyph_index].y / (FONT_CELL_SIZE / 64.0)),
        mix(glyph_uv.y, glyph_uv.w, local.y + 0.5)
    );

    // Check bounds
    if any(uv < vec2<f32>(glyph_uv.x, glyph_uv.y)) || any(uv > vec2<f32>(glyph_uv.z, glyph_uv.w)) {
        return 0.0;
    }

    // Sample SDF
    let sdf = sample_font_sdf(uv);
    // Keep lowercase strokes legible even as the poster turns.
    let aa = clamp(fwidth(sdf) * 0.6, 0.025, 0.38);
    return smoothstep(0.46 - aa, 0.46 + aa, sdf);
}

// Render a string label using the font atlas
// aspect: poster width/height ratio (used to correct for non-square coordinates)
fn render_atlas_label(pos: vec2<f32>, btn_index: i32, size: f32, aspect: f32) -> f32 {
    let btn_y_center = BUTTON_Y_START + (f32(btn_index) + 0.5) * BUTTON_HEIGHT;

    var label = array<i32, 11>(15, 11, 0, 24, 62, 62, 62, 62, 62, 62, 62); // PLAY
    var length = 4;
    if btn_index == BTN_DETAILS {
        label = array<i32, 11>(3, 4, 19, 0, 8, 11, 18, 62, 62, 62, 62);
        length = 7;
    } else if btn_index == BTN_WATCHED {
        label = array<i32, 11>(22, 0, 19, 2, 7, 4, 3, 62, 62, 62, 62);
        length = 7;
    } else if btn_index == BTN_SAVE {
        label = array<i32, 11>(18, 0, 21, 4, 62, 62, 62, 62, 62, 62, 62);
    } else if btn_index == BTN_CONNECTIONS {
        label = array<i32, 11>(2, 14, 13, 13, 4, 2, 19, 8, 14, 13, 18); // CONNECTIONS
        length = 11;
    }
    // Share a baseline and keep long labels clear of the icon on both
    // faces. Fit to the real proportional advances, including narrow cards.
    var units = 0.0;
    for (var i = 0; i < length; i += 1) {
        if i > 0 { label[i] += 26; }
        units += glyph_metrics[label[i]].x;
    }
    let factor = (FONT_CELL_SIZE / 64.0) * aspect;
    let char_scale = min(size * 1.5, 0.636 * factor / max(units, 0.001));
    let advance_scale = char_scale / factor;
    var pen_x = 0.29;
    var coverage = 0.0;
    for (var i = 0; i < length; i += 1) {
        coverage = max(coverage, render_char(pos, vec2<f32>(pen_x, btn_y_center), label[i], char_scale, aspect));
        pen_x += glyph_metrics[label[i]].x * advance_scale;
    }

    return coverage;
}

fn vertex_position(vertex_index: u32) -> vec2<f32> {
    let x = f32(vertex_index & 1u);
    let y = f32((vertex_index >> 1u) & 1u);
    return vec2<f32>(x, y);
}

fn apply_3d_transform(pos: vec2<f32>, center: vec2<f32>, z_depth: f32, scale: f32) -> vec2<f32> {
    let scaled = center + (pos - center) * scale;
    let perspective_factor = 1.0 / (1.0 - z_depth * 0.001);
    return center + (scaled - center) * perspective_factor;
}

@vertex
fn vs_main_back(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;

    let position = input.position_and_size.xy;
    let size = input.position_and_size.zw;
    let radius = input.radius_opacity_rotation_anim.x;
    let opacity = input.radius_opacity_rotation_anim.y;
    let rotation_y = input.radius_opacity_rotation_anim.z;
    let animation_progress = input.radius_opacity_rotation_anim.w;
    let theme_color = input.theme_color_zdepth.xyz;
    let z_depth = input.theme_color_zdepth.w;
    let scale = input.scale_shadow_glow_type.x;
    let atlas_uv_min = input.atlas_uvs.xy;
    let atlas_uv_max = input.atlas_uvs.zw;
    let mouse_pos = input.mouse_pos_and_padding.xy;

    let vertex_pos = vertex_position(input.vertex_index);
    let position_final = position + vertex_pos * size;
    let center = position + size * 0.5;

    var transformed_pos = apply_3d_transform(position_final, center, z_depth, scale);

    // Flip handling (keep consistent with front shader)
    if abs(rotation_y) > 0.00001 {
        let pi = 3.14159265359;
        let norm_rotation = rotation_y - floor(rotation_y / pi) * pi;
        let flip_progress = sin(norm_rotation);
        let scale_x = abs(cos(norm_rotation));
        transformed_pos.x = center.x + (transformed_pos.x - center.x) * scale_x;
        let perspective_offset = flip_progress * 0.001;
        let depth = sin(norm_rotation) * 100.0;
        let perspective_scale = 1.0 / (1.0 + depth * perspective_offset);
        transformed_pos.x = center.x + (transformed_pos.x - center.x) * scale_x * perspective_scale;
        transformed_pos.y = center.y + (transformed_pos.y - center.y) * perspective_scale;
    }

    let viewport_width = 2.0 / globals.transform[0][0];
    let viewport_height = 2.0 / abs(globals.transform[1][1]);
    let physical_pos = transformed_pos * globals.scale_factor;
    let clip_x = (physical_pos.x / viewport_width) * 2.0 - 1.0;
    let clip_y = 1.0 - (physical_pos.y / viewport_height) * 2.0;
    output.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);

    // Keep the desktop menu's backdrop upright. A centered crop keeps
    // most title and credit lettering out from under the action labels.
    let mirrored = vec2<f32>(1.0 - vertex_pos.x, vertex_pos.y);
    let crop = vertex_pos * 0.58 + vec2<f32>(0.21);
    let uv = select(mirrored, crop, input.mouse_pos_and_padding.w > 0.5);
    output.tex_coord = mix(atlas_uv_min, atlas_uv_max, uv);

    let min_dimension = min(size.x, size.y);
    output.corner_radius_normalized = radius / min_dimension;
    output.opacity = opacity;
    output.theme_color = theme_color;
    output.local_pos = vertex_pos;
    output.layer = f32(input.atlas_layer);
    output.mouse_pos = mouse_pos; // Already normalized to 0-1 by Rust
    output.aspect_ratio = size.x / size.y;
    output.progress_color = input.progress_color_and_padding.xyz;
    output.selected_button = input.mouse_pos_and_padding.z;
    output.desktop = input.mouse_pos_and_padding.w;
    output.unavailable = u32(input.progress_color_and_padding.w);
    return output;
}

// Menu button layout constants
// SYNC WARNING: Must match crates/ferrex-player-ui/src/infra/constants/menu.rs
// Run `cargo test -p ferrex-player-ui shader_menu_constants_sync` to verify synchronization
const BUTTON_X_PADDING: f32 = 0.0;
const BUTTON_Y_START: f32 = 0.0;
const BUTTON_HEIGHT: f32 = 0.2;
const BUTTON_GAP: f32 = 0.0;
const BUTTON_RADIUS: f32 = 0.0;
const NUM_BUTTONS: i32 = 5;

// Button indices (must match menu::button_index::*)
const BTN_PLAY: i32 = 0;
const BTN_DETAILS: i32 = 1;
const BTN_WATCHED: i32 = 2;
const BTN_SAVE: i32 = 3;
const BTN_CONNECTIONS: i32 = 4;

// Returns which button index the point is in, or -1 if none
fn get_button_index(pos: vec2<f32>) -> i32 {
    let y = pos.y;

    // With full coverage (no gaps), simply divide by button height
    if y < 0.0 || y > 1.0 {
        return -1;
    }

    let index = i32(y / BUTTON_HEIGHT);
    return select(index, NUM_BUTTONS - 1, index >= NUM_BUTTONS);
}

// ============================================================================
// Icon SDFs for menu buttons
// ============================================================================

// Play triangle icon (pointing right)
fn icon_play_sdf(p: vec2<f32>, size: f32) -> f32 {
    let k = sqrt(3.0);
    var q = p;
    q.x = abs(q.x) - size;
    q.y = q.y + size / k;
    if q.x + k * q.y > 0.0 {
        q = vec2<f32>(q.x - k * q.y, -k * q.x - q.y) / 2.0;
    }
    q.x -= clamp(q.x, -2.0 * size, 0.0);
    return -length(q) * sign(q.y);
}

// Circle SDF (for info icon base)
fn icon_circle_sdf(p: vec2<f32>, r: f32) -> f32 {
    return length(p) - r;
}

// Rounded box SDF for general shapes
fn icon_box_sdf(p: vec2<f32>, b: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - b + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Line segment SDF helper
fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h);
}

// Render button icon - returns coverage (0-1)
// aspect: poster width/height ratio (used to correct for non-square coordinates)
fn render_icon(pos: vec2<f32>, btn_index: i32, size: f32, aspect: f32) -> f32 {
    let btn_y_center = BUTTON_Y_START + (f32(btn_index) + 0.5) * BUTTON_HEIGHT;
    let icon_x = 0.15; // Left side with padding
    // Apply aspect ratio to X for proper proportions, flip Y for SDF math convention (Y-up)
    let local_p = vec2<f32>((pos.x - icon_x) * aspect, -(pos.y - btn_y_center));

    var d = 1000.0;
    let icon_size = size;

    if btn_index == BTN_PLAY {
        // Rotate play triangle to point right
        let rotated = vec2<f32>(-local_p.y, local_p.x);
        d = icon_play_sdf(rotated, icon_size);
    } else if btn_index == BTN_DETAILS {
        // Info icon: circle with dot and line
        let circle = abs(icon_circle_sdf(local_p, icon_size)) - icon_size * 0.15;
        let info = vec2<f32>(local_p.x, -local_p.y);
        let dot = icon_circle_sdf(info + vec2<f32>(0.0, icon_size * 0.5), icon_size * 0.12);
        let stem = icon_box_sdf(info + vec2<f32>(0.0, -icon_size * 0.15), vec2<f32>(icon_size * 0.1, icon_size * 0.35), 0.0);
        d = min(circle, min(dot, stem));
    } else if btn_index == BTN_WATCHED {
        let p = local_p / icon_size;
        let joint = vec2<f32>(-0.20, -0.53);
        let left = sd_segment(p, vec2<f32>(-0.80, 0.07), joint);
        let right = sd_segment(p, joint, vec2<f32>(0.83, 0.55));
        d = (min(left, right) - 0.13) * icon_size;
    } else if btn_index == BTN_SAVE {
        // Use a bookmark silhouette for Save. Mirror the two sides.
        let p = vec2<f32>(abs(local_p.x), local_p.y) / icon_size;
        let a = vec2<f32>(0.0, 0.86);
        let b = vec2<f32>(0.64, 0.86);
        let c = vec2<f32>(0.64, -0.86);
        let tip = vec2<f32>(0.0, -0.48);
        let line = min(sd_segment(p, a, b), min(sd_segment(p, b, c), sd_segment(p, c, tip)));
        d = (line - 0.11) * icon_size;
    } else if btn_index == BTN_CONNECTIONS {
        d = connections_path_distance(local_p / icon_size) * icon_size;
    }

    let aa = max(0.001, fwidth(d));
    return 1.0 - smoothstep(-0.45 * aa, 0.65 * aa, d);
}

fn offers_button(input: VertexOutput, row: i32) -> bool {
    return row >= 0 && (input.unavailable & (1u << u32(row))) == 0u;
}

// Pointer and keyboard share the actual button boundaries during the
// flip. The matte limits the effect of the underlying artwork on contrast.
fn poster_menu(input: VertexOutput, art: vec3<f32>) -> vec3<f32> {
    let pos = input.local_pos;
    let aspect = input.aspect_ratio;
    let row = get_button_index(pos);
    let enabled = offers_button(input, row);
    let hovered = enabled && row == get_button_index(input.mouse_pos);
    let selected = enabled && row == i32(round(input.selected_button));
    let pressed = hovered && input.desktop > 1.5;
    let controller = input.desktop < 0.5;
    // The chosen accent, which batch_state.rs makes light enough for the menu.
    let accent = input.progress_color;
    let copper = vec3<f32>(0.4735, 0.1946, 0.0865);
    let white = vec3<f32>(0.89, 0.90, 0.84);
    let quiet = vec3<f32>(0.13, 0.17, 0.19);
    let dark = vec3<f32>(0.0030, 0.0056, 0.0086);
    let px = max(fwidth(pos.y), 0.0001);
    // The rows reach the edges of the card, with a line between them. The
    // first and the last one share its round corners.
    let local = vec2<f32>((pos.x - 0.5) * aspect, pos.y - (f32(row) + 0.5) * BUTTON_HEIGHT);
    let edge = max(
        icon_box_sdf(local, vec2<f32>(0.5 * aspect, BUTTON_HEIGHT * 0.5), 0.0),
        rounded_rect_sdf_aspect(pos, input.corner_radius_normalized, aspect),
    );
    var color = mix(vec3<f32>(0.005, 0.012, 0.016), art, 0.024);
    // The tones of the square controls, in linear light. From the couch the
    // row that the remote is on has to stand out more, so it is filled.
    let remote_focus = controller && selected;
    if remote_focus {
        color = accent;
    } else if pressed {
        color = vec3<f32>(0.0242, 0.0648, 0.0844);
    } else if selected {
        color = vec3<f32>(0.0144, 0.0356, 0.0467);
    } else if hovered {
        color = vec3<f32>(0.0110, 0.0262, 0.0369);
    }
    let last = row == NUM_BUTTONS - 1;
    if !last && f32(row + 1) * BUTTON_HEIGHT - pos.y < px {
        color = vec3<f32>(0.0159, 0.0319, 0.0437);
    }
    if selected && !controller {
        let outline = 1.0 - smoothstep(1.5 * px, 2.5 * px, abs(edge));
        color = mix(color, accent, outline);
    }
    let label_color = select(select(quiet, white, enabled), dark, remote_focus);
    let colored = enabled && !remote_focus && (row == BTN_PLAY || row == BTN_CONNECTIONS);
    let icon_color = select(label_color, select(accent, copper, row == BTN_PLAY), colored);
    let symbol = render_icon(pos, row, select(0.032, 0.037, controller), aspect);
    let label = render_atlas_label(pos, row, select(0.048, 0.055, controller), aspect);
    color = mix(color, icon_color, symbol);
    return mix(color, label_color, label);
}

@fragment
fn fs_main_back(input: VertexOutput) -> @location(0) vec4<f32> {
    let pos = input.local_pos;
    let aspect = input.aspect_ratio;

    // Sample texture for background or use theme color
    let uv = input.tex_coord;
    let uv_oob = any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0));
    var bg_rgb: vec3<f32>;

    if uv_oob {
        bg_rgb = input.theme_color;
    } else {
        let sampled = textureSample(atlas_texture, atlas_sampler, uv, i32(input.layer));
        let tex_rgb = sampled.rgb;
        bg_rgb = select(srgb_to_linear(tex_rgb), tex_rgb, globals.atlas_is_srgb > 0.5);
    }

    // Frosted glass effect: dim and desaturate
    let luminance = dot(bg_rgb, vec3<f32>(0.299, 0.587, 0.114));
    let desaturated = mix(bg_rgb, vec3<f32>(luminance), 0.6);

    // Outer card rounded rect - use aspect-corrected SDF for uniform border
    let card_dist = rounded_rect_sdf_aspect(pos, input.corner_radius_normalized, aspect);
    let card_aa = max(1e-3, fwidth(card_dist));
    let card_coverage = 1.0 - smoothstep(0.0, card_aa, card_dist);

    // Keep controls legible even when the front artwork is transparent.
    let final_rgb = poster_menu(input, desaturated);
    let final_alpha = 1.0;

    // Apply card coverage and opacity
    var final_color = to_premul(vec4<f32>(final_rgb, final_alpha)) * (card_coverage * input.opacity);

    // Card outer border (accent color) - thin line exactly at the edge
    let border_aa = max(1e-3, fwidth(card_dist));
    let border_thickness = border_aa * 1.5; // ~1.5 pixels
    // Border is centered on the edge (dist = 0), extending slightly in and out
    let border_alpha = smoothstep(border_thickness, 0.0, abs(card_dist)) * card_coverage;
    if border_alpha > 0.01 {
        let border_rgb = select(input.progress_color, vec3<f32>(0.11, 0.16, 0.18), input.desktop > 0.5);
        let border_pm = vec4<f32>(border_rgb * border_alpha, border_alpha);
        final_color = over(border_pm, final_color);
    }

    // Un-premultiply and convert color space
    if final_color.a > 0.0001 {
        final_color = vec4<f32>(final_color.rgb / final_color.a, final_color.a);
    }
    if globals.target_is_srgb <= 0.5 {
        final_color = vec4<f32>(linear_to_srgb(final_color.rgb), final_color.a);
    }
    return final_color;
}
