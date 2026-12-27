// Models: metallic roughness shading by one key light, one fill light and a sky that is computed.
// World space is right handed with +Y up. Depth is reversed, 1 at the near plane. Colours are
// linear Rec.709 light, the result has premultiplied alpha.

const PI: f32 = 3.14159265;

// Written by `frame_words`.
struct Frame {
    view_projection: mat4x4<f32>,
    // The axes of the file to those of the world.
    root: mat4x4<f32>,
    // w: 0 material, 1 clay, 2 normals, 3 checker
    eye: vec4<f32>,
    // Directions to the lights. w: cosine of the half angle of their mirror image
    key: vec4<f32>,
    key_color: vec4<f32>,
    fill: vec4<f32>,
    fill_color: vec4<f32>,
    sky: vec4<f32>,
    wall: vec4<f32>,
    ground: vec4<f32>,
    // Middle of the ground, w: radius of the model
    grid: vec4<f32>,
    // Width and height in pixels, side of a grid square, size of a point at the distance 1 in pixels
    view: vec4<f32>,
}

struct Place {
    world: mat4x4<f32>,
    normal: mat3x3<f32>,
}

struct Material {
    base: vec4<f32>,
    // w: nothing is drawn below this alpha
    emissive: vec4<f32>,
    // Metallic, roughness, scale of the normal map, strength of the occlusion map
    surface: vec4<f32>,
    uv_x: vec4<f32>,
    uv_y: vec4<f32>,
    // Bits of the maps that exist, bits of those with the second coordinates, unlit, blended
    flags: vec4<u32>,
}

const BASE_MAP = 1u;
const METAL_ROUGH_MAP = 2u;
const NORMAL_MAP = 4u;
const OCCLUSION_MAP = 8u;
const EMISSIVE_MAP = 16u;

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> place: Place;
@group(2) @binding(0) var<uniform> material: Material;
@group(2) @binding(1) var base_map: texture_2d<f32>;
@group(2) @binding(2) var base_sampler: sampler;
@group(2) @binding(3) var metal_rough_map: texture_2d<f32>;
@group(2) @binding(4) var metal_rough_sampler: sampler;
@group(2) @binding(5) var normal_map: texture_2d<f32>;
@group(2) @binding(6) var normal_sampler: sampler;
@group(2) @binding(7) var occlusion_map: texture_2d<f32>;
@group(2) @binding(8) var occlusion_sampler: sampler;
@group(2) @binding(9) var emissive_map: texture_2d<f32>;
@group(2) @binding(10) var emissive_sampler: sampler;

struct Vertex {
    @location(0) position: vec3<f32>,
    // Length 0 asks for flat shading.
    @location(1) normal: vec4<f32>,
    @location(2) uv: vec4<f32>,
    @location(3) color: vec4<f32>,
}

struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec4<f32>,
    @location(3) color: vec4<f32>,
}

fn varying_of(vertex: Vertex) -> Varying {
    var out: Varying;
    let world = frame.root * (place.world * vec4(vertex.position, 1.0));
    out.world = world.xyz;
    out.clip = frame.view_projection * vec4(world.xyz, 1.0);
    out.normal = (frame.root * vec4(place.normal * vertex.normal.xyz, 0.0)).xyz;
    out.uv = vertex.uv;
    out.color = vertex.color;
    return out;
}

@vertex
fn vs_main(vertex: Vertex) -> Varying {
    return varying_of(vertex);
}

// A little nearer than the surface that the lines lie on.
@vertex
fn vs_wire(vertex: Vertex) -> Varying {
    var out = varying_of(vertex);
    out.clip.z *= 1.0005;
    return out;
}

