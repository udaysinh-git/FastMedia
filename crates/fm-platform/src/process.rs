/// Ends this process at once. No destructors, handlers or drivers run, since one of them may hang.
#[cfg(windows)]
pub fn end_process(code: i32) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: the pseudo handle of this process is always valid.
    unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
    std::process::abort()
}

/// Ends this process at once. No destructors, handlers or drivers run, since one of them may hang.
#[cfg(unix)]
pub fn end_process(code: i32) -> ! {
    unsafe extern "C" {
        fn _exit(code: std::ffi::c_int) -> !;
    }
    // SAFETY: it only ends the process.
    unsafe { _exit(code) }
}

/// Puts the calling thread behind those of the interface, for as long as it lives. It still gets
/// all the time that nobody else wants.
#[cfg(windows)]
pub fn step_back() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: the pseudo handle of this thread is always valid.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// Puts the calling thread behind those of the interface, for as long as it lives. It still gets
/// all the time that nobody else wants.
#[cfg(target_os = "linux")]
pub fn step_back() {
    // Linux keeps this number for each thread, and `None` is the calling one.
    if let Err(error) = rustix::process::setpriority_process(None, 5) {
        tracing::debug!(%error, "a thread keeps its priority");
    }
}

/// Does nothing here. The lower classes of macOS also move a thread to the slow cores.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn step_back() {}

/// The time that all processors have spent on this process.
#[cfg(windows)]
pub fn cpu_time() -> Option<std::time::Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut times = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: the pseudo handle is always valid, and the four places outlive the call.
    let done = unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) };
    // In steps of 100 ns.
    let steps =
        |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    (done != 0).then(|| std::time::Duration::from_nanos((steps(kernel) + steps(user)) * 100))
}

/// The time that all processors have spent on this process.
#[cfg(unix)]
pub fn cpu_time() -> Option<std::time::Duration> {
    unsafe extern "C" {
        fn clock() -> std::ffi::c_long;
    }
    // SAFETY: it takes nothing and only reads a clock.
    let ticks = unsafe { clock() };
    // POSIX fixes a million of them per second, whatever the real steps are.
    let ticks = u64::try_from(ticks).ok()?;
    Some(std::time::Duration::from_micros(ticks))
}

/// Lets a program with windows write into the console that it was started from. Output that goes to
/// a file or a pipe stays there.
#[cfg(windows)]
pub fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: takes a constant. It fails without harm when there is no console, or one already.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Only Windows hides the console from programs with windows.
#[cfg(not(windows))]
pub fn attach_console() {}

/// How long ago the system has made this process. Loading the program and its libraries comes
/// before `main` and takes a part of the start.
#[cfg(windows)]
pub fn process_age() -> Option<std::time::Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut times = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 5];
    let [now, created, ended, kernel, user] = &mut times;
    // SAFETY: the pseudo handle is always valid, and the places outlive the calls.
    let done = unsafe {
        GetSystemTimePreciseAsFileTime(now);
        GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user)
    };
    // In steps of 100 ns.
    let steps =
        |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    let age = steps(now).saturating_sub(steps(created));
    (done != 0).then(|| std::time::Duration::from_nanos(age * 100))
}

/// How long ago the system has made this process, in steps of 10 ms. Loading the program and its
/// libraries comes before `main` and takes a part of the start.
#[cfg(target_os = "linux")]
pub fn process_age() -> Option<std::time::Duration> {
    // Linux tells programs times in this unit, whatever its own clock does.
    const TICKS: f64 = 100.0;
    let about = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The name of the program stands in brackets and can hold spaces.
    let (_, fields) = about.rsplit_once(')')?;
    let begun: f64 = fields.split_whitespace().nth(19)?.parse().ok()?;
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    let now: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    std::time::Duration::try_from_secs_f64((now - begun / TICKS).max(0.0)).ok()
}

/// How long ago the system has made this process. Loading the program and its libraries comes
/// before `main` and takes a part of the start.
#[cfg(target_os = "macos")]
pub fn process_age() -> Option<std::time::Duration> {
    use std::ffi::{c_int, c_void};
    use std::time::{Duration, UNIX_EPOCH};
    unsafe extern "C" {
        fn proc_pidinfo(
            pid: c_int,
            flavor: c_int,
            arg: u64,
            buffer: *mut c_void,
            size: c_int,
        ) -> c_int;
    }
    const PROC_PIDTBSDINFO: c_int = 3;
    // `struct proc_bsdinfo`. Its last two fields are the seconds and microseconds of the start.
    let mut about = [0_u64; 17];
    let size = size_of_val(&about) as c_int;
    let pid = c_int::try_from(std::process::id()).ok()?;
    // SAFETY: the buffer is writable and has the size that is passed.
    let filled = unsafe { proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, about.as_mut_ptr().cast(), size) };
    let begun = Duration::from_secs(about[15]) + Duration::from_micros(about[16]);
    (filled == size).then(|| UNIX_EPOCH.elapsed().ok()?.checked_sub(begun))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_runs_in_a_young_process() {
        let age = process_age().unwrap();
        assert!(age < std::time::Duration::from_secs(600), "{age:?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
        let later = process_age().unwrap();
        // Linux counts in steps.
        assert!(
            later >= age + std::time::Duration::from_millis(30),
            "{age:?} {later:?}"
        );
    }
}
