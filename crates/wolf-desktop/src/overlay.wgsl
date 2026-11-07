// crates/wolf-desktop/src/overlay.wgsl
// Draws the window-sized overlay layer over the game frame: a fullscreen triangle whose
// fragments read the layer texel under them. The layer is premultiplied RGBA (each color already
// multiplied by its alpha) and the pipeline blends it with `One, OneMinusSrcAlpha`.

@group(0) @binding(0) var layer: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
};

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
    let size = vec2<f32>(textureDimensions(layer));
    let at = in.position.xy;
    if (at.x >= size.x || at.y >= size.y) {
        return vec4<f32>(0.0);
    }
    return textureLoad(layer, vec2<i32>(at), 0);
}
