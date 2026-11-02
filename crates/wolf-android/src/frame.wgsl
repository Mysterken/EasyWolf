// crates/wolf-android/src/frame.wgsl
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
    sampling: u32,
    // Pad the struct to the 16-byte multiple a struct holding a vec4 has.
    pad0: u32,
    pad1: u32,
    pad2: u32,
};

@group(0) @binding(0) var<uniform> u: FrameUniforms;
// The bytes of softbuffer's 0x00RRGGBB pixels: the texture's red is the
// picture's blue.
@group(0) @binding(1) var pixels: texture_2d<f32>;
// Bilinear, clamped to the picture's edge; read only when `sampling` is 1.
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

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    // The pixel's whole coordinates; the fragment sits at its center (x + 0.5).
    let pixel = vec2<u32>(position.xy);
    let local = pixel - min(pixel, u.viewport.xy);
    if (u.sampling == 1u) {
        // The center of the viewport pixel, as a fraction of the picture. The level is explicit
        // because a branch on a uniform is not enough for implicit derivatives everywhere.
        let uv = (vec2<f32>(local) + vec2<f32>(0.5, 0.5)) / vec2<f32>(u.viewport.zw);
        let s = textureSampleLevel(pixels, smp, uv, 0.0);
        return vec4<f32>(s.b, s.g, s.r, 1.0);
    }
    let last = u.source - vec2<u32>(1u, 1u);
    let texel = min(local * u.source / u.viewport.zw, last);
    let c = textureLoad(pixels, texel, 0);
    return vec4<f32>(c.b, c.g, c.r, 1.0);
}
