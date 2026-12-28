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
