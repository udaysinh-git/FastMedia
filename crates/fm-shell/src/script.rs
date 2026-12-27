//! Replays named commands from `--script <file>` for tests, 03 section 11. M1.10 fills this file.

use std::path::PathBuf;
use std::time::Instant;

use crate::commands::{Command, Outcome};
use crate::state::WindowState;

/// A script that runs in the first window. The loop asks it for the next step after each frame.
#[derive(Debug)]
pub struct Script {}

#[derive(Clone, Debug, PartialEq)]
pub enum ScriptStep {
    /// Run it, then report through [`Script::ran`].
    Run(Command),
    /// Ask again after the next frame or at this time.
    Wait(Option<Instant>),
    /// End the program with this result.
    End(Result<(), String>),
}

impl Script {
    /// Reads the whole file. The error names the line.
    pub fn load(_file: PathBuf) -> Result<Self, String> {
        Err("M1.10 writes the scripts".into())
    }

    pub fn next(&mut self, _window: &WindowState, _now: Instant) -> ScriptStep {
        ScriptStep::End(Ok(()))
    }

    pub fn ran(&mut self, _outcome: Outcome) {}
}