// One square of pixels for each vertex.
@vertex
fn vs_point(vertex: Vertex, @builtin(vertex_index) index: u32) -> Varying {
    var out = varying_of(vertex);
    let corner = vec2(f32(index & 1u), f32(index >> 1u)) * 2.0 - 1.0;
    let side = clamp(frame.view.w / max(out.clip.w, 1e-20), 1.5, 24.0);
    let moved = out.clip.xy + corner * side / frame.view.xy * out.clip.w;
    out.clip = vec4(moved, out.clip.zw);
    return out;
}

// Light from everywhere but the two lamps, softer for a rough surface.
fn surroundings(direction: vec3<f32>, roughness: f32) -> vec3<f32> {
    let soft = mix(0.08, 1.0, roughness);
    let up = direction.y;
    let above = mix(frame.wall.rgb, frame.sky.rgb, smoothstep(0.0, 1.0, up * 0.8 + 0.1));
    return mix(frame.ground.rgb, above, smoothstep(-soft, soft, up));
}

// The mirror image of a lamp.
fn image_of(direction: vec3<f32>, lamp: vec4<f32>, color: vec3<f32>, roughness: f32) -> vec3<f32> {
    let soft = mix(0.015, 0.5, roughness);
    let inside = smoothstep(lamp.w - soft, lamp.w + soft, dot(direction, lamp.xyz));
    let fades = (1.0 - roughness) * (1.0 - roughness);
    return color * (1.6 * inside * fades);
}

struct Surface {
    normal: vec3<f32>,
    view: vec3<f32>,
    diffuse: vec3<f32>,
    // Reflected at a right angle.
    specular: vec3<f32>,
    roughness: f32,
}

fn lit(surface: Surface, light: vec3<f32>, color: vec3<f32>) -> vec3<f32> {
    let towards = max(dot(surface.normal, light), 0.0);
    let half_way = normalize(light + surface.view + vec3(0.0, 1e-6, 0.0));
    let n_h = clamp(dot(surface.normal, half_way), 0.0, 1.0);
    let v_h = clamp(dot(surface.view, half_way), 0.0, 1.0);
    let n_v = max(dot(surface.normal, surface.view), 1e-3);
    // GGX, with the height correlated shadowing of Smith.
    let a = max(surface.roughness * surface.roughness, 0.01);
    let a2 = a * a;
    let d = n_h * n_h * (a2 - 1.0) + 1.0;
    let spread = a2 / (PI * d * d);
    let shadow = towards * sqrt(n_v * n_v * (1.0 - a2) + a2)
        + n_v * sqrt(towards * towards * (1.0 - a2) + a2);
    let mirrored = surface.specular + (1.0 - surface.specular) * pow(1.0 - v_h, 5.0);
    let highlight = mirrored * min(PI * spread * 0.5 / max(shadow, 1e-4), 12.0);
    return (surface.diffuse * (1.0 - mirrored) + highlight) * color * towards;
}

// Share of the surroundings that a surface reflects, after Karis.
fn reflected(specular: vec3<f32>, roughness: f32, n_v: f32) -> vec3<f32> {
    let r = roughness * vec4(-1.0, -0.0275, -0.572, 0.022) + vec4(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * n_v)) * r.x + r.y;
    return max(specular * (-1.04 * a + r.z) + 1.04 * a + r.w, vec3(0.0));
}

fn shade(surface: Surface, occlusion: f32) -> vec3<f32> {
    let n_v = clamp(dot(surface.normal, surface.view), 0.0, 1.0);
    let mirror = reflect(-surface.view, surface.normal);
    var reflection = surroundings(mirror, surface.roughness);
    reflection += image_of(mirror, frame.key, frame.key_color.rgb, surface.roughness);
    reflection += image_of(mirror, frame.fill, frame.fill_color.rgb, surface.roughness);
    let share = reflected(surface.specular, surface.roughness, n_v);
    let ambient = surface.diffuse * (1.0 - share) * surroundings(surface.normal, 1.0)
        + share * reflection;
    return ambient * occlusion
        + lit(surface, frame.key.xyz, frame.key_color.rgb)
        + lit(surface, frame.fill.xyz, frame.fill_color.rgb);
}

