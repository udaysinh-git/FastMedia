//! For work that nobody has asked for: whether the computer has power to spare, a thread that
//! stands back behind all others, and disks that are always there.

use std::path::Path;

/// Where the computer gets its power from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PowerStatus {
    /// Also when the system does not say, as on most desktops.
    Mains,
    /// With the charge in percent, if it is known.
    Battery(Option<u8>),
}

/// Asks the system. Takes microseconds up to a millisecond, on any thread.
pub fn power_status() -> PowerStatus {
    system::power()
}

/// While `on`, the calling thread gets processor and disk only when nobody else wants them. Linux
/// lets a thread stand back but not come forward again, so there it stays that way.
pub fn background_thread(on: bool) {
    system::background(on);
}

/// Whether a folder may be read without being asked for: it lies on a disk of this computer that is
/// always there, and the system does not ask the user about it.
pub fn is_fixed_disk(path: &Path) -> bool {
    system::is_fixed(path)
}

/// Bytes that are free for this user on the disk of an existing folder.
pub fn free_space(folder: &Path) -> Option<u64> {
    system::free(folder)
}

#[cfg(windows)]
mod system {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Path, Prefix};

    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        THREAD_MODE_BACKGROUND_END,
    };

    use super::PowerStatus;

    const DRIVE_FIXED: u32 = 3;
    const DRIVE_RAMDISK: u32 = 6;

    pub fn power() -> PowerStatus {
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: the structure is writable.
        let known = unsafe { GetSystemPowerStatus(&raw mut status) } != 0;
        // 0 is the battery, 1 the mains, 255 unknown.
        if known && status.ACLineStatus == 0 {
            let charge = status.BatteryLifePercent;
            PowerStatus::Battery((charge <= 100).then_some(charge))
        } else {
            PowerStatus::Mains
        }
    }

    pub fn background(on: bool) {
        let mode = if on {
            THREAD_MODE_BACKGROUND_BEGIN
        } else {
            THREAD_MODE_BACKGROUND_END
        };
        // SAFETY: the pseudo handle of this thread is always valid.
        if unsafe { SetThreadPriority(GetCurrentThread(), mode) } == 0 {
            tracing::debug!(on, "the thread keeps its priority");
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub fn is_fixed(path: &Path) -> bool {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
            return false;
        };
        let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: the text ends with a zero.
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        matches!(kind, DRIVE_FIXED | DRIVE_RAMDISK)
    }

    pub fn free(folder: &Path) -> Option<u64> {
        let folder = wide(folder);
        let mut bytes = 0;
        let none = std::ptr::null_mut();
        // SAFETY: the text ends with a zero, and the system writes one number.
        let known =
            unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &raw mut bytes, none, none) } != 0;
        known.then_some(bytes)
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::{CStr, c_char, c_int, c_long, c_void};
    use std::path::Path;

    use objc2_foundation::{NSFileManager, NSFileSystemFreeSize, NSNumber, NSString};

    use super::PowerStatus;

    type Ref = *const c_void;

    const PRIO_DARWIN_THREAD: c_int = 3;
    const PRIO_DARWIN_BG: c_int = 0x1000;
    /// `kIOPSTimeRemainingUnlimited`: not on a battery.
    const UNLIMITED: f64 = -2.0;
    const UTF8: u32 = 0x0800_0100;
    const NUMBER_INT: c_long = 9;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSGetTimeRemainingEstimate() -> f64;
        fn IOPSCopyPowerSourcesInfo() -> Ref;
        fn IOPSCopyPowerSourcesList(info: Ref) -> Ref;
        fn IOPSGetPowerSourceDescription(info: Ref, source: Ref) -> Ref;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(array: Ref) -> c_long;
        fn CFArrayGetValueAtIndex(array: Ref, index: c_long) -> Ref;
        fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
        fn CFNumberGetValue(number: Ref, kind: c_long, value: *mut c_void) -> u8;
        fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
        fn CFRelease(object: Ref);
    }

    unsafe extern "C" {
        fn setpriority(which: c_int, who: u32, priority: c_int) -> c_int;
    }

    /// A reference that is given back.
    struct Owned(Ref);

    impl Owned {
        fn new(object: Ref) -> Option<Self> {
            (!object.is_null()).then_some(Self(object))
        }
    }

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: it was created for us and is not null.
            unsafe { CFRelease(self.0) };
        }
    }

    pub fn power() -> PowerStatus {
        // SAFETY: takes nothing and returns a number.
        if unsafe { IOPSGetTimeRemainingEstimate() } == UNLIMITED {
            PowerStatus::Mains
        } else {
            PowerStatus::Battery(charge())
        }
    }

    /// Of the first battery, in percent.
    fn charge() -> Option<u8> {
        // SAFETY: created objects are released by `Owned`, those from a getter live as long as the
        // object that they belong to, and none is used when it is null.
        unsafe {
            let info = Owned::new(IOPSCopyPowerSourcesInfo())?;
            let list = Owned::new(IOPSCopyPowerSourcesList(info.0))?;
            if CFArrayGetCount(list.0) == 0 {
                return None;
            }
            let battery = IOPSGetPowerSourceDescription(info.0, CFArrayGetValueAtIndex(list.0, 0));
            if battery.is_null() {
                return None;
            }
            let number = |name: &CStr| {
                let key = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8);
                let key = Owned::new(key)?;
                let number = CFDictionaryGetValue(battery, key.0);
                let mut value: c_int = 0;
                let known = !number.is_null()
                    && CFNumberGetValue(number, NUMBER_INT, (&raw mut value).cast()) != 0;
                known.then_some(i64::from(value))
            };
            let (now, most) = (number(c"Current Capacity")?, number(c"Max Capacity")?);
            u8::try_from(now * 100 / most.max(1)).ok()
        }
    }

    pub fn background(on: bool) {
        let priority = if on { PRIO_DARWIN_BG } else { 0 };
        // SAFETY: takes numbers, and 0 means the calling thread.
        if unsafe { setpriority(PRIO_DARWIN_THREAD, 0, priority) } != 0 {
            tracing::debug!(on, "the thread keeps its priority");
        }
    }

    pub fn is_fixed(path: &Path) -> bool {
        // The system asks the user before a program may look into these for the first time.
        let home = std::env::var_os("HOME").unwrap_or_default();
        let asks = ["Desktop", "Documents", "Downloads"];
        let is_guarded = asks.iter().any(|name| Path::new(&home).join(name) == path);
        !is_guarded && !path.starts_with("/Volumes") && !path.starts_with("/Network")
    }

    pub fn free(folder: &Path) -> Option<u64> {
        let path = NSString::from_str(folder.to_str()?);
        let about = NSFileManager::defaultManager().attributesOfFileSystemForPath_error(&path);
        // SAFETY: the name is a constant of the framework.
        let free = about.ok()?.objectForKey(unsafe { NSFileSystemFreeSize })?;
        free.downcast::<NSNumber>().ok().map(|free| free.as_u64())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use std::fs;
    use std::path::Path;

    use super::PowerStatus;

    /// Of 19. The disk follows it.
    const NICE: i32 = 15;

    pub fn power() -> PowerStatus {
        power_in(Path::new("/sys/class/power_supply"))
    }

    pub(super) fn power_in(supplies: &Path) -> PowerStatus {
        let read = |folder: &Path, name: &str| {
            let text = fs::read_to_string(folder.join(name)).unwrap_or_default();
            text.trim().to_owned()
        };
        let mut battery = None;
        for supply in fs::read_dir(supplies).into_iter().flatten().flatten() {
            let supply = supply.path();
            match &*read(&supply, "type") {
                "Mains" | "USB" | "Wireless" if read(&supply, "online") == "1" => {
                    return PowerStatus::Mains;
                }
                // A mouse has the scope Device.
                "Battery" if read(&supply, "scope") != "Device" => {
                    if read(&supply, "status") != "Discharging" {
                        return PowerStatus::Mains;
                    }
                    battery = Some(read(&supply, "capacity").parse().ok());
                }
                _ => {}
            }
        }
        battery.map_or(PowerStatus::Mains, PowerStatus::Battery)
    }

    #[cfg(target_os = "linux")]
    pub fn background(on: bool) {
        if on && let Err(error) = rustix::process::setpriority_process(None, NICE) {
            tracing::debug!(%error, "the thread keeps its priority");
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn background(_on: bool) {
        let _ = NICE;
    }

    pub fn is_fixed(path: &Path) -> bool {
        let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        is_fixed_in(&mounts, path)
    }

    /// Desktops mount removable disks in two places, and other kinds of files come over a network.
    pub(super) fn is_fixed_in(mounts: &str, path: &Path) -> bool {
        let mut best = (0, "");
        for line in mounts.lines() {
            let mut words = line.split(' ').skip(1);
            let (Some(point), Some(kind)) = (words.next(), words.next()) else {
                continue;
            };
            let point = point.replace("\\040", " ");
            if path.starts_with(&point) && point.len() >= best.0 {
                best = (point.len(), kind);
            }
        }
        let far = ["nfs", "cifs", "smb", "fuse", "9p", "afs", "ceph", "davfs"];
        let is_far = far.iter().any(|kind| best.1.starts_with(kind)) && best.1 != "fuseblk";
        !is_far && !path.starts_with("/media") && !path.starts_with("/run/media")
    }

    #[cfg(target_os = "linux")]
    pub fn free(folder: &Path) -> Option<u64> {
        let about = rustix::fs::statvfs(folder).ok()?;
        Some(about.f_bavail * about.f_frsize)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn free(_folder: &Path) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_stands_back_and_the_disk_has_room() {
        let thread = std::thread::spawn(|| {
            background_thread(true);
            background_thread(false);
            power_status()
        });
        assert!(thread.join().is_ok());
        let folder = std::env::temp_dir();
        assert!(free_space(&folder).is_some_and(|bytes| bytes > 0));
    }

    #[cfg(windows)]
    #[test]
    fn a_share_is_no_fixed_disk() {
        assert!(!is_fixed_disk(Path::new(r"\\server\photos\2026")));
        assert!(!is_fixed_disk(Path::new("photos")));
        assert!(is_fixed_disk(&std::env::temp_dir()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_mount_of_a_folder_decides() {
        let mounts = "/dev/sda1 / ext4 rw 0 0\nnas:/a /mnt/nas nfs4 rw 0 0\n\
                      /dev/sdb1 /media/me/My\\040Disk vfat rw 0 0\n/dev/sdc1 /mnt/win fuseblk rw 0 0\n";
        let is_fixed = |path: &str| system::is_fixed_in(mounts, Path::new(path));
        assert!(is_fixed("/home/me/a") && is_fixed("/mnt/win/a"));
        assert!(!is_fixed("/mnt/nas/a") && !is_fixed("/media/me/My Disk/a"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_battery_counts_when_it_is_in_use() {
        let folder = tempfile::tempdir().unwrap();
        let write = |supply: &str, name: &str, text: &str| {
            let supply = folder.path().join(supply);
            std::fs::create_dir_all(&supply).unwrap();
            std::fs::write(supply.join(name), text).unwrap();
        };
        let power = || system::power_in(folder.path());
        assert_eq!(power(), PowerStatus::Mains);
        write("BAT0", "type", "Battery\n");
        write("BAT0", "status", "Discharging\n");
        write("BAT0", "capacity", "71\n");
        write("AC", "type", "Mains\n");
        write("AC", "online", "0\n");
        assert_eq!(power(), PowerStatus::Battery(Some(71)));
        write("AC", "online", "1\n");
        assert_eq!(power(), PowerStatus::Mains);
    }
}
