//! Transfers with servers that were paused or cut off by the end of the program. They go on when
//! the user says so.

use std::sync::{Mutex, MutexGuard, PoisonError};

use fm_engine::{Engine, FileOp, Servers};

use crate::places::wake;
use crate::startup::spawn;

/// Of all windows.
static LEFT: Mutex<Vec<FileOp>> = Mutex::new(Vec::new());

fn left() -> MutexGuard<'static, Vec<FileOp>> {
    LEFT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Not on the interface thread, once at the start.
pub(crate) fn read(servers: &Servers) {
    let found = servers.unfinished();
    if !found.is_empty() {
        left().extend(found);
        wake();
    }
}

pub(super) fn add(op: FileOp) {
    left().push(op);
}

pub(crate) fn count() -> usize {
    left().len()
}

pub(crate) fn take() -> Vec<FileOp> {
    std::mem::take(&mut *left())
}

/// Nobody wants them any more.
pub(crate) fn forget(engine: &Engine) {
    let (all, servers) = (take(), engine.servers());
    let forget = move || {
        for op in all {
            servers.forget_transfer(&op);
        }
    };
    if let Err(error) = spawn("transfers", forget) {
        tracing::error!(%error, "cannot forget the transfers");
    }
}
