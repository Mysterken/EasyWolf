// crates/wolf-render/src/gpu/shaders/effect.wgsl
//
// Full-screen effects over the frame drawn so far: each reads the source target with textureLoad
// and writes the next target, in the CPU passes' integer arithmetic (tone.rs, transition.rs). The alpha channel passes through unchanged, as on the CPU.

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

// Screen tone: `min(value * factor / 255 + add, 255)`, `a.xyz` the factors
// `max(min(offset, 0) + 255, 0)`, `b.xyz` the adds `clamp(offset, 0, 255)`.
@fragment
fn fs_tone(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let color = load(source, pixel(position));
    let factor = vec3<u32>(max(params.a.xyz, vec3<i32>(0)));
    let add = vec3<u32>(max(params.b.xyz, vec3<i32>(0)));
    let rgb = min(color.rgb * factor / vec3<u32>(255u) + add, vec3<u32>(255u));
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

// The pixel of a `frozen_size` frame that lies under pixel `at` of a `size` target: `at` itself
// when they are as large, the frozen frame stretched over the target otherwise.
fn frozen_pixel(at: vec2<i32>, size: vec2<i32>, frozen_size: vec2<i32>) -> vec2<i32> {
    return min(at * frozen_size / max(size, vec2<i32>(1)), frozen_size - 1);
}

// Plain transition: the frozen frame at `a.x` over the target.
@fragment
fn fs_transition(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = pixel(position);
    let color = load(source, at);
    let size = vec2<i32>(textureDimensions(source));
    let frozen_at = frozen_pixel(at, size, vec2<i32>(textureDimensions(frozen)));
    let alpha = u32(params.a.x);
    let rgb = div_255(load(frozen, frozen_at).rgb * alpha + color.rgb * (255u - alpha));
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
    let size = vec2<i32>(textureDimensions(source));
    let rule_size = params.b.zw;
    let rule_at = min(at * rule_size / max(size, vec2<i32>(1)), rule_size - 1);
    let value = i32(to_byte(textureLoad(masks, params.b.xy + rule_at, 0).r));
    let coverage = rule_coverage(255 - params.a.x, value);
    if coverage == 0u {
        return store(color);
    }
    let frozen_at = frozen_pixel(at, size, vec2<i32>(textureDimensions(frozen)));
    let rgb = div_255(load(frozen, frozen_at).rgb * coverage + color.rgb * (255u - coverage));
    return store(vec4<u32>(rgb, color.a));
}

// FrameBuffer::upscale_into: pixel (x, y) of the target is pixel (x / a.x, y / a.x) of the source,
// passed through untouched.
@fragment
fn fs_upscale(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let factor = max(params.a.x, 1);
    return textureLoad(source, pixel(position) / vec2<i32>(factor), 0);
}
