//! Tells the start-up test which subsystems have started.

/// A part of the program that must not start before the first picture is on screen, 01 section 2.3.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum Subsystem {
    Listing,
    Watcher,
    Database,
    LogFile,
    SystemFonts,
    IconFont,
    MediaLibrary,
    Network,
    Worker,
    LaterPipelines,
}

/// Records the order of subsystem starts against `Mark::FirstPresent`.
///
/// Each subsystem calls [`StartupGuard::started`] on the thread that starts it, right before the
/// work. The call never blocks and may come any number of times. M1.14 writes the recording and the
/// test that reads it.
#[derive(Debug, Default)]
pub struct StartupGuard {}

impl StartupGuard {
    /// The guard of this process.
    pub fn global() -> &'static StartupGuard {
        static GLOBAL: StartupGuard = StartupGuard {};
        &GLOBAL
    }

    pub fn started(&self, _: Subsystem) {}
}
