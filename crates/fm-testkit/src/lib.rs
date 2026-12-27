//! Fakes and corpus access for tests. Never shipped.

mod compare;
mod corpus;
mod source;

pub use compare::{Difference, compare, fnv1a};
pub use corpus::{corpus, corpus_bytes, corpus_path};
pub use source::ScriptedSource;
