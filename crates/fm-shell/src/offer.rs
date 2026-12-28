//! Notices with a button: what the button does is a command.

use std::time::Instant;

use fm_ui::widgets::{Notice, NoticeEvent, Notices};

use crate::commands::Command;

/// Older offers are gone from the screen.
const KEPT: usize = 16;

/// Of one window. `window.offers.say(...)` from a command or an event, then set `Dirty::CHROME`.
#[derive(Debug, Default)]
pub struct Offers {
    told: Vec<(Notice, Command)>,
    open: Vec<(u64, Command)>,
}

impl Offers {
    /// Says something, and runs `command` when the user presses the button of the notice.
    pub fn say(&mut self, notice: Notice, command: Command) {
        self.told.push((notice, command));
    }

    /// Once per frame. Returns whether there was something to say.
    pub(crate) fn tell(&mut self, notices: &mut Notices, now: Instant) -> bool {
        let told = std::mem::take(&mut self.told);
        let is_new = !told.is_empty();
        for (notice, command) in told {
            let number = notices.push(notice, now);
            self.offer(number, command);
        }
        is_new
    }

    /// What the button of a notice does that is on screen already.
    pub(crate) fn offer(&mut self, number: u64, command: Command) {
        self.open.retain(|(open, _)| *open != number);
        self.open.push((number, command));
        let old = self.open.len().saturating_sub(KEPT);
        self.open.drain(..old);
    }

    pub(crate) fn pressed(&mut self, event: NoticeEvent) -> Option<Command> {
        let at = self.open.iter().position(|(open, _)| *open == event.0)?;
        Some(self.open.remove(at).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_of_a_notice_runs_its_command() {
        let (mut offers, mut notices) = (Offers::default(), Notices::default());
        let command = Command::new("app.quit");
        offers.say(Notice::new("one").action("Undo"), command.clone());
        assert!(offers.tell(&mut notices, Instant::now()));
        assert!(!offers.tell(&mut notices, Instant::now()));
        assert_eq!(offers.pressed(NoticeEvent(1)), Some(command));
        assert_eq!(offers.pressed(NoticeEvent(1)), None);
    }
}
