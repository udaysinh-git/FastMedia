//! Folders of this computer and saved servers side by side.
//!
//! What all windows share is in one [`Shared`]: the lists, how each server is doing, and the
//! questions about host keys. Reading files, the key store and the network belong to worker
//! threads, which write there and then wake the windows. A window only has its open dialog.

mod again;
mod dialog;
mod form;
mod found;
mod kinds;
mod local;
mod pick;
pub(crate) mod pinned;
pub(crate) mod tree;
mod trouble;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use egui::Context;
use fm_config::{Connection, RemoteUrl, Sidebar, UserFolder};
use fm_core::{Cancel, Challenge, Trust, VfsError, VfsErrorKind};
use fm_engine::{Engine, Servers};
use fm_ui::t;

use crate::args::remote_url;
use crate::files;
use crate::keep;
use crate::startup::spawn;

use dialog::Dialog;
pub(crate) use dialog::{PICKED, show};
use form::{Form, Login, Removal};
pub(crate) use found::{Typed, address_of, found, typed};
#[cfg(test)]
pub(crate) use local::LocalKind;
pub use local::LocalPlace;
#[cfg(feature = "video")]
pub(crate) use pick::is_subtitle;
pub(crate) use pick::{Picked, Picks};
pub(crate) use trouble::{explain, reason};

/// A worker does not wait longer for somebody who looks at a fingerprint.
const PATIENCE: Duration = Duration::from_secs(600);
/// Of the sidebar, in points.
const USUAL_WIDTH: f64 = 240.0;
const WIDTHS: std::ops::RangeInclusive<f64> = 180.0..=400.0;

/// How a server is doing, as far as the last request tells.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PlaceState {
    #[default]
    Idle,
    Connecting(Instant),
    Connected,
    Offline,
    NeedsLogin,
    /// Nobody has approved its host key, or it has changed.
    Untrusted,
}

#[derive(Default)]
struct Shared {
    /// Of the open windows, to wake them.
    contexts: Vec<Context>,
    is_read: bool,
    local: Arc<[LocalPlace]>,
    /// Drives that were in the list in this run and are not any more.
    gone: Vec<PathBuf>,
    /// Pinned folders of this computer that are not there now.
    missing: Arc<[PathBuf]>,
    saved: Arc<[Connection]>,
    /// Those that announce themselves in the network.
    found: Arc<[fm_engine::FoundServer]>,
    /// By the id of the connection.
    states: HashMap<String, PlaceState>,
    /// Servers that did not answer, by the same id.
    retries: HashMap<String, again::Retry>,
    is_asking: bool,
    /// Of the thread that asks them.
    asking: Cancel,
    questions: Vec<Question>,
    last_question: u64,
    /// While its edge is dragged. After that it is in `state.toml`.
    sidebar: Option<Sidebar>,
}

struct Question {
    number: u64,
    challenge: Challenge,
    answer: Sender<Trust>,
}

/// One process has one engine, and with it one set of servers.
static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(Mutex::default);

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// From a worker thread, since a pass on the interface thread would wait for its own context.
pub(crate) fn wake() {
    let contexts = shared().contexts.clone();
    for ctx in contexts {
        ctx.request_repaint();
    }
}

/// Makes the program ask the user about host keys. Touches neither the disk nor the network.
pub(crate) fn connect(engine: &Engine) {
    engine.servers().set_trust_prompt(Arc::new(ask));
}

/// Shows the question in every window and waits for an answer from any of them.
fn ask(challenge: &Challenge) -> Trust {
    let (answer, inbox) = channel();
    let mut all = shared();
    all.last_question += 1;
    let number = all.last_question;
    all.questions.push(Question {
        number,
        challenge: challenge.clone(),
        answer,
    });
    drop(all);
    wake();
    let trust = inbox.recv_timeout(PATIENCE).unwrap_or(Trust::Refuse);
    shared().questions.retain(|open| open.number != number);
    wake();
    trust
}

/// The question that waits first.
fn question() -> Option<(u64, Challenge)> {
    let all = shared();
    let first = all.questions.first()?;
    Some((first.number, first.challenge.clone()))
}

fn answer(number: u64, trust: Trust) {
    let mut all = shared();
    all.questions.retain(|open| {
        if open.number == number {
            // The worker may have given up.
            let _ = open.answer.send(trust);
        }
        open.number != number
    });
}

