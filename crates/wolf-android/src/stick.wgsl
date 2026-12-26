// Draws the virtual joystick from its shapes, discs and circles, as the CPU's canvas draws them
// (`hud.rs`): the same edge smoothing, the same order, and the same rounding of every blend to 8
// bits. The CPU blends them over black and over white and takes the gamepad's gray and coverage
// from the two; so does this, and the result is composited like a patch of its mask (`hud.wgsl`).

struct Shape {
    // The middle x and y, the radius, and the width of a circle's line (0 for a filled disc).
    place: vec4<f32>,
    // The gray and alpha of the fill, then of a disc's one-pixel rim.
    ink: vec4<u32>,
};

struct StickUniforms {
    // The square's place on the target: x, y, width, height in pixels.
    rect: vec4<f32>,
    // The target's width and height.
    target_size: vec2<f32>,
    // What every alpha is multiplied by.
    opacity: f32,
    // How many of `rim_pixels` hold a pixel.
    rim_count: u32,
    shapes: array<Shape, 8>,
    // Pixels too near a rim's inner edge for 32 bits to tell their side, told by the CPU: x in
    // bits 0 to 12, y in 13 to 25, the shape in 26 to 28, and bit 29 set for rim.
    rim_pixels: array<vec4<u32>, 8>,
};

@group(0) @binding(0) var<uniform> u: StickUniforms;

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
    // The pixel's middle, in the square's pixels.
    let at = position.xy - u.rect.xy;
    let key = u32(at.x) | (u32(at.y) << 13u);
    // The shapes this pixel's side is given for, and those it is rim of.
    var told = 0u;
    var rimmed = 0u;
    for (var n = 0u; n < u.rim_count; n++) {
        let entry = u.rim_pixels[n / 4u][n % 4u];
        if (entry & 0x03ffffffu) == key {
            let shape = 1u << ((entry >> 26u) & 7u);
            told |= shape;
            if (entry & 0x20000000u) != 0u {
                rimmed |= shape;
            }
        }
    }
    var black = 0u;
    var white = 255u;
    for (var i = 0u; i < 8u; i++) {
        let place = u.shapes[i].place;
        let ink = u.shapes[i].ink;
        let d = length(at - place.xy);
        var color = ink.xy;
        var coverage: f32;
        if place.w > 0.0 {
            coverage = place.w / 2.0 + 0.5 - abs(d - place.z);
        } else {
            coverage = place.z - d + 0.5;
            var rim = d > place.z - 1.0;
            if (told & (1u << i)) != 0u {
                rim = (rimmed & (1u << i)) != 0u;
            }
            if rim {
                color = ink.zw;
            }
        }
        if coverage <= 0.0 {
            continue;
        }
        var alpha = color.y;
        if coverage < 1.0 {
            alpha = u32(floor(f32(alpha) * coverage + 0.5));
        }
        if u.opacity != 1.0 {
            alpha = u32(min(floor(f32(alpha) * u.opacity + 0.5), 255.0));
        }
        black = (color.x * alpha + black * (255u - alpha) + 127u) / 255u;
        white = (color.x * alpha + white * (255u - alpha) + 127u) / 255u;
    }
    let gray = f32(black) / 255.0;
    let cover = f32(255u - min(white - min(black, white), 255u)) / 255.0;
    return vec4<f32>(gray, gray, gray, cover);
}