// PBR Neutral of Khronos: colours below 0.8 stay as they are.
fn tone_map(light: vec3<f32>) -> vec3<f32> {
    let start = 0.8 - 0.04;
    let least = min(light.r, min(light.g, light.b));
    let offset = select(0.04, least - 6.25 * least * least, least < 0.08);
    let color = light - offset;
    let peak = max(color.r, max(color.g, color.b));
    let d = 1.0 - start;
    let new_peak = 1.0 - d * d / (max(peak, start) + d - start);
    let gray = 1.0 - 1.0 / (0.15 * (peak - new_peak) + 1.0);
    let pressed = mix(color * new_peak / max(peak, 1e-4), vec3(new_peak), gray);
    return select(pressed, color, peak < start);
}

fn has(map: u32) -> bool {
    return (material.flags.x & map) != 0u;
}

fn uv_of(in: Varying, map: u32) -> vec2<f32> {
    let uv = vec3(select(in.uv.xy, in.uv.zw, (material.flags.y & map) != 0u), 1.0);
    return vec2(dot(material.uv_x.xyz, uv), dot(material.uv_y.xyz, uv));
}

@fragment
fn fs_main(in: Varying) -> @location(0) vec4<f32> {
    // Everything that needs the neighbouring pixels comes before the first branch.
    let uv = uv_of(in, NORMAL_MAP);
    // With y upwards, as the maths of tangents expects it.
    let along_x = dpdx(in.world);
    let along_y = -dpdy(in.world);
    let uv_x = dpdx(uv);
    let uv_y = -dpdy(uv);
    let base_texel = textureSample(base_map, base_sampler, uv_of(in, BASE_MAP));
    let metal_rough = textureSample(metal_rough_map, metal_rough_sampler, uv_of(in, METAL_ROUGH_MAP));
    let bump = textureSample(normal_map, normal_sampler, uv).xyz * 2.0 - 1.0;
    let occlusion_texel = textureSample(occlusion_map, occlusion_sampler, uv_of(in, OCCLUSION_MAP));
    let emissive_texel = textureSample(emissive_map, emissive_sampler, uv_of(in, EMISSIVE_MAP));

    // Towards the eye on both sides of a surface.
    let flat = normalize(cross(along_x, along_y));
    let is_smooth = dot(in.normal, in.normal) > 1e-6;
    let given = normalize(select(flat, in.normal, is_smooth));
    var normal = select(given, -given, dot(given, flat) < 0.0);
    let bend_x = dpdx(normal);
    let bend_y = dpdy(normal);

    var base = material.base * in.color;
    if has(BASE_MAP) {
        base *= base_texel;
    }
    if base.a < material.emissive.w {
        discard;
    }
    let alpha = select(1.0, base.a, material.flags.w != 0u);
    let mode = u32(frame.eye.w);
    if mode == 2u {
        // The usual colours: what faces the eye is light blue.
        let shown = given * 0.5 + 0.5;
        return vec4(pow(shown, vec3(2.2)), 1.0);
    }
    if mode == 3u {
        let cell = floor(uv * 8.0);
        let odd = fract((cell.x + cell.y) * 0.5) > 0.25;
        let tint = vec3(fract(uv), 0.35);
        return vec4(tint * select(0.75, 0.3, odd), 1.0);
    }
    var metallic = clamp(material.surface.x, 0.0, 1.0);
    var roughness = clamp(material.surface.y, 0.0, 1.0);
    var occlusion = 1.0;
    if mode == 1u {
        base = vec4(0.434, 0.434, 0.434, 1.0);
        metallic = 0.0;
        roughness = 0.8;
    } else {
        if material.flags.z != 0u {
            return vec4(base.rgb * alpha, alpha);
        }
        if has(METAL_ROUGH_MAP) {
            roughness *= metal_rough.g;
            metallic *= metal_rough.b;
        }
        if has(OCCLUSION_MAP) {
            occlusion = 1.0 + material.surface.w * (occlusion_texel.r - 1.0);
        }
        if has(NORMAL_MAP) {
            let x = cross(along_y, normal);
            let y = cross(normal, along_x);
            let to_right = x * uv_x.x + y * uv_y.x;
            let down = x * uv_x.y + y * uv_y.y;
            let scale = inverseSqrt(max(max(dot(to_right, to_right), dot(down, down)), 1e-30));
            let tilt = bump.xy * material.surface.z * scale;
            normal = normalize(to_right * tilt.x - down * tilt.y + normal * max(bump.z, 1e-3));
        }
    }
    // Where the normal turns within a pixel, a smooth surface would sparkle.
    let bend = 0.5 * (dot(bend_x, bend_x) + dot(bend_y, bend_y));
    roughness = sqrt(min(roughness * roughness + min(bend, 0.18), 1.0));

    var surface: Surface;
    surface.normal = normal;
    surface.view = normalize(frame.eye.xyz - in.world);
    surface.diffuse = base.rgb * (1.0 - metallic);
    surface.specular = mix(vec3(0.04), base.rgb, metallic);
    surface.roughness = max(roughness, 0.03);
    var light = shade(surface, occlusion);
    if mode == 0u {
        light += material.emissive.rgb * select(vec3(1.0), emissive_texel.rgb, has(EMISSIVE_MAP));
    }
    return vec4(tone_map(light) * alpha, alpha);
}

