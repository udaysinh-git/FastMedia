//! Files in other programs: the file manager, the usual program of a file, and a list to choose from.
//!
//! These calls can wait for the system, so they do not belong on the thread of the event loop.

#[cfg(not(any(windows, target_os = "macos")))]
mod bus;
#[cfg_attr(windows, path = "open_with/windows.rs")]
#[cfg_attr(target_os = "macos", path = "open_with/macos.rs")]
#[cfg_attr(not(any(windows, target_os = "macos")), path = "open_with/linux.rs")]
mod system;

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::Path;

/// The endings of programs, scripts, installers and links. They count on every system, since a file
/// can come from another one.
const PROGRAMS: &[&str] = &[
    // Windows
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "bat",
    "chm",
    "cmd",
    "com",
    "cpl",
    "diagcab",
    "exe",
    "gadget",
    "hlp",
    "hta",
    "inf",
    "ins",
    "isp",
    "jse",
    "library-ms",
    "lnk",
    "msc",
    "msh",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "pif",
    "ps1",
    "ps1xml",
    "psc1",
    "psd1",
    "psm1",
    "reg",
    "scf",
    "scr",
    "sct",
    "search-ms",
    "searchconnector-ms",
    "settingcontent-ms",
    "shb",
    "shs",
    "url",
    "vb",
    "vbe",
    "vbs",
    "ws",
    "wsc",
    "wsf",
    "wsh",
    "xbap",
    "xll",
    // macOS
    "action",
    "app",
    "applescript",
    "command",
    "fileloc",
    "inetloc",
    "kext",
    "mpkg",
    "pkg",
    "prefpane",
    "saver",
    "scpt",
    "scptd",
    "terminal",
    "tool",
    "webloc",
    "workflow",
    // Linux
    "appimage",
    "csh",
    "deb",
    "desktop",
    "fish",
    "flatpakref",
    "flatpakrepo",
    "ksh",
    "rpm",
    "run",
    "sh",
    "snap",
    "zsh",
    "bash",
    // Everywhere
    "class",
    "jar",
    "jnlp",
    "js",
    "lua",
    "mjs",
    "php",
    "pl",
    "py",
    "pyc",
    "pyw",
    "pyz",
    "pyzw",
    "rb",
    "rbw",
    "tcl",
];

/// Opens the file manager with this file selected. A folder is opened itself when `inside` is true.
pub fn reveal(path: &Path, inside: bool) -> io::Result<()> {
    // On macOS a program is a folder, and to open it would run it.
    system::reveal(path, inside && !is_program(path))
}

/// Opens a file in the program that the system has for it. Refuses everything that
/// [`is_program`] knows.
pub fn open(path: &Path) -> io::Result<()> {
    if is_program(path) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    system::open(path)
}

/// See [`crate::usual`].
#[cfg(target_os = "linux")]
pub(crate) fn appearance(key: &str) -> io::Result<u32> {
    system::appearance(key)
}

/// Opens a page in the browser of the user. Refuses everything that is no web address.
pub fn open_page(address: &str) -> io::Result<()> {
    if !address.starts_with("https://") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    system::open_page(address)
}

/// Shows the dialog of the system in which the user chooses a program. It is no error when the user
/// closes it.
pub fn choose_program(path: &Path) -> io::Result<()> {
    system::choose_program(path)
}

/// Programs, scripts and links to them. They are shown in the file manager and never run. Reads the
/// first bytes of the file.
pub fn is_program(path: &Path) -> bool {
    let target = fs::canonicalize(path).ok();
    let target = target.as_deref().filter(|target| *target != path);
    let has_ending = |path: &Path| {
        ending(path).is_some_and(|ending| {
            PROGRAMS.contains(&&*ending) || system::is_program_ending(&ending)
        })
    };
    has_ending(path) || target.is_some_and(has_ending) || starts_like_a_program(path)
}

/// In small letters. Windows leaves out dots and spaces at the end of a name.
fn ending(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let (_, ending) = name.trim_end_matches(['.', ' ']).rsplit_once('.')?;
    Some(ending.to_lowercase())
}

/// Unix finds programs by their content and not by their name.
fn starts_like_a_program(path: &Path) -> bool {
    // A pipe would block.
    if !fs::metadata(path).is_ok_and(|about| about.is_file()) {
        return false;
    }
    let mut start = Vec::new();
    let read = File::open(path).and_then(|file| file.take(4).read_to_end(&mut start));
    read.is_ok()
        && (start.starts_with(b"#!")
            || matches!(
                &start[..],
                b"\x7fELF"
                    | b"\xcf\xfa\xed\xfe"
                    | b"\xce\xfa\xed\xfe"
                    | b"\xca\xfe\xba\xbe"
                    | b"MZ\x90\x00"
            ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_web_address_is_a_page() {
        for address in [
            "C:\\Windows\\notepad.exe",
            "file:///etc/passwd",
            "calc:",
            "",
        ] {
            assert!(open_page(address).is_err());
        }
    }

    #[test]
    fn programs_are_known_by_name_and_by_content() {
        let folder = std::env::temp_dir().join(format!("fm-open-with-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let is = |name: &str, content: &[u8]| {
            let path = folder.join(name);
            fs::write(&path, content).unwrap();
            is_program(&path)
        };
        assert!(!is("notes.txt", b"#1 on the list"));
        assert!(!is("report.docx", b"PK\x03\x04"));
        assert!(!is("empty", b""));
        assert!(is("Setup.EXE", b""));
        assert!(is("run.sh", b"echo"));
        assert!(is("page.url", b""));
        assert!(is("tool", b"#!/bin/sh\n"));
        assert!(is("renamed.txt", b"\x7fELF\x02"));
        assert!(is_program(Path::new("gone.exe. .")));
        let error = open(&folder.join("run.sh")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        fs::remove_dir_all(&folder).unwrap();
    }
}
