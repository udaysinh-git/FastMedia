use std::sync::Arc;
use std::time::Duration;

use fm_core::{
    Demand, ItemId, SetId, SetSnapshot, Size, SurfaceKey, ThumbBucket, Uploader, ViewId,
};

use crate::{Command, Event, ItemView, OpId, ThumbState};

/// Called from any thread when events wait. It must not block, and it must work before the event
/// loop runs. The engine calls it once and then not again before [`Engine::drain`].
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What the engine has to know before the first file.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// The likely canvas in physical pixels. The first decode uses it, as there is no window yet.
    pub canvas: Size,
    /// Bytes for decoded pictures in main memory. `None` takes a sixteenth of the memory, between
    /// 128 MiB and 1 GiB.
    pub cache_bytes: Option<u64>,
}

/// The engine of the process, shared by all windows. Clones are cheap and mean the same engine.
///
/// Every method may be called on the interface thread inside a frame: none of them blocks.
#[derive(Clone)]
pub struct Engine {}

impl Engine {
    /// Starts the focus thread and nothing else. Other threads start with their first work.
    pub fn start(_config: EngineConfig, _wake: Wake) -> Engine {
        Engine {}
    }

    /// A device exists. Pictures that were decoded before are uploaded now. Called again with a new
    /// uploader after a device loss, which makes all earlier textures invalid.
    pub fn gpu_ready(&self, _uploader: Arc<dyn Uploader>) {}

    /// The device is lost. Until the next `gpu_ready` pictures stay in main memory.
    pub fn gpu_lost(&self) {}

    /// The renderer has dropped these textures. The engine uploads them again when they are wanted.
    /// May be called from any thread.
    pub fn texture_evicted(&self, _keys: &[SurfaceKey]) {}

    /// Replaces the demand of a view. Of two calls in a row only the last counts.
    pub fn set_demand(&self, _view: ViewId, _demand: Demand) {}

    /// The view is gone. Work that only this view wanted is cancelled.
    pub fn close_view(&self, _view: ViewId) {}

    /// Starts something that takes time. Answers come as events that carry the returned id.
    pub fn send(&self, _command: Command) -> OpId {
        OpId(0)
    }

    /// The latest state of a set, or `None` when it is closed or never existed.
    pub fn snapshot(&self, _set: SetId) -> Option<Arc<SetSnapshot>> {
        None
    }

    /// The best that is there for an item right now. Changes only between two calls of `drain`.
    pub fn view(&self, _item: ItemId) -> ItemView {
        ItemView::default()
    }

    /// The thumbnail that is there right now. Asking does not start any work: only the visible
    /// ranges of a demand do.
    pub fn thumb(&self, _item: ItemId, _bucket: ThumbBucket) -> ThumbState {
        ThumbState::Pending
    }

    /// Appends all waiting events to `out`. The interface calls it once at the start of a frame.
    pub fn drain(&self, _out: &mut Vec<Event>) {}

    /// Cancels everything and waits for the threads for at most `wait`. Blocks, so it comes after
    /// the last window has closed.
    pub fn shutdown(&self, _wait: Duration) {}
}
