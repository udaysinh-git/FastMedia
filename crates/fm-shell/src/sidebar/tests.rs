//! Draws the browser without a window, with real folders. The pictures go to `target/gallery/`.

use std::path::Path;

use egui_kittest::Harness;
use fm_core::{Location, PlaceId, Size, VPath, ViewId};
use fm_engine::{Command as EngineCommand, Engine, EngineConfig, Event};
use fm_ui::Theme;
use fm_ui::theme::{ThemeKind, install_bundled_fonts};

use super::*;
use crate::browser::{self, Way};
use crate::screen::StripEnds;
use crate::state::{Mode, WindowState};

const SIZE: [f32; 2] = [900.0, 640.0];
const PATIENCE: Duration = Duration::from_secs(20);

pub(crate) struct Shown {
    has_fonts: bool,
    pub engine: Engine,
    pub window: WindowState,
    pub theme: Theme,
    commands: Vec<Command>,
}

fn draw_all(ui: &mut Ui, shown: &mut Shown) {
    if !shown.has_fonts {
        return;
    }
    let mut events = Vec::new();
    shown.engine.drain(&mut events);
    for event in events {
        if let Event::SetOpened { set, .. } = event {
            shown.window.browser.opened(set);
            shown.window.set = Some(set);
        }
    }
    browser::sync(&mut shown.window, &shown.engine, SIZE, 1.0);
    let mut state = std::mem::take(&mut shown.window.browser);
    let mut focus = shown.window.focus;
    let mut out = ScreenOut::default();
    let cx = ScreenCx {
        textures: None,
        engine: &shown.engine,
        window: &shown.window,
        theme: &shown.theme,
        scale: 1.0,
        ends: StripEnds::default(),
        now: Instant::now(),
    };
    browser::draw(ui, &cx, &mut state, &mut focus, &mut out);
    shown.window.browser = state;
    shown.window.focus = focus;
    shown.commands.append(&mut out.commands);
}

pub(crate) fn harness() -> Harness<'static, Shown> {
    let config = EngineConfig {
        canvas: Size::new(100, 100),
        cache_bytes: Some(1 << 20),
    };
    let shown = Shown {
        has_fonts: false,
        engine: Engine::start(config, Arc::new(|| ())),
        window: WindowState::new(ViewId(1), Mode::Browser),
        theme: Theme::new(ThemeKind::Dark),
        commands: Vec::new(),
    };
    let theme = shown.theme.clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .build_ui_state(draw_all, shown);
    install_bundled_fonts(&harness.ctx);
    theme.apply(&harness.ctx);
    harness.state_mut().has_fonts = true;
    harness
}

pub(crate) fn save(name: &str, harness: &mut Harness<'static, Shown>) {
    let image = harness.render().expect("a picture");
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    std::fs::create_dir_all(&folder).expect("a folder");
    image
        .save(folder.join(format!("{name}.png")))
        .expect("a file");
}

pub(crate) fn go(shown: &mut Shown, folder: &Path) {
    let to = folder.to_owned();
    browser::visit(&mut shown.window, &shown.engine, to.clone(), Way::New, None);
    shown.engine.send(EngineCommand::OpenFolder {
        at: Location {
            place: PlaceId::LOCAL,
            path: VPath::local(to),
            member: None,
        },
        view: shown.window.browser.opening_view(folder),
        first: None,
    });
}

