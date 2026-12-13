
// The quads of the atlases: an RGBA texel, or a mask texel's coverage painted with its color.

// The draw call's atlas page (or standalone texture) of each atlas.
@group(1) @binding(0) var colors: texture_2d<f32>;
@group(1) @binding(1) var masks: texture_2d<f32>;

// The texel at `at` of the quad's texture, which lies at `input.texture.xy` of its page.
fn source_texel(input: VertexOut, at: vec2<u32>) -> vec4<u32> {
    let page = vec2<i32>(input.texture.xy + at);
    if (input.flags.x & MASK) != 0u {
        let coverage = to_byte(textureLoad(masks, page, 0).r);
        let rgb = input.flags.z;
        return vec4<u32>((rgb >> 16u) & 255u, (rgb >> 8u) & 255u, rgb & 255u, coverage);
    }
    return to_bytes(textureLoad(colors, page, 0));
}
