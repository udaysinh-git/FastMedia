//!include color
//!include quad

// Draws one view of a sphere, or of the picture of one eye, into a texture of the size of the
// window. The result is linear Rec.2020 and premultiplied, so the compositor does the rest.

const PI: f32 = 3.14159265;

const FLAT: u32 = 0u;
const SPHERE: u32 = 1u;
const CUBE_3X2: u32 = 2u;
const CUBE_6X1: u32 = 3u;
const FISHEYES: u32 = 4u;

const ONE_EYE: u32 = 0u;
const ANAGLYPH: u32 = 1u;
const PAIR: u32 = 2u;

const ENCODING_SRGB: u32 = 1u;
const ENCODING_PQ: u32 = 2u;

// What each lens of a camera with two of them sees.
const LENS: f32 = 3.3161256; // 190 degrees

struct Draw {
    to_working: mat3x3<f32>,  // primaries of the first picture to linear Rec.2020
    to_working_b: mat3x3<f32>,
    turn: mat3x3<f32>,        // right, up and forward of the window in the space of the camera
    parts: array<vec4<f32>, 2>, // of the left and the right eye: corner and size in the upright picture
    area: vec4<f32>,          // part of the sphere: corner and size
    place: vec4<f32>,         // of the flat picture: the uv at pixel 0, and the change per pixel
    origin: vec2<f32>,        // the stored uv of an upright one is origin + u * right + v * down
    right: vec2<f32>,
    down: vec2<f32>,
    size: vec2<f32>,          // of the target
    pictures: vec2<u32>,      // which picture has the left and the right eye
    eyes: vec2<u32>,          // the eye that is shown first, and the other one
    reach: f32,               // tangent at the end of the longer side
    planet: f32,              // 0: straight lines stay straight, 1: shapes stay as they are
    amount: f32,              // of the sphere over the flat picture
    white: f32,               // nits of SDR white, for PQ
    kind: u32,
    output: u32,
    encoding: u32,            // 0: the sampler returns linear light
    has_alpha: u32,           // premultiplied
}

@group(0) @binding(0) var<uniform> draw: Draw;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var picture_b: texture_2d<f32>;
@group(0) @binding(3) var linear_repeat: sampler;

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    return vec4(quad_corner(vertex) * 2.0 - 1.0, 0.0, 1.0);
}

// A place in the picture of an eye.
struct Place {
    uv: vec2<f32>,
    low: vec2<f32>,  // samples stay between these
    high: vec2<f32>,
    step: vec2<f32>, // change of uv per pixel
    cover: f32,
}

fn texels(index: u32) -> vec2<f32> {
    if index == 1u {
        return vec2<f32>(textureDimensions(picture_b, 0));
    }
    return vec2<f32>(textureDimensions(picture, 0));
}

fn levels(index: u32) -> u32 {
    if index == 1u {
        return textureNumLevels(picture_b);
    }
    return textureNumLevels(picture);
}

fn tap(index: u32, uv: vec2<f32>, lod: f32) -> vec4<f32> {
    if index == 1u {
        return textureSampleLevel(picture_b, linear_repeat, uv, lod);
    }
    return textureSampleLevel(picture, linear_repeat, uv, lod);
}

// Catmull-Rom from nine linear samples: the two middle texels of each axis share one. `low` and
// `high` are texel centres.
fn sample_cubic(index: u32, at: vec2<f32>, low: vec2<f32>, high: vec2<f32>, size: vec2<f32>) -> vec4<f32> {
    let centre = floor(at - 0.5) + 0.5;
    let f = at - centre;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    var weights = array(w0, w1 + w2, w3);
    var places = array(
        clamp(centre - 1.0, low, high),
        clamp(centre + w2 / (w1 + w2), low, high),
        clamp(centre + 2.0, low, high),
    );
    var sum = vec4(0.0);
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            let uv = vec2(places[x].x, places[y].y) / size;
            sum += tap(index, uv, 0.0) * weights[x].x * weights[y].y;
        }
    }
    // The filter overshoots at hard edges.
    return vec4(max(sum.rgb, vec3(0.0)), clamp(sum.a, 0.0, 1.0));
}

fn stored(upright: vec2<f32>) -> vec2<f32> {
    return draw.origin + upright.x * draw.right + upright.y * draw.down;
}

