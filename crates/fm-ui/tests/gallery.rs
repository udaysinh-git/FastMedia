//! Draws the gallery. The pictures always go to `target/gallery/`, and Linux compares them with
//! those in `tests/snapshots/`, since each system draws edges a little differently.

#![allow(clippy::unwrap_used)]

#[path = "../examples/gallery/pages.rs"]
mod pages;

use std::path::Path;

use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::try_image_snapshot;

fn draw(page: &str) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    std::fs::create_dir_all(&folder).unwrap();
    let mut wrong = Vec::new();
    for shot in pages::shots() {
        if shot.page.name != page {
            continue;
        }
        let name = shot.name();
        let image = shot.harness().render().unwrap();
        image.save(folder.join(format!("{name}.png"))).unwrap();
        if cfg!(target_os = "linux")
            && !shot.page.system_fonts
            && let Err(error) = try_image_snapshot(&image, name)
        {
            wrong.push(error.to_string());
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

macro_rules! draws {
    ($($page:ident),*) => {$(
        #[test]
        fn $page() {
            draw(stringify!($page));
        }
    )*};
}

draws!(
    controls, text, icons, menu, dialog, message, overlay, switches, fields, lists, keys, scripts
);

#[test]
fn every_page_has_a_test() {
    let names = pages::PAGES.iter().map(|page| page.name);
    let tested =
        "controls text icons menu dialog message overlay switches fields lists keys scripts";
    assert_eq!(names.collect::<Vec<_>>().join(" "), tested);
}

/// Every control says what it is.
#[test]
fn every_control_has_a_name() {
    use egui::Role;
    for shot in pages::shots() {
        if shot.variant != "dark" || shot.page.system_fonts {
            continue;
        }
        let harness = shot.harness();
        let mut controls = 0;
        for node in harness.root().children_recursive() {
            let node = node.accesskit_node();
            if matches!(
                node.role(),
                Role::Button
                    | Role::MenuItem
                    | Role::MenuItemCheckBox
                    | Role::ComboBox
                    | Role::ListBox
                    | Role::ListBoxOption
                    | Role::RadioButton
                    | Role::RadioGroup
                    | Role::Slider
                    | Role::Switch
                    | Role::TextInput
            ) {
                controls += 1;
                let name = node.label().unwrap_or_default();
                assert!(!name.trim().is_empty(), "{}: {node:?}", shot.page.name);
            }
        }
        let has_controls = !matches!(shot.page.name, "text" | "icons");
        assert_eq!(controls > 0, has_controls, "{}", shot.page.name);
    }
}

#[test]
fn a_cut_name_is_read_out_whole() {
    let shot = pages::shots()
        .into_iter()
        .find(|shot| shot.name() == "text-dark")
        .unwrap();
    let harness = shot.harness();
    let name = "2025-03-14 Lisbon, Miradouro da Senhora do Monte, evening light 0412.jpeg";
    assert_eq!(harness.query_all_by_label(name).count(), 5);
}
