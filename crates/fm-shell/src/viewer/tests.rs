//! Draws strip, status line and states without a window. The pictures go to `target/gallery/`.

use std::path::Path;
use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use fm_core::{VfsErrorKind, ViewId};
use fm_engine::EngineConfig;
use fm_ui::Theme;
use fm_ui::theme::{ThemeKind, install_bundled_fonts};

use super::*;
use crate::screen::StripEnds;
use crate::state::Origin;

const SIZE: [f32; 2] = [1000.0, 400.0];

struct Shown {
    /// The harness runs its first pass before it hands out the context for the fonts.
    has_fonts: bool,
    engine: Engine,
    window: WindowState,
    theme: Theme,
    item: ItemView,
    facts: Facts,
    out: ScreenOut,
}

fn shown(kind: ThemeKind) -> Shown {
    let config = EngineConfig {
        canvas: Size::new(100, 100),
        cache_bytes: Some(1 << 20),
    };
    let from = Origin::System;
    let mut window = WindowState::new(ViewId(0), Mode::Viewer { from });
    window.viewer.zoomed = Some(Instant::now());
    Shown {
        has_fonts: false,
        engine: Engine::start(config, Arc::new(|| ())),
        window,
        theme: Theme::new(kind),
        item: ItemView::default(),
        facts: Facts {
            name: "DSC_0412.jpg".into(),
            folder: "Lisbon 2025".into(),
            counter: Some("37 / 412".into()),
            page: None,
            size: Some(Size::new(6000, 4000)),
            zoom: Some(0.213),
            bytes: Some(12_400_000),
            stats: Vec::new(),
            gone: false,
        },
        out: ScreenOut::default(),
    }
}

fn draw_all(ui: &mut egui::Ui, shown: &mut Shown) {
    if !shown.has_fonts {
        return;
    }
    let ctx = ui.ctx().clone();
    let canvas = if shown.window.full_screen {
        [0; 3]
    } else {
        shown.window.viewer.options.canvas.color(&shown.theme)
    };
    let [r, g, b] = canvas;
    let back = egui::Color32::from_rgba_premultiplied(r, g, b, 255);
    ui.painter().rect_filled(ctx.content_rect(), 0.0, back);
    let cx = ScreenCx {
        textures: None,
        engine: &shown.engine,
        window: &shown.window,
        theme: &shown.theme,
        scale: 1.0,
        ends: StripEnds::default(),
        now: Instant::now(),
    };
    let size = ctx.content_rect().size();
    let region = canvas_region(cx.window, [size.x, size.y], 1.0);
    let out = &mut shown.out;
    page::show(&ctx, &cx, &shown.item, &shown.facts, region, out);
    if cx.window.full_screen {
        overlay::status(&ctx, &cx, &shown.facts, region);
    } else {
        strip::show(&ctx, &cx, &shown.facts, out);
    }
}

fn harness(shown: Shown, size: [f32; 2]) -> Harness<'static, Shown> {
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

fn save(name: &str, shown: Shown, size: [f32; 2]) -> Harness<'static, Shown> {
    let mut harness = harness(shown, size);
    let image = harness.render().unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    std::fs::create_dir_all(&folder).unwrap();
    image.save(folder.join(format!("{name}.png"))).unwrap();
    #[cfg(target_os = "linux")]
    egui_kittest::try_image_snapshot(&image, name).unwrap();
    harness
}

#[test]
fn the_strip_shows_what_the_spec_lists() {
    let harness = save("viewer-strip", shown(ThemeKind::Dark), SIZE);
    for text in ["37 / 412", "6000 x 4000", "21%"] {
        assert_eq!(harness.query_all_by_label(text).count(), 1, "{text}");
    }
    for name in ["Minimize", "Maximize", "Close"] {
        assert_eq!(harness.query_all_by_label(name).count(), 1, "{name}");
    }
    assert_eq!(harness.state().out.strip.height, 32.0);
    assert_eq!(harness.state().out.strip.buttons.len(), 3);
}

