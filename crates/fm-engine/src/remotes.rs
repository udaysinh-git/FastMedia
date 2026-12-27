//! The servers of the engine. Nothing in here runs before the first address of a server.

#[cfg(feature = "net")]
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
#[cfg(feature = "net")]
use std::sync::{Mutex, MutexGuard, PoisonError};

use fm_config::RemoteUrl;
#[cfg(feature = "net")]
use fm_config::{Connection, Paths, Protocol};
#[cfg(feature = "net")]
use fm_core::{Location, VPath, VfsErrorKind};
use fm_core::{MediaKind, PlaceId, VfsError};
#[cfg(feature = "net")]
use fm_net::{Net, Secret};
use fm_vfs::{Places, Storage};

/// A password for the server on the command line, where others could read it.
#[cfg(feature = "net")]
const PASSWORD: &str = "FASTMEDIA_PASSWORD";
/// The fingerprint that its host key must have, as `ssh-keygen -l` prints it.
#[cfg(feature = "net")]
const HOST_KEY: &str = "FASTMEDIA_HOST_KEY";

/// Whether a text is the address of a server, such as `sftp://user@host/path`.
pub fn is_remote_url(text: &str) -> bool {
    RemoteUrl::is_one(text)
}

/// Whether an address leads to a file for the viewer and not to a folder. Only its name counts, so
/// this asks nobody. A slash at the end always means a folder.
pub fn is_remote_file(text: &str) -> bool {
    RemoteUrl::parse(text).is_ok_and(|url| {
        let kind = MediaKind::from_name(&String::from_utf8_lossy(&url.path));
        let is_shown = matches!(
            kind,
            MediaKind::Image
                | MediaKind::Video
                | MediaKind::Audio
                | MediaKind::Model
                | MediaKind::Splat
        );
        !url.is_folder && is_shown
    })
}

#[derive(Default)]
pub(crate) struct Remotes {
    places: Places,
    data_dir: OnceLock<Option<PathBuf>>,
    #[cfg(feature = "net")]
    net: OnceLock<Arc<Net>>,
    #[cfg(feature = "net")]
    open: Mutex<HashMap<PlaceId, Connection>>,
}

impl Remotes {
    /// Counts until the first server is opened.
    pub fn set_data_dir(&self, folder: Option<PathBuf>) {
        // Only the first one can count.
        let _ = self.data_dir.set(folder);
    }

    pub fn storage(&self, place: PlaceId) -> Result<Arc<dyn Storage>, VfsError> {
        self.places.get(place)
    }
}

#[cfg(feature = "net")]
impl Remotes {
    pub fn net(&self) -> &Arc<Net> {
        self.net.get_or_init(|| {
            let folder = self.data_dir.get().cloned().flatten();
            Arc::new(Net::new(Paths::resolve(folder)))
        })
    }

    fn open(&self) -> MutexGuard<'_, HashMap<PlaceId, Connection>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The address of something in a place that was opened, for `Command::OpenUrl`.
    pub fn url(&self, location: &Location) -> Option<String> {
        let open = self.open();
        Some(open.get(&location.place)?.url(location.path.as_bytes()))
    }

    /// Makes the place of an address and says where in it the address leads. Reads the saved
    /// connections, and leaves the network to the first request.
    pub fn resolve(&self, url: &str) -> Result<Location, VfsError> {
        let error = |source: fm_core::BoxError| VfsError {
            source: Some(source),
            ..VfsErrorKind::NameNotAllowed.into()
        };
        let url = RemoteUrl::parse(url).map_err(|wrong| error(wrong.into()))?;
        let net = self.net();
        let saved = net.connections().map_err(|wrong| error(wrong.into()))?;
        let saved = saved.get(&url.connection.id()).cloned();
        let mut connection = saved.unwrap_or(url.connection);
        let environment = |name| std::env::var(name).ok().filter(|text| !text.is_empty());
        if let Some(password) = environment(PASSWORD) {
            net.set_password(&connection, Some(Secret::new(password)));
        }
        if connection.host_key.is_none() && connection.protocol == Protocol::Sftp {
            connection.host_key = environment(HOST_KEY);
        }
        let storage = Arc::new(net.open(&connection)?);
        let place = storage.place();
        self.places.add(storage);
        self.open().insert(place, connection);
        Ok(Location {
            place,
            path: VPath::remote(url.path),
            member: None,
        })
    }
}
