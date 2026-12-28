//! Names in all folders below this one.

use super::BrowserState;

#[derive(Default)]
pub(crate) struct State {}

/// Esc.
pub(super) fn dismiss(_browser: &mut BrowserState) -> bool {
    false
}
