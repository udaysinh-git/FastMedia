//! Keeps compiled shaders between two starts. Direct3D 12 takes the output of a compiler that needs
//! 10 to 50 ms for each shader, and wgpu has no cache for it. The output depends on the source alone
//! and not on the GPU.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// A new version of the file begins empty.
const NAME: &str = "shaders-1.bin";
const HASH: usize = blake3::OUT_LEN;
/// The name, the hash of the bytes and their number.
const HEAD: usize = 2 * HASH + 4;
/// Every version of the program leaves its shaders behind. All of one version take less than 1 MB.
const MOST: u64 = 8 << 20;

#[cfg(windows)]
pub(crate) use windows::keep;

type Key = [u8; HASH];

struct Store {
    file: PathBuf,
    known: OnceLock<HashMap<Key, Vec<u8>>>,
    /// Opened for the first new shader.
    out: Mutex<Option<File>>,
}

impl Store {
    fn new(folder: &Path) -> Self {
        Self {
            file: folder.join(NAME),
            known: OnceLock::new(),
            out: Mutex::default(),
        }
    }

    fn find(&self, key: &Key) -> Option<Vec<u8>> {
        self.known().get(key).cloned()
    }

    fn known(&self) -> &HashMap<Key, Vec<u8>> {
        self.known.get_or_init(|| {
            load(&self.file).unwrap_or_else(|error| {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(%error, "the compiled shaders cannot be read");
                }
                HashMap::new()
            })
        })
    }

    fn keep(&self, key: &Key, shader: &[u8]) {
        if let Err(error) = self.write(key, shader) {
            tracing::debug!(%error, "a compiled shader is not kept");
        }
    }

    fn write(&self, key: &Key, shader: &[u8]) -> io::Result<()> {
        let length = u32::try_from(shader.len()).map_err(io::Error::other)?;
        let mut entry = Vec::with_capacity(HEAD + shader.len());
        entry.extend_from_slice(key);
        entry.extend_from_slice(blake3::hash(shader).as_bytes());
        entry.extend_from_slice(&length.to_le_bytes());
        entry.extend_from_slice(shader);
        let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
        if out.is_none() {
            if let Some(folder) = self.file.parent() {
                fs::create_dir_all(folder)?;
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.file)?;
            *out = Some(file);
        }
        match &mut *out {
            // In one piece, since another process can write into the same file.
            Some(out) => out.write_all(&entry),
            None => Ok(()),
        }
    }
}

/// Reads all shaders. What a crash has left behind the last whole one is cut off.
fn load(file: &Path) -> io::Result<HashMap<Key, Vec<u8>>> {
    if fs::metadata(file)?.len() > MOST {
        fs::remove_file(file)?;
        return Ok(HashMap::new());
    }
    let bytes = fs::read(file)?;
    let mut known = HashMap::new();
    let mut rest = &bytes[..];
    while let Some((key, shader, after)) = entry(rest) {
        known.insert(key, shader.to_vec());
        rest = after;
    }
    if !rest.is_empty() {
        let whole = bytes.len() - rest.len();
        OpenOptions::new()
            .write(true)
            .open(file)?
            .set_len(whole as u64)?;
    }
    Ok(known)
}

fn entry(bytes: &[u8]) -> Option<(Key, &[u8], &[u8])> {
    let (key, rest) = bytes.split_first_chunk::<HASH>()?;
    let (hash, rest) = rest.split_first_chunk::<HASH>()?;
    let (length, rest) = rest.split_first_chunk::<4>()?;
    let (shader, rest) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
    (blake3::hash(shader).as_bytes() == hash).then_some((*key, shader, rest))
}

#[cfg(windows)]
mod windows {
    use std::sync::Arc;
    use std::thread;

    use wgpu::hal::dx12::fastmedia::{Request, ShaderStore, set_shader_store};

    use super::*;

    struct Shared(Arc<Store>);

    impl ShaderStore for Shared {
        fn find(&self, request: &Request<'_>) -> Option<Vec<u8>> {
            self.0.find(&key(request))
        }

        fn keep(&self, request: &Request<'_>, shader: &[u8]) {
            self.0.keep(&key(request), shader);
        }
    }

    pub fn keep(folder: PathBuf) {
        let store = Arc::new(Store::new(&folder));
        set_shader_store(Box::new(Shared(store.clone())));
        // The first shader waits for the file, or reads it if this thread does not start.
        let _ = thread::Builder::new()
            .name("shaders".into())
            .spawn(move || store.known().len());
    }

    fn key(request: &Request<'_>) -> Key {
        let mut hasher = blake3::Hasher::new();
        for part in [request.target, request.entry_point, request.source] {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part.as_bytes());
        }
        hasher.update(&request.flags.to_le_bytes());
        *hasher.finalize().as_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shader_comes_back_in_the_next_start() {
        let folder = tempfile::tempdir().unwrap();
        let below = folder.path().join("cache");
        let store = Store::new(&below);
        assert_eq!(store.find(&[1; HASH]), None);
        store.keep(&[1; HASH], b"first");
        store.keep(&[2; HASH], b"");
        let next = Store::new(&below);
        assert_eq!(next.find(&[1; HASH]).as_deref(), Some(&b"first"[..]));
        assert_eq!(next.find(&[2; HASH]).as_deref(), Some(&b""[..]));
        assert_eq!(next.find(&[3; HASH]), None);
    }

    #[test]
    fn a_damaged_end_is_cut_off() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path());
        store.keep(&[1; HASH], b"first");
        let file = folder.path().join(NAME);
        let whole = fs::metadata(&file).unwrap().len();
        store.keep(&[2; HASH], b"second");
        let mut bytes = fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&file, bytes).unwrap();
        let next = Store::new(folder.path());
        assert!(next.find(&[1; HASH]).is_some());
        assert_eq!(next.find(&[2; HASH]), None);
        assert_eq!(fs::metadata(&file).unwrap().len(), whole);
        // What follows can be read again.
        next.keep(&[3; HASH], b"third");
        assert!(Store::new(folder.path()).find(&[3; HASH]).is_some());
    }
}
