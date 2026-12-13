
// The quads of a planar 4:2:0 picture (a video frame): each texel is converted to RGB as it is
// read, so filtering, painting and blending are those of any opaque texture.

// The luma plane and the two chroma planes of half its size, each a texture of its own.
@group(1) @binding(0) var lumas: texture_2d<f32>;
@group(1) @binding(1) var blue_differences: texture_2d<f32>;
@group(1) @binding(2) var red_differences: texture_2d<f32>;

// The texel at `at` of the picture: video-range BT.601 in 8-bit fixed point, the integer formula
// of the CPU's conversion (`yuv::convert_row`).
fn source_texel(input: VertexOut, at: vec2<u32>) -> vec4<u32> {
    let half = vec2<i32>(at >> vec2<u32>(1u));
    let luma = i32(to_byte(textureLoad(lumas, vec2<i32>(at), 0).r));
    let d = i32(to_byte(textureLoad(blue_differences, half, 0).r)) - 128;
    let e = i32(to_byte(textureLoad(red_differences, half, 0).r)) - 128;
    let c = (luma - 16) * 298 + 128;
    // `>>` of a signed integer keeps the sign, as the CPU's shift does.
    let rgb = vec3<i32>(c + 409 * e, c - 100 * d - 208 * e, c + 516 * d) >> vec3<u32>(8u);
    return vec4<u32>(vec3<u32>(clamp(rgb, vec3<i32>(0), vec3<i32>(255))), 255u);
}
