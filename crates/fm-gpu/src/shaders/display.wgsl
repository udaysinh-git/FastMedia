//!include color

const DISPLAY_LINEAR: u32 = 1u;

struct Display {
    to_display: mat3x3<f32>, // linear Rec.2020 to the primaries of the surface
    mode: u32,               // 0: sRGB curve, 1: scRGB linear
    sdr_scale: f32,          // value of SDR white in mode 1
}

@group(0) @binding(0) var<uniform> display: Display;

// Fits light above white into the last fifth of a display without HDR, so that bright parts keep
// their steps. `fm_color::roll_off` is the same.
fn roll_off(light: vec3<f32>) -> vec3<f32> {
    let start = 0.8;
    let peak = max(light.r, max(light.g, light.b));
    if display.mode == DISPLAY_LINEAR || peak <= start {
        return light;
    }
    let room = 1.0 - start;
    let new_peak = 1.0 - room * room / (peak + room - start);
    // The brightest colours lose some of their strength, as they do to the eye.
    let gray = 1.0 - 1.0 / (0.15 * (peak - new_peak) + 1.0);
    return mix(light * new_peak / peak, vec3(new_peak), gray);
}

fn encode_display(linear2020: vec3<f32>) -> vec3<f32> {
    let c = display.to_display * linear2020;
    if display.mode == DISPLAY_LINEAR {
        return c * display.sdr_scale;
    }
    return srgb_encode(clamp(c, vec3(0.0), vec3(1.0)));
}
