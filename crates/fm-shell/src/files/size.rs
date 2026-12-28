//! How much is in a folder, said in a notice as soon as everything is counted.

use fm_core::Location;
use fm_engine::{Engine, Measure};
use fm_ui::t;
use fm_ui::text::file_size;
use fm_ui::widgets::Notice;

use super::done;
use crate::places;
use crate::redraw::Dirty;
use crate::state::WindowState;

/// The result takes the place of the notice that it is being counted.
const TOPIC: &str = "folder size";

#[derive(Default)]
pub(super) struct State {
    now: Option<(String, Measure)>,
}

/// Another folder takes the place of the one that is being counted.
pub(crate) fn count(window: &mut WindowState, engine: &Engine, folder: &Location) {
    let name = done::name_of(folder);
    match engine.servers().measure(folder, places::wake) {
        Ok(measure) => {
            let text = t!("size-counting", name = name.as_str());
            window.viewer.say(Notice::new(text).topic(TOPIC));
            window.files.parts.size.now = Some((name, measure));
        }
        Err(error) => tracing::warn!(%error, "cannot count a folder"),
    }
    window.dirty |= Dirty::CHROME | Dirty::BROWSER;
}

/// Once per frame.
pub(crate) fn tell(window: &mut WindowState) {
    let now = &mut window.files.parts.size.now;
    let Some(result) = now.as_ref().and_then(|(_, measure)| measure.result()) else {
        return;
    };
    let Some((name, _)) = now.take() else {
        return;
    };
    let text = match result {
        Ok(found) => {
            let text = t!(
                "size-of-folder",
                name = name,
                files = found.files as usize,
                folders = found.folders as usize,
                size = file_size(found.bytes)
            );
            if found.closed > 0 {
                format!(
                    "{text} {}",
                    t!("size-closed", count = found.closed as usize)
                )
            } else {
                text
            }
        }
        Err(error) => format!(
            "{} {}",
            t!("size-failed", name = name),
            places::explain(&error)
        ),
    };
    window.viewer.say(Notice::new(text).topic(TOPIC));
    window.dirty |= Dirty::CHROME | Dirty::BROWSER;
}
