// Textured quads: tiles, characters, shadows, pictures, glyphs and CPU-drawn layers.
//
// This is the part every quad shares. A module is this file followed by one that declares the
// textures of group 1 and `source_texel`: quad_rgba.wgsl (the atlases) or quad_yuv.wgsl (the
// planes of a planar picture).
//
// Every texel is read with textureLoad and every channel computed in integers on the 0..=255
// scale, as the CPU rasterizer does, so a quad draws the bytes the CPU draws: nearest and
// bilinear stretches pick their taps with the CPU's exact integer formulas, brightness is
// `min(value * bright / 255, 255)` (the draw brightness, its second additive pass above 255 included),
// opacity rounds as `with_opacity`, and the blend states finish Command 150's modes. The target is
// Rgba8Unorm (not sRGB) holding premultiplied alpha; over an opaque target, which a scene frame
// is, that equals the CPU's straight-alpha compositing.

struct Globals {
    target_size: vec4<f32>,
}

@group(0) @binding(0) var<uniform> globals: Globals;

const AFFINE: u32 = 1u;
const CLIP_UV: u32 = 2u;
const FLIP_X: u32 = 4u;
const FLIP_Y: u32 = 8u;
const BILINEAR: u32 = 16u;
const MASK: u32 = 32u;
const PRE_TONE: u32 = 64u;
const BANDED: u32 = 128u;
const FLOAT_AXIS: u32 = 256u;
const SHARP_BILINEAR: u32 = 512u;
const CENTRE: u32 = 2048u;
const PMA_TEX: u32 = 1024u;

struct VertexIn {
    @builtin(vertex_index) vertex: u32,
    @location(0) corners_top: vec4<f32>,
    @location(1) corners_bottom: vec4<f32>,
    @location(2) dest: vec4<i32>,
    @location(3) cell: vec4<u32>,
    @location(4) texture: vec4<u32>,
    @location(5) paint: vec4<u32>,
    @location(6) flags: vec4<u32>,
}

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    // Cell-local texel coordinates (affine quads).
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) dest: vec4<i32>,
    @location(2) @interpolate(flat) cell: vec4<u32>,
    @location(3) @interpolate(flat) texture: vec4<u32>,
    @location(4) @interpolate(flat) paint: vec4<u32>,
    @location(5) @interpolate(flat) flags: vec4<u32>,
    // The box (x, y, width, height) of a FLOAT_AXIS quad.
    @location(6) @interpolate(flat) float_dest: vec4<f32>,
}

// Corner of each of the six vertices: top-left 0, top-right 1, bottom-left 2, bottom-right 3;
// the triangles top-left / top-right / bottom-right and top-left / bottom-right / bottom-left.
fn corner_of(vertex: u32) -> u32 {
    var corners = array<u32, 6>(0u, 1u, 3u, 0u, 3u, 2u);
    return corners[vertex % 6u];
}

fn corner_position(input: VertexIn, corner: u32) -> vec2<f32> {
    if (input.flags.x & AFFINE) != 0u {
        switch corner {
            case 0u: { return input.corners_top.xy; }
            case 1u: { return input.corners_top.zw; }
            case 2u: { return input.corners_bottom.xy; }
            default: { return input.corners_bottom.zw; }
        }
    }
    if (input.flags.x & FLOAT_AXIS) != 0u {
        let box = input.corners_top;
        let fx = select(box.x, box.x + box.z, corner == 1u || corner == 3u);
        let fy = select(box.y, box.y + box.w, corner >= 2u);
        return vec2<f32>(fx, fy);
    }
    let right = f32(input.dest.x + input.dest.z);
    let bottom = f32(input.dest.y + input.dest.w);
    let x = select(f32(input.dest.x), right, corner == 1u || corner == 3u);
    let y = select(f32(input.dest.y), bottom, corner >= 2u);
    return vec2<f32>(x, y);
}

