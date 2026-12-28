//!include display
//!include quad

const FILTER_EXACT: u32 = 0u;
const FILTER_MIPS: u32 = 1u;

const CHECKER_SIDE: f32 = 8.0;
const GRID_STRENGTH: f32 = 0.24;

struct Draw {
    to_working: mat3x3<f32>, // primaries of the picture to linear Rec.2020
    bounds: vec4<f32>,       // the pixels to touch: top left corner and size in clip space
    even: vec4<f32>,         // sRGB colours of the squares behind transparent pixels
    odd: vec4<f32>,
    anchor: vec2<f32>,       // corner of the viewport in physical pixels
    // The texel at the anchor is `base + start`. In two parts, since f32 is too coarse for the
    // place inside a texel of a wide picture.
    start: vec2<f32>,
    right: vec2<f32>,        // change in texels per physical pixel
    down: vec2<f32>,
    zoom: vec2<f32>,         // physical pixels per texel along the axes of the texture
    base: vec2<i32>,
    filter_mode: u32,        // 0: one texel, 1: mips, 2: enlarged
    lod: f32,
    sharp: f32,              // 0: Catmull-Rom, 1: square pixels
    grid: f32,               // strength of the lines between pixels
    has_alpha: u32,          // premultiplied
    dither: f32,             // one step of the target
    is_hdr: u32,             // light above SDR white
}

@group(1) @binding(0) var<uniform> draw: Draw;
@group(1) @binding(1) var picture: texture_2d<f32>;
@group(1) @binding(2) var linear_clamp: sampler;

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    return vec4(draw.bounds.xy + quad_corner(vertex) * draw.bounds.zw, 0.0, 1.0);
}

fn texel_at(offset: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(picture)) - 1;
    return textureLoad(picture, clamp(draw.base + offset, vec2(0), last), 0);
}

// Catmull-Rom from nine linear samples: the two middle texels of each axis share one.
fn sample_smooth(at: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    let first = floor(at - 0.5);
    let f = at - 0.5 - first;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let centre = vec2<f32>(draw.base) + first + 0.5;
    var weights = array(w0, w1 + w2, w3);
    var places = array(centre - 1.0, centre + w2 / (w1 + w2), centre + 2.0);
    var sum = vec4(0.0);
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            let uv = vec2(places[x].x, places[y].y) / size;
            sum += textureSampleLevel(picture, linear_clamp, uv, 0.0) * weights[x].x * weights[y].y;
        }
    }
    // The filter overshoots at hard edges.
    return vec4(max(sum.rgb, vec3(0.0)), clamp(sum.a, 0.0, 1.0));
}

// Only the pixel on the border of two texels mixes them. Exact loads, because the samplers of some
// GPUs know only 256 places between two texels.
fn sample_sharp(at: vec2<f32>) -> vec4<f32> {
    let first = floor(at - 0.5);
    let part = clamp((at - 1.0 - first) * draw.zoom + 0.5, vec2(0.0), vec2(1.0));
    let corner = vec2<i32>(first);
    let top = mix(texel_at(corner), texel_at(corner + vec2(1, 0)), part.x);
    let below = mix(texel_at(corner + vec2(0, 1)), texel_at(corner + vec2(1, 1)), part.x);
    return mix(top, below, part.y);
}

fn sample_picture(at: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    if draw.filter_mode == FILTER_EXACT {
        return texel_at(vec2<i32>(floor(at)));
    }
    if draw.filter_mode == FILTER_MIPS {
        let uv = (vec2<f32>(draw.base) + at) / size;
        return textureSampleLevel(picture, linear_clamp, uv, draw.lod);
    }
    if draw.sharp <= 0.0 {
        return sample_smooth(at, size);
    }
    if draw.sharp >= 1.0 {
        return sample_sharp(at);
    }
    return mix(sample_smooth(at, size), sample_sharp(at), draw.sharp);
}

// A dark line at the left and top edge of each texel, as seen on screen, and a light one beside it.
fn add_grid(color: vec3<f32>, at: vec2<f32>) -> vec3<f32> {
    let part = fract(at);
    let from_edge = select(1.0 - part, part, draw.right + draw.down >= vec2(0.0)) * draw.zoom;
    let nearest = min(from_edge.x, from_edge.y);
    if nearest >= 2.0 {
        return color;
    }
    // Mixed as on a display without HDR, so that both lines are equally strong to the eye.
    let line = select(1.0, 0.0, nearest < 1.0);
    return srgb_decode(mix(srgb_encode(color), vec3(line), GRID_STRENGTH * draw.grid));
}

// Interleaved gradient noise, -0.5 to 0.5.
fn noise(at: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(floor(at), vec2(0.06711056, 0.00583715)))) - 0.5;
}

// The target blends encoded, premultiplied values.
@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let from_corner = position.xy - draw.anchor;
    let at = draw.start + from_corner.x * draw.right + from_corner.y * draw.down;
    let size = vec2<f32>(textureDimensions(picture));
    let base = vec2<f32>(draw.base);
    let inside = clamp(min(base + at, size - base - at) * draw.zoom + 0.5, vec2(0.0), vec2(1.0));

    let texel = sample_picture(at, size);
    var color = draw.to_working * texel.rgb;
    if draw.is_hdr == 1u {
        color = roll_off(color / max(texel.a, 0.00001)) * texel.a;
    }
    if draw.has_alpha == 1u {
        let square = vec2<i32>(floor(from_corner / CHECKER_SIDE));
        let behind = select(draw.even, draw.odd, ((square.x + square.y) & 1) == 1);
        color += srgb_to_rec2020(srgb_decode(behind.rgb)) * (1.0 - texel.a);
    }
    if draw.grid > 0.0 {
        color = add_grid(color, at);
    }
    let encoded = encode_display(color) + noise(position.xy) * draw.dither;
    return vec4(encoded, 1.0) * inside.x * inside.y;
}
