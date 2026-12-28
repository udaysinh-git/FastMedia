use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use directories::{BaseDirs, ProjectDirs, UserDirs};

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
    pub fn resolve(data_dir: Option<PathBuf>) -> Self {
        // To see whether the folder beside the program takes files costs two writes, and a start asks
        // some times.
        static USUAL: OnceLock<Paths> = OnceLock::new();
        let named = env::var_os("FASTMEDIA_DATA_DIR").filter(|folder| !folder.is_empty());
        if let Some(folder) = data_dir.or_else(|| named.map(PathBuf::from)) {
            return Self::choose(Some(folder), None);
        }
        let usual = USUAL.get_or_init(|| {
            let program = env::current_exe().ok();
            Self::choose(None, program.as_deref().and_then(Path::parent))
        });
        usual.clone()
    }

    fn choose(named: Option<PathBuf>, program: Option<&Path>) -> Self {
        if let Some(folder) = named {
            // The working folder can change later.
            return Self::below(&std::path::absolute(&folder).unwrap_or(folder));
        }
        let beside = program.map(|folder| folder.join("data"));
        if let Some(folder) = beside.filter(|folder| is_writable(folder)) {
            return Self {
                portable: true,
                ..Self::below(&folder)
            };
        }
        Self::system().unwrap_or_else(|| Self::below(&env::temp_dir().join("fastmedia")))
    }

    fn below(folder: &Path) -> Self {
        Self {
            config: folder.join("config"),
            data: folder.join("data"),
            cache: folder.join("cache"),
            logs: folder.join("logs"),
            portable: false,
        }
    }

    /// `None` when the user has no home folder.
    fn system() -> Option<Self> {
        let folders = ProjectDirs::from("", "", "FastMedia")?;
        let logs = if cfg!(target_os = "macos") {
            BaseDirs::new()?.home_dir().join("Library/Logs/FastMedia")
        } else if let Some(state) = folders.state_dir() {
            state.to_owned()
        } else {
            folders.cache_dir().with_file_name("logs")
        };
        Some(Self {
            config: folders.config_dir().to_owned(),
            data: folders.data_local_dir().to_owned(),
            cache: folders.cache_dir().to_owned(),
            logs,
            portable: false,
        })
    }
}

/// A folder that the system gives every user.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum UserFolder {
    Home,
    Pictures,
    Videos,
    Music,
    Downloads,
    Desktop,
}

/// Those that this system names, whether they exist or not.
pub fn user_folders() -> Vec<(UserFolder, PathBuf)> {
    let Some(folders) = UserDirs::new() else {
        return Vec::new();
    };
    let all = [
        (UserFolder::Home, Some(folders.home_dir())),
        (UserFolder::Pictures, folders.picture_dir()),
        (UserFolder::Videos, folders.video_dir()),
        (UserFolder::Music, folders.audio_dir()),
        (UserFolder::Downloads, folders.download_dir()),
        (UserFolder::Desktop, folders.desktop_dir()),
    ];
    let named = all.into_iter();
    named
        .filter_map(|(folder, path)| Some((folder, path?.to_owned())))
        .collect()
}

/// The attributes of a folder do not tell this on Windows.
fn is_writable(folder: &Path) -> bool {
    if !folder.is_dir() {
        return false;
    }
    let probe = folder.join(format!(".write-test-{}", std::process::id()));
    let written = fs::write(&probe, b"").is_ok();
    written && fs::remove_file(&probe).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_folder_comes_before_the_one_beside_the_program() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("data")).unwrap();
        let named = folder.path().join("named");
        let paths = Paths::choose(Some(named.clone()), Some(folder.path()));
        assert_eq!(paths.config, named.join("config"));
        assert!(!paths.portable);
        assert!(!named.exists());
    }

    #[test]
    fn a_data_folder_beside_the_program_makes_it_portable() {
        let folder = tempfile::tempdir().unwrap();
        assert!(!Paths::choose(None, Some(folder.path())).portable);
        let data = folder.path().join("data");
        fs::create_dir(&data).unwrap();
        let paths = Paths::choose(None, Some(folder.path()));
        assert!(paths.portable);
        assert_eq!(paths.logs, data.join("logs"));
        assert_eq!(fs::read_dir(&data).unwrap().count(), 0);
    }

    #[test]
    fn the_system_folders_follow_the_table() {
        let Some(paths) = Paths::system() else { return };
        let ends: [&str; 4] = if cfg!(windows) {
            [
                r"FastMedia\config",
                r"FastMedia\data",
                r"FastMedia\cache",
                r"FastMedia\logs",
            ]
        } else if cfg!(target_os = "macos") {
            [
                "Application Support/FastMedia",
                "Application Support/FastMedia",
                "Caches/FastMedia",
                "Logs/FastMedia",
            ]
        } else {
            ["fastmedia"; 4]
        };
        let paths = [paths.config, paths.data, paths.cache, paths.logs];
        for (path, end) in paths.iter().zip(ends) {
            assert!(path.ends_with(end), "{} {end}", path.display());
        }
    }
}
