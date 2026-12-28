//! Without a window: what the palette finds, and what it does with a row.

use super::*;
use crate::commands::tests::Bench;
use crate::state::Origin;

fn open(mode: Mode, contexts: Contexts, text: &str) -> (Bench, WindowPalette) {
    let mut bench = Bench::new(mode);
    let mut palette = WindowPalette::default();
    palette.open(text);
    palette.prepare(&bench.window, &bench.engine, contexts, Keymap::standard());
    palette.hits = palette.find(text, &Context::default()).unwrap_or_default();
    bench.window.dirty = Dirty::empty();
    (bench, palette)
}

fn rows(palette: &WindowPalette) -> Vec<PaletteRow> {
    let hits = palette.hits.iter();
    hits.map(|hit| palette.facts.row(hit)).collect()
}

const BROWSER: Contexts = Contexts::BROWSER.union(Contexts::EVERYWHERE);

#[test]
fn a_command_shows_its_key_and_a_foreign_one_its_place() {
    let (_, palette) = open(Mode::Browser, BROWSER, "parent folder");
    let first = &rows(&palette)[0];
    assert_eq!(first.title, "Parent folder");
    assert_eq!(first.end, RowEnd::Key("Backspace".into()));
    assert!(!first.is_off);

    let (_, mut palette) = open(Mode::Browser, BROWSER, "fit to window");
    let first = rows(&palette).remove(0);
    assert_eq!(first.end, RowEnd::Reason("Only in the viewer".into()));
    assert!(first.is_off);
    // Enter leaves it alone.
    palette.act(PaletteAct::Run {
        row: 0,
        stays: false,
    });
    assert!(palette.is_open && palette.chosen.is_empty());
}

#[test]
fn what_is_not_built_stands_at_the_end_and_does_not_run() {
    let from = Origin::System;
    let viewer = Contexts::IMAGE | Contexts::VIEWER | Contexts::EVERYWHERE;
    let (_, palette) = open(Mode::Viewer { from }, viewer, "e");
    let rows = rows(&palette);
    let planned = |row: &PaletteRow| row.end == RowEnd::Reason("Planned".into());
    let first = rows.iter().position(planned);
    if let Some(first) = first {
        assert!(rows[first..].iter().all(planned));
    }
    let (_, palette) = open(Mode::Browser, BROWSER, "");
    assert!(!super::tests::rows(&palette).iter().any(planned));
}

#[test]
fn choices_and_settings_are_found() {
    let (_, mut palette) = open(Mode::Browser, BROWSER, "sort by size");
    assert_eq!(rows(&palette)[0].title, "Sort by size");
    palette.act(PaletteAct::Run {
        row: 0,
        stays: false,
    });
    let chosen = palette.chosen.pop();
    let Some(Chosen::Run(command)) = chosen else {
        panic!("nothing runs");
    };
    assert_eq!(command.to_string(), "browse.sort size");
    assert!(!palette.is_open);

    let (_, mut palette) = open(Mode::Browser, BROWSER, "wrap");
    let at = palette.hits.iter().position(
        |hit| matches!(hit.aim, Aim::Setting(setting) if setting.key == "viewer.wrap_at_end"),
    );
    palette.act(PaletteAct::Run {
        row: at.unwrap(),
        stays: false,
    });
    assert!(palette.is_open, "a switch leaves it open");
    assert_eq!(palette.requests.len(), 1);

    let (_, mut palette) = open(Mode::Browser, BROWSER, "theme");
    let at = palette.hits.iter().position(
        |hit| matches!(hit.aim, Aim::Setting(setting) if setting.key == "appearance.theme"),
    );
    palette.act(PaletteAct::Into(at.unwrap()));
    assert!(matches!(palette.level, Some(Level::Setting(_))));
    palette.act(PaletteAct::Out);
    assert!(palette.level.is_none() && palette.is_open);
}

/// `docs/research/10-settings.md` asks for 2 ms. The test build is many times slower.
#[test]
fn an_answer_is_quick() {
    let (_, palette) = open(Mode::Browser, BROWSER, "s");
    let begun = Instant::now();
    for text in [
        "s", "su", "sub", "subt", "zoom", "next f", "xyz", "folder", "a", "e",
    ] {
        palette.find(text, &Context::default());
    }
    let each = begun.elapsed() / 10;
    assert!(each.as_millis() < 100, "{each:?}");
}
