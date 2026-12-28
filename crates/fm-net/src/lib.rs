//! Remote protocols: copyparty, WebDAV, S3, SFTP, SMB and FTP, with logins, saved connections and trust.
//!
//! The clients are async on a small tokio runtime that starts with the first request. The rest of
//! the program sees blocking [`fm_vfs::Storage`] handles.
// Without a protocol nothing is left to do here, and nobody builds it like that for use.
#![cfg_attr(
    not(any(feature = "copyparty", feature = "sftp", feature = "smb")),
    allow(dead_code, unreachable_code, unused_imports, unused_variables)
)]

mod access;
#[cfg(feature = "copyparty")]
mod clock;
#[cfg(feature = "copyparty")]
mod copyparty;
#[cfg(feature = "copyparty")]
mod dav;
#[cfg(feature = "copyparty")]
mod digest;
mod discover;
#[cfg(feature = "ftp")]
mod ftp;
#[cfg(feature = "copyparty")]
mod http;
mod net;
#[cfg(any(feature = "copyparty", feature = "sftp", feature = "smb"))]
#[cfg(feature = "copyparty")]
mod rclone;
mod runtime;
#[cfg(feature = "copyparty")]
mod s3;
#[cfg(feature = "copyparty")]
mod sending;
#[cfg(feature = "sftp")]
mod sftp;
#[cfg(feature = "smb")]
mod smb;
#[cfg(feature = "copyparty")]
mod tls;
#[cfg(feature = "copyparty")]
mod x509;
#[cfg(feature = "copyparty")]
mod xml;

pub use access::{AskTrust, Secret};
pub use discover::{Finder, Found};
pub use net::{Net, SaveError};
#[cfg(feature = "sftp")]
pub use sftp::user_of;