@vertex
fn vs_main(input: VertexIn) -> VertexOut {
    let corner = corner_of(input.vertex);
    let position = corner_position(input, corner);
    let size = vec2<f32>(input.cell.zw);
    let uv = vec2<f32>(
        select(0.0, size.x, corner == 1u || corner == 3u),
        select(0.0, size.y, corner >= 2u),
    );
    var out: VertexOut;
    let ndc = vec2<f32>(
        position.x / globals.target_size.x * 2.0 - 1.0,
        1.0 - position.y / globals.target_size.y * 2.0,
    );
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    out.dest = input.dest;
    out.cell = input.cell;
    out.texture = input.texture;
    out.paint = input.paint;
    out.flags = input.flags;
    out.float_dest = input.corners_top;
    return out;
}

// Set for a draw of FLOAT_AXIS quads only, none AFFINE or PRE_TONE. The other kinds' code is then
// left out of the pipeline, which a phone's graphics chip runs much faster for it.
override FLOAT_ONLY: bool = false;

fn to_byte(value: f32) -> u32 {
    return u32(round(clamp(value, 0.0, 1.0) * 255.0));
}

fn to_bytes(value: vec4<f32>) -> vec4<u32> {
    return vec4<u32>(to_byte(value.r), to_byte(value.g), to_byte(value.b), to_byte(value.a));
}

// The texel at cell-local `local`, as 0..=255 bytes; transparent past the texture's own pixels.
fn fetch(input: VertexOut, local: vec2<u32>) -> vec4<u32> {
    let at = input.cell.xy + local;
    if at.x >= input.texture.z || at.y >= input.texture.w {
        return vec4<u32>(0u);
    }
    return source_texel(input, at);
}

// `a / b` rounded toward negative infinity, for `b > 0`.
fn div_floor(a: i32, b: i32) -> i32 {
    let q = a / b;
    return select(q, q - 1, (a % b) != 0 && a < 0);
}

// The CPU's BilinearTap: destination pixel `index` of `dest` pixels over `src` source pixels maps
// its center to `(index + 0.5) * src / dest - 0.5`; the two taps (clamped to the source) and the
// weight of the second, 0..=256.
fn bilinear_tap(index: i32, dest: i32, src: i32) -> vec3<i32> {
    let numerator = (2 * index + 1) * src - dest;
    let denominator = 2 * dest;
    let first = div_floor(numerator, denominator);
    let weight = (numerator - first * denominator) * 256 / denominator;
    let last = src - 1;
    return vec3<i32>(clamp(first, 0, last), clamp(first + 1, 0, last), weight);
}

// The CPU's mix_bilinear: four taps weighted by their alpha, at the weights `w` (0..=256 each).
fn mix_bilinear(t0: vec4<u32>, t1: vec4<u32>, t2: vec4<u32>, t3: vec4<u32>, w: vec2<u32>) -> vec4<u32> {
    if all(t0 == t1) && all(t0 == t2) && all(t0 == t3) {
        return t0;
    }
    if (t0.a | t1.a | t2.a | t3.a) == 0u {
        return vec4<u32>(0u);
    }
    let w0 = (256u - w.x) * (256u - w.y);
    let w1 = w.x * (256u - w.y);
    let w2 = (256u - w.x) * w.y;
    let w3 = w.x * w.y;
    if t0.a == t1.a && t0.a == t2.a && t0.a == t3.a {
        let rgb = (w0 * t0.rgb + w1 * t1.rgb + w2 * t2.rgb + w3 * t3.rgb + vec3<u32>(32768u)) >> vec3<u32>(16u);
        return vec4<u32>(rgb, t0.a);
    }
    let a0 = w0 * t0.a;
    let a1 = w1 * t1.a;
    let a2 = w2 * t2.a;
    let a3 = w3 * t3.a;
    let alpha_sum = a0 + a1 + a2 + a3;
    if alpha_sum == 0u {
        return vec4<u32>(0u);
    }
    let sum = a0 * t0.rgb + a1 * t1.rgb + a2 * t2.rgb + a3 * t3.rgb;
    let rgb = (sum + vec3<u32>(alpha_sum / 2u)) / vec3<u32>(alpha_sum);
    return vec4<u32>(rgb, (alpha_sum + 32768u) >> 16u);
}