#[test]
fn a_calm_strip_keeps_the_name_and_the_counter() {
    let mut shown = shown(ThemeKind::Light);
    shown.window.viewer.look.calm = true;
    let harness = save("viewer-strip-calm-light", shown, SIZE);
    assert!(harness.query_by_label("37 / 412").is_some());
    assert!(harness.query_by_label("21%").is_none());
    assert!(harness.query_by_label("Close").is_none());
    // They still work.
    assert_eq!(harness.state().out.strip.buttons.len(), 3);
}

#[test]
fn a_narrow_strip_drops_the_folder_first() {
    let mut shown = shown(ThemeKind::Dark);
    shown.facts.name = "2025-03-14 Lisbon, Miradouro da Senhora do Monte, evening.jpeg".into();
    shown.window.viewer.hover = Some(StripButton::Close);
    let harness = save("viewer-strip-narrow", shown, [480.0, 320.0]);
    assert!(harness.query_by_label("37 / 412").is_some());
    assert!(harness.query_by_label("Lisbon 2025").is_none());
}

#[test]
fn every_control_of_a_state_has_a_name() {
    let mut shown = shown(ThemeKind::Dark);
    let error = DecodeError::damaged("the data ends too early");
    shown.item.error = Some(Arc::new(error));
    let harness = save("viewer-damaged", shown, SIZE);
    for name in ["Try again", "Copy details"] {
        let button = harness.get_by_label(name);
        assert_eq!(button.accesskit_node().role(), egui::Role::Button);
    }
}

#[test]
fn a_file_without_a_decoder_is_named() {
    let mut shown = shown(ThemeKind::Light);
    shown.facts.name = "Poster.psb".into();
    let error = DecodeError::unsupported(fm_core::FormatId::Unknown, "no decoder knows it");
    shown.item.error = Some(Arc::new(error));
    let harness = save("viewer-unsupported-light", shown, SIZE);
    let title = "FastMedia can't open .psb files";
    assert!(harness.query_by_label(title).is_some());
}

#[test]
fn a_file_that_is_gone_can_be_looked_for() {
    let mut shown = shown(ThemeKind::Dark);
    let error = DecodeError::Source(VfsErrorKind::NotFound.into());
    shown.item.error = Some(Arc::new(error));
    shown.facts.gone = true;
    let mut harness = save("viewer-gone", shown, SIZE);
    harness.get_by_label("Refresh folder").click();
    harness.run_steps(3);
    let commands = &harness.state().out.commands;
    assert!(commands.iter().any(|command| command.id.0 == "view.reload"));
}

#[test]
fn full_screen_has_a_status_line_and_no_strip() {
    let mut shown = shown(ThemeKind::Dark);
    shown.window.full_screen = true;
    shown.window.viewer.options.status = Status::Full;
    let harness = save("viewer-status", shown, SIZE);
    assert_eq!(harness.state().out.strip.height, 0.0);
    assert_eq!(harness.query_all_by_label_contains("37 / 412").count(), 1);
}

#[test]
fn the_wake_up_is_the_earliest() {
    let start = Instant::now();
    let mut wake = Wake::default();
    assert!(!wake.over(start, Duration::from_secs(2), start));
    assert!(!wake.over(start, Duration::from_secs(1), start));
    assert!(wake.over(start, Duration::ZERO, start));
    assert_eq!(wake.0, Some(start + Duration::from_secs(1)));
}

#[test]
fn the_picture_lies_below_the_strip() {
    let mut window = shown(ThemeKind::Dark).window;
    let size = [1200.0, 800.0];
    let region = canvas_region(&window, size, 1.5);
    assert_eq!(region, Rect::new(0.0, 48.0, 1200.0, 752.0));
    window.full_screen = true;
    assert_eq!(canvas_region(&window, size, 1.5).height, 800.0);
}