/// Draws until the row is on screen.
fn wait_for(harness: &mut Harness<'static, Shown>, row: &str) -> egui::Pos2 {
    let start = Instant::now();
    loop {
        harness.run_steps(1);
        if let Some(at) = harness.state().window.places.row(row) {
            return at.into();
        }
        assert!(start.elapsed() < PATIENCE, "{row} is not in the sidebar");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Two folders of the user and a disk in place of those of this computer.
fn places_in(home: &Path, disk: Option<&Path>) {
    let kinds = [fm_config::UserFolder::Home, fm_config::UserFolder::Pictures];
    let own = kinds
        .into_iter()
        .zip([home.to_owned(), home.join("Pictures")]);
    let own = own.map(|(kind, path)| (places::LocalKind::Folder(kind), path));
    let disk = disk.map(|disk| (places::LocalKind::Drive, disk.to_owned()));
    let all = own.chain(disk).map(|(kind, path)| places::LocalPlace {
        kind,
        path,
        label: String::new(),
    });
    places::show_instead(all.collect());
}

#[test]
fn the_tree_opens_to_the_folder_and_a_disk_goes() {
    let all = tempfile::Builder::new().prefix("side").tempdir().unwrap();
    // The system may name the folder in another way.
    let home = all.path().join("home");
    let disk = all.path().join("Card");
    let deep = home.join("Pictures/2025/Lisbon/Day 1/Morning/Best");
    for folder in [&deep, &disk.join("DCIM"), &home.join("Pictures/2024")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(disk.join("DCIM/1.txt"), "a picture").unwrap();
    places_in(&home, None);
    let mut harness = harness();
    go(harness.state_mut(), &deep);
    for row in ["2024", "Lisbon", "Day 1", "Morning", "Best"] {
        wait_for(&mut harness, row);
    }
    harness.run_steps(3);
    save("sidebar-tree", &mut harness);

    // A card is put in, opened, and pulled out.
    places_in(&home, Some(&disk));
    wait_for(&mut harness, "Card");
    go(harness.state_mut(), &disk.join("DCIM"));
    wait_for(&mut harness, "DCIM");
    assert!(!places::is_removed(&disk.join("DCIM")));
    harness.run_steps(3);
    places_in(&home, None);
    harness.run_steps(3);
    assert!(places::is_removed(&disk.join("DCIM")));
    use egui_kittest::kittest::Queryable as _;
    assert!(
        harness
            .query_by_label(&t!("browse-drive-removed"))
            .is_some()
    );
    save("sidebar-removed", &mut harness);
}

#[test]
fn pins_are_dragged_into_an_order() {
    let all = tempfile::Builder::new().prefix("side").tempdir().unwrap();
    std::fs::create_dir_all(all.path().join("Pictures")).unwrap();
    places_in(all.path(), None);
    let mut harness = harness();
    for name in ["Alps", "Baltic", "Corsica"] {
        let folder = all.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let (command, _) = pinned::offer(Some(&folder), Some(&folder.to_string_lossy()));
        let shown = harness.state_mut();
        let outcome = crate::commands::run(
            &command,
            &mut crate::commands::CommandCx {
                engine: &shown.engine,
                window: &mut shown.window,
                arg: command.arg.as_deref(),
                viewport: fm_gpu::Rect::new(0.0, 0.0, 100.0, 100.0),
                scale: 1.0,
                now: Instant::now(),
                commands: &mut Vec::new(),
                requests: &mut Vec::new(),
            },
        );
        assert_eq!(outcome, crate::commands::Outcome::Done);
    }
    let first = wait_for(&mut harness, "Alps");
    let last = wait_for(&mut harness, "Corsica");
    harness.hover_at(first);
    harness.run_steps(1);
    harness.drag_at(first);
    harness.run_steps(1);
    harness.hover_at(last + vec2(0.0, 8.0));
    harness.run_steps(2);
    save("sidebar-drag", &mut harness);
    harness.drop_at(last + vec2(0.0, 8.0));
    harness.run_steps(2);
    let names: Vec<_> = pinned::all();
    let names = names.iter().filter_map(|pin| pin.file_name()?.to_str());
    assert_eq!(names.collect::<Vec<_>>(), ["Baltic", "Corsica", "Alps"]);
    // A drag opens nothing.
    let opened = |command: &Command| command.id.0 == "places.open";
    assert!(!harness.state().commands.iter().any(opened));
}
