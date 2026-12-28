//! Builds the programs with the `dist` profile and packs it for the current system.

use std::env::consts;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

use serde_json::Value;

use crate::native;

/// All crates share the workspace version.
const VERSION: &str = env!("CARGO_PKG_VERSION");
const MIN_MACOS: &str = "13.0";
const TEXTS: &[&str] = &[
    "README.md",
    "LICENSE-APACHE",
    "LICENSE-MIT",
    "LICENSE-unrar-rs",
];

/// Of what is built into the programs, with the name in the package.
const LICENCES: &[(&str, &str)] = &[
    (
        "crates/fm-ui/assets/source-sans/LICENSE.md",
        "LICENSE-source-sans",
    ),
    ("crates/fm-ui/assets/phosphor/LICENSE", "LICENSE-phosphor"),
];

/// The version of the build in native/lock.toml. The filters and devices of FFmpeg stay out.
const FFMPEG: &[&str] = &[
    "avcodec-63.dll",
    "avformat-63.dll",
    "avutil-61.dll",
    "swresample-7.dll",
    "swscale-10.dll",
];

pub fn run() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("xtask has no parent folder")?;
    let programs = build(root)?;
    let target = programs[0]
        .ancestors()
        .nth(2)
        .ok_or("the program is not in a target folder")?;

    let name = package_name(consts::OS, consts::ARCH);
    let work = target.join("package-work");
    let stage = work.join(&name);
    let out = target.join("package");
    empty_dir(&work)?;
    empty_dir(&out)?;
    empty_dir(&stage)?;
    for file in TEXTS.iter().map(|text| root.join(text)).chain(programs) {
        copy_into(&file, &stage)?;
    }
    for (file, name) in LICENCES {
        let from = root.join(file);
        fs::copy(&from, stage.join(name)).map_err(|e| at(&from, &e))?;
    }

    if let Some(set) = native::libmpv() {
        let folder = native::fetch(set)?;
        copy_into(&folder.join("libmpv-2.dll"), &stage)?;
        let licence = stage.join("LICENSE-libmpv");
        fs::copy(folder.join("LICENSE.GPL"), &licence).map_err(|e| at(&licence, &e))?;
    }

    if let Some(set) = native::ffmpeg() {
        let folder = native::fetch(set)?;
        for library in FFMPEG {
            copy_into(&folder.join("bin").join(library), &stage)?;
        }
        let licence = stage.join("LICENSE-ffmpeg");
        fs::copy(folder.join("LICENSE"), &licence).map_err(|e| at(&licence, &e))?;
    }

    let packaging = root.join("packaging");
    match consts::OS {
        "windows" => windows(&packaging, &work, &name, &out)?,
        "macos" => run_command(
            Command::new("bash")
                .arg(packaging.join("macos/dmg.sh"))
                .arg(&stage)
                .arg(out.join(format!("{name}.dmg")))
                .args([VERSION, MIN_MACOS]),
        )?,
        "linux" => linux(&packaging, &work, &name, &out)?,
        other => return Err(format!("no package for {other}")),
    }

    for entry in fs::read_dir(&out).map_err(|e| at(&out, &e))? {
        let entry = entry.map_err(|e| at(&out, &e))?;
        let size = entry.metadata().map_err(|e| at(&entry.path(), &e))?.len();
        println!("{} ({size} bytes)", entry.path().display());
    }
    Ok(())
}

/// `fm-worker` decodes files for `fastmedia`, which looks for it beside itself.
const PROGRAMS: [&str; 2] = ["fastmedia", "fm-worker"];

/// Returns the paths of the programs, which depend on the target folder of the user's Cargo config.
fn build(root: &Path) -> Result<[PathBuf; 2], String> {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command
        .current_dir(root)
        .args(["build", "--locked", "--profile", "dist"])
        .args(PROGRAMS.map(|name| format!("--package={name}")))
        .args(["--features", "fastmedia/full"])
        .arg("--message-format=json-render-diagnostics")
        .env("MACOSX_DEPLOYMENT_TARGET", MIN_MACOS)
        .stderr(Stdio::inherit());
    if cfg!(windows) {
        // The program must start on systems without the Visual C++ runtime. Cargo ignores the
        // setting while one of these is there.
        command
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS");
        command.args([
            "--config",
            "target.'cfg(windows)'.rustflags=['-Ctarget-feature=+crt-static']",
        ]);
    }
    let output = command
        .output()
        .map_err(|e| format!("cannot start cargo build: {e}"))?;
    if !output.status.success() {
        return Err(format!("cargo build: {}", output.status));
    }
    let messages = String::from_utf8_lossy(&output.stdout);
    let path = |name| {
        program_path(&messages, name).ok_or_else(|| format!("cargo build reported no {name}"))
    };
    Ok([path(PROGRAMS[0])?, path(PROGRAMS[1])?])
}