/// Reads both lists on a thread of its own, once. The thread then goes on looking at the disks.
pub(crate) fn read(engine: &Engine) {
    if std::mem::replace(&mut shared().is_read, true) {
        return;
    }
    let servers = engine.servers();
    found::look(&servers, false);
    let read = spawn("places", move || {
        // The disks can take long to answer, and the servers do not wait for them.
        list_servers(&servers);
        files::unfinished::read(&servers);
        local::follow(local::drives, local::EVERY, |places| {
            set_local(places);
            true
        });
    });
    if let Err(error) = read {
        tracing::error!(%error, "cannot read the places");
    }
}

/// Moves a server up or down in the sidebar.
pub(crate) fn shift(engine: &Engine, connection: Connection, up: bool) {
    let servers = engine.servers();
    let moved = spawn("servers", move || {
        if let Err(error) = servers.shift(&connection, up) {
            tracing::warn!(error, "cannot save the order of the servers");
        }
        list_servers(&servers);
    });
    if let Err(error) = moved {
        tracing::error!(%error, "cannot move a server");
    }
}

/// Forgets the host key or certificate of a server that the user has approved.
pub(crate) fn distrust(engine: &Engine, connection: Connection) {
    let servers = engine.servers();
    let done = spawn("servers", move || {
        if let Err(error) = servers.distrust(&connection) {
            tracing::warn!(error, "cannot forget the key of a server");
        }
        list_servers(&servers);
    });
    if let Err(error) = done {
        tracing::error!(%error, "cannot forget the key of a server");
    }
}

/// The disks are other ones than before. Not on the interface thread.
fn set_local(places: Vec<LocalPlace>) {
    let mut all = shared();
    all.gone = local::gone(&all.local, &all.gone, &places);
    all.local = places.into();
    let gone = all.gone.clone();
    drop(all);
    tree::forget(&gone);
    pinned::look();
    wake();
}

/// In place of what is on this computer.
#[cfg(all(test, feature = "automation"))]
pub(crate) fn show_instead(places: Vec<LocalPlace>) {
    shared().is_read = true;
    set_local(places);
}

/// The drive of a folder of this computer is not there any more.
pub(crate) fn is_removed(folder: &Path) -> bool {
    let all = shared();
    all.gone.iter().any(|drive| folder.starts_with(drive))
}

/// Not on the interface thread.
fn list_servers(servers: &Servers) {
    match servers.list() {
        Ok(saved) => shared().saved = saved.into(),
        Err(error) => tracing::warn!(error, "cannot read the saved servers"),
    }
    wake();
}

pub(crate) fn local() -> Arc<[LocalPlace]> {
    Arc::clone(&shared().local)
}

/// Where the browser begins: the pictures of the user, or the home folder. `None` until the list is
/// there.
pub(crate) fn first_local() -> Option<PathBuf> {
    let local = local();
    let find = |wanted| {
        let wanted = local::LocalKind::Folder(wanted);
        local.iter().find(|place| place.kind == wanted)
    };
    let first = find(UserFolder::Pictures).or_else(|| find(UserFolder::Home));
    first.map(|place| place.path.clone())
}

pub(crate) fn saved() -> Arc<[Connection]> {
    Arc::clone(&shared().saved)
}

pub(crate) fn state(id: &str) -> PlaceState {
    shared().states.get(id).copied().unwrap_or_default()
}

/// Returns whether anything is different now.
fn set_state(id: String, state: PlaceState) -> bool {
    let old = shared().states.insert(id, state);
    old.unwrap_or_default() != state
}

/// The id in an address.
pub(crate) fn id_of(folder: &Path) -> Option<String> {
    let url = RemoteUrl::parse(remote_url(folder)?).ok()?;
    Some(url.connection.id())
}

/// The saved connection of an address, or what the address itself says.
pub(crate) fn connection_of(folder: &Path) -> Option<Connection> {
    let url = RemoteUrl::parse(remote_url(folder)?).ok()?;
    Some(find(&url.connection.id()).unwrap_or(url.connection))
}

pub(crate) fn find(id: &str) -> Option<Connection> {
    saved().iter().find(|known| known.id() == id).cloned()
}

/// The address of the folder that a place opens with.
pub(crate) fn first_folder(connection: &Connection) -> PathBuf {
    folder_url(connection, connection.folder.as_bytes())
}

/// An address that ends with a slash, so that nobody takes the folder for a file.
fn folder_url(connection: &Connection, path: &[u8]) -> PathBuf {
    let mut url = connection.id();
    let parts = path.split(|byte| *byte == b'/');
    for part in parts.filter(|part| !part.is_empty()) {
        let part = [b"/", part].concat();
        let part = connection.url(&part);
        url.push_str(part.get(connection.id().len()..).unwrap_or_default());
    }
    url.push('/');
    url.into()
}

