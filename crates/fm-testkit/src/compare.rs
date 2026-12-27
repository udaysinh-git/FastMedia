/// How far two byte sequences are apart.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Difference {
    pub max: u8,
    pub mean: f64,
}

/// # Panics
/// When the lengths differ.
pub fn compare(found: &[u8], expected: &[u8]) -> Difference {
    assert_eq!(found.len(), expected.len(), "the pictures differ in size");
    let mut max = 0;
    let mut sum = 0;
    for (a, b) in found.iter().zip(expected) {
        let difference = a.abs_diff(*b);
        max = max.max(difference);
        sum += u64::from(difference);
    }
    Difference {
        max,
        mean: sum as f64 / found.len().max(1) as f64,
    }
}

/// 64 bit FNV-1a, a hash that reference scripts can compute in a few lines.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_are_measured() {
        let found = compare(&[1, 2, 3, 10], &[1, 4, 3, 4]);
        assert_eq!(found, Difference { max: 6, mean: 2.0 });
    }

    #[test]
    fn hash_matches_published_values() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }
}
