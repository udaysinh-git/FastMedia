//! What each kind of server needs to know. The dialog draws its fields from these lists, so a new
//! protocol is one more of them.

use fm_config::{Connection, Protocol};
use fm_ui::t;

/// The name of a field in `Connection::options` for those that few protocols have.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Field {
    Host,
    Port,
    Folder,
    User,
    Password,
    KeyFile,
    Option(&'static str),
}

pub(super) struct Kind {
    pub name: fn() -> String,
    pub protocol: Protocol,
    /// The same over TLS, which adds a switch.
    pub secure: Option<Protocol>,
    /// One of the services that `fm_config::s3_host` knows the address of.
    pub provider: &'static str,
    pub needs_user: bool,
    /// Below the type and the name.
    pub rows: &'static [Row],
}

impl Kind {
    pub fn fields(&self) -> impl Iterator<Item = Field> + use<> {
        let rows = self.rows;
        rows.iter().flat_map(|row| match row {
            Row::One(one) => [Some(one.field), None].into_iter().flatten(),
            Row::Two(_, left, right) => [Some(left.field), Some(right.field)].into_iter().flatten(),
            Row::Switch(name, _) => [Some(Field::Option(name)), None].into_iter().flatten(),
            Row::Secure | Row::ReadOnly => [None, None].into_iter().flatten(),
        })
    }

    /// Whether people know the address of such a server as `http://`.
    pub fn is_web(&self) -> bool {
        matches!(
            self.protocol,
            Protocol::Copyparty | Protocol::Webdav | Protocol::S3
        )
    }
}