/// The folder itself and all above it, each with the name that the user reads. A server begins with
/// the name of its place.
pub(crate) fn trail(folder: &Path) -> Vec<(String, PathBuf)> {
    let Some(url) = remote_url(folder).and_then(|url| RemoteUrl::parse(url).ok()) else {
        let above = folder.ancestors();
        return above
            .filter(|path| !path.as_os_str().is_empty())
            .map(|path| {
                let name = path.file_name().unwrap_or(path.as_os_str());
                (name.to_string_lossy().into_owned(), path.to_owned())
            })
            .collect();
    };
    let connection = find(&url.connection.id()).unwrap_or(url.connection);
    let mut trail = vec![(connection.to_string(), folder_url(&connection, b""))];
    let ends = url.path.iter().enumerate().skip(1);
    let ends = ends.filter(|(_, byte)| **byte == b'/').map(|(at, _)| at);
    let ends: Vec<usize> = ends.chain([url.path.len()]).collect();
    let mut start = 1;
    for end in ends {
        let name = url.path.get(start..end).unwrap_or_default();
        if !name.is_empty() {
            let path = url.path.get(..end).unwrap_or_default();
            let name = String::from_utf8_lossy(name).into_owned();
            trail.push((name, folder_url(&connection, path)));
        }
        start = end + 1;
    }
    trail.reverse();
    trail
}

/// The address of a folder that the engine has listed, for a place that is not on this computer.
pub(crate) fn url_of(engine: &Engine, location: &fm_core::Location) -> Option<PathBuf> {
    let mut url = engine.servers().url(location)?;
    if !url.ends_with('/') {
        url.push('/');
    }
    Some(url.into())
}

/// A folder of a server is asked for.
pub(crate) fn connecting(folder: &Path, now: Instant) {
    if let Some(id) = id_of(folder) {
        set_state(id, PlaceState::Connecting(now));
    }
}

/// Nobody waits for the answer any more.
pub(crate) fn gave_up(folder: &Path) {
    let Some(id) = id_of(folder) else { return };
    if matches!(state(&id), PlaceState::Connecting(_)) {
        set_state(id, PlaceState::Idle);
    }
}

pub(crate) fn connected(folder: &Path) -> bool {
    id_of(folder).is_some_and(|id| set_state(id, PlaceState::Connected))
}

/// In each frame that shows something of a server. True when the server has come back since the
/// last frame, and what is shown should be loaded again.
pub(crate) fn follow(engine: &Engine, folder: &Path, seen: &mut Option<(String, u64)>) -> bool {
    let Some(connection) = connection_of(folder) else {
        *seen = None;
        return false;
    };
    let servers = engine.servers();
    let id = connection.id();
    // Pictures and thumbnails notice it too, and nobody else hears of that.
    if state(&id) == PlaceState::Connected && servers.is_offline(&connection) {
        set_state(id.clone(), PlaceState::Offline);
    }
    again::shown(&connection, &servers);
    let now = (id, again::answers(&connection.id()));
    let old = seen.replace(now.clone());
    old.is_some_and(|old| old.0 == now.0 && old.1 != now.1)
}

/// Notes how the server is doing after an error, and asks for a login when it wants one.
pub(crate) fn failed(places: &WindowPlaces, folder: &Path, error: &VfsError) {
    let Some(connection) = connection_of(folder) else {
        return;
    };
    let state = state_after(&error.kind);
    set_state(connection.id(), state);
    if state == PlaceState::NeedsLogin {
        places.sign_in(connection, folder);
    }
}

fn state_after(kind: &VfsErrorKind) -> PlaceState {
    match kind {
        VfsErrorKind::AuthNeeded | VfsErrorKind::AuthFailed => PlaceState::NeedsLogin,
        VfsErrorKind::TrustNeeded(_) | VfsErrorKind::TrustChanged(_) => PlaceState::Untrusted,
        VfsErrorKind::Offline | VfsErrorKind::TimedOut | VfsErrorKind::ConnectionLost => {
            PlaceState::Offline
        }
        VfsErrorKind::Unsupported => PlaceState::Idle,
        // The server has answered.
        _ => PlaceState::Connected,
    }
}

/// What the status bar says about the place of a folder.
pub(crate) fn status(folder: &Path) -> Option<String> {
    let connection = connection_of(folder)?;
    let name = connection.to_string();
    Some(match state(&connection.id()) {
        PlaceState::Idle => return None,
        PlaceState::Connecting(_) => t!("places-status-connecting", name = name),
        PlaceState::Connected if connection.protocol.is_open() => {
            t!("places-status-plain", name = name)
        }
        PlaceState::Connected => t!("places-status-connected", name = name),
        PlaceState::Offline => match again::seconds(&connection.id()) {
            Some(0) => t!("places-status-asking", name = name),
            Some(seconds) => t!("places-status-again", name = name, seconds = seconds),
            None => t!("places-status-offline", name = name),
        },
        PlaceState::NeedsLogin => t!("places-status-login", name = name),
        PlaceState::Untrusted => t!("places-status-trust", name = name),
    })
}

