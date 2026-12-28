//! Folders beside this one, and random items. Batch 27.

use std::path::{Path, PathBuf};

use fm_core::{Cancel, GridSource as _, VfsError};
use fm_engine::Engine;
use fm_ui::TextId;

use crate::commands::go::{as_folder, beside, end_of};
use crate::commands::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Request, not_yet};
use crate::places;
use crate::startup::spawn;
use crate::system::Reply;

pub(super) const COMMANDS: &[CommandDef] = &[
    CommandDef {
        run: |cx| step(cx, 1),
        state: |_| CommandState::Enabled,
        ..not_yet("nav.next_folder", Contexts::VIEWER)
    },
    CommandDef {
        run: |cx| step(cx, -1),
        state: |_| CommandState::Enabled,
        ..not_yet("nav.previous_folder", Contexts::VIEWER)
    },
    not_yet("nav.random", Contexts::VIEWER),
    not_yet("nav.random_back", Contexts::VIEWER),
];

/// Shows the first file of the next folder beside this one that has something to show.
fn step(cx: &mut CommandCx<'_>, by: isize) -> Outcome {
    let set = cx.window.set.and_then(|set| cx.engine.snapshot(set));
    let location = set.zip(cx.window.focus).and_then(|(set, item)| {
        // The item may belong to a set that is gone.
        set.row(item)?;
        set.store.location(item.slot)
    });
    let Some(at) = location else {
        return Outcome::Ignored;
    };
    let file = match at.path.as_local() {
        Some(path) => Some(path.to_owned()),
        None => places::url_of(cx.engine, &at),
    };
    let mut trail = file.map(|file| places::trail(&file)).into_iter().flatten();
    let (Some((name, _)), Some((_, above))) = (trail.nth(1), trail.next()) else {
        return Outcome::Refused(end_of(by));
    };
    let engine = cx.engine.clone();
    let reply = Reply::to(cx.window);
    let started = spawn("next folder", move || {
        match look(&engine, &above, &name, by, &Cancel::new()) {
            Ok(file) => reply.send(|window| window.requests.push(Request::OpenHere(vec![file]))),
            Err(text) => reply.tell(text.text()),
        }
    });
    if let Err(error) = started {
        tracing::warn!(%error, "cannot look for the next folder");
        return Outcome::Ignored;
    }
    Outcome::Done
}

fn look(
    engine: &Engine,
    above: &Path,
    name: &str,
    by: isize,
    cancel: &Cancel,
) -> Result<PathBuf, TextId> {
    let unread = |error: VfsError| {
        tracing::warn!(%error, "cannot list the folder above");
        end_of(by)
    };
    let folders = engine.folders_in(above, cancel).map_err(unread)?;
    let mut by = by;
    let mut before = None;
    while let Some(folder) = beside(&folders, name, by).filter(|folder| before != Some(*folder)) {
        // One that cannot be read has nothing to show either.
        if let Ok(Some(file)) = engine.first_file_in(&as_folder(folder), cancel) {
            return Ok(file);
        }
        before = Some(folder);
        by += by.signum();
    }
    Err(end_of(by))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use fm_core::Size;
    use fm_engine::EngineConfig;

    use super::*;

    #[test]
    fn folders_without_media_are_passed() {
        let above = tempfile::tempdir().unwrap();
        for name in [
            "Vol 1/b.jpg",
            "Vol 2/notes.txt",
            "Vol 10/2.png",
            "Vol 10/10.png",
        ] {
            let file = above.path().join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"").unwrap();
        }
        let config = EngineConfig {
            canvas: Size::new(9, 9),
            cache_bytes: Some(1 << 20),
        };
        let engine = Engine::start(config, Arc::new(|| ()));
        let go = |name, by| look(&engine, above.path(), name, by, &Cancel::new());
        assert_eq!(
            go("Vol 1", 1),
            Ok(above.path().join("Vol 10").join("2.png"))
        );
        assert_eq!(
            go("Vol 10", -1),
            Ok(above.path().join("Vol 1").join("b.jpg"))
        );
        assert_eq!(go("Vol 10", 1), Err(end_of(1)));
        assert_eq!(go("Vol 1", -1), Err(end_of(-1)));
    }
}
