//! The file dialogs of the system.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use rfd::AsyncFileDialog;
use winit::window::Window;

static WINDOWS: Mutex<Vec<Weak<Window>>> = Mutex::new(Vec::new());

/// A window that dialogs can belong to.
pub(crate) fn add(window: &Arc<Window>) {
    let mut windows = WINDOWS.lock().unwrap_or_else(PoisonError::into_inner);
    let is_other = |one: &Weak<Window>| {
        let one = one.upgrade();
        one.is_some_and(|one| one.id() != window.id())
    };
    windows.retain(is_other);
    windows.push(Arc::downgrade(window));
}

/// An empty dialog in front of the window that the user works in, which waits for it. Only for the
/// interface thread: elsewhere the system does not say which window it is.
pub(crate) fn file_dialog() -> AsyncFileDialog {
    let dialog = AsyncFileDialog::new();
    let windows = WINDOWS.lock().unwrap_or_else(PoisonError::into_inner);
    let front = windows.iter().filter_map(Weak::upgrade);
    match front.into_iter().find(|window| window.has_focus()) {
        Some(window) => dialog.set_parent(&*window),
        None => dialog,
    }
}
