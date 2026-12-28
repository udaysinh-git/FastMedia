//! The drives of Windows. Other systems mount theirs in folders.

use std::path::PathBuf;

/// A drive with something in it, such as `E:\`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Drive {
    pub path: PathBuf,
    /// Empty when it has none.
    pub label: String,
}

/// Asks the system. A drive on the network is not touched, since it can take long to answer. Not on
/// the interface thread all the same.
#[cfg(windows)]
pub fn drives() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SetThreadErrorMode,
    };
    const NO_ROOT: u32 = 1;
    const REMOTE: u32 = 4;
    // SAFETY: the old mode is not wanted. Without this Windows asks the user for a disk when a
    // reader is empty.
    unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, std::ptr::null_mut()) };
    // SAFETY: takes nothing and returns one bit for each letter.
    let letters = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for (index, letter) in ('A'..='Z').enumerate() {
        if letters & (1 << index) == 0 {
            continue;
        }
        let path = format!("{letter}:\\");
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: the path ends with a zero.
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        let label = match kind {
            0 | NO_ROOT => continue,
            REMOTE => String::new(),
            _ => match label(&wide) {
                Some(label) => label,
                None => continue,
            },
        };
        drives.push(Drive {
            path: path.into(),
            label,
        });
    }
    drives
}

/// `None` when nothing is in the drive. `root` ends with a zero.
#[cfg(windows)]
fn label(root: &[u16]) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let mut name = [0; 261];
    let null = std::ptr::null_mut;
    // SAFETY: the path ends with a zero, `name` is as long as the call says, and everything else may
    // be null.
    let known = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            name.as_mut_ptr(),
            name.len() as u32,
            null(),
            null(),
            null(),
            std::ptr::null_mut(),
            0,
        )
    };
    let end = name.iter().position(|unit| *unit == 0)?;
    (known != 0).then(|| String::from_utf16_lossy(&name[..end]))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_drive_of_the_program_is_there() {
        let program = std::env::current_exe().unwrap();
        let drives = drives();
        assert!(
            drives.iter().any(|drive| program.starts_with(&drive.path)),
            "{drives:?}"
        );
    }
}
