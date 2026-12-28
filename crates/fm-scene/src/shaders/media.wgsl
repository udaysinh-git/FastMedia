//!include display
//!include quad

const FILTER_EXACT: u32 = 0u;
const FILTER_MIPS: u32 = 1u;
const FILTER_CUBIC: u32 = 2u;

const ENCODING_SRGB: u32 = 1u;
const ENCODING_PQ: u32 = 2u;

struct Picture {
    to_working: mat3x3<f32>, // primaries of the picture to linear Rec.2020
    zoom: vec2<f32>,         // physical pixels per texel
    lod: f32,
    white: f32,              // nits of SDR white, for PQ
    encoding: u32,           // 0: the sampler returns linear light
    filter_mode: u32,        // 0: one texel, 1: mips, 2: Catmull-Rom, 3: nearest with soft edges
    has_alpha: u32,          // premultiplied
    is_hdr: u32,             // light above SDR white
}

struct MediaDraw {
    picture: Picture,
    next: Picture,
    dst: vec4<f32>,    // left, top, right, bottom in physical pixels
    clip: vec4<f32>,
    bounds: vec4<f32>, // the pixels to touch: top left corner and size in clip space
    uv_origin: vec2<f32>,
    uv_right: vec2<f32>, // change of uv along the width of dst
    uv_down: vec2<f32>,
    next_origin: vec2<f32>,
    next_right: vec2<f32>,
    next_down: vec2<f32>,
    radius: f32,
    opacity: f32,
    amount: f32,       // of the cross fade
}

@group(1) @binding(0) var<uniform> draw: MediaDraw;
@group(1) @binding(1) var picture: texture_2d<f32>;
@group(1) @binding(2) var next_picture: texture_2d<f32>;
@group(1) @binding(3) var linear_clamp: sampler;

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    return vec4(draw.bounds.xy + quad_corner(vertex) * draw.bounds.zw, 0.0, 1.0);
}

// Part of the pixel around `at` that the rectangle covers.
fn box_coverage(at: vec2<f32>, area: vec4<f32>) -> f32 {
    let covered = clamp(min(at + 0.5, area.zw) - max(at - 0.5, area.xy), vec2(0.0), vec2(1.0));
    return covered.x * covered.y;
}

fn clip_coverage(at: vec2<f32>) -> f32 {
    if draw.radius <= 0.0 {
        return box_coverage(at, draw.clip);
    }
    let half_size = (draw.clip.zw - draw.clip.xy) * 0.5;
    let beyond = abs(at - draw.clip.xy - half_size) - half_size + draw.radius;
    let outside = length(max(beyond, vec2(0.0))) + min(max(beyond.x, beyond.y), 0.0) - draw.radius;
    return clamp(0.5 - outside, 0.0, 1.0);
}

// Catmull-Rom from nine linear samples: the two middle texels of each axis share one.
fn sample_cubic(source: texture_2d<f32>, at: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    let centre = floor(at - 0.5) + 0.5;
    let f = at - centre;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let p0 = (centre - 1.0) / size;
    let p12 = (centre + w2 / w12) / size;
    let p3 = (centre + 2.0) / size;
    var sum = textureSampleLevel(source, linear_clamp, vec2(p0.x, p0.y), 0.0) * w0.x * w0.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p12.x, p0.y), 0.0) * w12.x * w0.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p3.x, p0.y), 0.0) * w3.x * w0.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p0.x, p12.y), 0.0) * w0.x * w12.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p12.x, p12.y), 0.0) * w12.x * w12.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p3.x, p12.y), 0.0) * w3.x * w12.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p0.x, p3.y), 0.0) * w0.x * w3.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p12.x, p3.y), 0.0) * w12.x * w3.y;
    sum += textureSampleLevel(source, linear_clamp, vec2(p3.x, p3.y), 0.0) * w3.x * w3.y;
    // The filter overshoots at hard edges.
    return vec4(max(sum.rgb, vec3(0.0)), clamp(sum.a, 0.0, 1.0));
}

// Linear light in the working space, premultiplied.
fn sample_picture(source: texture_2d<f32>, about: Picture, uv: vec2<f32>) -> vec4<f32> {
    let texels = textureDimensions(source, 0);
    let size = vec2<f32>(texels);
    let at = uv * size;
    var texel: vec4<f32>;
    if about.filter_mode == FILTER_EXACT {
        texel = textureLoad(source, clamp(vec2<i32>(floor(at)), vec2(0), vec2<i32>(texels) - 1), 0);
    } else if about.filter_mode == FILTER_MIPS {
        texel = textureSampleLevel(source, linear_clamp, uv, about.lod);
    } else if about.filter_mode == FILTER_CUBIC {
        texel = sample_cubic(source, at, size);
    } else {
        // Texel centres give the plain colour. Only the pixel on a border blends two.
        let centre = floor(at - 0.5) + 0.5;
        let part = clamp((at - centre - 0.5) * about.zoom + 0.5, vec2(0.0), vec2(1.0));
        texel = textureSampleLevel(source, linear_clamp, (centre + part) / size, 0.0);
    }
    var alpha = 1.0;
    if about.has_alpha == 1u {
        alpha = texel.a;
    }
    var rgb = texel.rgb;
    if about.encoding == ENCODING_SRGB {
        rgb = srgb_decode(rgb / max(alpha, 0.00001)) * alpha;
    } else if about.encoding == ENCODING_PQ {
        rgb = pq_decode(rgb / max(alpha, 0.00001)) / about.white * alpha;
    }
    var light = about.to_working * rgb;
    if about.is_hdr == 1u {
        light = roll_off(light / max(alpha, 0.00001)) * alpha;
    }
    return vec4(light, alpha);
}

// The target blends encoded, premultiplied values.
@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    let coverage = min(box_coverage(at, draw.dst), clip_coverage(at)) * draw.opacity;
    let part = clamp((at - draw.dst.xy) / (draw.dst.zw - draw.dst.xy), vec2(0.0), vec2(1.0));
    let uv = draw.uv_origin + part.x * draw.uv_right + part.y * draw.uv_down;
    var color = sample_picture(picture, draw.picture, uv);
    if draw.amount > 0.0 {
        let next_uv = draw.next_origin + part.x * draw.next_right + part.y * draw.next_down;
        color = mix(color, sample_picture(next_picture, draw.next, next_uv), draw.amount);
    }
    let encoded = encode_display(color.rgb / max(color.a, 0.00001));
    return vec4(encoded * color.a, color.a) * coverage;
}
