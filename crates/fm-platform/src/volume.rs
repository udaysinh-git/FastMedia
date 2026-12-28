//! The disk that a path is on, in a form that stays when its letter or mount point changes.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use fm_core::Volume;

/// Another disk can get the same letter, so an answer does not count forever.
const KEEP: Duration = Duration::from_secs(5);

/// Give it to [`fm_core::set_volumes`]. Asks the system at most every few seconds for each disk,
/// which may wait for one that sleeps or for the network, so it does not belong on the interface
/// thread.
pub fn volume_of(path: &Path) -> Volume {
    static KNOWN: Mutex<Vec<(PathBuf, Instant, Volume)>> = Mutex::new(Vec::new());
    let Some(root) = system::root(path) else {
        return Volume::Fixed;
    };
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let found = known()
        .iter()
        .find(|(at, since, _)| *at == root && since.elapsed() < KEEP)
        .map(|(.., volume)| volume.clone());
    if let Some(volume) = found {
        return volume;
    }
    let volume = system::look(&root).unwrap_or_default();
    let mut known = known();
    known.retain(|(at, since, _)| *at != root && since.elapsed() < KEEP);
    known.push((root, Instant::now(), volume.clone()));
    volume
}

#[cfg(windows)]
mod system {
    use std::ffi::OsString;
    use std::fs::OpenOptions;
    use std::mem::size_of;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Path, PathBuf, Prefix};
    use std::ptr::null_mut;

    use fm_core::Volume;
    use windows_sys::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    use windows_sys::Win32::Storage::FileSystem::{
        BusType1394, BusTypeUsb, GetDriveTypeW, GetVolumeInformationW,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
        STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    };

    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    const REMOTE: u32 = 4;

    /// `E:\` or `\\server\photos\`.
    pub fn root(path: &Path) -> Option<PathBuf> {
        let mut parts = path.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return None;
        };
        let is_disk = matches!(
            prefix.kind(),
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..)
        );
        let is_rooted = parts.next() == Some(Component::RootDir);
        let mut root = prefix.as_os_str().to_owned();
        root.push("\\");
        (is_disk && is_rooted).then(|| root.into())
    }

    pub fn look(root: &Path) -> Option<Volume> {
        let Some(Component::Prefix(prefix)) = root.components().next() else {
            return None;
        };
        let letter = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => char::from(letter),
            _ => {
                return Some(Volume::Network {
                    name: root.to_owned(),
                    root: root.to_owned(),
                });
            }
        };
        let drive = wide(format!("{letter}:\\").as_ref());
        // SAFETY: the text ends with a zero.
        let kind = unsafe { GetDriveTypeW(drive.as_ptr()) };
        if kind == REMOTE {
            return Some(Volume::Network {
                name: share(letter).unwrap_or_else(|| root.to_owned()),
                root: root.to_owned(),
            });
        }
        // A disk in a USB case says that it is a fixed one.
        if kind != REMOVABLE && !(kind == FIXED && is_outside(letter)) {
            return None;
        }
        Some(Volume::Removable {
            id: format!("{:08x}", serial(&drive)?),
            root: root.to_owned(),
        })
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    /// `\\server\photos` of a letter that stands for it.
    fn share(letter: char) -> Option<PathBuf> {
        let device = wide(format!("{letter}:").as_ref());
        let mut name = [0; 1024];
        let mut len = name.len() as u32;
        // SAFETY: `device` ends with a zero, and `name` is as long as `len` says.
        let error = unsafe { WNetGetConnectionW(device.as_ptr(), name.as_mut_ptr(), &raw mut len) };
        let end = name.iter().position(|unit| *unit == 0)?;
        (error == 0 && end > 0).then(|| OsString::from_wide(&name[..end]).into())
    }

    /// The number that a disk gets when it is formatted. `drive` ends with a zero.
    fn serial(drive: &[u16]) -> Option<u32> {
        let mut serial = 0;
        // SAFETY: the text ends with a zero, the system writes one number, and the rest may be null.
        let known = unsafe {
            GetVolumeInformationW(
                drive.as_ptr(),
                null_mut(),
                0,
                &raw mut serial,
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            )
        };
        (known != 0 && serial != 0).then_some(serial)
    }

    /// Whether a disk is connected by a cable that can be pulled out.
    fn is_outside(letter: char) -> bool {
        // No access rights are needed for a question about the device.
        let device = format!(r"\\.\{letter}:");
        let Ok(device) = OpenOptions::new().access_mode(0).open(device) else {
            return false;
        };
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        let mut about = STORAGE_DEVICE_DESCRIPTOR::default();
        let mut written = 0;
        // SAFETY: both structures live through the call and are as long as it says. What does not
        // fit into the second one is left out.
        let known = unsafe {
            DeviceIoControl(
                device.as_raw_handle(),
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&raw const query).cast(),
                size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                (&raw mut about).cast(),
                size_of::<STORAGE_DEVICE_DESCRIPTOR>() as u32,
                &raw mut written,
                null_mut(),
            )
        };
        known != 0 && [BusTypeUsb, BusType1394].contains(&about.BusType)
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::path::{Path, PathBuf};

    use fm_core::Volume;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{
        NSNumber, NSString, NSURL, NSURLResourceKey, NSURLVolumeIsInternalKey,
        NSURLVolumeUUIDStringKey,
    };

    /// Everything but the disk of the system is mounted there.
    pub fn root(path: &Path) -> Option<PathBuf> {
        let name = path.strip_prefix("/Volumes").ok()?.components().next()?;
        Some(Path::new("/Volumes").join(name))
    }

    pub fn look(root: &Path) -> Option<Volume> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(root.to_str()?));
        let ask = |key: &NSURLResourceKey| -> Option<Retained<AnyObject>> {
            let mut value = None;
            // SAFETY: the type of the answer is checked below.
            unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
            value
        };
        // SAFETY: both names are constants of the framework.
        let (is_internal, id) = unsafe { (NSURLVolumeIsInternalKey, NSURLVolumeUUIDStringKey) };
        let is_internal = ask(is_internal)?.downcast::<NSNumber>().ok()?;
        if is_internal.boolValue() {
            return None;
        }
        let id = ask(id)?.downcast::<NSString>().ok()?;
        Some(Volume::Removable {
            id: id.to_string(),
            root: root.to_owned(),
        })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    use fm_core::Volume;

    /// Desktops mount disks that are plugged in at `/run/media/user/label` or `/media/user/label`,
    /// and older ones at `/media/label`.
    pub fn root(path: &Path) -> Option<PathBuf> {
        let top = ["/run/media", "/media"].map(Path::new);
        let top = top.into_iter().find(|top| path.starts_with(top))?;
        let outside = fs::metadata(top).ok()?.dev();
        let below: Vec<&Path> = path
            .ancestors()
            .take_while(|folder| *folder != top)
            .collect();
        // The first folder on another device.
        let mut below = below.into_iter().rev().take(2);
        below
            .find(|folder| fs::metadata(folder).is_ok_and(|about| about.dev() != outside))
            .map(Path::to_owned)
    }

    pub fn look(root: &Path) -> Option<Volume> {
        let device = fs::metadata(root).ok()?.dev();
        let mut disks = fs::read_dir("/dev/disk/by-uuid").ok()?.flatten();
        let disk = disks.find(|disk| {
            let about = fs::metadata(disk.path());
            about.is_ok_and(|about| about.rdev() == device)
        })?;
        Some(Volume::Removable {
            id: disk.file_name().to_str()?.to_owned(),
            root: root.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disk_of_the_system_is_a_fixed_one() {
        let folder = std::env::temp_dir();
        assert_eq!(volume_of(&folder), Volume::Fixed);
        assert_eq!(volume_of(Path::new("photos")), Volume::Fixed);
    }

    #[cfg(windows)]
    #[test]
    fn a_share_is_known_by_its_name() {
        let path = Path::new(r"\\server\photos\2024");
        let volume = volume_of(path);
        assert!(matches!(volume, Volume::Network { .. }));
        assert_eq!(volume.lasting(path), fm_core::VPath::local(path));
    }
}
