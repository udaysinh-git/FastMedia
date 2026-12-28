//! Asks servers that did not answer once more, as long as a window shows something of them.
//!
//! One thread does it for all windows. It starts with the first server that is gone and ends when
//! none is left or the last window is closed.

use std::sync::{Condvar, LazyLock};
use std::time::{Duration, Instant};

use fm_config::Connection;
use fm_core::{Cancel, VfsError, tune};
use fm_engine::Servers;

use super::{PlaceState, set_state, shared, state_after, wake};
use crate::startup::spawn;

/// Seconds before each question. The last one stays.
const WAITS: [u64; 3] = [5, 10, 15];
/// A server that was there for this long begins with the first wait again.
const STEADY: Duration = Duration::from_secs(60);
/// A window that draws nothing for this long shows nothing.
const SHOWN: Duration = Duration::from_secs(5);

/// A server that is asked again.
pub(super) struct Retry {
    connection: Connection,
    at: Instant,
    step: usize,
    /// When a window has last shown something of it.
    shown: Instant,
    /// When it has answered last.
    back: Option<Instant>,
    /// Counts the answers, so that each window loads its folder once.
    pub(super) answers: u64,
    pub(super) is_waiting: bool,
}

static BELL: LazyLock<Condvar> = LazyLock::new(Condvar::new);

/// From a window that shows something of a server, in each frame.
pub(super) fn shown(connection: &Connection, servers: &Servers) {
    if !tune::RECONNECT.is_on() {
        return;
    }
    let id = connection.id();
    let mut all = shared();
    let is_offline = all.states.get(&id) == Some(&PlaceState::Offline);
    let now = Instant::now();
    let Some(retry) = all.retries.get_mut(&id) else {
        if is_offline {
            let retry = Retry {
                connection: connection.clone(),
                at: now + Duration::from_secs(WAITS[0]),
                step: 0,
                shown: now,
                back: None,
                answers: 0,
                is_waiting: true,
            };
            all.retries.insert(id, retry);
            start(&mut all, servers);
        }
        return;
    };
    retry.shown = now;
    if is_offline && !retry.is_waiting {
        retry.is_waiting = true;
        if retry.back.is_none_or(|back| back.elapsed() > STEADY) {
            retry.step = 0;
        }
        retry.at = now + Duration::from_secs(WAITS[retry.step]);
        start(&mut all, servers);
    }
}

/// Seconds until the server is asked again.
pub(super) fn seconds(id: &str) -> Option<u64> {
    let all = shared();
    let retry = all.retries.get(id).filter(|retry| retry.is_waiting)?;
    let left = retry.at.saturating_duration_since(Instant::now());
    Some(left.as_secs_f32().ceil() as u64)
}

/// Another number than before means that the server has answered a question from here.
pub(super) fn answers(id: &str) -> u64 {
    shared().retries.get(id).map_or(0, |retry| retry.answers)
}

/// The last window is closed.
pub(super) fn stop(all: &mut super::Shared) {
    all.retries.clear();
    all.asking.cancel();
    BELL.notify_all();
}

fn start(all: &mut super::Shared, servers: &Servers) {
    if !std::mem::replace(&mut all.is_asking, true) {
        all.asking = Cancel::new();
        let servers = servers.clone();
        if let Err(error) = spawn("reconnect", move || run(&servers)) {
            tracing::error!(%error, "servers are not asked again");
            all.is_asking = false;
        }
    }
}

fn run(servers: &Servers) {
    loop {
        let mut all = shared();
        if all.contexts.is_empty() || !all.retries.values().any(|retry| retry.is_waiting) {
            all.is_asking = false;
            return;
        }
        let cancel = all.asking.clone();
        let now = Instant::now();
        let due = all
            .retries
            .iter()
            .find(|(_, retry)| retry.is_waiting && retry.at <= now && retry.shown + SHOWN > now);
        let due = due.map(|(id, retry)| (id.clone(), retry.connection.clone()));
        let Some((id, connection)) = due else {
            // The next second is on screen.
            let second = Duration::from_secs(1);
            drop(BELL.wait_timeout(all, second));
            wake();
            continue;
        };
        drop(all);
        let answer = servers.probe(&connection, &cancel);
        if cancel.is_cancelled() {
            shared().is_asking = false;
            return;
        }
        take(id, answer);
        wake();
    }
}

fn take(id: String, answer: Result<(), VfsError>) {
    let state = match &answer {
        Ok(()) => PlaceState::Connected,
        Err(error) => state_after(&error.kind),
    };
    let mut all = shared();
    if let Some(retry) = all.retries.get_mut(&id) {
        if state == PlaceState::Offline {
            retry.step = (retry.step + 1).min(WAITS.len() - 1);
            retry.at = Instant::now() + Duration::from_secs(WAITS[retry.step]);
        } else {
            retry.is_waiting = false;
            retry.back = Some(Instant::now());
            // Also after a refused login, since the folder then asks for the password.
            retry.answers += 1;
        }
    }
    drop(all);
    set_state(id, state);
}