pub(super) enum Row {
    One(Input),
    /// With the share of the first one.
    Two(f32, Input, Input),
    /// The switch for TLS, and what it means that it is off.
    Secure,
    /// One of the options, which is not empty when it is on.
    Switch(&'static str, fn() -> String),
    ReadOnly,
}

pub(super) struct Input {
    pub field: Field,
    pub name: fn() -> String,
    /// Shown while the field is empty.
    pub hint: Hint,
}

#[derive(Clone, Copy)]
pub(super) enum Hint {
    None,
    Example(&'static str),
    Text(fn() -> String),
    /// The port that the protocol usually has.
    Port,
}

const HOST: Row = Row::Two(
    0.75,
    Input {
        field: Field::Host,
        name: || t!("places-host"),
        hint: Hint::Example("nas.local"),
    },
    Input {
        field: Field::Port,
        name: || t!("places-port"),
        hint: Hint::Port,
    },
);
const FOLDER: Row = Row::One(Input {
    field: Field::Folder,
    name: || t!("places-folder"),
    hint: Hint::Example("/"),
});
const LOGIN: Row = Row::Two(
    0.5,
    Input {
        field: Field::User,
        name: || t!("places-user"),
        hint: Hint::Text(|| t!("places-optional")),
    },
    Input {
        field: Field::Password,
        name: || t!("places-password"),
        hint: Hint::None,
    },
);

const COPYPARTY: Kind = Kind {
    name: || t!("places-copyparty"),
    protocol: Protocol::Copyparty,
    secure: Some(Protocol::Copypartys),
    provider: "",
    needs_user: false,
    rows: &[HOST, Row::Secure, Row::ReadOnly, FOLDER, LOGIN],
};
const SFTP: Kind = Kind {
    name: || t!("places-sftp"),
    protocol: Protocol::Sftp,
    secure: None,
    provider: "",
    needs_user: true,
    rows: &[
        HOST,
        Row::ReadOnly,
        FOLDER,
        Row::Two(
            0.5,
            Input {
                field: Field::User,
                name: || t!("places-user"),
                hint: Hint::None,
            },
            Input {
                field: Field::Password,
                name: || t!("places-passphrase"),
                hint: Hint::None,
            },
        ),
        Row::One(Input {
            field: Field::KeyFile,
            name: || t!("places-key-file"),
            hint: Hint::Text(|| t!("places-key-usual")),
        }),
    ],
};
const WEBDAV: Kind = Kind {
    name: || t!("places-webdav"),
    protocol: Protocol::Webdav,
    secure: Some(Protocol::Webdavs),
    provider: "",
    needs_user: false,
    rows: &[HOST, Row::Secure, Row::ReadOnly, FOLDER, LOGIN],
};

const SMB: Kind = Kind {
    name: || t!("places-smb"),
    protocol: Protocol::Smb,
    secure: None,
    provider: "",
    needs_user: false,
    rows: &[
        HOST,
        Row::ReadOnly,
        Row::One(Input {
            field: Field::Folder,
            name: || t!("places-share"),
            hint: Hint::Text(|| t!("places-share-hint")),
        }),
        LOGIN,
        Row::One(Input {
            field: Field::Option("domain"),
            name: || t!("places-domain"),
            hint: Hint::Text(|| t!("places-optional")),
        }),
    ],
};

const KEYS: Row = Row::Two(
    0.5,
    Input {
        field: Field::User,
        name: || t!("places-access-key"),
        hint: Hint::None,
    },
    Input {
        field: Field::Password,
        name: || t!("places-secret-key"),
        hint: Hint::None,
    },
);
const BUCKET: Row = Row::One(Input {
    field: Field::Folder,
    name: || t!("places-bucket"),
    hint: Hint::Text(|| t!("places-bucket-hint")),
});
const FTP: Kind = Kind {
    name: || t!("places-ftp"),
    protocol: Protocol::Ftp,
    secure: Some(Protocol::Ftps),
    provider: "",
    needs_user: false,
    rows: &[HOST, Row::Secure, Row::ReadOnly, FOLDER, LOGIN],
};
const RCLONE: Kind = Kind {
    name: || t!("places-rclone"),
    protocol: Protocol::Rclone,
    secure: None,
    provider: "",
    needs_user: false,
    rows: &[
        Row::ReadOnly,
        Row::One(Input {
            field: Field::Folder,
            name: || t!("places-rclone-remote"),
            hint: Hint::Text(|| t!("places-rclone-hint")),
        }),
        Row::One(Input {
            field: Field::Password,
            name: || t!("places-rclone-password"),
            hint: Hint::Text(|| t!("places-optional")),
        }),
    ],
};
const R2: Kind = Kind {
    name: || t!("places-r2"),
    protocol: Protocol::S3,
    secure: Some(Protocol::S3s),
    provider: "r2",
    needs_user: true,
    rows: &[
        Row::One(Input {
            field: Field::Option("account"),
            name: || t!("places-account"),
            hint: Hint::None,
        }),
        Row::ReadOnly,
        BUCKET,
        KEYS,
    ],
};
const AMAZON: Kind = Kind {
    name: || t!("places-aws"),
    protocol: Protocol::S3,
    secure: Some(Protocol::S3s),
    provider: "aws",
    needs_user: true,
    rows: &[
        Row::One(Input {
            field: Field::Option("region"),
            name: || t!("places-region"),
            hint: Hint::Example("us-east-1"),
        }),
        Row::ReadOnly,
        BUCKET,
        KEYS,
    ],
};
const B2: Kind = Kind {
    name: || t!("places-b2"),
    protocol: Protocol::S3,
    secure: Some(Protocol::S3s),
    provider: "b2",
    needs_user: true,
    rows: &[
        Row::One(Input {
            field: Field::Option("region"),
            name: || t!("places-region"),
            hint: Hint::Example("us-west-004"),
        }),
        Row::ReadOnly,
        BUCKET,
        KEYS,
    ],
};
const WASABI: Kind = Kind {
    name: || t!("places-wasabi"),
    protocol: Protocol::S3,
    secure: Some(Protocol::S3s),
    provider: "wasabi",
    needs_user: true,
    rows: &[
        Row::One(Input {
            field: Field::Option("region"),
            name: || t!("places-region"),
            hint: Hint::Example("us-east-1"),
        }),
        Row::ReadOnly,
        BUCKET,
        KEYS,
    ],
};
const S3: Kind = Kind {
    name: || t!("places-s3"),
    protocol: Protocol::S3,
    secure: Some(Protocol::S3s),
    provider: "",
    needs_user: false,
    rows: &[
        HOST,
        Row::Secure,
        Row::Switch("bucket_host", || t!("places-bucket-host")),
        Row::ReadOnly,
        Row::One(Input {
            field: Field::Option("region"),
            name: || t!("places-region"),
            hint: Hint::Example("us-east-1"),
        }),
        BUCKET,
        KEYS,
    ],
};

/// In the order of the list in the dialog.
pub(super) static ALL: &[Kind] = &[
    COPYPARTY, SFTP, WEBDAV, SMB, R2, AMAZON, B2, WASABI, S3, FTP, RCLONE,
];

/// The place in [`ALL`]. `provider` is empty for those that are none of the known services.
pub(super) fn of(protocol: Protocol, provider: &str) -> usize {
    let speaks = |kind: &Kind| kind.protocol == protocol || kind.secure == Some(protocol);
    let is_it = |kind: &Kind| speaks(kind) && kind.provider == provider;
    ALL.iter().position(is_it).unwrap_or(0)
}

/// The same for a saved server.
pub(super) fn of_saved(connection: &Connection) -> usize {
    let provider = connection.options.get("provider");
    of(connection.protocol, provider.map_or("", String::as_str))
}
