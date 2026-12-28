use std::env;
use std::ffi::{CStr, CString, c_char, c_int};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::OnceLock;

use crate::layout::{LAYOUTS, Layout};
use crate::sys::*;

/// Folder with the libraries to use in place of those that are found.
const VARIABLE: &str = "FASTMEDIA_FFMPEG";

#[derive(Clone, Debug, thiserror::Error)]
pub enum LoadError {
    #[error("the libraries of FFmpeg were not found")]
    Missing,
    #[error("FFmpeg in {} cannot be loaded: {reason}", .folder.display())]
    Broken { folder: PathBuf, reason: String },
    #[error("{name} has the major version {found}, but {needed} is needed")]
    Version {
        name: &'static str,
        found: u32,
        needed: u32,
    },
}

/// A negative answer of FFmpeg.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Error(pub i32);

impl Error {
    pub const END: Self = Self(AVERROR_EOF);
    pub const INVALID: Self = Self(AVERROR_INVALIDDATA);
    pub(crate) const MEMORY: Self = Self(AVERROR_ENOMEM);
}

impl std::error::Error for Error {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Ok(library) = Library::get() else {
            return write!(f, "error {}", self.0);
        };
        let mut text = [0u8; 128];
        // SAFETY: the function writes a text that ends with zero into the given room.
        unsafe {
            (library.functions.av_strerror)(self.0, text.as_mut_ptr().cast(), text.len());
        }
        let text = CStr::from_bytes_until_nul(&text).unwrap_or_default();
        f.write_str(&text.to_string_lossy())
    }
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({self})", self.0)
    }
}

pub(crate) fn check(code: c_int) -> Result<(), Error> {
    if code < 0 { Err(Error(code)) } else { Ok(()) }
}

/// The libraries of FFmpeg. Once loaded they stay until the program ends.
pub struct Library {
    pub(crate) functions: Functions,
    pub(crate) layout: Layout,
    pub(crate) rgba: c_int,
    pub(crate) rgba16: c_int,
    /// Keep the functions valid.
    _libraries: Libraries,
    /// avcodec needs it, and finds it more surely when it is there already.
    _swresample: Option<libloading::Library>,
}

impl Library {
    /// Loads the libraries on the first call. A failure is final as well.
    pub fn get() -> Result<&'static Self, LoadError> {
        static LIBRARY: OnceLock<Result<Library, LoadError>> = OnceLock::new();
        let library = LIBRARY.get_or_init(|| {
            let library = Self::load();
            match &library {
                Ok(library) => {
                    tracing::info!(avcodec = library.layout.avcodec, "FFmpeg is loaded");
                }
                Err(error) => tracing::warn!(%error, "no FFmpeg"),
            }
            library
        });
        library.as_ref().map_err(Clone::clone)
    }

    /// Major version of avcodec.
    pub fn major(&self) -> u32 {
        self.layout.avcodec
    }

    fn load() -> Result<Self, LoadError> {
        let mut problem = LoadError::Missing;
        for folder in folders() {
            for layout in &LAYOUTS {
                if let Some(folder) = &folder
                    && !folder.join(name("avcodec", layout.avcodec)).is_file()
                {
                    continue;
                }
                match Self::open(folder.as_deref(), layout) {
                    Ok(library) => return Ok(library),
                    // The system says the same for a name that it does not know.
                    Err(LoadError::Broken { .. }) if folder.is_none() => {}
                    Err(error) => problem = error,
                }
            }
        }
        Err(problem)
    }

    /// Without a folder, the system looks for the names.
    fn open(folder: Option<&Path>, layout: &Layout) -> Result<Self, LoadError> {
        let broken = |error: libloading::Error| LoadError::Broken {
            folder: folder.unwrap_or(Path::new("the system")).to_owned(),
            reason: error.to_string(),
        };
        let load = |library: &str, major: u32| {
            let name = name(library, major);
            let path = folder.map_or_else(|| name.clone().into(), |folder| folder.join(&name));
            // SAFETY: the file is a library of FFmpeg by its name and place. Its initialisers need
            // nothing from us.
            unsafe { open(&path) }.map_err(broken)
        };
        // In the order in which they need each other.
        let avutil = load("avutil", layout.avutil)?;
        let swresample = load("swresample", layout.swresample).ok();
        let avcodec = load("avcodec", layout.avcodec)?;
        let avformat = load("avformat", layout.avformat)?;
        let swscale = load("swscale", layout.swscale)?;
        let libraries = Libraries {
            avutil,
            avcodec,
            avformat,
            swscale,
        };
        // SAFETY: the libraries are stored next to the functions.
        let functions = unsafe { Functions::find(&libraries) }.map_err(broken)?;
        // SAFETY: the functions take nothing and can be called at any time.
        let versions = unsafe {
            [
                ("avutil", (functions.avutil_version)(), layout.avutil),
                ("avcodec", (functions.avcodec_version)(), layout.avcodec),
                ("avformat", (functions.avformat_version)(), layout.avformat),
                ("swscale", (functions.swscale_version)(), layout.swscale),
            ]
        };
        for (name, version, needed) in versions {
            let found = version >> 16;
            if found != needed {
                return Err(LoadError::Version {
                    name,
                    found,
                    needed,
                });
            }
        }
        // SAFETY: the texts end with zero. The level only concerns what FFmpeg writes to stderr.
        let (rgba, rgba16) = unsafe {
            (functions.av_log_set_level)(AV_LOG_QUIET);
            (
                (functions.av_get_pix_fmt)(c"rgba".as_ptr()),
                (functions.av_get_pix_fmt)(c"rgba64le".as_ptr()),
            )
        };
        Ok(Self {
            functions,
            layout: *layout,
            rgba,
            rgba16,
            _libraries: libraries,
            _swresample: swresample,
        })
    }
}

