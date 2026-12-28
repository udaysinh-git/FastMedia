//! Draws the page without a window. The pictures go to `target/gallery/`.

use std::path::Path;
use std::sync::Arc;

use egui::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use fm_core::{Size, ViewId};
use fm_engine::{Engine, EngineConfig};
use fm_ui::Theme;
use fm_ui::text;
use fm_ui::theme::{ThemeKind, install_bundled_fonts};

use super::*;
use crate::screen::{ScreenCx, ScreenOut, StripEnds};
use crate::state::{Mode, WindowState};

struct Shown {
    has_fonts: bool,
    engine: Engine,
    window: WindowState,
    page: SettingsPage,
    theme: Theme,
    commands: Vec<Command>,
}

fn draw_all(ui: &mut egui::Ui, shown: &mut Shown) {
    if !shown.has_fonts {
        return;
    }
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
    draw(ui, &cx, &mut shown.page, &mut out);
    shown.commands.append(&mut out.commands);
    // As the event loop does it.
    let mut settings = Settings::clone(&shown.window.settings);
    for request in shown.page.requests.drain(..) {
        if let Request::Change(changes) = request {
            for change in changes {
                assert!(settings.set(change.setting, &change.value));
            }
        }
    }
    shown.window.settings = Arc::new(settings);
}

fn harness(kind: ThemeKind, at: &str, size: [f32; 2]) -> Harness<'static, Shown> {
    let config = EngineConfig {
        canvas: Size::new(100, 100),
        cache_bytes: Some(1 << 20),
    };
    let from = crate::state::Origin::System;
    let mut page = SettingsPage::default();
    assert!(page.open_at(at));
    let shown = Shown {
        has_fonts: false,
        engine: Engine::start(config, Arc::new(|| ())),
        window: WindowState::new(ViewId(0), Mode::Viewer { from }),
        page,
        theme: Theme::new(kind),
        commands: Vec::new(),
    };
    let theme = shown.theme.clone();
    let mut harness = Harness::builder()
        .with_size(size)
        .build_ui_state(draw_all, shown);
    install_bundled_fonts(&harness.ctx);
    theme.apply(&harness.ctx);
    harness.state_mut().has_fonts = true;
    harness.run_steps(3);
    harness
}

fn save(name: &str, harness: &mut Harness<'static, Shown>) {
    let image = harness.render().unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    std::fs::create_dir_all(&folder).unwrap();
    image.save(folder.join(format!("{name}.png"))).unwrap();
}

#[test]
fn every_section_shows_all_its_settings() {
    for section in &SECTIONS {
        let mut harness = harness(ThemeKind::Dark, section.name, [1000.0, 4200.0]);
        for setting in section.settings {
            let title = text::format(&setting.text_id(), &[]);
            // The label and the control. The buttons of a path have the title in their names.
            let least = match setting.kind {
                schema::Kind::Folder | schema::Kind::File => 1,
                _ => 2,
            };
            let count = harness.query_all_by_label(&title).count();
            assert!(count >= least, "{} is not on the page", setting.key);
        }
        save(&format!("settings-{}", section.name), &mut harness);
    }
}

#[test]
fn the_page_fits_narrow_and_light_windows() {
    let mut narrow = harness(ThemeKind::Light, "browser", [520.0, 900.0]);
    save("settings-narrow-light", &mut narrow);
    let mut middle = harness(ThemeKind::Light, "storage", [700.0, 700.0]);
    save("settings-middle-light", &mut middle);
    let mut wide = harness(ThemeKind::Light, "appearance", [1200.0, 800.0]);
    save("settings-light", &mut wide);
}

#[test]
fn letters_go_to_the_search_and_esc_leads_back() {
    let mut harness = harness(ThemeKind::Dark, "viewer", [1000.0, 800.0]);
    harness.event(egui::Event::Text("wrap".into()));
    harness.run_steps(3);
    assert_eq!(harness.state().page.search, "wrap");
    harness.event(egui::Event::Text("x".into()));
    harness.run_steps(3);
    assert_eq!(harness.state().page.search, "wrapx");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert_eq!(harness.state().page.search, "");
    assert!(harness.state().commands.is_empty());
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert_eq!(harness.state().commands, [Command::new("window.back")]);
}

#[test]
fn a_switch_changes_and_its_reset_button_takes_it_back() {
    let mut harness = harness(ThemeKind::Dark, "browser.names", [1000.0, 3000.0]);
    let setting = schema::find("browser.names").unwrap();
    let title = text::format(&setting.text_id(), &[]);
    harness.get_by_role_and_label(Role::Switch, &title).click();
    harness.run_steps(3);
    assert!(!harness.state().window.settings.is_on(setting.key));
    harness.get_by_label("Back to on").click();
    harness.run_steps(3);
    assert!(harness.state().window.settings.is_on(setting.key));
    assert!(harness.query_by_label("Back to on").is_none());
    // Both steps can be taken back.
    assert_eq!(harness.state().page.undo.len(), 2);
}
