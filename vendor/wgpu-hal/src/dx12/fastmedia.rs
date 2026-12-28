//! What FastMedia has added to this backend, see `vendor/README.md`.

use alloc::{boxed::Box, vec::Vec};
use core::cell::Cell;
use std::{sync::OnceLock, thread_local};

use crate::auxil::dxgi::factory::DxgiAdapter;

thread_local! {
    static ONLY: Cell<Option<[u8; 8]>> = const { Cell::new(None) };
}

/// Runs `enumerate`, in which the instances of this thread find only the adapter with this LUID.
/// wgpu creates a device for every adapter that it finds, so all others would cost the time to load
/// their drivers.
pub fn with_only_adapter<T>(luid: Option<[u8; 8]>, enumerate: impl FnOnce() -> T) -> T {
    struct Back(Option<[u8; 8]>);
    impl Drop for Back {
        fn drop(&mut self) {
            ONLY.set(self.0);
        }
    }
    let _back = Back(ONLY.replace(luid));
    enumerate()
}

pub(super) fn is_wanted(adapter: &DxgiAdapter) -> bool {
    let Some(only) = ONLY.get() else { return true };
    let Ok(desc) = (unsafe { adapter.GetDesc() }) else {
        return false;
    };
    let mut luid = [0; 8];
    luid[..4].copy_from_slice(&desc.AdapterLuid.LowPart.to_le_bytes());
    luid[4..].copy_from_slice(&desc.AdapterLuid.HighPart.to_le_bytes());
    luid == only
}

/// Everything that the result of the compiler depends on.
pub struct Request<'a> {
    pub source: &'a str,
    pub entry_point: &'a str,
    /// For example `ps_5_1`.
    pub target: &'a str,
    pub flags: u32,
}

/// Keeps the output of FXC between two runs of the program. Several threads compile at once.
pub trait ShaderStore: Send + Sync {
    fn find(&self, request: &Request<'_>) -> Option<Vec<u8>>;
    fn keep(&self, request: &Request<'_>, shader: &[u8]);
}

static STORE: OnceLock<Box<dyn ShaderStore>> = OnceLock::new();

/// Only the first call counts.
pub fn set_shader_store(store: Box<dyn ShaderStore>) {
    let _ = STORE.set(store);
}

pub(super) fn store() -> Option<&'static dyn ShaderStore> {
    STORE.get().map(AsRef::as_ref)
}
