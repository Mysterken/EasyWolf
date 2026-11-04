// crates/wolf-android/src/hud.wgsl
// Draws one patch of the gamepad: the gray and the coverage its mask says,
// blended over what the frame pass drew (premultiplied alpha blending, in the
// target's own encoding, as the softbuffer path blends its layers of dark and
// white glass).

struct HudUniforms {
    // The patch's place on the target: x, y, width, height in pixels.
    rect: vec4<f32>,
    // The target's width and height.
    target_size: vec2<f32>,
    padding: vec2<f32>,
};

@group(0) @binding(0) var<uniform> u: HudUniforms;
// Two bytes per pixel (`Rg8Unorm`): red is the gray already multiplied by the
// coverage, green the coverage.
@group(0) @binding(1) var mask: texture_2d<f32>;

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
    let p = u.rect.xy + corners[index] * u.rect.zw;
    var out: VertexOutput;
    out.position = vec4<f32>(
        p.x / u.target_size.x * 2.0 - 1.0,
        1.0 - p.y / u.target_size.y * 2.0,
        0.0,
        1.0,
    );
    return out;
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let local = vec2<u32>(position.xy - u.rect.xy);
    let last = vec2<u32>(u.rect.zw) - vec2<u32>(1u, 1u);
    let texel = textureLoad(mask, min(local, last), 0);
    return vec4<f32>(texel.r, texel.r, texel.r, texel.g);
}
