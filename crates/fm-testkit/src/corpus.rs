use std::path::{Path, PathBuf};
use std::sync::Arc;

use fm_core::MemorySource;

/// Path of a file in `corpus/`.
pub fn corpus_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(name)
}

/// # Panics
/// When the file cannot be read.
pub fn corpus_bytes(name: &str) -> Vec<u8> {
    let path = corpus_path(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A file of the corpus, read into memory.
pub fn corpus(name: &str) -> Arc<MemorySource> {
    Arc::new(MemorySource::new(corpus_bytes(name)).with_path(corpus_path(name)))
}