/// How long ago a server has told what is in a folder, for a folder that is not up to date.
pub(crate) fn checked(engine: &Engine, folder: &fm_core::Location) -> Option<String> {
    let checked = engine.servers().checked(folder)?;
    let minutes = checked.elapsed().unwrap_or_default().as_secs() / 60;
    Some(match minutes {
        0 => t!("places-checked-now"),
        1..60 => t!("places-checked-minutes", count = minutes),
        60..1440 => t!("places-checked-hours", count = minutes / 60),
        _ => t!("places-checked-days", count = minutes / 1440),
    })
}

pub(crate) fn sidebar() -> Sidebar {
    let usual = Sidebar {
        shown: true,
        width: USUAL_WIDTH,
    };
    let dragged = shared().sidebar;
    let sidebar = dragged.or_else(|| keep::read(|state| state.sidebar));
    let sidebar = sidebar.unwrap_or(usual);
    Sidebar {
        width: sidebar.width.clamp(*WIDTHS.start(), *WIDTHS.end()),
        ..sidebar
    }
}

/// `keep` writes it for the next run.
pub(crate) fn set_sidebar(sidebar: Sidebar, keep: bool) {
    if keep {
        keep::change(|state| state.sidebar = Some(sidebar));
    }
    shared().sidebar = (!keep).then_some(sidebar);
}

/// Ends the session with a server.
pub(crate) fn disconnect(engine: &Engine, connection: &Connection) {
    engine.servers().close(connection);
    set_state(connection.id(), PlaceState::Idle);
}

/// The part of a window: its dialog. A screen draws it without changing the window, so the dialog
/// is in a cell.
#[derive(Default)]
pub struct WindowPlaces {
    dialog: RefCell<Option<Dialog>>,
    /// Woken when a worker is done.
    ctx: RefCell<Option<Context>>,
    /// Files on their way from the dialog of the system or from another program.
    pub(crate) picks: Picks,
    /// From the dialog for a subtitle file.
    #[cfg(feature = "video")]
    pub(crate) subtitle: pick::PickedFile,
    /// Dropped on the window since the last pass, one event for each.
    dropped: RefCell<Vec<PathBuf>>,
    /// The files in the viewer were opened from the browser, so Esc leads back there.
    pub(crate) opened_here: Cell<bool>,
    /// The window is empty because files of a double click may still come.
    pub(crate) waits: Cell<bool>,
    /// A button that a script has pressed.
    pressed: RefCell<Option<String>>,
    /// The middle of each row in the sidebar, in physical pixels, for scripts.
    #[cfg(feature = "automation")]
    rows: RefCell<HashMap<String, [f32; 2]>>,
    /// What the sidebar of this window follows.
    pub(crate) side: RefCell<crate::sidebar::Side>,
}

impl WindowPlaces {
    /// `address` fills the form.
    pub(crate) fn add(&self, address: Option<&str>, name: Option<&str>, servers: &Servers) {
        found::look(servers, true);
        let mut form = Form::new(None);
        if let Some(address) = address {
            address.clone_into(&mut form.host);
            form.error = form.take_address().err();
        }
        name.unwrap_or_default().clone_into(&mut form.name);
        self.open(Dialog::Form(Box::new(form)));
    }

    pub(crate) fn edit(&self, connection: Connection) {
        self.open(Dialog::Form(Box::new(Form::new(Some(connection)))));
    }

    pub(crate) fn remove(&self, connection: Connection, servers: Servers) {
        self.open(Dialog::Remove(Box::new(Removal::new(connection, servers))));
    }

    /// Asks for the password of a server, unless another dialog is open. `folder` opens after it.
    pub(crate) fn sign_in(&self, connection: Connection, folder: &Path) {
        if self.dialog.borrow().is_none() {
            self.open(Dialog::Login(Box::new(Login::new(connection, folder))));
        }
    }

    fn open(&self, dialog: Dialog) {
        self.dialog.replace(Some(dialog));
    }

    /// Whether a dialog of these places waits for an answer. It gets every key.
    pub(crate) fn asks(&self) -> bool {
        self.dialog.borrow().is_some() || !shared().questions.is_empty()
    }

    pub(crate) fn drop_file(&self, path: PathBuf) {
        self.dropped.borrow_mut().push(path);
    }