// Points and lines.
@fragment
fn fs_plain(in: Varying) -> @location(0) vec4<f32> {
    let color = material.base * in.color;
    if dot(in.normal, in.normal) < 1e-6 {
        return vec4(color.rgb, 1.0);
    }
    var surface: Surface;
    surface.normal = normalize(in.normal);
    surface.view = normalize(frame.eye.xyz - in.world);
    surface.diffuse = color.rgb;
    surface.specular = vec3(0.0);
    surface.roughness = 1.0;
    return vec4(tone_map(shade(surface, 1.0)), 1.0);
}

// Dark on light materials and light on dark ones.
@fragment
fn fs_wire() -> @location(0) vec4<f32> {
    let light = dot(material.base.rgb, vec3(0.2126, 0.7152, 0.0722));
    let is_dark = u32(frame.eye.w) == 0u && !has(BASE_MAP) && light < 0.18;
    return vec4(vec3(select(0.0103, 0.63, is_dark)), 1.0);
}

struct Ground {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
}

@vertex
fn vs_grid(@builtin(vertex_index) index: u32) -> Ground {
    var out: Ground;
    let corner = vec2(f32(index & 1u), f32(index >> 1u)) * 2.0 - 1.0;
    let far = frame.grid.w * 6.0;
    out.world = frame.grid.xyz + vec3(corner.x * far, 0.0, corner.y * far);
    out.clip = frame.view_projection * vec4(out.world, 1.0);
    return out;
}

// 1 on the lines of a grid with squares of this side, one pixel wide.
fn lines(at: vec2<f32>, width: vec2<f32>) -> f32 {
    let far = abs(fract(at - 0.5) - 0.5) / max(width, vec2(1e-9));
    let line = 1.0 - min(min(far.x, far.y), 1.0);
    // Lines closer than a few pixels become an even grey, so they fade.
    return line * (1.0 - smoothstep(0.15, 0.5, max(width.x, width.y)));
}

@fragment
fn fs_grid(in: Ground) -> @location(0) vec4<f32> {
    let at = in.world.xz / frame.view.z;
    let width = fwidth(at);
    let line = max(lines(at, width) * 0.45, lines(at / 10.0, width / 10.0) * 0.8);
    let away = distance(in.world.xz, frame.grid.xz) / (frame.grid.w * 6.0);
    let alpha = line * (1.0 - smoothstep(0.3, 1.0, away));
    return vec4(vec3(0.2) * alpha, alpha);
}
