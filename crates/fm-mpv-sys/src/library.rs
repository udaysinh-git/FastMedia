use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::sys::Functions;

/// The file name of the library on this system.
pub const NAME: &str = if cfg!(windows) {
    "libmpv-2.dll"
} else if cfg!(target_os = "macos") {
    "libmpv.2.dylib"
} else {
    "libmpv.so.2"
};

/// Path of a library to use in place of the one that is found.
const VARIABLE: &str = "FASTMEDIA_LIBMPV";
/// The major version of the client API that this binding is written for.
const MAJOR: u32 = 2;

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("{NAME} was not found")]
    Missing,
    #[error("{} cannot be loaded: {reason}", .path.display())]
    Broken { path: PathBuf, reason: String },
    #[error("{} has the client API {found}, but {MAJOR} is needed", .path.display())]
    Version { path: PathBuf, found: u32 },
}

/// libmpv. Once loaded it stays until the program ends.
pub struct Library {
    pub(crate) functions: Functions,
    /// Keeps the functions valid.
    _library: libloading::Library,
    path: PathBuf,
    version: u32,
}

impl Library {
    /// Loads the library at the first call, which can take a few hundred milliseconds. After a
    /// failure the next call looks again.
    pub fn get() -> Result<&'static Self, LoadError> {
        static LIBRARY: OnceLock<Library> = OnceLock::new();
        static LOADING: Mutex<()> = Mutex::new(());

        if let Some(library) = LIBRARY.get() {
            return Ok(library);
        }
        let _one = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(library) = LIBRARY.get() {
            return Ok(library);
        }
        let library = Self::load()?;
        tracing::info!(
            path = %library.path.display(),
            api = format!("{}.{}", library.version >> 16, library.version & 0xFFFF),
            "libmpv is loaded"
        );
        Ok(LIBRARY.get_or_init(|| library))
    }

    /// Where it was found.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Client API, major and minor.
    pub fn api_version(&self) -> [u32; 2] {
        [self.version >> 16, self.version & 0xFFFF]
    }

    fn load() -> Result<Self, LoadError> {
        let mut problem = LoadError::Missing;
        for path in candidates() {
            // A bare name is looked up by the system.
            if path.is_absolute() && !path.is_file() {
                continue;
            }
            match Self::open(&path) {
                Ok(library) => return Ok(library),
                // The system says the same for a name that it does not know.
                Err(LoadError::Broken { .. }) if !path.is_absolute() => {}
                Err(error) => problem = error,
            }
        }
        Err(problem)
    }

    fn open(path: &Path) -> Result<Self, LoadError> {
        let broken = |error: libloading::Error| LoadError::Broken {
            path: path.to_owned(),
            reason: error.to_string(),
        };
        // SAFETY: the file is libmpv by its name and place. Its initialisers need nothing from us.
        let library = unsafe { open(path) }.map_err(broken)?;
        // SAFETY: the library is stored next to the functions.
        let functions = unsafe { Functions::find(&library) }.map_err(broken)?;
        // SAFETY: the function takes nothing and can be called at any time.
        let version = unsafe { (functions.mpv_client_api_version)() };
        // It has 32 bits on every system.
        #[allow(clippy::unnecessary_cast)]
        let version = version as u32;
        if version >> 16 != MAJOR {
            return Err(LoadError::Version {
                path: path.to_owned(),
                found: version >> 16,
            });
        }
        Ok(Self {
            functions,
            _library: library,
            path: path.to_owned(),
            version,
        })
    }
}

#[cfg(windows)]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    use libloading::os::windows::{
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, Library,
    };
    // Not from the working folder, which can be the one with the videos.
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
    // SAFETY: up to the caller.
    unsafe { Library::load_with_flags(path, flags) }.map(Into::into)
}

#[cfg(not(windows))]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    // SAFETY: up to the caller.
    unsafe { libloading::Library::new(path) }
}

static CHOSEN: OnceLock<PathBuf> = OnceLock::new();

/// Tries this file before the usual places. Nothing happens with an empty path, and after the first
/// call.
pub fn use_library(path: PathBuf) {
    if !path.as_os_str().is_empty() {
        let _ = CHOSEN.set(path);
    }
}

/// In the order in which they are tried.
fn candidates() -> Vec<PathBuf> {
    if let Some(path) = env::var_os(VARIABLE) {
        return vec![path.into()];
    }
    let mut paths = Vec::new();
    paths.extend(CHOSEN.get().cloned());
    let program = env::current_exe().unwrap_or_default();
    if let Some(folder) = program.parent() {
        paths.push(folder.join(NAME));
        if cfg!(target_os = "macos") {
            paths.push(folder.join("../Frameworks").join(NAME));
        }
        // What `cargo xtask fetch-native` has put into the target folder, for programs in
        // `target/debug` and tests in `target/debug/build/<crate>/<hash>/out`.
        if cfg!(all(windows, debug_assertions)) {
            let set = if cfg!(target_arch = "aarch64") {
                "native/libmpv-windows-arm64"
            } else {
                "native/libmpv-windows-x64"
            };
            let targets = folder.ancestors().skip(1).take(5);
            paths.extend(targets.map(|target| target.join(set).join(NAME)));
        }
    }
    if cfg!(target_os = "macos") {
        // Programs from the Finder do not search the folders of Homebrew and MacPorts.
        for folder in ["/opt/homebrew/lib", "/usr/local/lib", "/opt/local/lib"] {
            paths.push(Path::new(folder).join(NAME));
        }
    }
    if cfg!(all(unix, not(target_os = "macos"))) {
        paths.push(NAME.into());
    }
    paths.retain(|path| path.is_absolute() || !cfg!(windows));
    paths
}
