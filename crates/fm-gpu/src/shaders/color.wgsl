fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let low = c * 12.92;
    let high = 1.055 * pow(max(c, vec3(0.0031308)), vec3(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3(0.0031308));
}

fn srgb_decode(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((max(c, vec3(0.04045)) + 0.055) / 1.055, vec3(2.4));
    return select(high, low, c <= vec3(0.04045));
}

// SMPTE ST 2084 to nits.
fn pq_decode(c: vec3<f32>) -> vec3<f32> {
    let p = pow(clamp(c, vec3(0.0), vec3(1.0)), vec3(1.0 / 78.84375));
    let top = max(p - 0.8359375, vec3(0.0));
    return pow(top / (18.8515625 - 18.6875 * p), vec3(1.0 / 0.1593017578125)) * 10000.0;
}

fn srgb_to_rec2020(linear: vec3<f32>) -> vec3<f32> {
    let matrix = mat3x3<f32>(
        0.6274039, 0.0690973, 0.0163914,
        0.329283, 0.9195404, 0.0880133,
        0.0433131, 0.0113623, 0.8955953,
    );
    return matrix * linear;
}
