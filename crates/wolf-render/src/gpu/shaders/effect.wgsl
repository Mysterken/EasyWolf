// crates/wolf-render/src/gpu/shaders/effect.wgsl
//
// Full-screen effects over the frame drawn so far: each reads the source target with textureLoad
// and writes the next target, in the CPU passes' integer arithmetic (tone.rs, transition.rs,
// zoom.rs). The alpha channel passes through unchanged, as on the CPU.

struct Params {
    a: vec4<i32>,
    b: vec4<i32>,
    c: vec4<i32>,
    d: vec4<i32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var frozen: texture_2d<f32>;
@group(0) @binding(3) var masks: texture_2d<f32>;

// One triangle covering the target.
@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vertex << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vertex & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn to_byte(value: f32) -> u32 {
    return u32(round(clamp(value, 0.0, 1.0) * 255.0));
}

fn load(texture: texture_2d<f32>, at: vec2<i32>) -> vec4<u32> {
    let c = textureLoad(texture, at, 0);
    return vec4<u32>(to_byte(c.r), to_byte(c.g), to_byte(c.b), to_byte(c.a));
}

fn store(color: vec4<u32>) -> vec4<f32> {
    return vec4<f32>(color) / 255.0;
}

fn div_255(x: vec3<u32>) -> vec3<u32> {
    return (x + vec3<u32>(1u) + (x >> vec3<u32>(8u))) >> vec3<u32>(8u);
}

fn pixel(position: vec4<f32>) -> vec2<i32> {
    return vec2<i32>(floor(position.xy));
}

// Screen tone: `min(value * factor / 255, 255)`, `a.xyz` the factors `max(offset + 255, 0)`.
@fragment
fn fs_tone(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let color = load(source, pixel(position));
    let factor = vec3<u32>(max(params.a.xyz, vec3<i32>(0)));
    let rgb = min(color.rgb * factor / vec3<u32>(255u), vec3<u32>(255u));
    return store(vec4<u32>(rgb, color.a));
}

// Screen flash: `(flash * a + value * (255 - a)) / 255`, `a.xyz` the color, `a.w` its alpha.
@fragment
fn fs_flash(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let color = load(source, pixel(position));
    let alpha = u32(params.a.w);
    let rgb = (vec3<u32>(params.a.xyz) * alpha + color.rgb * (255u - alpha)) / vec3<u32>(255u);
    return store(vec4<u32>(rgb, color.a));
}

// Plain transition: the frozen frame at `a.x` over the target, where both have pixels.
@fragment
fn fs_transition(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = pixel(position);
    let color = load(source, at);
    let size = vec2<i32>(textureDimensions(frozen));
    if any(at >= size) {
        return store(color);
    }
    let alpha = u32(params.a.x);
    let rgb = div_255(load(frozen, at).rgb * alpha + color.rgb * (255u - alpha));
    return store(vec4<u32>(rgb, color.a));
}

// transition.rs's rule_coverage: how much of the frozen frame shows at a rule value.
fn rule_coverage(border: i32, value: i32) -> u32 {
    let c = 1280 - border * 1280 / 255;
    var offset: i32;
    if c < 1024 {
        offset = -(255 - c * 255 / 1024);
    } else {
        offset = (c - 1024) * 64 / 256;
    }
    return u32(clamp((value + offset) * 4, 0, 255));
}

// Rule wipe: `a.x` the alpha; the rule mask at `b.xy` of the bound mask page, `b.zw` its size.
@fragment
fn fs_rule(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = pixel(position);
    let color = load(source, at);
    let shared_size = min(vec2<i32>(textureDimensions(source)), vec2<i32>(textureDimensions(frozen)));
    if any(at >= shared_size) {
        return store(color);
    }
    let rule_size = params.b.zw;
    let rule_at = min(at * rule_size / shared_size, rule_size - 1);
    let value = i32(to_byte(textureLoad(masks, params.b.xy + rule_at, 0).r));
    let coverage = rule_coverage(255 - params.a.x, value);
    if coverage == 0u {
        return store(color);
    }
    let rgb = div_255(load(frozen, at).rgb * coverage + color.rgb * (255u - coverage));
    return store(vec4<u32>(rgb, color.a));
}

fn div_floor(a: i32, b: i32) -> i32 {
    let q = a / b;
    return select(q, q - 1, (a % b) != 0 && a < 0);
}

// zoom.rs's zoom_taps: the two source indices and the weight of the second (`z`, 0..=256) that
// destination pixel `d` blends under a zoom of `percent` around `c`; `w < 0` past the layer.
fn zoom_tap(d: i32, c: i32, len: i32, percent: i32) -> vec4<i32> {
    let centered = 2 * c * percent + (2 * d + 1 - 2 * c) * 100;
    let denominator = 2 * percent;
    if centered < 0 || centered >= len * denominator {
        return vec4<i32>(0, 0, 0, -1);
    }
    let shifted = centered - percent;
    let first = div_floor(shifted, denominator);
    let weight = (shifted - first * denominator) * 256 / denominator;
    return vec4<i32>(clamp(first, 0, len - 1), clamp(first + 1, 0, len - 1), weight, 0);
}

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

// Map zoom: `a.xy` the center, `a.z` the percentage (>= 1), `a.w` 1 for bilinear, `b` the
// outside color.
@fragment
fn fs_zoom(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = pixel(position);
    // The scene's size when it fills only the top-left of the target (`c.yz`), else the target's.
    var size = vec2<i32>(textureDimensions(source));
    if params.c.y > 0 && params.c.z > 0 {
        size = params.c.yz;
    }
    let center = params.a.xy;
    let percent = max(params.a.z, 1);
    let outside = vec4<u32>(params.b);
    if params.a.w == 0 {
        // The source pixel `c + floor((d - c) * 100 / z)`.
        let unzoomed = center + vec2<i32>(
            div_floor((at.x - center.x) * 100, percent),
            div_floor((at.y - center.y) * 100, percent),
        );
        if any(unzoomed < vec2<i32>(0)) || any(unzoomed >= size) {
            return store(outside);
        }
        return store(load(source, unzoomed));
    }
    let column = zoom_tap(at.x, center.x, size.x, percent);
    let row = zoom_tap(at.y, center.y, size.y, percent);
    if column.w < 0 || row.w < 0 {
        return store(outside);
    }
    // A layer (`c.x` set) holds premultiplied colors: its taps are mixed straight, as the CPU
    // mixes its straight-alpha layer, and the mix premultiplied again.
    let layer = params.c.x != 0;
    let mixed = mix_bilinear(
        straight(load(source, vec2<i32>(column.x, row.x)), layer),
        straight(load(source, vec2<i32>(column.y, row.x)), layer),
        straight(load(source, vec2<i32>(column.x, row.y)), layer),
        straight(load(source, vec2<i32>(column.y, row.y)), layer),
        vec2<u32>(u32(column.z), u32(row.z)),
    );
    if layer {
        return store(premultiplied(mixed));
    }
    return store(mixed);
}

// A premultiplied color made straight (Color::unpremultiplied) when `layer`, else as it is.
fn straight(color: vec4<u32>, layer: bool) -> vec4<u32> {
    if !layer || color.a == 255u {
        return color;
    }
    if color.a == 0u {
        return vec4<u32>(0u);
    }
    let rgb = min((color.rgb * 255u + vec3<u32>(color.a / 2u)) / vec3<u32>(color.a), vec3<u32>(255u));
    return vec4<u32>(rgb, color.a);
}

// A straight color premultiplied (Color::premultiplied).
fn premultiplied(color: vec4<u32>) -> vec4<u32> {
    return vec4<u32>((color.rgb * color.a + vec3<u32>(127u)) / vec3<u32>(255u), color.a);
}

// FrameBuffer::upscale_into: pixel (x, y) of the target is pixel (x / a.x, y / a.x) of the source,
// passed through untouched.
@fragment
fn fs_upscale(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let factor = max(params.a.x, 1);
    return textureLoad(source, pixel(position) / vec2<i32>(factor), 0);
}
