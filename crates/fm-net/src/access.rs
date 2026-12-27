//! What a protocol needs to log in, and the key store of the system.

use std::fmt;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use fm_config::{Connection, Connections, Paths};
use fm_core::Challenge;
use keyring_core::{Entry, Error};

/// Shows the fingerprint of a server to the user and waits for the answer. True approves it, and
/// it is saved then. Called on a worker thread, never on two at once for one server.
pub type AskTrust = Arc<dyn Fn(&Challenge) -> bool + Send + Sync>;

/// A password, or the passphrase of a key file. Never printed.
#[derive(Clone, Eq, PartialEq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    #[cfg(any(feature = "copyparty", feature = "sftp"))]
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

const SERVICE: &str = "FastMedia";

fn entry(id: &str) -> Result<Entry, Error> {
    static READY: OnceLock<bool> = OnceLock::new();
    let is_ready = *READY.get_or_init(|| {
        set_store()
            .inspect_err(|error| tracing::warn!(%error, "no key store on this system"))
            .is_ok()
    });
    if !is_ready {
        return Err(Error::NoDefaultStore);
    }
    Entry::new(SERVICE, id)
}

fn set_store() -> Result<(), Error> {
    #[cfg(windows)]
    let store = windows_native_keyring_store::Store::new()?;
    #[cfg(target_os = "macos")]
    let store = apple_native_keyring_store::keychain::Store::new()?;
    #[cfg(target_os = "linux")]
    let store = zbus_secret_service_keyring_store::Store::new()?;
    keyring_core::set_default_store(store);
    Ok(())
}

/// `None` when there is none, or when this system has no key store.
fn stored(id: &str) -> Option<Secret> {
    match entry(id).and_then(|entry| entry.get_password()) {
        Ok(text) => Some(Secret(text)),
        Err(Error::NoEntry) => None,
        Err(error) => {
            tracing::warn!(%error, "cannot read the key store of the system");
            None
        }
    }
}

pub(crate) fn store(id: &str, secret: &Secret) -> Result<(), Error> {
    entry(id)?.set_password(&secret.0)
}

pub(crate) fn forget(id: &str) -> Result<(), Error> {
    match entry(id)?.delete_credential() {
        Err(Error::NoEntry) => Ok(()),
        result => result,
    }
}

/// Shared by all places.
pub(crate) struct Keeper {
    pub paths: Paths,
    /// Between reading and writing `connections.toml`.
    pub file: Mutex<()>,
    pub ask: RwLock<Option<AskTrust>>,
}

/// The way into one server.
pub(crate) struct Access {
    pub connection: Connection,
    /// Given for this session. Else the one in the key store counts.
    pub secret: Option<Secret>,
    pub keeper: Arc<Keeper>,
}

impl Access {
    /// Can wait for the user, who has to unlock the key store on some systems.
    pub fn secret(&self) -> Option<Secret> {
        let secret = self.secret.clone();
        secret.or_else(|| stored(&self.connection.id()))
    }

    /// The approved host key, which can be younger than `connection`.
    #[cfg(feature = "sftp")]
    pub fn host_key(&self) -> Option<String> {
        let saved = Connections::load(&self.keeper.paths).ok();
        saved
            .and_then(|saved| saved.get(&self.connection.id())?.host_key.clone())
            .or_else(|| self.connection.host_key.clone())
    }

    /// Asks the user and saves a yes. Without anybody to ask the answer is no.
    #[cfg(feature = "sftp")]
    pub fn approve(&self, challenge: &Challenge) -> bool {
        let ask = self.keeper.ask.read();
        let ask = ask.unwrap_or_else(PoisonError::into_inner).clone();
        if !ask.is_some_and(|ask| ask(challenge)) {
            return false;
        }
        let saved = self.keeper.change(|saved| {
            let known = saved.get(&self.connection.id()).cloned();
            let mut connection = known.unwrap_or_else(|| self.connection.clone());
            connection.host_key = Some(challenge.fingerprint.clone());
            saved.set(connection);
        });
        if let Err(error) = saved {
            tracing::warn!(error, "cannot save the approved host key");
        }
        true
    }
}

impl Keeper {
    pub fn change(&self, change: impl FnOnce(&mut Connections)) -> Result<(), String> {
        let _file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let mut connections = Connections::load(&self.paths)?;
        change(&mut connections);
        connections
            .save(&self.paths)
            .map_err(|error| error.to_string())
    }
}
