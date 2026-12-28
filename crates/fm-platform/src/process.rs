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