// The destination pixel's offset in an axis quad, mirrored on the flipped axes.
fn axis_index(input: VertexOut) -> vec2<i32> {
    let size = input.dest.zw;
    var index = clamp(vec2<i32>(floor(input.position.xy)) - input.dest.xy, vec2<i32>(0), size - 1);
    if (input.flags.x & FLIP_X) != 0u {
        index.x = size.x - 1 - index.x;
    }
    if (input.flags.x & FLIP_Y) != 0u {
        index.y = size.y - 1 - index.y;
    }
    return index;
}

fn axis_texel(input: VertexOut) -> vec4<u32> {
    let index = axis_index(input);
    let size = input.dest.zw;
    let cell = vec2<i32>(input.cell.zw);
    if (input.flags.x & BILINEAR) == 0u {
        // Column `i` reads `i * cell / size`, the CPU stretch's exact quotient, or the texel
        // under its center, `(2i + 1) * cell / (2 size)`.
        if (input.flags.x & CENTRE) != 0u {
            return tap(input, (2 * index + 1) * cell / (2 * size));
        }
        return tap(input, index * cell / size);
    }
    let tx = bilinear_tap(index.x, size.x, cell.x);
    let ty = bilinear_tap(index.y, size.y, cell.y);
    return mix_bilinear(
        tap(input, vec2<i32>(tx.x, ty.x)),
        tap(input, vec2<i32>(tx.y, ty.x)),
        tap(input, vec2<i32>(tx.x, ty.y)),
        tap(input, vec2<i32>(tx.y, ty.y)),
        vec2<u32>(vec2<i32>(tx.z, ty.z)),
    );
}

