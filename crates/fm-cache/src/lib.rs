//! Decoded picture cache, thumbnail store and remote originals.

mod memory;

pub use memory::{DecodedCache, Standing, budget_for, decoded_bytes};