// Linear light in the working space, premultiplied.
fn sample_eye(eye: u32, place: Place) -> vec4<f32> {
    let part = draw.parts[eye];
    let index = draw.pictures[eye];
    let size = texels(index);
    let at = stored(part.xy + place.uv * part.zw) * size;
    let one = stored(part.xy + place.low * part.zw) * size;
    let two = stored(part.xy + place.high * part.zw) * size;
    let change = place.step * part.zw;
    let steps = abs(change.x * draw.right + change.y * draw.down) * size;
    let wide = max(max(steps.x, steps.y), 0.000001);

    // The views of the other eye and of other faces lie next to this one, and must not mix in.
    var lod = 0.0;
    if wide > 1.0 {
        lod = min(log2(wide), f32(levels(index) - 1u));
    }
    let inset = 0.5 * exp2(ceil(lod));
    let low = min(one, two) + inset;
    let high = max(max(one, two) - inset, low);

    var texel: vec4<f32>;
    if wide <= 1.0 {
        texel = sample_cubic(index, at, low, high, size);
    } else {
        // Films have no smaller versions, so more samples stand in for them.
        let rest = wide / exp2(lod);
        let count = i32(clamp(ceil(rest * 0.75), 1.0, 4.0));
        for (var y = 0; y < count; y++) {
            for (var x = 0; x < count; x++) {
                let offset = ((vec2(f32(x), f32(y)) + 0.5) / f32(count) - 0.5) * steps;
                let uv = clamp(at + select(vec2(0.0), offset, count > 1), low, high) / size;
                texel += tap(index, uv, lod);
            }
        }
        texel /= f32(count * count);
    }

    var alpha = 1.0;
    if draw.has_alpha == 1u {
        alpha = texel.a;
    }
    var rgb = texel.rgb;
    if draw.encoding == ENCODING_SRGB {
        rgb = srgb_decode(rgb / max(alpha, 0.00001)) * alpha;
    } else if draw.encoding == ENCODING_PQ {
        rgb = pq_decode(rgb / max(alpha, 0.00001)) / draw.white * alpha;
    }
    var light: vec3<f32>;
    if index == 1u {
        light = draw.to_working_b * rgb;
    } else {
        light = draw.to_working * rgb;
    }
    return vec4(light, alpha) * place.cover;
}

// Part of a pixel that lies between 0 and 1.
fn inside(at: f32, step: f32) -> f32 {
    return clamp(min(at, 1.0 - at) / max(step, 0.000001) + 0.5, 0.0, 1.0);
}

fn on_sphere(ray: vec3<f32>, angle: f32) -> Place {
    var place: Place;
    let across = atan2(ray.x, ray.z) / (2.0 * PI) + 0.5;
    let down = 0.5 - asin(clamp(ray.y, -1.0, 1.0)) / PI;
    let is_round = draw.area.z >= 0.9999;
    place.step = vec2(angle / (2.0 * PI), angle / PI) / draw.area.zw;
    place.uv.y = (down - draw.area.y) / draw.area.w;
    place.cover = inside(place.uv.y, place.step.y);
    place.low = vec2(0.0);
    place.high = vec2(1.0);
    if is_round {
        place.uv.x = across - draw.area.x;
        // Without another eye beside it, the texture itself closes the circle.
        if draw.parts[0].z >= 1.0 {
            place.low.x = -4.0;
            place.high.x = 4.0;
        } else {
            place.uv.x = fract(place.uv.x);
        }
        // The poles are in the picture, so nothing is missing there.
        if draw.area.w >= 0.9999 {
            place.cover = 1.0;
        }
    } else {
        // Measured from the middle of the part, so that both of its edges are near.
        let from_middle = across - draw.area.x - draw.area.z * 0.5;
        place.uv.x = (from_middle - round(from_middle)) / draw.area.z + 0.5;
        place.cover *= inside(place.uv.x, place.step.x);
    }
    return place;
}

fn on_cube(ray: vec3<f32>, angle: f32) -> Place {
    let size = abs(ray);
    var cell: f32;
    var face: vec2<f32>;
    var depth: f32;
    if size.z >= size.x && size.z >= size.y {
        depth = size.z;
        cell = select(5.0, 4.0, ray.z > 0.0);
        face = vec2(select(-ray.x, ray.x, ray.z > 0.0), -ray.y);
    } else if size.x >= size.y {
        depth = size.x;
        cell = select(1.0, 0.0, ray.x > 0.0);
        face = vec2(select(ray.z, -ray.z, ray.x > 0.0), -ray.y);
    } else {
        // The front lies at the lower edge of the top, and at the upper edge of the bottom.
        depth = size.y;
        cell = select(3.0, 2.0, ray.y > 0.0);
        face = vec2(ray.x, select(-ray.z, ray.z, ray.y > 0.0));
    }
    var corner = vec2(cell, 0.0);
    var part = vec2(1.0 / 6.0, 1.0);
    if draw.kind == CUBE_3X2 {
        corner = vec2(cell % 3.0, floor(cell / 3.0));
        part = vec2(1.0 / 3.0, 0.5);
    }
    var place: Place;
    place.uv = (corner + face / depth * 0.5 + 0.5) * part;
    place.low = corner * part;
    place.high = (corner + 1.0) * part;
    place.step = angle * 0.5 / (depth * depth) * part;
    place.cover = 1.0;
    return place;
}

