// Scales the game frame into the window: a fullscreen triangle whose fragments
// inside `display_rect` sample the frame, and whose margins are black. The frame is the game's
// own size, or already the size it is shown at when the scene renderer drew it for the display.

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
};

struct DisplayUniforms {
    // The letterboxed image in window pixels: x, y, width, height.
    display_rect: vec4<f32>,
    // x: how the frame is read: 0 nearest, 1 linear, 2 sharp bilinear, 3 CRT scanlines, 4 LCD
    // grid. The sampler is linear for 1, 2 and 3 and nearest for the others.
    sampling: vec4<u32>,
    // xy: the size of the game frame in the game's own pixels, which the scanlines and the LCD
    // grid follow; zero to take the sampled frame's size. zw: unused.
    logical_size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: DisplayUniforms;
@group(0) @binding(1) var fb_texture: texture_2d<f32>;
@group(0) @binding(2) var fb_sampler: sampler;

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    // One oversized triangle covers the window: (-1,1), (3,1), (-1,-3) in NDC.
    let x = f32((vertex_index << 1u) & 2u);
    let y = f32(vertex_index & 2u);
    out.position = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    return out;
}

// How many window pixels a texel covers (at least one): the width of the band over which a sharp
// pixel is smoothed.
fn texel_scale(extent: vec2<f32>, source: vec2<f32>) -> f32 {
    let ratio = extent / source;
    return max(1.0, min(ratio.x, ratio.y));
}

// The sample point of a sharp bilinear read: the texel's center, moved toward its neighbor only
// across the seam between them, over one window pixel's width, so the inside of a texel stays
// exactly its color and the seam is anti-aliased without blur.
fn sharp_uv(uv: vec2<f32>, source: vec2<f32>, scale: f32) -> vec2<f32> {
    let q = uv * source - vec2<f32>(0.5, 0.5);
    let base = floor(q);
    let f = q - base;
    let g = clamp((f - vec2<f32>(0.5, 0.5)) * scale + vec2<f32>(0.5, 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    return (base + vec2<f32>(0.5, 0.5) + g) / source;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let origin = uniforms.display_rect.xy;
    let extent = uniforms.display_rect.zw;
    let local = in.position.xy - origin;

    if (local.x < 0.0 || local.y < 0.0 || local.x >= extent.x || local.y >= extent.y) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    // The early return makes the control flow non-uniform, so sample an
    // explicit level (the frame has no mips) instead of using derivatives.
    let uv = local / extent;
    let source = vec2<f32>(textureDimensions(fb_texture));
    let logical = uniforms.logical_size.xy;
    let logical_source = select(source, logical, logical.x > 0.0 && logical.y > 0.0);
    // How large one of the game's own pixels is shown, which the retro effects go by.
    let scale = texel_scale(extent, logical_source);
    let mode = uniforms.sampling.x;
    // A frame already the size it is shown at is read texel for texel: smoothing it again would
    // only blur what the renderer drew sharp.
    let drawn_at_display = all(abs(extent - source) <= vec2<f32>(0.5));
    var color = vec3<f32>(0.0);
    if ((mode == 2u || mode == 3u) && !drawn_at_display) {
        let smoothed = sharp_uv(uv, source, texel_scale(extent, source));
        color = textureSampleLevel(fb_texture, fb_sampler, smoothed, 0.0).rgb;
    } else {
        color = textureSampleLevel(fb_texture, fb_sampler, uv, 0.0).rgb;
    }
    // The effects fade in with the size of a texel, where a scanline or a gap is wider than a
    // pixel; a frame shown smaller than twice its size gets none.
    let strength = clamp(scale - 1.0, 0.0, 1.0);
    if (mode == 3u) {
        // An arcade monitor: a scanline through the middle of each source row, the red, green
        // and blue columns of the shadow mask, and a vignette.
        let rows = uv.y * logical_source.y - 0.5;
        let scan = 0.78 + 0.22 * cos(6.2831853 * rows);
        var mask = vec3<f32>(0.96, 0.96, 0.96);
        let idx = u32(floor(local.x)) % 3u;
        if (idx == 0u) {
            mask.x = 1.0;
        } else if (idx == 1u) {
            mask.y = 1.0;
        } else {
            mask.z = 1.0;
        }
        let centered = uv * 2.0 - vec2<f32>(1.0, 1.0);
        let vignette = 1.0 - 0.12 * dot(centered, centered);
        color = mix(color, color * scan * mask * vignette, strength);
    } else if (mode == 4u) {
        // A handheld's LCD: a dark gap along the top and left of each texel, and a warm
        // response once a texel is wide enough for the grid to show.
        let cell = fract(uv * logical_source);
        if (cell.x < 0.15 || cell.y < 0.15) {
            color = color * mix(1.0, 0.82, strength);
        }
        if (scale >= 2.0) {
            color = color * vec3<f32>(1.02, 1.0, 0.97);
        }
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    // The window is opaque; the frame's own alpha was dropped by the softbuffer
    // path too.
    return vec4<f32>(color, 1.0);
}