/// Options for a call. FFmpeg takes out what it knows and the rest is dropped.
pub(crate) struct Dictionary<'a> {
    pub library: &'a Library,
    pub entries: *mut AVDictionary,
}

impl<'a> Dictionary<'a> {
    pub fn new(library: &'a Library, entries: &[(&CStr, &str)]) -> Self {
        let mut dictionary = Self {
            library,
            entries: ptr::null_mut(),
        };
        for (key, value) in entries {
            let Ok(value) = CString::new(*value) else {
                continue;
            };
            let set = library.functions.av_dict_set;
            // SAFETY: FFmpeg copies both texts. It leaves the entries as they are when it fails.
            unsafe { set(&mut dictionary.entries, key.as_ptr(), value.as_ptr(), 0) };
        }
        dictionary
    }
}

impl Drop for Dictionary<'_> {
    fn drop(&mut self) {
        // SAFETY: the entries come from `av_dict_set` and may be null.
        unsafe { (self.library.functions.av_dict_free)(&mut self.entries) };
    }
}

/// # Safety
/// `text` ends with zero and is never changed or freed.
pub(crate) unsafe fn constant(text: *const c_char) -> &'static str {
    // SAFETY: up to the caller.
    let text = unsafe { CStr::from_ptr(text) };
    text.to_str().unwrap_or_default()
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

/// File name of a library on this system.
fn name(library: &str, major: u32) -> String {
    if cfg!(windows) {
        format!("{library}-{major}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{library}.{major}.dylib")
    } else {
        format!("lib{library}.so.{major}")
    }
}

/// In the order in which they are tried. `None` leaves the search to the system.
fn folders() -> Vec<Option<PathBuf>> {
    if let Some(folder) = env::var_os(VARIABLE) {
        return vec![Some(folder.into())];
    }
    let mut folders = Vec::new();
    let program = env::current_exe().unwrap_or_default();
    if let Some(folder) = program.parent() {
        folders.push(Some(folder.to_owned()));
        if cfg!(target_os = "macos") {
            folders.push(Some(folder.join("../Frameworks")));
        }
        // What `cargo xtask fetch-native` has put into the target folder, for programs in
        // `target/debug` and tests in `target/debug/build/<crate>/<hash>/out`.
        if cfg!(all(windows, debug_assertions)) {
            let targets = folder.ancestors().skip(1).take(5);
            folders
                .extend(targets.map(|target| Some(target.join("native/ffmpeg-windows-x64/bin"))));
        }
    }
    if cfg!(target_os = "macos") {
        // Programs from the Finder do not search the folders of Homebrew and MacPorts.
        for folder in ["/opt/homebrew/lib", "/usr/local/lib", "/opt/local/lib"] {
            folders.push(Some(folder.into()));
        }
    }
    if cfg!(all(unix, not(target_os = "macos"))) {
        folders.push(None);
    }
    folders
}
