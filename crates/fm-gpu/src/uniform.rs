use crate::color::Mat3;

/// Fills a uniform buffer of `N` words in the order and with the padding of WGSL. The caller
/// keeps vectors on their alignment.
#[derive(Debug, Clone)]
pub struct UniformWords<const N: usize> {
    words: [u32; N],
    used: usize,
}

impl<const N: usize> Default for UniformWords<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> UniformWords<N> {
    pub const fn new() -> Self {
        Self {
            words: [0; N],
            used: 0,
        }
    }

    #[must_use]
    pub fn floats(mut self, values: &[f32]) -> Self {
        for value in values {
            self.words[self.used] = value.to_bits();
            self.used += 1;
        }
        self
    }

    /// Each column takes four words.
    #[must_use]
    pub fn matrix(self, m: &Mat3) -> Self {
        m.iter()
            .fold(self, |words, [x, y, z]| words.floats(&[*x, *y, *z, 0.0]))
    }

    #[must_use]
    pub fn int(mut self, value: u32) -> Self {
        self.words[self.used] = value;
        self.used += 1;
        self
    }

    /// Words that were not filled are 0.
    pub fn finish(self) -> [u32; N] {
        self.words
    }
}
