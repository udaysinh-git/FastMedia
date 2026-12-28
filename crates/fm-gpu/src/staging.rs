use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fm_core::{Cancel, OnCancel, UploadError};

use crate::GpuContext;

/// Mapped buffers that decode threads write into, at most [`Staging::MOST`] of them.
///
/// A buffer goes round: `take` lends it mapped, the owner unmaps it and records a copy from it,
/// and `give_back` maps it again as soon as the GPU has read it.
pub struct Staging {
    gpu: GpuContext,
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    /// Mapped and ready.
    free: Vec<wgpu::Buffer>,
    /// All buffers, wherever they are.
    total: usize,
    /// Those the GPU has not finished with.
    mapping: usize,
    last_used: Instant,
}

impl Staging {
    pub const BUFFER_BYTES: u64 = 8 << 20;
    pub const MOST: usize = 8;
    /// What stays when nothing was uploaded for [`Staging::KEEP_FOR`].
    const KEPT: usize = 2;
    const KEEP_FOR: Duration = Duration::from_secs(2);

    pub fn new(gpu: &GpuContext) -> Arc<Self> {
        Arc::new(Self {
            gpu: gpu.clone(),
            state: Mutex::new(State {
                free: Vec::new(),
                total: 0,
                mapping: 0,
                last_used: Instant::now(),
            }),
            changed: Condvar::new(),
        })
    }

    /// Waits while all buffers are in use.
    pub fn take(self: &Arc<Self>, cancel: &Cancel) -> Result<wgpu::Buffer, UploadError> {
        let mut watched = None;
        loop {
            if cancel.is_cancelled() {
                return Err(UploadError::Cancelled);
            }
            if self.gpu.is_lost() {
                return Err(UploadError::NotReady);
            }
            let mut state = self.lock();
            state.last_used = Instant::now();
            if let Some(buffer) = state.free.pop() {
                return Ok(buffer);
            }
            if state.total < Self::MOST {
                state.total += 1;
                drop(state);
                return self.create();
            }
            let mapping = state.mapping > 0;
            drop(state);
            if watched.is_none() {
                watched = Some(self.wake_on(cancel));
            }
            if mapping {
                self.poll();
            }
            let state = self.lock();
            if state.free.is_empty() && !cancel.is_cancelled() {
                // Without new frames nobody else asks the GPU whether it is done. The longer
                // time covers a device that is lost while all buffers wait for a frame.
                let pause = Duration::from_millis(if mapping { 1 } else { 100 });
                let waited = self.changed.wait_timeout(state, pause);
                drop(waited.unwrap_or_else(PoisonError::into_inner));
            }
        }
    }

    fn create(&self) -> Result<wgpu::Buffer, UploadError> {
        let created = self.gpu.checked(|| {
            self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("staging"),
                size: Self::BUFFER_BYTES,
                usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            })
        });
        created.map_err(|error| {
            self.lock().total -= 1;
            self.changed.notify_all();
            UploadError::Gpu(error.to_string())
        })
    }

    fn wake_on(self: &Arc<Self>, cancel: &Cancel) -> OnCancel {
        let staging = Arc::downgrade(self);
        cancel.on_cancel(move || {
            if let Some(staging) = staging.upgrade() {
                // With the lock no waiter is between its last check and its sleep.
                drop(staging.lock());
                staging.changed.notify_all();
            }
        })
    }

    /// A buffer that is still mapped.
    pub fn give_mapped(&self, buffer: wgpu::Buffer) {
        self.lock().free.push(buffer);
        self.changed.notify_all();
    }

    /// Unmapped buffers. Every copy from them must be submitted. Hold no lock that the threads
    /// waiting in `take` need.
    pub fn give_back(self: &Arc<Self>, buffers: Vec<wgpu::Buffer>) {
        if buffers.is_empty() {
            return;
        }
        self.lock().mapping += buffers.len();
        for buffer in buffers {
            let staging = Arc::downgrade(self);
            let mapped = buffer.clone();
            buffer.map_async(wgpu::MapMode::Write, .., move |result| {
                let Some(staging) = staging.upgrade() else {
                    return;
                };
                let mut state = staging.lock();
                state.mapping -= 1;
                state.last_used = Instant::now();
                match result {
                    Ok(()) => state.free.push(mapped),
                    Err(_) => state.total -= 1,
                }
                drop(state);
                staging.changed.notify_all();
            });
        }
        self.changed.notify_all();
    }

    /// Returns the buffers that the GPU has finished with. Does not wait.
    pub fn poll(&self) {
        if let Err(error) = self.gpu.device.poll(wgpu::PollType::Poll) {
            tracing::warn!(%error, "cannot ask the GPU for finished work");
        }
    }

    /// Frees what has not been used for a while. Returns when to ask again.
    pub fn trim(&self, now: Instant) -> Option<Instant> {
        if self.lock().mapping > 0 {
            self.poll();
        }
        let mut state = self.lock();
        if state.total <= Self::KEPT {
            return None;
        }
        let due = state.last_used + Self::KEEP_FOR;
        if now < due {
            return Some(due);
        }
        while state.total > Self::KEPT && state.free.pop().is_some() {
            state.total -= 1;
        }
        // Some are still in the hands of a decoder.
        (state.total > Self::KEPT).then(|| now + Self::KEEP_FOR)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