    pub(crate) fn take_dropped(&self) -> Vec<PathBuf> {
        self.dropped.take()
    }

    /// Subtitles that were dropped on a film. When something else came with them, all of it opens
    /// as usual.
    #[cfg(feature = "video")]
    pub(crate) fn take_subtitles(&self) -> Vec<PathBuf> {
        let mut dropped = self.dropped.borrow_mut();
        if dropped.iter().all(|file| pick::is_subtitle(file)) {
            std::mem::take(&mut *dropped)
        } else {
            Vec::new()
        }
    }

    fn register(&self, ctx: &Context) {
        let mut own = self.ctx.borrow_mut();
        if own.as_ref() != Some(ctx) {
            shared().contexts.push(ctx.clone());
            *own = Some(ctx.clone());
        }
    }

    /// Rows that have scrolled away are not under the pointer any more.
    #[cfg(feature = "automation")]
    pub(crate) fn forget_rows(&self) {
        self.rows.borrow_mut().clear();
    }

    #[cfg(feature = "automation")]
    pub(crate) fn note_row(&self, name: &str, at: [f32; 2]) {
        self.rows.borrow_mut().insert(name.to_owned(), at);
    }

    #[cfg(feature = "automation")]
    pub(crate) fn row(&self, name: &str) -> Option<[f32; 2]> {
        self.rows.borrow().get(name).copied()
    }

    /// Types into the open dialog. False when it has no such field.
    #[cfg(feature = "automation")]
    pub(crate) fn fill(&self, field: &str, text: &str) -> bool {
        match &mut *self.dialog.borrow_mut() {
            Some(Dialog::Form(form)) => form.fill(field, text),
            Some(Dialog::Login(login)) => login.fill(field, text),
            _ => false,
        }
    }

    #[cfg(feature = "automation")]
    pub(crate) fn press(&self, button: &str) {
        self.pressed.replace(Some(button.to_owned()));
    }

    /// `trust`, `form`, `login`, `remove` or `none`.
    #[cfg(feature = "automation")]
    pub(crate) fn shown(&self) -> &'static str {
        if question().is_some() {
            return "trust";
        }
        match &*self.dialog.borrow() {
            Some(Dialog::Form(_)) => "form",
            Some(Dialog::Login(_)) => "login",
            Some(Dialog::Remove(_)) => "remove",
            None => "none",
        }
    }

    /// `works` or `failed` after a test of the connection.
    #[cfg(feature = "automation")]
    pub(crate) fn tested(&self) -> Option<&'static str> {
        match &*self.dialog.borrow() {
            Some(Dialog::Form(form)) => form.tested(),
            _ => None,
        }
    }
}

impl Drop for WindowPlaces {
    fn drop(&mut self) {
        if let Some(ctx) = self.ctx.take() {
            let mut all = shared();
            all.contexts.retain(|known| *known != ctx);
            if all.contexts.is_empty() {
                again::stop(&mut all);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use fm_config::Protocol;

    use super::*;

    #[test]
    fn a_path_on_a_server_is_taken_apart() {
        let trail = trail(Path::new("sftp://me@host:2222/a%20b/c/"));
        let names: Vec<_> = trail.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["c", "a b", "host"]);
        assert_eq!(trail[1].1, Path::new("sftp://me@host:2222/a%20b/"));
        assert_eq!(trail[2].1, Path::new("sftp://me@host:2222/"));
        assert_eq!(super::trail(Path::new("sftp://host")).len(), 1);
    }

    #[test]
    fn a_place_opens_its_folder() {
        let mut connection = Connection::new(Protocol::Copyparty, "nas");
        assert_eq!(first_folder(&connection), Path::new("copyparty://nas/"));
        connection.folder = "/Photos 1/2025/".into();
        let url = "copyparty://nas/Photos%201/2025/";
        assert_eq!(first_folder(&connection), Path::new(url));
        assert_eq!(id_of(Path::new(url)).as_deref(), Some("copyparty://nas"));
        assert_eq!(id_of(Path::new("photos")), None);
    }

    #[test]
    fn a_question_waits_for_its_answer() {
        let challenge = Challenge {
            host: "nas".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:abc".into(),
            previous: None,
            certificate: None,
        };
        let asked = challenge.clone();
        let worker = std::thread::spawn(move || ask(&asked));
        let start = Instant::now();
        let (number, shown) = loop {
            if let Some(question) = question() {
                break question;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "no question");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(shown, challenge);
        answer(number, Trust::Once);
        assert_eq!(worker.join().unwrap(), Trust::Once);
        assert!(question().is_none());
    }
}
