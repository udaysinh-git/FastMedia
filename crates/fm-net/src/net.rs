use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use fm_config::{Connection, Connections, Paths, Protocol};
use fm_core::{
    Cancel, Location, MediaKind, PlaceId, SourceKey, VPath, Version, VfsError, VfsErrorKind,
};
use fm_vfs::{Listings, Offline, Originals, Remote, RemoteStorage};

use crate::access::{self, Access, AskTrust, Keeper, Secret};

/// Opens servers and keeps the saved ones.
pub struct Net {
    keeper: Arc<Keeper>,
    originals: Arc<Originals>,
    listings: Arc<Listings>,
    offline: Arc<Offline>,
    /// Passwords that were given for this session, by the key of the connection.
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
        let listings = paths.cache.join("listings");
        let offline = paths.cache.join("offline");
        Self {
            keeper: Arc::new(Keeper {
                paths,
                file: Mutex::default(),
                ask: RwLock::default(),
                approved: Mutex::default(),
            }),
            originals: Arc::new(Originals::following_settings(folder)),
            listings: Arc::new(Listings::new(listings)),
            offline: Arc::new(Offline::new(offline)),
            secrets: Mutex::default(),
        }
    }

    pub fn cache_folder(&self) -> &std::path::Path {
        &self.keeper.paths.cache
    }

    /// Who decides about unknown and changed host keys and certificates. Without it they are
    /// refused, unless the system or the `known_hosts` file of the user has them.
    pub fn set_trust_prompt(&self, ask: AskTrust) {
        let place = self.keeper.ask.write();
        *place.unwrap_or_else(PoisonError::into_inner) = Some(ask);
    }

    /// For this session only. Counts for places that are opened afterwards.
    pub fn set_password(&self, connection: &Connection, secret: Option<Secret>) {
        let mut secrets = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
        match secret {
            Some(secret) => secrets.insert(connection.key(), secret),
            None => secrets.remove(&connection.key()),
        };
    }

    pub fn connections(&self) -> Result<Connections, String> {
        Connections::load(&self.keeper.paths)
    }

    /// The connection with the key under which its password is or will be.
    pub fn with_key(&self, connection: &Connection) -> Connection {
        match self.connections() {
            Ok(saved) => saved.with_key(connection.clone()),
            Err(_) => connection.clone(),
        }
    }

    /// Saves a connection, and its password in the key store of the system. `None` leaves an
    /// earlier password alone, and a connection without a host key or certificate keeps the approved one. Blocks: the system may ask the user to unlock the key store.
    pub fn save(&self, connection: &Connection, secret: Option<&Secret>) -> Result<(), SaveError> {
        let (id, key) = (connection.id(), connection.key());
        let mut connection = connection.clone();
        self.keeper
            .change(|saved| {
                if connection.approved().is_none() {
                    let approved = self.keeper.approved(&id).filter(|approved| approved.keep);
                    let known = || saved.get(&id)?.approved().cloned();
                    let fingerprint = approved.map(|key| key.fingerprint).or_else(known);
                    connection.approve(fingerprint);
                }
                saved.set(connection);
            })
            .map_err(SaveError::File)?;
        match secret {
            Some(secret) => {
                access::store(&key, secret).map_err(|error| SaveError::KeyStore(error.to_string()))
            }
            None => Ok(()),
        }
    }

    /// Moves a saved connection up or down in the list.
    pub fn shift(&self, connection: &Connection, up: bool) -> Result<(), String> {
        self.keeper
            .change(|saved| saved.shift(&connection.key(), up))
    }

    /// Forgets a connection together with its password.
    pub fn remove(&self, connection: &Connection) -> Result<(), SaveError> {
        self.set_password(connection, None);
        let approved = self.keeper.approved.lock();
        let mut approved = approved.unwrap_or_else(PoisonError::into_inner);
        approved.remove(&connection.id());
        drop(approved);
        self.keeper
            .change(|saved| saved.remove(&connection.key()))
            .map_err(SaveError::File)?;
        access::forget(&connection.key()).map_err(|error| SaveError::KeyStore(error.to_string()))
    }

    /// Folders that stay on this computer.
    pub fn offline(&self) -> &Offline {
        &self.offline
    }

    /// Forgets which host key or certificate the user has approved. The next session asks again.
    pub fn distrust(&self, connection: &Connection) -> Result<(), String> {
        let id = connection.id();
        let approved = self.keeper.approved.lock();
        let mut approved = approved.unwrap_or_else(PoisonError::into_inner);
        approved.remove(&id);
        drop(approved);
        self.keeper.change(|saved| {
            if let Some(mut known) = saved.get(&id).cloned() {
                known.approve(None);
                saved.set(known);
            }
        })
    }

    /// Bytes of opened files that this computer keeps of a server, without the folders that stay.
    /// Reads the disk.
    pub fn kept(&self, connection: &Connection) -> u64 {
        let place = Self::place(connection);
        self.originals.size_of(place) + self.listings.size_of(place)
    }

    /// Removes these files.
    pub fn forget_files(&self, connection: &Connection) -> std::io::Result<()> {
        let place = Self::place(connection);
        self.originals.forget(place)?;
        self.listings.forget(place)
    }

    /// The same in every session, so that kept thumbnails and originals are found again.
    pub fn place(connection: &Connection) -> PlaceId {
        let nowhere = Location {
            place: PlaceId::LOCAL,
            path: VPath::remote(""),
            member: None,
        };
        let key = connection.key();
        let key = SourceKey::new(key.as_bytes(), &nowhere, &Version::default()).0;
        PlaceId(u32::from_le_bytes([key[0], key[1], key[2], key[3]]).max(1))
    }

    /// A handle for the server. The first request connects, so mistakes show up there. After a
    /// wrong password or a refused host key all requests fail until the place is opened again.
    pub fn open(&self, connection: &Connection) -> Result<RemoteStorage, VfsError> {
        let secrets = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
        let secret = secrets.get(&connection.key()).cloned();
        drop(secrets);
        let remote = self.remote(connection, secret, false)?;
        let originals = connection.cache_files.then(|| Arc::clone(&self.originals));
        let listings = connection.cache_files.then(|| Arc::clone(&self.listings));
        Ok(RemoteStorage::new(remote, originals)
            .with_listings(listings)
            .with_offline(connection.cache_files.then(|| Arc::clone(&self.offline)))
            .with_read_only(connection.read_only))
    }

    /// Connects and lists a folder, without saving anything. Returns the names of the folders in
    /// it. Blocks.
    pub fn test(
        &self,
        connection: &Connection,
        secret: Option<Secret>,
        folder: &VPath,
        cancel: &Cancel,
    ) -> Result<Vec<String>, VfsError> {
        let secret = secret.or_else(|| {
            let secrets = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
            secrets.get(&connection.key()).cloned()
        });
        // Without the storage around it, which would repeat a request that fails.
        let remote = self.remote(connection, secret, true)?;
        let entries = remote.list(folder, cancel)?.into_iter();
        let folders = entries.filter(|entry| entry.stat.kind == MediaKind::Folder);
        Ok(folders
            .map(|entry| entry.name.display().into_owned())
            .collect())
    }

    fn remote(
        &self,
        connection: &Connection,
        secret: Option<Secret>,
        is_trial: bool,
    ) -> Result<Arc<dyn Remote>, VfsError> {
        let access = Access {
            connection: connection.clone(),
            secret,
            keeper: Arc::clone(&self.keeper),
            is_trial,
        };
        let place = Self::place(connection);
        Ok(match connection.protocol {
            #[cfg(feature = "copyparty")]
            Protocol::Copyparty | Protocol::Copypartys => {
                Arc::new(crate::copyparty::Copyparty::new(place, access))
            }
            #[cfg(feature = "copyparty")]
            Protocol::Webdav | Protocol::Webdavs => Arc::new(crate::dav::Dav::new(place, access)),
            #[cfg(feature = "sftp")]
            Protocol::Sftp => Arc::new(crate::sftp::Sftp::new(place, access)),
            #[cfg(feature = "copyparty")]
            Protocol::S3 | Protocol::S3s => Arc::new(crate::s3::S3::new(place, access)),
            #[cfg(feature = "copyparty")]
            Protocol::Rclone => Arc::new(crate::rclone::Rclone::new(place, access)),
            #[cfg(feature = "ftp")]
            Protocol::Ftp | Protocol::Ftps => Arc::new(crate::ftp::Ftp::new(place, access)),
            #[cfg(feature = "smb")]
            Protocol::Smb => Arc::new(crate::smb::Smb::new(place, access)),
            #[allow(unreachable_patterns)] // Depends on the features.
            _ => {
                drop(access);
                return Err(VfsErrorKind::Unsupported.into());
            }
        })
    }
}
