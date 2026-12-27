use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use fm_config::{Connection, Connections, Paths, Protocol};
use fm_core::{Cancel, Location, PlaceId, SourceKey, VPath, Version, VfsError, VfsErrorKind};
use fm_vfs::{ListOpts, Originals, Remote, RemoteStorage, Storage};

use crate::access::{self, Access, AskTrust, Keeper, Secret};

/// Opens servers and keeps the saved ones.
pub struct Net {
    keeper: Arc<Keeper>,
    originals: Arc<Originals>,
    /// Passwords that were given for this session, by the id of the connection.
    secrets: Mutex<HashMap<String, Secret>>,
}

#[derive(Debug)]
pub enum SaveError {
    /// `connections.toml` cannot be read or written.
    File(String),
    /// The system has no key store or refuses it. The connection is saved without the password.
    KeyStore(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(error) => write!(f, "cannot save the connection: {error}"),
            Self::KeyStore(error) => write!(f, "cannot save the password: {error}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl Net {
    /// Touches neither the disk nor the network.
    pub fn new(paths: Paths) -> Self {
        let folder = paths.cache.join("originals");
        Self {
            keeper: Arc::new(Keeper {
                paths,
                file: Mutex::default(),
                ask: RwLock::default(),
                approved: Mutex::default(),
            }),
            originals: Arc::new(Originals::new(folder, Originals::USUAL_LIMIT)),
            secrets: Mutex::default(),
        }
    }

    /// Who decides about unknown and changed host keys. Without it they are refused, unless the
    /// `known_hosts` file of the user has them.
    pub fn set_trust_prompt(&self, ask: AskTrust) {
        let place = self.keeper.ask.write();
        *place.unwrap_or_else(PoisonError::into_inner) = Some(ask);
    }

    /// For this session only. Counts for places that are opened afterwards.
    pub fn set_password(&self, connection: &Connection, secret: Option<Secret>) {
        let mut secrets = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
        match secret {
            Some(secret) => secrets.insert(connection.id(), secret),
            None => secrets.remove(&connection.id()),
        };
    }

    pub fn connections(&self) -> Result<Connections, String> {
        Connections::load(&self.keeper.paths)
    }

    /// Saves a connection, and its password in the key store of the system. `None` leaves an
    /// earlier password alone, and a connection without a host key keeps the approved one. Blocks: the system may ask the user to unlock the key store.
    pub fn save(&self, connection: &Connection, secret: Option<&Secret>) -> Result<(), SaveError> {
        let id = connection.id();
        let mut connection = connection.clone();
        self.keeper
            .change(|saved| {
                if connection.host_key.is_none() {
                    let approved = self.keeper.approved(&id).filter(|approved| approved.keep);
                    let known = || saved.get(&id)?.host_key.clone();
                    connection.host_key = approved.map(|key| key.fingerprint).or_else(known);
                }
                saved.set(connection);
            })
            .map_err(SaveError::File)?;
        match secret {
            Some(secret) => {
                access::store(&id, secret).map_err(|error| SaveError::KeyStore(error.to_string()))
            }
            None => Ok(()),
        }
    }

    /// Forgets a connection together with its password.
    pub fn remove(&self, connection: &Connection) -> Result<(), SaveError> {
        self.set_password(connection, None);
        let approved = self.keeper.approved.lock();
        let mut approved = approved.unwrap_or_else(PoisonError::into_inner);
        approved.remove(&connection.id());
        drop(approved);
        self.keeper
            .change(|saved| saved.remove(&connection.id()))
            .map_err(SaveError::File)?;
        access::forget(&connection.id()).map_err(|error| SaveError::KeyStore(error.to_string()))
    }

    /// The same in every session, so that kept thumbnails and originals are found again.
    pub fn place(connection: &Connection) -> PlaceId {
        let nowhere = Location {
            place: PlaceId::LOCAL,
            path: VPath::remote(""),
            member: None,
        };
        let id = connection.id();
        let key = SourceKey::new(id.as_bytes(), &nowhere, &Version::default()).0;
        PlaceId(u32::from_le_bytes([key[0], key[1], key[2], key[3]]).max(1))
    }

    /// A handle for the server. The first request connects, so mistakes show up there. After a
    /// wrong password or a refused host key all requests fail until the place is opened again.
    pub fn open(&self, connection: &Connection) -> Result<RemoteStorage, VfsError> {
        let secrets = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
        let secret = secrets.get(&connection.id()).cloned();
        drop(secrets);
        self.open_with(connection, secret, false)
    }

    /// Connects and lists the first folder, without saving anything. Blocks.
    pub fn test(
        &self,
        connection: &Connection,
        secret: Option<Secret>,
        folder: &VPath,
        cancel: &Cancel,
    ) -> Result<(), VfsError> {
        let secret = secret.or_else(|| {
            let secrets = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
            secrets.get(&connection.id()).cloned()
        });
        let storage = self.open_with(connection, secret, true)?;
        storage.list(folder, ListOpts::default(), cancel, &mut |_| Ok(()))
    }

    fn open_with(
        &self,
        connection: &Connection,
        secret: Option<Secret>,
        is_trial: bool,
    ) -> Result<RemoteStorage, VfsError> {
        let access = Access {
            connection: connection.clone(),
            secret,
            keeper: Arc::clone(&self.keeper),
            is_trial,
        };
        let place = Self::place(connection);
        let remote: Arc<dyn Remote> = match connection.protocol {
            #[cfg(feature = "copyparty")]
            Protocol::Copyparty | Protocol::Copypartys => {
                Arc::new(crate::copyparty::Copyparty::new(place, access))
            }
            #[cfg(feature = "sftp")]
            Protocol::Sftp => Arc::new(crate::sftp::Sftp::new(place, access)),
            #[allow(unreachable_patterns)] // Depends on the features.
            _ => {
                drop(access);
                return Err(VfsErrorKind::Unsupported.into());
            }
        };
        Ok(RemoteStorage::new(
            remote,
            Some(Arc::clone(&self.originals)),
        ))
    }
}
