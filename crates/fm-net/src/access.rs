//! What a protocol needs to log in, and the key store of the system.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use fm_config::{Connection, Connections, Paths};
use fm_core::{Challenge, Trust};
use keyring_core::{Entry, Error};

/// Shows the fingerprint of a server to the user and waits for the answer. Called on a worker thread, never on two at once for one server.
pub type AskTrust = Arc<dyn Fn(&Challenge) -> Trust + Send + Sync>;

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
    /// Host keys and certificates that were approved in this session, by the id of the connection.
    pub approved: Mutex<HashMap<String, Approved>>,
}

#[derive(Clone)]
pub(crate) struct Approved {
    pub fingerprint: String,
    /// Belongs into the file as soon as the connection is saved.
    pub keep: bool,
}

/// The way into one server.
pub(crate) struct Access {
    pub connection: Connection,
    /// Given for this session. Else the one in the key store counts.
    pub secret: Option<Secret>,
    pub keeper: Arc<Keeper>,
    /// Only a test of a connection that may never be saved.
    pub is_trial: bool,
}

impl Access {
    /// Where the settings are.
    #[cfg(feature = "copyparty")]
    pub fn paths(&self) -> &Paths {
        &self.keeper.paths
    }

    /// Can wait for the user, who has to unlock the key store on some systems.
    pub fn secret(&self) -> Option<Secret> {
        let secret = self.secret.clone();
        secret.or_else(|| stored(&self.connection.key()))
    }

    /// The approved host key or certificate, which can be younger than `connection`.
    pub fn fingerprint(&self) -> Option<String> {
        if let Some(approved) = self.keeper.approved(&self.connection.id()) {
            return Some(approved.fingerprint);
        }
        let saved = Connections::load(&self.keeper.paths).ok();
        saved
            .and_then(|saved| saved.get(&self.connection.id())?.approved().cloned())
            .or_else(|| self.connection.approved().cloned())
    }

    /// Asks the user and saves a yes that has to be remembered. Without anybody to ask the answer is no.
    pub fn approve(&self, challenge: &Challenge) -> bool {
        let ask = self.keeper.ask.read();
        let ask = ask.unwrap_or_else(PoisonError::into_inner).clone();
        let answer = ask.map_or(Trust::Refuse, |ask| ask(challenge));
        if answer == Trust::Refuse {
            return false;
        }
        let id = self.connection.id();
        let approved = Approved {
            fingerprint: challenge.fingerprint.clone(),
            keep: answer == Trust::Remember,
        };
        self.keeper.approve(&id, approved);
        if answer == Trust::Once {
            return true;
        }
        let saved = self.keeper.change(|saved| {
            let known = saved.get(&id).cloned();
            // `Net::save` takes the key over when the user keeps what was tested.
            let new = (!self.is_trial).then(|| self.connection.clone());
            if let Some(mut connection) = known.or(new) {
                connection.approve(Some(challenge.fingerprint.clone()));
                saved.set(connection);
            }
        });
        if let Err(error) = saved {
            tracing::warn!(error, "cannot save what the user has approved");
        }
        true
    }
}

impl Keeper {
    pub fn approve(&self, id: &str, approved: Approved) {
        let all = self.approved.lock();
        let mut all = all.unwrap_or_else(PoisonError::into_inner);
        all.insert(id.to_owned(), approved);
    }

    pub fn approved(&self, id: &str) -> Option<Approved> {
        let approved = self.approved.lock();
        let approved = approved.unwrap_or_else(PoisonError::into_inner);
        approved.get(id).cloned()
    }

    pub fn change(&self, change: impl FnOnce(&mut Connections)) -> Result<(), String> {
        let _file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let mut connections = Connections::load(&self.paths)?;
        change(&mut connections);
        connections
            .save(&self.paths)
            .map_err(|error| error.to_string())
    }
}
