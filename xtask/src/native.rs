//! Fetches the prebuilt libraries of `native/lock.toml`, checked by size and SHA-256.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fmt::Write as _};

use serde::Deserialize;
use sha2::{Digest, Sha256};

const LOCK: &str = "native/lock.toml";

#[derive(Deserialize)]
struct Lock {
    file: Vec<Locked>,
}

#[derive(Debug, Deserialize)]
struct Locked {
    set: String,
    url: String,
    size: u64,
    sha256: String,
    /// How many folders around the files of the archive are left out.
    #[serde(default)]
    strip: u32,
}

pub fn run(set: Option<String>) -> Result<(), String> {
    let set = set.ok_or("usage: cargo xtask fetch-native <set of native/lock.toml>")?;
    let folder = fetch(&set)?;
    println!("{}", folder.display());
    Ok(())
}

/// The set with libmpv for the system that runs this. `None` where it comes from a package of the
/// system.
pub fn libmpv() -> Option<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => Some("libmpv-windows-x64"),
        ("windows", "aarch64") => Some("libmpv-windows-arm64"),
        _ => None,
    }
}

/// The set with the libraries of FFmpeg, as for [`libmpv`].
pub fn ffmpeg() -> Option<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => Some("ffmpeg-windows-x64"),
        _ => None,
    }
}

/// Returns `target/native/<set>` with the unpacked files.
pub fn fetch(set: &str) -> Result<PathBuf, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no parent folder")?;
    let lock = fs::read_to_string(root.join(LOCK)).map_err(|e| format!("{LOCK}: {e}"))?;
    let locked = find(&lock, set)?;
    let native = match env::var_os("CARGO_TARGET_DIR") {
        Some(target) => root.join(target).join("native"),
        None => root.join("target/native"),
    };
    let folder = native.join(set);
    // Written last, so a run that was cut off starts again.
    let stamp = native.join(format!("{set}.sha256"));
    if fs::read_to_string(&stamp).is_ok_and(|done| done == locked.sha256) {
        return Ok(folder);
    }
    fs::create_dir_all(&native).map_err(|e| at(&native, &e))?;
    let archive = native.join(format!("{set}.download"));
    run_command(
        Command::new("curl")
            .args(["--fail", "--silent", "--show-error", "--location"])
            .args(["--retry", "3", "--output"])
            .arg(&archive)
            .arg(&locked.url),
    )?;
    check(&archive, &locked)?;
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(|e| at(&folder, &e))?;
    }
    fs::create_dir_all(&folder).map_err(|e| at(&folder, &e))?;
    run_command(
        Command::new(tar()?)
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&folder)
            .arg(format!("--strip-components={}", locked.strip)),
    )?;
    fs::remove_file(&archive).map_err(|e| at(&archive, &e))?;
    fs::write(&stamp, &locked.sha256).map_err(|e| at(&stamp, &e))?;
    Ok(folder)
}

fn find(lock: &str, set: &str) -> Result<Locked, String> {
    let lock: Lock = toml::from_str(lock).map_err(|e| format!("{LOCK}: {e}"))?;
    let mut files = lock.file.into_iter();
    files
        .find(|file| file.set == set)
        .ok_or_else(|| format!("{LOCK} has no set {set}"))
}

fn check(file: &Path, locked: &Locked) -> Result<(), String> {
    let mut open = File::open(file).map_err(|e| at(file, &e))?;
    let mut hash = Sha256::new();
    let (mut size, mut buffer) = (0, vec![0; 1 << 20]);
    loop {
        let read = open.read(&mut buffer).map_err(|e| at(file, &e))?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
        size += read as u64;
    }
    let mut found = String::new();
    for byte in hash.finalize() {
        write!(found, "{byte:02x}").map_err(|e| e.to_string())?;
    }
    if (size, &found) == (locked.size, &locked.sha256) {
        Ok(())
    } else {
        Err(format!(
            "{} has {size} bytes with SHA-256 {found}, but {LOCK} wants {} bytes with {}",
            locked.url, locked.size, locked.sha256
        ))
    }
}

/// Git Bash puts GNU tar on the PATH of Windows, which cannot read zip files.
fn tar() -> Result<PathBuf, String> {
    if !cfg!(windows) {
        return Ok("tar".into());
    }
    let system = env::var_os("SystemRoot").ok_or("SystemRoot is not set")?;
    Ok(Path::new(&system).join("System32").join("tar.exe"))
}

fn run_command(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program}: {status}"))
    }
}

fn at(path: &Path, error: &io::Error) -> String {
    format!("{}: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_file_is_refused() {
        let file = env::temp_dir().join(format!("fastmedia-lock-{}", std::process::id()));
        fs::write(&file, "abc").unwrap();
        let mut locked = Locked {
            set: "test".into(),
            url: "test".into(),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            strip: 0,
        };
        assert_eq!(check(&file, &locked), Ok(()));
        locked.size = 4;
        assert!(check(&file, &locked).is_err());
        locked.size = 3;
        fs::write(&file, "abd").unwrap();
        assert!(check(&file, &locked).is_err());
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn the_lock_file_has_the_windows_libraries() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let lock = fs::read_to_string(root.join(LOCK)).unwrap();
        for set in [
            "libmpv-windows-x64",
            "libmpv-windows-arm64",
            "ffmpeg-windows-x64",
        ] {
            assert_eq!(find(&lock, set).unwrap().sha256.len(), 64);
        }
        assert!(find(&lock, "other").is_err());
    }
}
