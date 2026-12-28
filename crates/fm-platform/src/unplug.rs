//! Disks that the user takes away while the program runs.

use std::path::Path;

/// Whether a folder lies on a disk that the system gives free only when no program has a folder on
/// it open. That is a USB stick, a disk on USB or a memory card, and only Windows is like that. Asks
/// the system, so not on the interface thread.
pub fn can_be_unplugged(path: &Path) -> bool {
    system(path)
}

#[cfg(not(windows))]
fn system(_: &Path) -> bool {
    false
}

#[cfg(windows)]
fn system(path: &Path) -> bool {
    use std::fs::File;
    use std::mem::size_of_val;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use std::path::{Component, Prefix};
    use std::ptr;

    use windows_sys::Win32::Storage::FileSystem::{
        BusTypeMmc, BusTypeSd, BusTypeUsb, GetDriveTypeW,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
        StorageDeviceProperty,
    };

    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    /// Of the bus in `STORAGE_DEVICE_DESCRIPTOR`, in units of 4 bytes.
    const BUS: usize = 7;

    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let letter = char::from(letter);
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
    // SAFETY: the path ends with a zero.
    match unsafe { GetDriveTypeW(root.as_ptr()) } {
        REMOVABLE => return true,
        FIXED => {}
        _ => return false,
    }
    // Without any right to the contents, so that everybody may do it.
    let volume = File::options()
        .access_mode(0)
        .open(format!(r"\\.\{letter}:"));
    let Ok(volume) = volume else {
        return false;
    };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut about = [0_u32; 64];
    let mut len = 0;
    // SAFETY: both sizes are those of the buffers, and the handle is open.
    let known = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of_val(&query) as u32,
            about.as_mut_ptr().cast(),
            size_of_val(&about) as u32,
            &raw mut len,
            ptr::null_mut(),
        )
    };
    let bus = about[BUS] as i32;
    known != 0 && len as usize > BUS * 4 && [BusTypeUsb, BusTypeSd, BusTypeMmc].contains(&bus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disk_of_the_system_stays() {
        assert!(!can_be_unplugged(&std::env::temp_dir()));
        assert!(!can_be_unplugged(Path::new(r"\\server\photos")));
        assert!(!can_be_unplugged(Path::new("photos")));
    }
}
