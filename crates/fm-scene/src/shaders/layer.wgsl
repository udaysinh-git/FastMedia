//!include display
//!include quad

const KIND_COPY: u32 = 0u;
const KIND_SOLID: u32 = 2u;

struct LayerDraw {
    color: vec4<f32>, // for a solid fill, encoded for the surface and premultiplied
    kind: u32,        // 0: copy, 1: convert from sRGB to the surface, 2: fill with `color`
}

@group(1) @binding(0) var<uniform> draw: LayerDraw;
@group(1) @binding(1) var layer: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let corner = quad_corner(vertex);
    return vec4(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
}

// Layers have the size of the window, so no filter is needed.
@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let texel = textureLoad(layer, vec2<i32>(position.xy), 0);
    if draw.kind == KIND_SOLID {
        return draw.color;
    }
    if draw.kind == KIND_COPY {
        return texel;
    }
    let linear = srgb_decode(texel.rgb / max(texel.a, 0.00001));
    return vec4(encode_display(srgb_to_rec2020(linear)) * texel.a, texel.a);
}
