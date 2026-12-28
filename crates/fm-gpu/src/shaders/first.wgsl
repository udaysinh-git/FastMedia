//!include display
//!include quad

const ALPHA_STRAIGHT: u32 = 1u;
const ALPHA_PREMULTIPLIED: u32 = 2u;
const ALPHA_STRAIGHT_FILTERED: u32 = 3u;

const KIND_SOLID: u32 = 1u;
const KIND_HDR: u32 = 2u;

struct Draw {
    to_working: mat3x3<f32>, // primaries of the picture to linear Rec.2020
    clip: vec4<f32>,         // top left corner and size in clip space
    uv_axes: vec4<f32>,      // change of uv along the width (xy) and the height (zw)
    uv_origin: vec2<f32>,
    alpha: u32,
    kind: u32,               // 1: fill with `color` and ignore the picture, 2: light above white
    color: vec4<f32>,        // already encoded for the surface
}

@group(1) @binding(0) var<uniform> draw: Draw;
@group(1) @binding(1) var picture: texture_2d<f32>;
@group(1) @binding(2) var picture_sampler: sampler;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> Varying {
    let corner = quad_corner(vertex);
    var out: Varying;
    out.position = vec4(draw.clip.xy + corner * draw.clip.zw, 0.0, 1.0);
    out.uv = draw.uv_origin + corner.x * draw.uv_axes.xy + corner.y * draw.uv_axes.zw;
    return out;
}

fn premultiplied_texel(at: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(picture)) - 1;
    let texel = textureLoad(picture, clamp(at, vec2(0), last), 0);
    return vec4(texel.rgb * texel.a, texel.a);
}

// Bilinear with the weight of each texel's alpha, so transparent texels add no colour.
fn sample_straight(uv: vec2<f32>) -> vec4<f32> {
    let at = uv * vec2<f32>(textureDimensions(picture)) - 0.5;
    let first = vec2<i32>(floor(at));
    let part = fract(at);
    let top = mix(premultiplied_texel(first), premultiplied_texel(first + vec2(1, 0)), part.x);
    let below = mix(
        premultiplied_texel(first + vec2(0, 1)),
        premultiplied_texel(first + vec2(1, 1)),
        part.x,
    );
    return mix(top, below, part.y);
}

// The target blends encoded, premultiplied values.
@fragment
fn fs_main(in: Varying) -> @location(0) vec4<f32> {
    var texel = textureSampleLevel(picture, picture_sampler, in.uv, 0.0);
    if draw.kind == KIND_SOLID {
        return draw.color;
    }
    if draw.alpha == ALPHA_STRAIGHT_FILTERED {
        texel = sample_straight(in.uv);
    }
    var rgb = texel.rgb;
    var alpha = 1.0;
    if draw.alpha == ALPHA_STRAIGHT {
        alpha = texel.a;
    } else if draw.alpha == ALPHA_PREMULTIPLIED || draw.alpha == ALPHA_STRAIGHT_FILTERED {
        alpha = texel.a;
        rgb = rgb / max(alpha, 0.00001);
    }
    var light = draw.to_working * rgb;
    if draw.kind == KIND_HDR {
        light = roll_off(light);
    }
    return vec4(encode_display(light) * alpha, alpha);
}
