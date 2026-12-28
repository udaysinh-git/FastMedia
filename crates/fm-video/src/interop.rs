//! Frames that never leave the GPU, 02 section 6.
//!
//! mpv decodes and draws with Direct3D 11, the window is drawn with Direct3D 12, and both see the
//! same textures. Only Windows has this so far. Everything that can go wrong ends in an error, and
//! the player goes on with frames through main memory.

use std::ffi::c_void;

use fm_gpu::GpuContext;

use crate::port::{FramePort, PortError};

#[cfg(windows)]
mod windows;

/// Whether this system has such a way at all.
pub(crate) const EXISTS: bool = cfg!(windows);

/// What mpv draws with, and the way of its frames.
pub(crate) struct Shared {
    /// `ID3D11Device`, which lives at least as long as the port.
    pub device: *mut c_void,
    pub port: Box<dyn FramePort + Send>,
}

/// Opens a second device on the same adapter and sends a small picture across, which has to arrive.
#[cfg(windows)]
pub(crate) fn open(gpu: &GpuContext) -> Result<Shared, PortError> {
    let port = windows::SharedPort::open(gpu)?;
    Ok(Shared {
        device: port.device(),
        port: Box::new(port),
    })
}

#[cfg(not(windows))]
pub(crate) fn open(_: &GpuContext) -> Result<Shared, PortError> {
    Err(PortError::Gpu(
        "this system has no shared textures yet".into(),
    ))
}
