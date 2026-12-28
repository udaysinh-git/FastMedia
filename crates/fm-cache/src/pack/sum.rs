//! A checksum against torn writes and wrong places. It reads 32 bytes at a time, since whole
//! screens of thumbnails pass through it.

const FACTORS: [u64; 4] = [
    0x9e37_79b1_85eb_ca87,
    0xc2b2_ae3d_27d4_eb4f,
    0x1656_67b1_9e37_79f9,
    0x27d4_eb2f_1656_67c5,
];

pub(super) fn sum(bytes: &[u8]) -> u32 {
    let mut lanes = FACTORS;
    let (blocks, rest) = bytes.as_chunks::<32>();
    for block in blocks {
        mix(&mut lanes, block);
    }
    let mut last = [0; 32];
    last[..rest.len()].copy_from_slice(rest);
    mix(&mut lanes, &last);
    let mut all = bytes.len() as u64;
    for lane in lanes {
        all = (all ^ lane ^ lane >> 29).wrapping_mul(FACTORS[1]);
        all ^= all >> 32;
    }
    all as u32
}

/// Of several pieces, where it matters where one ends.
pub(super) fn sum_of(parts: &[&[u8]]) -> u32 {
    parts.iter().fold(1_u32, |all, part| {
        all.rotate_left(9).wrapping_mul(0x9e37_79b1) ^ sum(part)
    })
}

fn mix(lanes: &mut [u64; 4], block: &[u8; 32]) {
    for ((lane, word), factor) in lanes.iter_mut().zip(block.as_chunks::<8>().0).zip(FACTORS) {
        *lane = (lane.rotate_left(23) ^ u64::from_le_bytes(*word)).wrapping_mul(factor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bit_counts() {
        let bytes: Vec<u8> = (0..100).collect();
        let whole = sum(&bytes);
        for at in 0..bytes.len() {
            for bit in 0..8 {
                let mut other = bytes.clone();
                other[at] ^= 1 << bit;
                assert_ne!(sum(&other), whole);
            }
        }
        assert_ne!(sum(&[0; 64]), sum(&[0; 96]));
        assert_ne!(sum_of(&[b"ab", b"c"]), sum_of(&[b"a", b"bc"]));
    }
}
