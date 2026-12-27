// Corners of a triangle strip: (0, 0), (1, 0), (0, 1), (1, 1).
fn quad_corner(vertex: u32) -> vec2<f32> {
    return vec2(f32(vertex & 1u), f32(vertex >> 1u));
}
