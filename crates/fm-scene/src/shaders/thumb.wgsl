//!include color
//!include quad

const KIND_PLATE: u32 = 0u;

struct ThumbTarget {
    size: vec2<f32>, // in pixels
    edge: f32,       // side of a layer in texels
}

@group(0) @binding(0) var<uniform> target_info: ThumbTarget;
@group(0) @binding(1) var page: texture_2d_array<f32>;
@group(0) @binding(2) var linear_clamp: sampler;

struct Thumb {
    @location(0) dst: vec4<f32>,   // left, top, right, bottom in pixels
    @location(1) uv: vec4<f32>,    // the same in texels
    @location(2) color: vec4<f32>, // of the plate, encoded with straight alpha
    @location(3) about: vec4<f32>, // layer, radius, opacity, kind
}

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) dst: vec4<f32>,
    @location(1) @interpolate(flat) uv: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) about: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, thumb: Thumb) -> Varying {
    let first = floor(thumb.dst.xy);
    let last = ceil(thumb.dst.zw);
    let at = mix(first, last, quad_corner(vertex)) / target_info.size;
    var out: Varying;
    out.position = vec4(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
    out.dst = thumb.dst;
    out.uv = thumb.uv;
    out.color = thumb.color;
    out.about = thumb.about;
    return out;
}

// Part of the pixel around `at` that the rounded rectangle covers.
fn rounded_coverage(at: vec2<f32>, area: vec4<f32>, radius: f32) -> f32 {
    let box_part = clamp(min(at + 0.5, area.zw) - max(at - 0.5, area.xy), vec2(0.0), vec2(1.0));
    if radius <= 0.0 {
        return box_part.x * box_part.y;
    }
    let half_size = (area.zw - area.xy) * 0.5;
    let beyond = abs(at - area.xy - half_size) - half_size + radius;
    let outside = length(max(beyond, vec2(0.0))) + min(max(beyond.x, beyond.y), 0.0) - radius;
    return clamp(0.5 - outside, 0.0, 1.0);
}

// Never mixes in what lies beside the picture in its layer.
fn sample_page(area: vec4<f32>, texel: vec2<f32>, layer: i32) -> vec4<f32> {
    let uv = clamp(texel, area.xy + 0.5, area.zw - 0.5) / target_info.edge;
    return textureSampleLevel(page, linear_clamp, uv, layer, 0.0);
}

// The layer blends encoded, premultiplied values, as egui does.
@fragment
fn fs_main(in: Varying) -> @location(0) vec4<f32> {
    let at = in.position.xy;
    let coverage = rounded_coverage(at, in.dst, in.about.y) * in.about.z;
    let part = clamp((at - in.dst.xy) / (in.dst.zw - in.dst.xy), vec2(0.0), vec2(1.0));
    let texel = mix(in.uv.xy, in.uv.zw, part);
    // A page has one level. Four samples between the texels take in up to 4 x 4 of them.
    let ratio = (in.uv.zw - in.uv.xy) / (in.dst.zw - in.dst.xy);
    let spread = clamp((ratio - 1.0) / 3.0, vec2(0.0), vec2(1.0));
    let layer = i32(in.about.x);
    var color = sample_page(in.uv, texel - spread, layer);
    color += sample_page(in.uv, texel + spread, layer);
    color += sample_page(in.uv, texel + vec2(spread.x, -spread.y), layer);
    color += sample_page(in.uv, texel + vec2(-spread.x, spread.y), layer);
    color *= 0.25;
    if u32(in.about.w) == KIND_PLATE {
        return vec4(in.color.rgb * in.color.a, in.color.a) * coverage;
    }
    let encoded = srgb_encode(color.rgb / max(color.a, 0.00001));
    return vec4(encoded * color.a, color.a) * coverage;
}
