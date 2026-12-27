//!include color

const DISPLAY_LINEAR: u32 = 1u;

struct Display {
    to_display: mat3x3<f32>, // linear Rec.2020 to the primaries of the surface
    mode: u32,               // 0: sRGB curve, 1: scRGB linear
    sdr_scale: f32,          // value of SDR white in mode 1
}

@group(0) @binding(0) var<uniform> display: Display;

fn encode_display(linear2020: vec3<f32>) -> vec3<f32> {
    let c = display.to_display * linear2020;
    if display.mode == DISPLAY_LINEAR {
        return c * display.sdr_scale;
    }
    return srgb_encode(clamp(c, vec3(0.0), vec3(1.0)));
}
