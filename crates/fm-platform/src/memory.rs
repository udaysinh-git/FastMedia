/// Main memory of the machine in bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryStatus {
    pub total: u64,
    /// What a program can take without pushing others out.
    pub available: u64,
}

/// Asks the system. Takes microseconds and works on every thread.
#[cfg(windows)]
pub fn memory_status() -> Option<MemoryStatus> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is writable and says its own size.
    let known = unsafe { GlobalMemoryStatusEx(&raw mut status) } != 0;
    known.then_some(MemoryStatus {
        total: status.ullTotalPhys,
        available: status.ullAvailPhys,
    })
}

/// Asks the system. Takes microseconds and works on every thread.
#[cfg(target_os = "macos")]
pub fn memory_status() -> Option<MemoryStatus> {
    let total = u64::from_ne_bytes(sysctl(c"hw.memsize")?);
    // The part in percent that the system counts as free, caches included.
    let level = u32::from_ne_bytes(sysctl(c"kern.memorystatus_level")?);
    Some(MemoryStatus {
        total,
        available: total / 100 * u64::from(level.min(100)),
    })
}

/// A value of exactly `N` bytes.
#[cfg(target_os = "macos")]
fn sysctl<const N: usize>(name: &std::ffi::CStr) -> Option<[u8; N]> {
    use std::ffi::{c_char, c_int, c_void};
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            old: *mut c_void,
            old_len: *mut usize,
            new: *mut c_void,
            new_len: usize,
        ) -> c_int;
    }
    let mut value = [0; N];
    let mut len = N;
    // SAFETY: the name ends with a zero, `len` is the size of `value`, and nothing is written to
    // the system.
    let failed = unsafe {
        sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0;
    (!failed && len == N).then_some(value)
}

/// The engine reads `/proc/meminfo` itself.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn memory_status() -> Option<MemoryStatus> {
    None
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_the_memory_is_free() {
        let MemoryStatus { total, available } = memory_status().unwrap();
        assert!(total > 1 << 30, "{total}");
        assert!(available > 0 && available < total, "{available} of {total}");
    }
}
