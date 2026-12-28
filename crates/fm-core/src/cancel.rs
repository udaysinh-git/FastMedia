use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tokio_util::sync::CancellationToken;

type Callback = Box<dyn FnOnce() + Send>;

/// Asks running work to stop. Clones share one state, children follow their parent.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Inner>);

#[derive(Default)]
struct Inner {
    token: CancellationToken,
    callbacks: Mutex<Vec<(u64, Callback)>>,
    /// How many callbacks there were.
    registered: AtomicU64,
    children: Mutex<Vec<Weak<Inner>>>,
    /// Keeps the way from the root to this value intact, so that callbacks are always reached.
    _parent: Option<Arc<Inner>>,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.token.cancel();
        self.0.run_callbacks();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.token.is_cancelled()
    }

    /// Needs no particular async runtime.
    pub async fn cancelled(&self) {
        self.0.token.cancelled().await;
    }

    /// Cancelled together with `self`. Cancelling the child leaves `self` alone.
    pub fn child(&self) -> Cancel {
        let child = Arc::new(Inner {
            token: self.0.token.child_token(),
            _parent: Some(Arc::clone(&self.0)),
            ..Inner::default()
        });
        let mut children = lock(&self.0.children);
        if children.len() == children.capacity() {
            children.retain(|c| c.strong_count() > 0);
        }
        children.push(Arc::downgrade(&child));
        Cancel(child)
    }

    /// Runs `f` once on the thread that cancels, or at once if that has already happened.
    /// `f` is dropped unused together with the value that comes back.
    pub fn on_cancel(&self, f: impl FnOnce() + Send + 'static) -> OnCancel {
        let id = self.0.registered.fetch_add(1, Ordering::Relaxed);
        let mut callbacks = lock(&self.0.callbacks);
        // Checked under the lock: `cancel` sets the token before it takes the list.
        if self.is_cancelled() {
            drop(callbacks);
            f();
        } else {
            callbacks.push((id, Box::new(f)));
        }
        OnCancel {
            of: Arc::clone(&self.0),
            id,
        }
    }
}

/// A callback of [`Cancel::on_cancel`], for as long as this lives.
#[must_use = "the callback goes with it"]
pub struct OnCancel {
    of: Arc<Inner>,
    id: u64,
}

impl Drop for OnCancel {
    fn drop(&mut self) {
        let mut callbacks = lock(&self.of.callbacks);
        let own = callbacks.iter().position(|(id, _)| *id == self.id);
        let own = own.map(|own| callbacks.swap_remove(own));
        // What it holds may have a callback too.
        drop(callbacks);
        drop(own);
    }
}

impl Inner {
    fn run_callbacks(&self) {
        let callbacks = std::mem::take(&mut *lock(&self.callbacks));
        for (_, callback) in callbacks {
            // The others still have to be told. The hook for panics has said it already.
            let _ = catch_unwind(AssertUnwindSafe(callback));
        }
        let children = std::mem::take(&mut *lock(&self.children));
        for child in children.iter().filter_map(Weak::upgrade) {
            child.run_callbacks();
        }
    }
}

impl fmt::Debug for Cancel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Cancel").field(&self.is_cancelled()).finish()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU32;

    use super::*;

    fn counter(cancel: &Cancel) -> (Arc<AtomicU32>, OnCancel) {
        let count = Arc::new(AtomicU32::new(0));
        let seen = Arc::clone(&count);
        let callback = cancel.on_cancel(move || {
            seen.fetch_add(1, Ordering::Relaxed);
        });
        (count, callback)
    }

    #[test]
    fn children_follow_the_parent() {
        let parent = Cancel::new();
        let child = parent.child();
        let grandchild = child.child();
        let (count, _callback) = counter(&grandchild);
        parent.cancel();
        assert!(child.is_cancelled() && grandchild.is_cancelled());
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_dropped_link_does_not_hide_its_child() {
        let parent = Cancel::new();
        let grandchild = parent.child().child();
        let (count, _callback) = counter(&grandchild);
        parent.cancel();
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn the_parent_survives_its_child() {
        let parent = Cancel::new();
        let (count, _callback) = counter(&parent);
        parent.child().cancel();
        assert!(!parent.is_cancelled());
        assert_eq!(count.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn callbacks_run_once() {
        let cancel = Cancel::new();
        let (before, _before) = counter(&cancel);
        cancel.cancel();
        cancel.clone().cancel();
        let (after, _after) = counter(&cancel);
        assert_eq!(before.load(Ordering::Relaxed), 1);
        assert_eq!(after.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_callback_can_be_taken_back() {
        let cancel = Cancel::new();
        let (dropped, callback) = counter(&cancel);
        let (kept, _callback) = counter(&cancel);
        drop(callback);
        assert_eq!(lock(&cancel.0.callbacks).len(), 1);
        cancel.cancel();
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        assert_eq!(kept.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_panic_does_not_keep_the_others_from_being_told() {
        let parent = Cancel::new();
        let child = parent.child();
        let _broken = parent.on_cancel(|| panic!("on purpose"));
        let (own, _own) = counter(&parent);
        let (below, _below) = counter(&child);
        parent.cancel();
        assert_eq!(own.load(Ordering::Relaxed), 1);
        assert_eq!(below.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn dropped_children_are_forgotten() {
        let parent = Cancel::new();
        for _ in 0..1000 {
            drop(parent.child());
        }
        assert!(lock(&parent.0.children).len() < 100);
    }
}