fn program_path(messages: &str, name: &str) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["target"]["name"] == name)
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
}

fn package_name(os: &str, arch: &str) -> String {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("FastMedia-{VERSION}-{os}-{arch}")
}

fn windows(packaging: &Path, work: &Path, name: &str, out: &Path) -> Result<(), String> {
    let stage = work.join(name);
    let compiler = env::var_os("ISCC").unwrap_or_else(|| "ISCC.exe".into());
    run_command(
        Command::new(compiler)
            .arg("/Qp")
            .arg(format!("/DAppVersion={VERSION}"))
            .arg(format!("/DSourceDir={}", stage.display()))
            .arg(format!("/DOutputDir={}", out.display()))
            .arg(format!("/DOutputName={name}-setup"))
            .arg(packaging.join("windows").join("fastmedia.iss")),
    )?;

    // This folder makes a copy portable, so it is made after the installer.
    empty_dir(&stage.join("data"))?;
    // Git Bash puts GNU tar on the PATH, which cannot write zip files.
    let system = env::var_os("SystemRoot").ok_or("SystemRoot is not set")?;
    run_command(
        Command::new(Path::new(&system).join("System32").join("tar.exe"))
            .args(["-a", "-c", "-f"])
            .arg(out.join(format!("{name}.zip")))
            .arg("-C")
            .arg(work)
            .arg(name),
    )
}

fn linux(packaging: &Path, work: &Path, name: &str, out: &Path) -> Result<(), String> {
    run_command(
        Command::new("bash")
            .arg(packaging.join("linux/appimage.sh"))
            .arg(work.join(name))
            .arg(out.join(format!("{name}.AppImage")))
            .arg(VERSION),
    )?;
    run_command(
        Command::new("tar")
            .args(["--owner=0", "--group=0", "--numeric-owner", "-czf"])
            .arg(out.join(format!("{name}.tar.gz")))
            .arg("-C")
            .arg(work)
            .arg(name),
    )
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

fn empty_dir(path: &Path) -> Result<(), String> {
    if path.exists() {
        fs::remove_dir_all(path).map_err(|e| at(path, &e))?;
    }
    fs::create_dir_all(path).map_err(|e| at(path, &e))
}

fn copy_into(file: &Path, folder: &Path) -> Result<(), String> {
    let name = file
        .file_name()
        .ok_or_else(|| format!("{} is not a file", file.display()))?;
    fs::copy(file, folder.join(name)).map_err(|e| at(file, &e))?;
    Ok(())
}

fn at(path: &Path, error: &std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_use_short_architectures() {
        let name = package_name("windows", "x86_64");
        assert_eq!(name, format!("FastMedia-{VERSION}-windows-x64"));
        let name = package_name("macos", "aarch64");
        assert_eq!(name, format!("FastMedia-{VERSION}-macos-arm64"));
    }

    #[test]
    fn every_bundled_licence_is_there() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let bundled = LICENCES.iter().map(|(file, _)| file);
        for file in TEXTS.iter().chain(bundled) {
            assert!(root.join(file).is_file(), "{file}");
        }
    }

    #[test]
    fn program_path_skips_libraries_and_other_programs() {
        let messages = r#"
            {"reason":"compiler-artifact","target":{"name":"fastmedia"},"executable":null}
            {"reason":"compiler-artifact","target":{"name":"other"},"executable":"/t/dist/other"}
            {"reason":"compiler-artifact","target":{"name":"fastmedia"},"executable":"/t/dist/fastmedia"}
            {"reason":"build-finished","success":true}"#;
        let path = |name| program_path(messages, name);
        assert_eq!(path("fastmedia"), Some("/t/dist/fastmedia".into()));
        assert_eq!(path("fm-worker"), None);
    }
}
