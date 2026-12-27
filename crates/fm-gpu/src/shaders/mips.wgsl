//!include quad

@group(0) @binding(0) var larger: texture_2d<f32>;
@group(0) @binding(1) var linear: sampler;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> Varying {
    let corner = quad_corner(vertex);
    var out: Varying;
    out.position = vec4(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
    out.uv = corner;
    return out;
}

// The sample lies between four texels of the larger level. The format makes it linear light.
@fragment
fn fs_main(in: Varying) -> @location(0) vec4<f32> {
    return textureSampleLevel(larger, linear, in.uv, 0.0);
}
