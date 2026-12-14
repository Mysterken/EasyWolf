// Draws the game frame (or the launcher's screen) into the viewport of the
// target: a quad over the viewport whose pixels read the texel the softbuffer
// blit would have copied there, `x * source / width` in whole numbers, or with
// the bilinear filter when the player asks for smoothing. The margins are not
// drawn: the pass clears them to black.

struct FrameUniforms {
    // The picture's place on the target: x, y, width, height in pixels.
    viewport: vec4<u32>,
    // The texture's width and height.
    source: vec2<u32>,
    // The target's width and height.
    target_size: vec2<u32>,
    // 0: the texel the CPU blit copies. 1: the texture sampled with the sampler (bilinear).
    // 2: sharp bilinear. 3: CRT. 4: LCD grid.
    sampling: u32,
    // 0: the texture holds blue, green, red (the CPU frame's packing); 1: red, green, blue (a
    // frame the scene renderer drew, copied in VRAM).
    channels: u32,
    // The scene's size in the game's own pixels, which the retro filters follow: a frame drawn
    // at the display's resolution holds more texels than that. 0 for the texture's size.
    logical_source: vec2<u32>,
};

@group(0) @binding(0) var<uniform> u: FrameUniforms;
// The bytes of softbuffer's 0x00RRGGBB pixels: the texture's red is the
// picture's blue.
@group(0) @binding(1) var pixels: texture_2d<f32>;
// Bilinear, clamped to the picture's edge; read when `sampling` is 1, 2 or 3.
@group(0) @binding(2) var smp: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let rect = vec4<f32>(u.viewport);
    let size = vec2<f32>(u.target_size);
    let p = rect.xy + corners[index] * rect.zw;
    var out: VertexOutput;
    out.position = vec4<f32>(p.x / size.x * 2.0 - 1.0, 1.0 - p.y / size.y * 2.0, 0.0, 1.0);
    return out;
}

// The texel the CPU blit copies to a viewport pixel, as whole numbers.
// A texel's color whatever order its texture holds the channels in.
fn texel_rgb(c: vec4<f32>) -> vec3<f32> {
    if (u.channels == 1u) {
        return c.rgb;
    }
    return vec3<f32>(c.b, c.g, c.r);
}

fn nearest_texel(local: vec2<u32>) -> vec3<f32> {
    let last = u.source - vec2<u32>(1u, 1u);
    let texel = min(local * u.source / u.viewport.zw, last);
    let c = textureLoad(pixels, texel, 0);
    return texel_rgb(c);
}

// How many screen pixels a texel of a `size` picture covers (at least one): the width of the
// band over which a sharp pixel is smoothed, and how strong a retro filter may be.
fn texel_scale(size: vec2<u32>) -> f32 {
    let ratio = vec2<f32>(u.viewport.zw) / vec2<f32>(size);
    return max(1.0, min(ratio.x, ratio.y));
}

// The sample point of a sharp bilinear read: the texel's center, moved toward its neighbor only
// across the seam between them, over one screen pixel's width, so the inside of a texel stays
// exactly its color and the seam is anti-aliased without blur.
fn sharp_uv(uv: vec2<f32>) -> vec2<f32> {
    let src = vec2<f32>(u.source);
    let q = uv * src - vec2<f32>(0.5, 0.5);
    let base = floor(q);
    let f = q - base;
    let s = texel_scale(u.source);
    let g = clamp((f - vec2<f32>(0.5, 0.5)) * s + vec2<f32>(0.5, 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    return (base + vec2<f32>(0.5, 0.5) + g) / src;
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    // The pixel's whole coordinates; the fragment sits at its center (x + 0.5).
    let pixel = vec2<u32>(position.xy);
    let local = pixel - min(pixel, u.viewport.xy);
    // The center of the viewport pixel, as a fraction of the picture. The levels below are
    // explicit because a branch on a uniform is not enough for implicit derivatives everywhere.
    let uv = (vec2<f32>(local) + vec2<f32>(0.5, 0.5)) / vec2<f32>(u.viewport.zw);
    let logical = select(u.source, u.logical_source, u.logical_source.x > 0u && u.logical_source.y > 0u);
    // A frame drawn at the viewport's size is already scaled (and already sharp-bilinear): it
    // is shown texel for pixel, not filtered a second time.
    if (u.sampling <= 2u && all(u.source == u.viewport.zw)) {
        return vec4<f32>(nearest_texel(local), 1.0);
    }
    if (u.sampling == 1u) {
        let s = textureSampleLevel(pixels, smp, uv, 0.0);
        return vec4<f32>(texel_rgb(s), 1.0);
    }
    if (u.sampling == 2u) {
        let s = textureSampleLevel(pixels, smp, sharp_uv(uv), 0.0);
        return vec4<f32>(texel_rgb(s), 1.0);
    }
    if (u.sampling == 3u) {
        // An arcade monitor: phosphor read with sharp texels, a scanline through the middle of
        // each source row, the red, green and blue columns of the shadow mask, and a vignette.
        let s = textureSampleLevel(pixels, smp, sharp_uv(uv), 0.0);
        var color = texel_rgb(s);
        let rows = uv.y * f32(logical.y) - 0.5;
        let scan = 0.78 + 0.22 * cos(6.2831853 * rows);
        // The effect fades in with the size of a texel, where a scanline is wider than a pixel.
        let strength = clamp(texel_scale(logical) - 1.0, 0.0, 1.0);
        var mask = vec3<f32>(0.96, 0.96, 0.96);
        mask[local.x % 3u] = 1.0;
        let centered = uv * 2.0 - vec2<f32>(1.0, 1.0);
        let vignette = 1.0 - 0.12 * dot(centered, centered);
        let shaded = color * scan * mask * vignette;
        color = mix(color, shaded, strength);
        return vec4<f32>(color, 1.0);
    }
    if (u.sampling == 4u) {
        // A handheld's LCD: crisp texels with a dark gap along the top and left of each, and a
        // warm response once a texel is wide enough for the grid to show.
        var color = nearest_texel(local);
        let cell = fract(uv * vec2<f32>(logical));
        let scale = texel_scale(logical);
        let strength = clamp(scale - 1.0, 0.0, 1.0);
        if (cell.x < 0.15 || cell.y < 0.15) {
            color = color * mix(1.0, 0.82, strength);
        }
        if (scale >= 2.0) {
            color = color * vec3<f32>(1.02, 1.0, 0.97);
        }
        return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
    }
    return vec4<f32>(nearest_texel(local), 1.0);
}