// A FLOAT_AXIS quad: the pixel center's continuous cell coordinate picks the texels.
fn float_axis_texel(input: VertexOut) -> vec4<u32> {
    let rect = input.float_dest;
    let cell_i = vec2<i32>(input.cell.zw);
    let cell_f = vec2<f32>(input.cell.zw);
    var c = (input.position.xy - rect.xy) / rect.zw * cell_f;
    if (input.flags.x & FLIP_X) != 0u {
        c.x = cell_f.x - c.x;
    }
    if (input.flags.x & FLIP_Y) != 0u {
        c.y = cell_f.y - c.y;
    }
    if (input.flags.x & (SHARP_BILINEAR | BILINEAR)) == 0u {
        return tap(input, clamp(vec2<i32>(floor(c)), vec2<i32>(0), cell_i - 1));
    }
    let q = c - vec2<f32>(0.5, 0.5);
    let base = floor(q);
    var g = q - base;
    if (input.flags.x & SHARP_BILINEAR) != 0u {
        // Each texel is a flat block; the blend spans one target pixel around its edge.
        let scale = max(vec2<f32>(1.0), rect.zw / cell_f);
        g = clamp((g - vec2<f32>(0.5, 0.5)) * scale + vec2<f32>(0.5, 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    }
    let w = vec2<u32>(round(g * 256.0));
    let i0 = clamp(vec2<i32>(base), vec2<i32>(0), cell_i - 1);
    let i1 = clamp(vec2<i32>(base) + 1, vec2<i32>(0), cell_i - 1);
    return mix_bilinear(
        tap(input, vec2<i32>(i0.x, i0.y)),
        tap(input, vec2<i32>(i1.x, i0.y)),
        tap(input, vec2<i32>(i0.x, i1.y)),
        tap(input, vec2<i32>(i1.x, i1.y)),
        w,
    );
}

// The texel at cell-local `local` of an axis quad: painted as it is read under PRE_TONE, at the
// band's opacity in the band's rows.
fn tap(input: VertexOut, local: vec2<i32>) -> vec4<u32> {
    let texel = fetch(input, vec2<u32>(local));
    if FLOAT_ONLY || (input.flags.x & PRE_TONE) == 0u {
        return texel;
    }
    var paint = input.paint;
    if (input.flags.x & BANDED) != 0u && u32(local.y) >= (input.flags.w >> 8u) {
        paint.a = input.flags.w & 255u;
    }
    return painted(input, texel, paint);
}

// The texel brightened and its alpha scaled by `paint` (transparent stays transparent). A
// PMA_TEX texel's color is first weighted by its alpha.
fn painted(input: VertexOut, texel: vec4<u32>, paint: vec4<u32>) -> vec4<u32> {
    if texel.a == 0u {
        return vec4<u32>(0u);
    }
    var color = texel.rgb;
    if (input.flags.x & PMA_TEX) != 0u {
        color = div_255(color * vec3<u32>(texel.a));
    }
    let rgb = min(color * paint.rgb / vec3<u32>(255u), vec3<u32>(255u));
    return vec4<u32>(rgb, with_opacity(texel.a, paint.a));
}

fn affine_texel(input: VertexOut) -> vec4<u32> {
    let size = vec2<f32>(input.cell.zw);
    let uv = input.uv;
    let outside = any(uv < vec2<f32>(0.0)) || any(uv >= size);
    if (input.flags.x & CLIP_UV) != 0u && outside {
        return vec4<u32>(0u);
    }
    let local = clamp(vec2<i32>(floor(uv)), vec2<i32>(0), vec2<i32>(input.cell.zw) - 1);
    return fetch(input, vec2<u32>(local));
}

// The CPU's with_opacity: `(a * opacity + 127) / 255` by shift-multiply.
fn with_opacity(alpha: u32, opacity: u32) -> u32 {
    if opacity == 255u || alpha == 0u {
        return alpha;
    }
    if alpha == 255u {
        return opacity;
    }
    let t = alpha * opacity + 128u;
    return (t + (t >> 8u)) >> 8u;
}

fn div_255(x: vec3<u32>) -> vec3<u32> {
    return (x + vec3<u32>(1u) + (x >> vec3<u32>(8u))) >> vec3<u32>(8u);
}

// The texel brightened and its alpha scaled: the color the blend receives (alpha 0 draws nothing).
fn prepared(input: VertexOut) -> vec4<u32> {
    if FLOAT_ONLY {
        return painted(input, float_axis_texel(input), input.paint);
    }
    var texel: vec4<u32>;
    if (input.flags.x & AFFINE) != 0u {
        texel = affine_texel(input);
    } else if (input.flags.x & FLOAT_AXIS) != 0u {
        texel = float_axis_texel(input);
    } else {
        texel = axis_texel(input);
    }
    if (input.flags.x & PRE_TONE) != 0u {
        return texel;
    }
    return painted(input, texel, input.paint);
}

// Source-over, premultiplied: blend state (One, OneMinusSrcAlpha) on color and alpha.
@fragment
fn fs_normal(input: VertexOut) -> @location(0) vec4<f32> {
    let color = prepared(input);
    if color.a == 0u {
        discard;
    }
    let alpha = f32(color.a) / 255.0;
    return vec4<f32>(vec3<f32>(color.rgb) / 255.0 * alpha, alpha);
}

// The weighted source `div_255(c * a)`, added (One, One) or subtracted from the target
// (ReverseSubtract); the target's alpha is kept (Zero, One).
@fragment
fn fs_weighted(input: VertexOut) -> @location(0) vec4<f32> {
    let color = prepared(input);
    if color.a == 0u {
        discard;
    }
    let weighted = div_255(color.rgb * vec3<u32>(color.a));
    return vec4<f32>(vec3<f32>(weighted) / 255.0, 0.0);
}

// Multiply: the target times `255 - a + div_255(c * a)` (blend factors Zero, Src), toward
// `target * c / 255` by the texel's alpha; the target's alpha is kept.
@fragment
fn fs_multiply(input: VertexOut) -> @location(0) vec4<f32> {
    let color = prepared(input);
    if color.a == 0u {
        discard;
    }
    let factor = vec3<u32>(255u - color.a) + div_255(color.rgb * vec3<u32>(color.a));
    return vec4<f32>(vec3<f32>(factor) / 255.0, 1.0);
}
