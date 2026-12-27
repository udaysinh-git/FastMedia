/// The name of a system library that the window needs and that cannot be loaded.
///
/// winit loads it on X11 without a way to handle its absence: it panics.
#[cfg(target_os = "linux")]
pub fn missing_library() -> Option<&'static str> {
    const XKB_X11: &str = "libxkbcommon-x11.so.0";
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET") || !set("DISPLAY") {
        return None;
    }
    // SAFETY: the library has no initialisers with preconditions, and nothing of it is used here.
    let found = unsafe { libloading::Library::new(XKB_X11) };
    found.is_err().then_some(XKB_X11)
}

#[cfg(not(target_os = "linux"))]
pub fn missing_library() -> Option<&'static str> {
    None
}
