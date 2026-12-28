use fearless_simd::{Level, Simd, dispatch};

/// Runs `work` with the vector instructions of this processor, for which the compiler makes a copy
/// of it for each kind. Only what is inlined into `work` gains from that, so the functions it calls
/// need `#[inline(always)]`.
#[inline(always)]
pub fn fast<R>(work: impl FnOnce() -> R) -> R {
    dispatch!(Level::new(), simd => simd.vectorize(work))
}
