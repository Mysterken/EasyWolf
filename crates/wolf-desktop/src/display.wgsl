// crates/wolf-desktop/src/display.wgsl
// Scales the game frame into the window: a fullscreen triangle whose fragments
// inside `display_rect` sample the frame, and whose margins are black.

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
};

struct DisplayUniforms {
    // The letterboxed image in window pixels: x, y, width, height.
    display_rect: vec4<f32>,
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
    let color = textureSampleLevel(fb_texture, fb_sampler, local / extent, 0.0);
    // The window is opaque; the frame's own alpha was dropped by the softbuffer
    // path too.
    return vec4<f32>(color.rgb, 1.0);
}
