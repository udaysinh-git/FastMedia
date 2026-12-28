use crate::{VfsError, VfsErrorKind};

/// Why a server cannot be used, where [`VfsErrorKind`] says too little to help the user. It is the
/// `source` of a [`VfsError`]. The texts are for the log, and the interface has its own.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Cause {
    #[error("no computer with this name was found")]
    NameNotFound,
    /// The computer is there, and nothing listens on the port.
    #[error("the connection was refused")]
    Refused,
    #[error("there is no way to this computer")]
    Unreachable,
    #[error("nothing answers at this address")]
    NoAnswer,
    /// It was asked over plain HTTP.
    #[error("the server wants HTTPS on port {port}")]
    NeedsHttps { port: u16 },
    /// It was asked over HTTPS.
    #[error("the server does not speak HTTPS on this port")]
    NoHttps,
    #[error("no secure connection could be agreed on")]
    Tls,
    #[error("the certificate is not valid")]
    Certificate,
    #[error("something else than a web server answers on this port")]
    NotHttp,
    #[error("the web server is not a copyparty")]
    NotCopyparty,
    #[error("no WebDAV server answers at this address")]
    NotWebdav,
    #[error("no SSH server answers on this port")]
    NotSsh,
    #[error("no server for SMB 2 or 3 answers on this port")]
    NotSmb,
    #[error("the archive is damaged or of an unknown kind")]
    Archive,
    #[error("the program rclone was not found")]
    NoRclone,
    #[error("no FTP server answers on this port")]
    NotFtp,
    #[error("the server has no FTPS")]
    NoFtps,
    #[error("the server does not speak S3")]
    NotS3,
    #[error("the service does not know the access key")]
    WrongAccessKey,
    #[error("the secret key does not belong to the access key")]
    WrongSecretKey,
    #[error("the bucket is in another region")]
    WrongRegion,
    /// By more than the server accepts, also after the difference was taken into account.
    #[error("the clock of this computer is wrong")]
    WrongClock,
    #[error("there is no bucket with this name")]
    NoBucket,
    /// The account may not list the buckets.
    #[error("the name of a bucket is needed")]
    BucketNeeded,
    /// To another host, often the login page of a proxy.
    #[error("the server sends its visitors to {0}")]
    Elsewhere(String),
    #[error("the server has blocked this computer for a time")]
    Banned,
    /// The login is right.
    #[error("the account may read nothing in this folder")]
    NothingToRead,
    #[error("the private key file cannot be used")]
    KeyFile,
    #[error("the list of saved servers cannot be read")]
    SavedServers,
    /// The server has given its own reason.
    #[error("the server says: {0}")]
    Said(String),
}

impl Cause {
    pub fn of(error: &VfsError) -> Option<&Self> {
        error.source.as_ref()?.downcast_ref()
    }

    pub fn error(self, kind: VfsErrorKind) -> VfsError {
        VfsError {
            source: Some(self.into()),
            ..kind.into()
        }
    }
}
