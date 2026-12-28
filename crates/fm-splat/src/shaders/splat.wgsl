struct Frame {
    // Axes of the file to those of the camera, which looks along -Z.
    view: mat4x4<f32>,
    // In the axes of the file. Without perspective it is the way the camera looks, with w = 1.
    eye: vec4<f32>,
    // Of the target in pixels.
    size: vec2<f32>,
    // Pixels for a length of 1 at the distance 1, or at any distance without perspective.
    focal: f32,
    near: f32,
    // Splats in a row of the textures.
    columns: u32,
    // Bands of harmonics that are drawn, and that are in the texture.
    degree: u32,
    stored: u32,
    antialiased: u32,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var base: texture_2d<u32>;
@group(1) @binding(1) var harmonics: texture_2d<u32>;

struct Corner {
    @builtin(position) position: vec4<f32>,
    // 1 at the edge of the splat.
    @location(0) at: vec2<f32>,
    @location(1) color: vec4<f32>,
}

// Standard deviations from the middle of a splat to its edge, where exp(-4) is left of it.
const REACH: f32 = 2.8284271;
const REST: f32 = 0.018315639;
// Square pixels. The training widens everything by this much.
const WIDER: f32 = 0.3;
const LARGEST: f32 = 1024.0;

fn hidden() -> Corner {
    return Corner(vec4(0.0, 0.0, 2.0, 1.0), vec2(0.0), vec4(0.0));
}

fn color_part(value: u32) -> f32 {
    return f32(value & 0xffffu) / 65535.0 * 8.0 - 4.0;
}

fn scale_part(value: u32) -> f32 {
    return exp(f32(value & 0xffffu) / 65535.0 * 32.0 - 20.0);
}

// The parts w, x, y and z of the rotation.
fn turn(word: u32) -> vec4<f32> {
    let parts = vec3(f32(word >> 20u & 1023u), f32(word >> 10u & 1023u), f32(word & 1023u));
    let rest = (parts - 512.0) / (511.0 * 1.41421356);
    let largest = sqrt(max(1.0 - dot(rest, rest), 0.0));
    switch word >> 30u {
        case 0u: { return vec4(largest, rest); }
        case 1u: { return vec4(rest.x, largest, rest.yz); }
        case 2u: { return vec4(rest.xy, largest, rest.z); }
        default: { return vec4(rest, largest); }
    }
}

fn matrix_of(q: vec4<f32>) -> mat3x3<f32> {
    let w = q.x;
    let v = q.yzw;
    return mat3x3(
        1.0 - 2.0 * (v.y * v.y + v.z * v.z), 2.0 * (v.x * v.y + w * v.z), 2.0 * (v.x * v.z - w * v.y),
        2.0 * (v.x * v.y - w * v.z), 1.0 - 2.0 * (v.x * v.x + v.z * v.z), 2.0 * (v.y * v.z + w * v.x),
        2.0 * (v.x * v.z + w * v.y), 2.0 * (v.y * v.z - w * v.x), 1.0 - 2.0 * (v.x * v.x + v.y * v.y),
    );
}

// Four coefficients of three colours are in three words, a signed byte for each.
fn four(words: vec3<u32>, weights: vec4<f32>) -> vec3<f32> {
    let a = unpack4x8snorm(words.x);
    let b = unpack4x8snorm(words.y);
    let c = unpack4x8snorm(words.z);
    return a.xyz * weights.x + vec3(a.w, b.xy) * weights.y + vec3(b.zw, c.x) * weights.z + c.yzw * weights.w;
}

// What the direction from the eye adds to the colour.
fn sheen(row: u32, column: u32, d: vec3<f32>) -> vec3<f32> {
    let first = column * frame.stored;
    let squares = d * d;
    let a = textureLoad(harmonics, vec2(first, row), 0);
    var weights = vec4(-0.48860251 * d.y, 0.48860251 * d.z, -0.48860251 * d.x, 0.0);
    if frame.degree < 2u {
        return four(a.xyz, weights);
    }
    let b = textureLoad(harmonics, vec2(first + 1u, row), 0);
    weights.w = 1.0925484 * d.x * d.y;
    var sum = four(a.xyz, weights);
    sum += four(vec3(a.w, b.xy), vec4(
        -1.0925484 * d.y * d.z,
        0.31539157 * (2.0 * squares.z - squares.x - squares.y),
        -1.0925484 * d.x * d.z,
        0.5462742 * (squares.x - squares.y),
    ));
    if frame.degree < 3u {
        return sum;
    }
    let c = textureLoad(harmonics, vec2(first + 2u, row), 0);
    let low = 4.0 * squares.z - squares.x - squares.y;
    sum += four(vec3(b.zw, c.x), vec4(
        -0.59004359 * d.y * (3.0 * squares.x - squares.y),
        2.8906114 * d.x * d.y * d.z,
        -0.45704579 * d.y * low,
        0.37317633 * d.z * (2.0 * squares.z - 3.0 * squares.x - 3.0 * squares.y),
    ));
    sum += four(c.yzw, vec4(
        -0.45704579 * d.x * low,
        1.4453057 * d.z * (squares.x - squares.y),
        -0.59004359 * d.x * (squares.x - 3.0 * squares.y),
        0.0,
    ));
    return sum;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @location(0) splat: u32) -> Corner {
    let row = splat / frame.columns;
    let column = splat % frame.columns;
    let first = textureLoad(base, vec2(column * 2u, row), 0);
    let second = textureLoad(base, vec2(column * 2u + 1u, row), 0);
    let place = bitcast<vec3<f32>>(first.xyz);
    var opacity = bitcast<f32>(first.w);

    let c = (frame.view * vec4(place, 1.0)).xyz;
    let is_flat = frame.eye.w == 1.0;
    let depth = -c.z;
    if opacity <= 0.0 || (!is_flat && depth < frame.near) {
        return hidden();
    }
    // How a small step from the middle moves on screen, by the axes of the camera.
    var pixels = frame.focal;
    var slope = vec2(0.0);
    if !is_flat {
        pixels = frame.focal / depth;
        slope = c.xy / depth;
    }
    let middle = c.xy * pixels;

    // Half of a splat: its covariance is this matrix times its transpose, and that of its picture
    // the products of the two rows below.
    let axes = matrix_of(turn(second.x));
    let view = mat3x3(frame.view[0].xyz, frame.view[1].xyz, frame.view[2].xyz);
    let spread = view * axes;
    let x = scale_part(second.y) * spread[0];
    let y = scale_part(second.y >> 16u) * spread[1];
    let z = scale_part(second.z) * spread[2];
    let across = pixels * (vec3(x.x, y.x, z.x) + slope.x * vec3(x.z, y.z, z.z));
    let up = pixels * (vec3(x.y, y.y, z.y) + slope.y * vec3(x.z, y.z, z.z));
    let plain = vec3(dot(across, across), dot(across, up), dot(up, up));
    let wide = plain + vec3(WIDER, 0.0, WIDER);
    if frame.antialiased == 1u {
        // It is as strong as before in all.
        let before = max(plain.x * plain.z - plain.y * plain.y, 0.0);
        let after = wide.x * wide.z - wide.y * wide.y;
        opacity *= sqrt(before / after);
    }
    if opacity < 0.0039 {
        return hidden();
    }

    let half_sum = 0.5 * (wide.x + wide.z);
    let half_gap = 0.5 * (wide.x - wide.z);
    let bend = sqrt(half_gap * half_gap + wide.y * wide.y);
    let long = min(sqrt(half_sum + bend), LARGEST);
    let short = min(sqrt(max(half_sum - bend, 0.05)), LARGEST);
    let edge = 0.5 * frame.size + REACH * long;
    if any(abs(middle) > edge) {
        return hidden();
    }
    // Of the two ways to write the longer axis, the one that is not nearly zero.
    var axis = vec2(1.0, 0.0);
    if half_gap >= 0.0 {
        axis = vec2(half_gap + bend, wide.y);
    } else {
        axis = vec2(wide.y, bend - half_gap);
    }
    let size = length(axis);
    if size > 1e-6 {
        axis = axis / size;
    } else {
        axis = vec2(1.0, 0.0);
    }

    var color = vec3(color_part(second.z >> 16u), color_part(second.w), color_part(second.w >> 16u));
    if frame.degree > 0u {
        var way = frame.eye.xyz;
        if !is_flat {
            way = place - frame.eye.xyz;
        }
        color += sheen(row, column, normalize(way));
    }

    let at = vec2(f32(vertex & 1u), f32(vertex >> 1u)) * 2.0 - 1.0;
    let from = REACH * (at.x * long * axis + at.y * short * vec2(-axis.y, axis.x));
    var corner: Corner;
    corner.position = vec4((middle + from) * 2.0 / frame.size, 0.5, 1.0);
    corner.at = at;
    corner.color = vec4(max(color, vec3(0.0)), opacity);
    return corner;
}

// In sRGB, as in the training. The target is read back with that in mind.
@fragment
fn fs_main(corner: Corner) -> @location(0) vec4<f32> {
    let far = dot(corner.at, corner.at);
    if far >= 1.0 {
        discard;
    }
    let alpha = corner.color.a * (exp(-4.0 * far) - REST) / (1.0 - REST);
    return vec4(corner.color.rgb * alpha, alpha);
}
