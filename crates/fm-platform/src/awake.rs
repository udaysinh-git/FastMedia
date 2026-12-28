//! Keeps the computer and its screen on while something plays.

/// What must stay on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub enum Awake {
    /// The system sleeps when it wants to.
    #[default]
    No,
    /// For music: the screen may go dark.
    Computer,
    /// For films and slideshows.
    Screen,
}

/// The request of this program. It ends when this value is dropped, and with the process.
#[derive(Default)]
pub struct KeepAwake {
    now: Awake,
    system: system::System,
}

impl KeepAwake {
    /// Cheap when nothing has changed. Call it on the thread of the event loop only.
    pub fn set(&mut self, wanted: Awake) {
        if std::mem::replace(&mut self.now, wanted) != wanted {
            self.system.set(wanted);
        }
    }

    pub fn now(&self) -> Awake {
        self.now
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.set(Awake::No);
    }
}

#[cfg(windows)]
mod system {
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    use super::Awake;

    #[derive(Default)]
    pub struct System;

    impl System {
        /// The state belongs to the calling thread and ends with it.
        pub fn set(&mut self, wanted: Awake) {
            let state = match wanted {
                Awake::No => ES_CONTINUOUS,
                Awake::Computer => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
                Awake::Screen => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
            };
            // SAFETY: takes a number and has no other conditions.
            if unsafe { SetThreadExecutionState(state) } == 0 {
                tracing::warn!("the system does not keep the screen on");
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use objc2::rc::Retained;
    use objc2::runtime::{NSObjectProtocol, ProtocolObject};
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, ns_string};

    use super::Awake;

    #[derive(Default)]
    pub struct System {
        activity: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    }

    impl System {
        pub fn set(&mut self, wanted: Awake) {
            let process = NSProcessInfo::processInfo();
            if let Some(activity) = self.activity.take() {
                // SAFETY: it came from the call below and is ended once.
                unsafe { process.endActivity(&activity) };
            }
            let options = match wanted {
                Awake::No => return,
                Awake::Computer => NSActivityOptions::IdleSystemSleepDisabled,
                Awake::Screen => {
                    NSActivityOptions::IdleSystemSleepDisabled
                        | NSActivityOptions::IdleDisplaySleepDisabled
                }
            };
            let reason = ns_string!("Playing");
            self.activity = Some(process.beginActivityWithOptions_reason(options, reason));
        }
    }
}

/// The desktop is asked over D-Bus, on a thread of its own, since it can take its time. The request
/// ends with the connection at the latest.
#[cfg(target_os = "linux")]
mod system {
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::thread;
    use std::time::Duration;

    use zbus::{Connection, OwnedFd, connection};

    use super::Awake;

    const SAVER: &str = "org.freedesktop.ScreenSaver";
    const SAVER_PATH: &str = "/org/freedesktop/ScreenSaver";
    const PATIENCE: Duration = Duration::from_secs(5);

    #[derive(Default)]
    pub struct System {
        thread: Option<Sender<Awake>>,
    }

    impl System {
        pub fn set(&mut self, wanted: Awake) {
            let sender = self.thread.get_or_insert_with(|| {
                let (sender, inbox) = channel();
                let run = move || serve(&inbox);
                if let Err(error) = thread::Builder::new().name("awake".into()).spawn(run) {
                    tracing::warn!(%error, "nothing keeps the screen on");
                }
                sender
            });
            // Fails after the thread has failed, which has said so.
            let _ = sender.send(wanted);
        }
    }

    #[derive(Default)]
    struct Held {
        session: Option<Connection>,
        cookie: Option<u32>,
        /// The system sleeps again when it is closed.
        idle: Option<OwnedFd>,
    }

    fn serve(inbox: &Receiver<Awake>) {
        let mut held = Held::default();
        while let Ok(mut wanted) = inbox.recv() {
            while let Ok(newer) = inbox.try_recv() {
                wanted = newer;
            }
            if let Err(error) = zbus::block_on(held.set(wanted)) {
                tracing::warn!(%error, "the desktop does not keep the screen on");
            }
        }
    }

    impl Held {
        async fn set(&mut self, wanted: Awake) -> zbus::Result<()> {
            self.idle = None;
            if let (Some(session), Some(cookie)) = (&self.session, self.cookie.take()) {
                let to = (Some(SAVER), SAVER_PATH, Some(SAVER));
                session
                    .call_method(to.0, to.1, to.2, "UnInhibit", &cookie)
                    .await?;
            }
            match wanted {
                Awake::No => Ok(()),
                Awake::Computer => {
                    self.idle = Some(idle().await?);
                    Ok(())
                }
                Awake::Screen => {
                    if self.session.as_ref().is_none_or(Connection::is_closed) {
                        let session = connection::Builder::session().method_timeout(PATIENCE);
                        self.session = Some(session.build().await?);
                    }
                    let Some(session) = &self.session else {
                        return Ok(());
                    };
                    let to = (Some(SAVER), SAVER_PATH, Some(SAVER));
                    let reply = session
                        .call_method(to.0, to.1, to.2, "Inhibit", &("FastMedia", "Playing"))
                        .await?;
                    self.cookie = Some(reply.body().deserialize()?);
                    Ok(())
                }
            }
        }
    }

    /// The session manager lets nothing sleep while the file is open.
    async fn idle() -> zbus::Result<OwnedFd> {
        let system = connection::Builder::system().method_timeout(PATIENCE);
        let reply = system
            .build()
            .await?
            .call_method(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "Inhibit",
                &("idle", "FastMedia", "Playing", "block"),
            )
            .await?;
        reply.body().deserialize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_asks_for_the_screen_until_it_ends() {
        let mut keep = KeepAwake::default();
        keep.set(Awake::Screen);
        assert_eq!(keep.now(), Awake::Screen);
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{
                ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState,
            };
            // SAFETY: takes a number and returns the state before.
            let before = unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            assert_ne!(before & ES_DISPLAY_REQUIRED, 0);
            keep.set(Awake::Computer);
            keep.set(Awake::No);
            // SAFETY: as above.
            assert_eq!(
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) },
                ES_CONTINUOUS
            );
        }
        drop(keep);
    }
}
