use std::io;
use std::time::Duration;

use crate::{AllocError, Decoded, FormatId, PlaceId, VPath};

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A codec that the system can add.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Codec {
    Hevc,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Another decoder may still open the file.
    #[error("unsupported {format:?} file: {detail}")]
    Unsupported { format: FormatId, detail: Box<str> },
    #[error("the {0:?} codec is not installed")]
    NeedsCodec(Codec),
    #[error("damaged file: {detail}")]
    Damaged {
        detail: Box<str>,
        /// What could be read, the rest is filled.
        partial: Option<Box<Decoded>>,
    },
    /// Not damaged: a song without a cover, a folder without pictures.
    #[error("there is no picture in it")]
    NoPicture,
    #[error("protected by a password")]
    NeedsPassword,
    #[error("needs {needed} bytes, {allowed} are allowed")]
    TooLarge { needed: u64, allowed: u64 },
    #[error("a side of {side} pixels, {allowed} are allowed")]
    TooWide { side: u32, allowed: u32 },
    #[error(transparent)]
    OutOfMemory(#[from] AllocError),
    #[error(transparent)]
    Source(VfsError),
    /// The pixels are fine, but they do not reach the screen.
    #[error("the graphics card refused the picture: {0}")]
    Gpu(#[source] BoxError),
    #[error("the decoder crashed")]
    Crashed,
    #[error("the decoder took too long")]
    TimedOut,
    #[error("cancelled")]
    Cancelled,
}

impl DecodeError {
    pub fn unsupported(format: FormatId, detail: impl Into<Box<str>>) -> Self {
        Self::Unsupported {
            format,
            detail: detail.into(),
        }
    }

    pub fn damaged(detail: impl Into<Box<str>>) -> Self {
        Self::Damaged {
            detail: detail.into(),
            partial: None,
        }
    }
}

impl From<VfsError> for DecodeError {
    fn from(error: VfsError) -> Self {
        match error.kind {
            VfsErrorKind::Cancelled => Self::Cancelled,
            _ => Self::Source(error),
        }
    }
}

impl From<io::Error> for DecodeError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Self::damaged("the file ends too early")
        } else {
            VfsError::from(error).into()
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{kind:?}{}", path.as_ref().map(|p| format!(": {p:?}")).unwrap_or_default())]
pub struct VfsError {
    pub kind: VfsErrorKind,
    pub place: PlaceId,
    pub path: Option<VPath>,
    pub source: Option<BoxError>,
}

impl From<VfsErrorKind> for VfsError {
    fn from(kind: VfsErrorKind) -> Self {
        Self {
            kind,
            place: PlaceId::LOCAL,
            path: None,
            source: None,
        }
    }
}

/// Gives back the `VfsError` that [`crate::Seekable`] has put inside, if there is one.
impl From<io::Error> for VfsError {
    fn from(error: io::Error) -> Self {
        let kind = VfsErrorKind::from(error.kind());
        match error.downcast::<VfsError>() {
            Ok(inner) => inner,
            Err(error) => Self {
                source: Some(error.into()),
                ..Self::from(kind)
            },
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum VfsErrorKind {
    NotFound,
    AlreadyExists,
    NotAFolder,
    IsAFolder,
    NameNotAllowed,
    PermissionDenied,
    ReadOnly,
    NoSpace,
    Busy,
    Offline,
    TimedOut,
    ConnectionLost,
    ServerError(u16),
    RateLimited {
        retry_after: Option<Duration>,
    },
    AuthNeeded,
    AuthFailed,
    /// Nobody has approved the identity of the server yet.
    TrustNeeded(Box<Challenge>),
    /// The server shows another identity than the approved one.
    TrustChanged(Box<Challenge>),
    /// Size, date or ETag differs from the opened version.
    Changed,
    CrossesVolumes,
    NoAtomicReplace,
    CloudPlaceholder,
    TooLarge,
    Unsupported,
    Protocol,
    Cancelled,
    /// The operating system reported something else, see `source`.
    Other,
}

/// What a server shows to prove who it is. The user compares the fingerprint and decides.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Challenge {
    pub host: String,
    pub port: u16,
    /// Of the key, for example `ssh-ed25519`.
    pub algorithm: String,
    /// As `ssh-keygen -l` prints it, for example `SHA256:...`, and of a certificate as browsers
    /// show it, for example `62:5B:...`.
    pub fingerprint: String,
    /// The approved one, when it is another.
    pub previous: Option<String>,
    /// Of a server with HTTPS. `None` stands for the host key of SSH.
    pub certificate: Option<Certificate>,
}

/// What a certificate says about itself. Anybody can write anything in there, only the
/// fingerprint counts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Certificate {
    pub subject: String,
    pub issuer: String,
    /// The names and addresses for which it was made.
    pub hosts: Vec<String>,
    /// The first and the last day, as `2026-12-28`. Empty when it cannot be read.
    pub from: String,
    pub until: String,
    /// Today is not between them.
    pub is_outdated: bool,
}

/// What the user says to a [`Challenge`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trust {
    Refuse,
    /// Until the program ends.
    Once,
    /// The key or certificate is saved with the connection.
    Remember,
}

/// When repeating a failed request can help.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Retry {
    Never,
    Soon,
    AfterReconnect,
    AfterUser,
}

impl VfsErrorKind {
    pub fn retry(&self) -> Retry {
        match self {
            Self::Busy | Self::TimedOut | Self::RateLimited { .. } => Retry::Soon,
            Self::ServerError(status) if *status >= 500 => Retry::Soon,
            Self::Offline | Self::ConnectionLost => Retry::AfterReconnect,
            Self::AuthNeeded | Self::AuthFailed | Self::TrustNeeded(_) | Self::TrustChanged(_) => {
                Retry::AfterUser
            }
            _ => Retry::Never,
        }
    }
}

impl From<io::ErrorKind> for VfsErrorKind {
    fn from(kind: io::ErrorKind) -> Self {
        use io::ErrorKind as Io;
        match kind {
            Io::NotFound => Self::NotFound,
            Io::AlreadyExists => Self::AlreadyExists,
            Io::NotADirectory => Self::NotAFolder,
            Io::IsADirectory => Self::IsAFolder,
            Io::InvalidFilename => Self::NameNotAllowed,
            Io::PermissionDenied => Self::PermissionDenied,
            Io::ReadOnlyFilesystem => Self::ReadOnly,
            Io::StorageFull | Io::QuotaExceeded => Self::NoSpace,
            Io::ResourceBusy | Io::ExecutableFileBusy => Self::Busy,
            Io::TimedOut => Self::TimedOut,
            Io::HostUnreachable | Io::NetworkUnreachable | Io::NetworkDown => Self::Offline,
            Io::ConnectionReset | Io::ConnectionAborted | Io::NotConnected | Io::BrokenPipe => {
                Self::ConnectionLost
            }
            Io::CrossesDevices => Self::CrossesVolumes,
            Io::FileTooLarge => Self::TooLarge,
            Io::Unsupported => Self::Unsupported,
            _ => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vfs_error_survives_the_trip_through_io() {
        let error = io::Error::other(VfsError::from(VfsErrorKind::Changed));
        assert_eq!(VfsError::from(error).kind, VfsErrorKind::Changed);
        let error = io::Error::other(VfsError::from(VfsErrorKind::Cancelled));
        assert!(matches!(DecodeError::from(error), DecodeError::Cancelled));
    }

    #[test]
    fn io_errors_keep_their_meaning() {
        let error = VfsError::from(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(error.kind, VfsErrorKind::NotFound);
        assert!(error.source.is_some());
        let early = DecodeError::from(io::Error::from(io::ErrorKind::UnexpectedEof));
        assert!(matches!(early, DecodeError::Damaged { .. }));
    }

    #[test]
    fn retry_depends_on_the_kind() {
        assert_eq!(VfsErrorKind::ServerError(503).retry(), Retry::Soon);
        assert_eq!(VfsErrorKind::ServerError(404).retry(), Retry::Never);
        assert_eq!(VfsErrorKind::Offline.retry(), Retry::AfterReconnect);
        assert_eq!(VfsErrorKind::AuthFailed.retry(), Retry::AfterUser);
    }
}
