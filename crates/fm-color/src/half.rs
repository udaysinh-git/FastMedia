/// Rounds to the nearest half float. Values beyond its range become the largest one, and what is
/// not a number becomes 0, since one such texel would spoil every mip above it.
pub fn from_f32(value: f32) -> u16 {
    let sign = if value.is_sign_negative() { 0x8000 } else { 0 };
    let size = value.abs();
    if size.is_nan() {
        return 0;
    }
    let size = size.min(65504.0);
    if size < 6.103_515_6e-5 {
        // Below the normal range the steps are 2^-24 each.
        return sign | (size * 16_777_216.0 + 0.5) as u16;
    }
    let rebased = size.to_bits() - (112 << 23);
    sign | ((rebased + 0x1000) >> 13) as u16
}

pub fn to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let size = u32::from(bits & 0x7fff);
    let value = match size >> 10 {
        0 => size as f32 / 16_777_216.0,
        31 => f32::from_bits(0x7f80_0000 | size << 13),
        _ => f32::from_bits((size << 13) + (112 << 23)),
    };
    f32::from_bits(value.to_bits() | sign)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_finite_half_float_survives() {
        for bits in (0..=u16::MAX).filter(|bits| bits & 0x7c00 != 0x7c00) {
            assert_eq!(from_f32(to_f32(bits)), bits, "{bits:04x}");
        }
    }

    #[test]
    fn known_values() {
        for (value, bits) in [
            (1.0, 0x3c00),
            (-2.0, 0xc000),
            (0.5, 0x3800),
            (65504.0, 0x7bff),
            (1e9, 0x7bff),
            (f32::INFINITY, 0x7bff),
            (f32::NAN, 0),
            (0.333_333_34, 0x3555),
            (5.960_464_5e-8, 1),
        ] {
            assert_eq!(from_f32(value), bits, "{value}");
        }
        assert_eq!(to_f32(0x3c00), 1.0);
        assert_eq!(to_f32(0x7c00), f32::INFINITY);
        assert!(to_f32(0x7e00).is_nan());
    }
}
