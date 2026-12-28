use std::future::Future;
use std::io;
#[cfg(any(feature = "ftp", feature = "sftp"))]
use std::net::SocketAddr;
use std::sync::LazyLock;
use std::time::Duration;

use fm_core::{Cancel, Location, PlaceId, SourceKey, VPath, Version, VfsError, VfsErrorKind};
#[cfg(any(feature = "ftp", feature = "sftp"))]
use fm_core::{Cause, tune};
use fm_vfs::Upload;
#[cfg(any(feature = "ftp", feature = "sftp"))]
use tokio::net::TcpStream;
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

#[cfg(any(feature = "ftp", feature = "sftp"))]
/// A connection to the port, or why there is none.
pub(crate) async fn reach(host: &str, port: u16) -> Result<TcpStream, VfsError> {
    let offline = |cause: Cause, error: Option<io::Error>| {
        tracing::debug!(?error, "cannot reach a server");
        cause.error(VfsErrorKind::Offline)
    };
    let connect = async {
        let found = tokio::net::lookup_host((host, port)).await;
        let found = found.map_err(|error| offline(Cause::NameNotFound, Some(error)))?;
        let found: Vec<SocketAddr> = found.collect();
        TcpStream::connect(&found[..]).await.map_err(|error| {
            let cause = match error.kind() {
                io::ErrorKind::ConnectionRefused => Cause::Refused,
                io::ErrorKind::TimedOut => Cause::NoAnswer,
                _ => Cause::Unreachable,
            };
            offline(cause, Some(error))
        })
    };
    let late = |_| offline(Cause::NoAnswer, None);
    tokio::time::timeout(tune::CONNECT_SECONDS.seconds(), connect)
        .await
        .map_err(late)?
}

/// Says which file of which server an error is about.
pub(crate) fn about(place: PlaceId, path: &VPath, error: VfsError) -> VfsError {
    VfsError {
        place,
        path: Some(path.clone()),
        ..error
    }
}

/// The hidden name under which a file goes up. The same for the same file, so that a later try
/// finds it.
pub(crate) fn part(place: PlaceId, upload: &Upload<'_>) -> VPath {
    let to = Location {
        place,
        path: upload.to.clone(),
        member: None,
    };
    let version = Version {
        size: Some(upload.size),
        mtime_ns: upload.mtime_ns,
        etag: None,
    };
    let key = SourceKey::new(b"upload", &to, &version);
    let name: String = key.0[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let path = upload.to.as_bytes();
    let end = path
        .iter()
        .rposition(|byte| *byte == b'/')
        .map_or(0, |at| at + 1);
    VPath::remote([&path[..end], format!(".fastmedia-{name}.part").as_bytes()].concat())
}
