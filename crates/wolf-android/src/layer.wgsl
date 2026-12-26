// Draws the window-sized overlay layer (the settings modal, the diagnostic badge, the gear) over
// what the frame pass drew: premultiplied RGBA from the layer's texture (each color already
// multiplied by its alpha), blended with `One, OneMinusSrcAlpha` in the target's own encoding, as
// the softbuffer path blends.

struct HudUniforms {
    // The layer's place on the target: x, y, width, height in pixels.
    rect: vec4<f32>,
    // The target's width and height.
    target_size: vec2<f32>,
    padding: vec2<f32>,
    // A drawer on its way: the first column drawn (x), how far right of its place it is drawn
    // (y), and the alpha of the black over the whole target (z). All 0 for a layer drawn as it is.
    slide: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: HudUniforms;
// Four bytes per pixel, `Rgba8Unorm`: red, green, blue and coverage.
@group(0) @binding(1) var layer: texture_2d<f32>;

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
    let at = position.xy - u.rect.xy - vec2<f32>(u.slide.y, 0.0);
    var texel = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    if at.x >= u.slide.x {
        let last = vec2<u32>(u.rect.zw) - vec2<u32>(1u, 1u);
        texel = textureLoad(layer, min(vec2<u32>(at), last), 0);
    }
    // The dimming lies under the layer.
    return texel + vec4<f32>(0.0, 0.0, 0.0, u.slide.z * (1.0 - texel.a));
}
