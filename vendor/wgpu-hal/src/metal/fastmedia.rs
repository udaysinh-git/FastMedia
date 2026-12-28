//! What FastMedia has added to this backend, see `vendor/README.md`.

use core::cell::Cell;
use std::thread_local;

thread_local! {
    static HIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// Runs `acquire`, in which this thread gets the image of a window that is not on screen too.
/// macOS shows what was presented to a hidden window when the window appears, and gives no image
/// back before that. So ask for one image only: a second one can wait for ever.
pub fn with_hidden_window<T>(acquire: impl FnOnce() -> T) -> T {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            HIDDEN.set(self.0);
        }
    }
    let _back = Back(HIDDEN.replace(true));
    acquire()
}

pub(super) fn allows_hidden_window() -> bool {
    HIDDEN.get()
}
