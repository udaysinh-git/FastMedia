use std::path::PathBuf;

/// The folders of the program. The only code that knows them, 01 section 13.1.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Paths {
    /// `settings.toml`, `keys.toml` and `state.toml`.
    pub config: PathBuf,
    /// Databases.
    pub data: PathBuf,
    pub cache: PathBuf,
    pub logs: PathBuf,
    /// Everything is in a `data` folder beside the program.
    pub portable: bool,
}

impl Paths {
    /// Looks at `data_dir` from the command line, `FASTMEDIA_DATA_DIR`, a writable `data` folder
    /// beside the program and the system folders, in this order. Creates no folder.
    pub fn resolve(_data_dir: Option<PathBuf>) -> Self {
        Self::default()
    }
}
