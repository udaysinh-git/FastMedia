use std::future::Future;
use std::io;
use std::sync::LazyLock;
use std::time::Duration;

use fm_core::{Cancel, PlaceId, VPath, VfsError, VfsErrorKind};
use tokio::runtime::{Builder, Runtime};

/// Starts with the first request to a server, so that local files never pay for it.
static RUNTIME: LazyLock<io::Result<Runtime>> = LazyLock::new(|| {
    Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("network")
        .enable_all()
        .build()
});

/// Waits for `work` on the calling thread. After `cancel` or `limit` the work is dropped.
pub(crate) fn run<T>(
    cancel: &Cancel,
    limit: Duration,
    work: impl Future<Output = Result<T, VfsError>>,
) -> Result<T, VfsError> {
    let runtime = RUNTIME.as_ref().map_err(|error| {
        tracing::error!(%error, "cannot start the network threads");
        VfsErrorKind::Other
    })?;
    runtime.block_on(async {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(VfsErrorKind::Cancelled.into()),
            result = tokio::time::timeout(limit, work) => {
                result.unwrap_or_else(|_| Err(VfsErrorKind::TimedOut.into()))
            }
        }
    })
}

/// Says which file of which server an error is about.
pub(crate) fn about(place: PlaceId, path: &VPath, error: VfsError) -> VfsError {
    VfsError {
        place,
        path: Some(path.clone()),
        ..error
    }
}