fn on_fisheyes(ray: vec3<f32>, angle: f32) -> Place {
    let is_back = ray.z < 0.0;
    let across = select(ray.x, -ray.x, is_back);
    let from_axis = acos(clamp(abs(ray.z), 0.0, 1.0));
    let side = max(length(ray.xy), 0.000001);
    let circle = vec2(across, -ray.y) / side * from_axis / LENS + 0.5;
    let start = select(0.0, 0.5, is_back);
    var place: Place;
    place.uv = vec2(start + circle.x * 0.5, circle.y);
    place.low = vec2(start, 0.0);
    place.high = vec2(start + 0.5, 1.0);
    place.step = angle / LENS * vec2(0.5, 1.0);
    place.cover = 1.0;
    return place;
}

fn sample_ray(eye: u32, ray: vec3<f32>, angle: f32) -> vec4<f32> {
    switch draw.kind {
        case CUBE_3X2, CUBE_6X1: { return sample_eye(eye, on_cube(ray, angle)); }
        case FISHEYES: { return sample_eye(eye, on_fisheyes(ray, angle)); }
        default: { return sample_eye(eye, on_sphere(ray, angle)); }
    }
}

// What glasses with a red and a cyan side let through. E. Dubois, "A projection method to generate
// anaglyph stereo images", 2001: the least error for the colours of an sRGB display.
fn anaglyph(left: vec4<f32>, right: vec4<f32>) -> vec4<f32> {
    let from_left = mat3x3<f32>(
        0.4561, -0.0400822, -0.0152161,
        0.500484, -0.0378246, -0.0205971,
        0.176381, -0.0157589, -0.00546856,
    );
    let from_right = mat3x3<f32>(
        -0.0434706, 0.378476, -0.0721527,
        -0.0879388, 0.73364, -0.112961,
        -0.00155529, -0.0184503, 1.2264,
    );
    let sum = from_left * rec2020_to_srgb(left.rgb) + from_right * rec2020_to_srgb(right.rgb);
    let light = srgb_to_rec2020(clamp(sum, vec3(0.0), vec3(1.0)));
    return vec4(light, max(left.a, right.a));
}

fn rec2020_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let matrix = mat3x3<f32>(
        1.6604910, -0.1245505, -0.0181508,
        -0.5876411, 1.1328999, -0.1005789,
        -0.0728499, -0.0083494, 1.1187297,
    );
    return clamp(matrix * linear, vec3(0.0), vec3(1.0));
}

fn flat_light(at: vec2<f32>) -> vec4<f32> {
    let uv = draw.place.xy + at * draw.place.zw;
    var place: Place;
    place.uv = uv;
    place.low = vec2(0.0);
    place.high = vec2(1.0);
    place.step = draw.place.zw;
    place.cover = inside(uv.x, place.step.x) * inside(uv.y, place.step.y);
    if place.cover <= 0.0 {
        return vec4(0.0);
    }
    if draw.output == PAIR {
        let is_second = uv.x >= 0.5;
        place.uv.x = uv.x * 2.0 - select(0.0, 1.0, is_second);
        place.step.x *= 2.0;
        return sample_eye(select(draw.eyes.x, draw.eyes.y, is_second), place);
    }
    let first = sample_eye(draw.eyes.x, place);
    if draw.output == ANAGLYPH {
        return anaglyph(first, sample_eye(draw.eyes.y, place));
    }
    return first;
}

fn round_light(at: vec2<f32>) -> vec4<f32> {
    var from_corner = at;
    var size = draw.size;
    var eye = draw.eyes.x;
    if draw.output == PAIR {
        size.x *= 0.5;
        if from_corner.x >= size.x {
            from_corner.x -= size.x;
            eye = draw.eyes.y;
        }
    }
    let per_pixel = draw.reach / (0.5 * max(size.x, size.y));
    let from_middle = (from_corner - size * 0.5) * per_pixel;
    let far = max(length(from_middle), 0.000001);
    let theta = mix(atan(far), 2.0 * atan(far * 0.5), draw.planet);
    let along = mix(1.0 / (1.0 + far * far), 1.0 / (1.0 + far * far * 0.25), draw.planet);
    // The angle that one pixel covers, along the way from the middle and across it.
    let angle = per_pixel * max(along, sin(theta) / far);
    let side = from_middle / far * sin(theta);
    let ray = normalize(draw.turn * vec3(side.x, -side.y, cos(theta)));
    let first = sample_ray(eye, ray, angle);
    if draw.output == ANAGLYPH {
        return anaglyph(first, sample_ray(draw.eyes.y, ray, angle));
    }
    return first;
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    if draw.kind == FLAT || draw.amount <= 0.0 {
        return flat_light(position.xy);
    }
    if draw.amount >= 1.0 {
        return round_light(position.xy);
    }
    return mix(flat_light(position.xy), round_light(position.xy), draw.amount);
}
