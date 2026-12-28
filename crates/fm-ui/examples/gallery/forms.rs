//! The pages of the controls that forms are made of.

use egui::{Color32, Id, Rect, Ui, UiBuilder, pos2, vec2};
use fm_ui::theme::{Canvas, size, space};
use fm_ui::widgets::{
    KeyCap, KeyCapture, Menu, MenuEntry, NumberField, OrderedList, PathField, Preview, SearchField,
    Section, SectionList, Segments, Select, Slider, Swatch, Swatches, TextField, TickList, Toggle,
};

use super::{Look, STATES, heading};

/// A part of the page at a place from its corner.
fn put(ui: &mut Ui, [x, y]: [f32; 2], width: f32, add: impl FnOnce(&mut Ui)) {
    let min = ui.max_rect().min + vec2(x, y);
    let rect = Rect::from_min_max(min, pos2(min.x + width, ui.max_rect().bottom()));
    ui.scope_builder(UiBuilder::new().max_rect(rect), add);
}

/// The name of a state, in the middle of a row of controls.
fn state(ui: &mut Ui, look: &Look, y: f32, name: &str) {
    let y = y + look.theme.control_height() / 2.0 - space::S8;
    put(ui, [0.0, y], 76.0, |ui| heading(ui, name));
}

fn row(look: &Look) -> f32 {
    look.theme.control_height() + space::S12
}

pub fn switches(ui: &mut Ui, look: &Look) {
    let row = row(look);
    let columns = [0.0, 76.0, 136.0, 200.0, 440.0];
    for (x, name) in columns
        .into_iter()
        .zip(["", "Off", "On", "Segments", "Slider"])
    {
        put(ui, [x, 0.0], 200.0, |ui| heading(ui, name));
    }
    let choices = ["System", "Dark", "Light"].map(|text| look.say(text));
    let choices = choices.each_ref().map(String::as_str);
    for (index, (name, preview, enabled)) in STATES.into_iter().enumerate() {
        let y = 24.0 + row * index as f32;
        state(ui, look, y, name);
        put(ui, [76.0, y], ui.available_width() - 76.0, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                for (x, mut on) in [(0.0, false), (60.0, true)] {
                    put(ui, [x, 0.0], 44.0, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(Toggle::new("Names", &mut on).preview(preview));
                        });
                    });
                }
                put(ui, [124.0, 0.0], 232.0, |ui| {
                    Segments::new("Theme", &choices, 1)
                        .preview(preview)
                        .show(ui);
                });
                put(ui, [364.0, 0.0], 270.0, |ui| {
                    let value = 100.0 + 15.0 * index as f64;
                    let slider = Slider::new("Size", value, 75.0..=200.0, 5.0).unit("%");
                    slider.preview(preview).show(ui);
                });
            });
        });
    }

    let below = 24.0 + 5.0 * row + space::S16;
    for (x, name) in [(76.0, "Swatches"), (440.0, "Slider with stops")] {
        put(ui, [x, below], 200.0, |ui| heading(ui, name));
    }
    let colors = [
        (Canvas::Theme, "Theme"),
        (Canvas::Black, "Black"),
        (Canvas::Dark, "Dark"),
        (Canvas::MidGrey, "Mid grey"),
        (Canvas::Light, "Light"),
        (Canvas::White, "White"),
    ]
    .map(|(canvas, name)| {
        let [r, g, b] = canvas.color(&look.theme);
        (Color32::from_rgb(r, g, b), look.say(name))
    });
    let swatches = colors.each_ref().map(|(color, name)| Swatch {
        color: *color,
        name,
    });
    let unlimited = look.say("No limit");
    let stops = [
        (0.5, "500 MB"),
        (1.0, "1 GB"),
        (5.0, "5 GB"),
        (20.0, "20 GB"),
        (0.0, unlimited.as_str()),
    ];
    for (index, (name, preview, enabled)) in STATES.into_iter().enumerate() {
        let y = below + 24.0 + row * index as f32;
        state(ui, look, y, name);
        put(ui, [76.0, y], ui.available_width() - 76.0, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                put(ui, [0.0, 0.0], 356.0, |ui| {
                    let colors = Swatches::new("Background", &swatches, index);
                    colors.preview(preview).show(ui);
                });
                put(ui, [364.0, 0.0], 270.0, |ui| {
                    let slider = Slider::with_stops("Space", stops[index].0, &stops);
                    slider.preview(preview).show(ui);
                });
            });
        });
    }
}

pub fn fields(ui: &mut Ui, look: &Look) {
    let row = row(look);
    let states = [
        ("Rest", Preview::Live, true),
        ("Hover", Preview::Hover, true),
        ("Focus", Preview::Focus, true),
        ("Disabled", Preview::Live, false),
        ("Error", Preview::Error, true),
    ];
    let columns = [76.0, 252.0, 356.0, 532.0];
    let names = ["Text", "Number", "Choice", "Search"];
    for (x, name) in columns.into_iter().zip(names) {
        put(ui, [x, 0.0], 160.0, |ui| heading(ui, name));
    }
    let search = look.say("Search settings");
    let choices = ["Up to four", "Icon only"].map(|text| look.say(text));
    let choices = choices.each_ref().map(String::as_str);
    let wrong = look.say("Not a name");
    for (index, (name, preview, enabled)) in states.into_iter().enumerate() {
        let y = 24.0 + row * index as f32;
        state(ui, look, y, name);
        put(ui, [0.0, y], ui.available_width(), |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                put(ui, [columns[0], 0.0], 160.0, |ui| {
                    let mut text = "deband=yes".to_owned();
                    let id = Id::unique("gallery text").with(index);
                    let error = (preview == Preview::Error).then_some(wrong.as_str());
                    let field = TextField::new(id, "Options", &mut text).without_label();
                    field.error(error).preview(preview).show(ui);
                });
                put(ui, [columns[1], 0.0], 88.0, |ui| {
                    let value = if preview == Preview::Error {
                        900.0
                    } else {
                        5.0
                    };
                    let field = NumberField::new("Step", value, 1.0..=60.0).unit("s");
                    field.preview(preview).show(ui);
                });
                if preview != Preview::Error {
                    put(ui, [columns[2], 0.0], 160.0, |ui| {
                        let choice = Select::new("Folders", &choices, 0).without_label();
                        let _ = choice.preview(preview).show(ui);
                    });
                    put(ui, [columns[3], 0.0], 180.0, |ui| {
                        let mut text = if index == 0 { "" } else { "thumb" }.to_owned();
                        let id = Id::unique("gallery search").with(index);
                        let field = SearchField::new(id, &search, &mut text);
                        field.preview(preview).show(ui);
                    });
                }
            });
        });
    }

    let below = 24.0 + 5.0 * row + 28.0;
    put(ui, [76.0, below], 200.0, |ui| heading(ui, "File or folder"));
    let long = "D:/Pictures/2025/Lisbon, Miradouro da Senhora do Monte/FastMedia";
    let usual = look.say("The usual place");
    let paths = [
        ("Rest", long, Preview::Live, true, false),
        ("Empty", "", Preview::Hover, true, false),
        ("Focus", "D:/Pictures", Preview::Focus, true, false),
        ("Disabled", "D:/Pictures", Preview::Live, false, false),
        ("Missing", "E:/Archive/Frames", Preview::Live, true, true),
    ];
    for (index, (name, path, preview, enabled, missing)) in paths.into_iter().enumerate() {
        let y = below + 24.0 + row * index as f32;
        state(ui, look, y, name);
        put(ui, [76.0, y], 420.0, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                let field = PathField::new("Save frames to", path).empty(&usual);
                field
                    .width(420.0)
                    .missing(missing)
                    .preview(preview)
                    .show(ui);
            });
        });
    }
}

pub fn lists(ui: &mut Ui, look: &Look) {
    let titles = [
        ("General", None),
        ("Appearance", Some(3)),
        ("Browser", Some(12)),
        ("Viewer", Some(0)),
        ("Video and audio", Some(1)),
    ]
    .map(|(title, hits)| (look.say(title), hits));
    let plain = titles.each_ref().map(|(title, _)| Section::new(title));
    let found = titles.each_ref().map(|(title, hits)| Section {
        title,
        hits: hits.or(Some(0)),
    });
    let height = 5.0 * look.theme.row_height() + 24.0 + space::S16;
    for (index, (name, sections, preview)) in [
        ("Sections", &plain, Preview::Hover),
        ("With the hits of a search", &found, Preview::Focus),
    ]
    .into_iter()
    .enumerate()
    {
        let y = height * index as f32;
        put(ui, [0.0, y], 200.0, |ui| heading(ui, name));
        put(ui, [0.0, y + 24.0], 200.0, |ui| {
            SectionList::new("Sections", sections, 2)
                .preview(preview)
                .show(ui);
        });
    }

    let languages = ["Deutsch", "English", "Portugues do Brasil, 1998"].map(str::to_owned);
    let many: Vec<String> = (1..=9)
        .map(|n| format!("D:/Pictures/{}", 2015 + n))
        .collect();
    let (add, folder) = (look.say("Add a language"), look.say("Add a folder"));
    let empty = look.say("Follows the file");
    let lists: [(&str, &[String], &str, Preview, bool); 4] = [
        ("Ordered", &languages, &add, Preview::Hover, true),
        ("A row is dragged", &languages, &add, Preview::Pressed, true),
        ("Empty", &[], &add, Preview::Focus, true),
        (
            "Without an order, full",
            &many,
            &folder,
            Preview::Live,
            false,
        ),
    ];
    let mut y = 0.0;
    for (name, items, add, preview, ordered) in lists {
        put(ui, [224.0, y], 240.0, |ui| heading(ui, name));
        put(ui, [224.0, y + 24.0], 240.0, |ui| {
            let mut list = OrderedList::new(name, items, add).empty(&empty).most(9);
            if !ordered {
                list = list.unordered();
            }
            list.preview(preview).show(ui);
        });
        let rows = items.len().clamp(1, 6) as f32;
        let rest = 24.0 + space::S8 + look.theme.control_height() + space::S24;
        y += rows * look.theme.row_height() + rest;
    }

    let choices = ["Folder", "Position", "Pixel size", "Zoom"].map(|text| look.say(text));
    let choices = choices.each_ref().map(String::as_str);
    put(ui, [488.0, 0.0], 220.0, |ui| heading(ui, "Ticks"));
    put(ui, [488.0, 24.0], 220.0, |ui| {
        let ticked = [true, true, false, true];
        let list = TickList::new("In the title strip", &choices, &ticked);
        let button = list.preview(Preview::Pressed).show(ui).response;
        let entries =
            [0, 1, 2, 3].map(|index| MenuEntry::item(index, choices[index]).checked(ticked[index]));
        let mut open = true;
        let menu = Menu::at(ui, Id::unique("gallery ticks"), &button, &mut open);
        let _ = menu.name("In the title strip").preview(1).show(&entries);
    });
    let y = 24.0 + look.theme.control_height() + 5.0 * look.theme.row_height() + space::S16;
    put(ui, [488.0, y], 220.0, |ui| heading(ui, "A long choice"));
    put(ui, [488.0, y + 24.0], 220.0, |ui| {
        let choices = [
            "Czech", "Danish", "Dutch", "English", "French", "German", "Greek",
        ];
        let select = Select::new("Language", &choices, 3).without_label();
        let button = select.preview(Preview::Pressed).pick(ui).response;
        let entries = [0, 1, 2, 3, 4, 5, 6]
            .map(|index| MenuEntry::item(index, choices[index]).checked(index == 3));
        let mut open = true;
        let menu = Menu::at(ui, Id::unique("gallery filter"), &button, &mut open);
        let _ = menu.name("Language").filter().preview(1).show(&entries);
    });
}

pub fn keys(ui: &mut Ui, look: &Look) {
    let row = look.theme.size(size::CONTROL) + space::S4;
    let columns = [76.0, 200.0, 324.0, 448.0];
    let names = ["Of the preset", "Own", "Taken away", "Names"];
    for (x, name) in columns.into_iter().zip(names) {
        put(ui, [x, 0.0], 200.0, |ui| heading(ui, name));
    }
    let samples = [
        ["Ctrl+Wheel up", "Num 1", "/"],
        ["Right", "Down", "+"],
        ["Double click", "F12", "?"],
        ["Mouse 5", "Page Up", "1"],
        ["Ctrl+Shift+P", "Esc", "\\"],
    ];
    for (index, (name, preview, enabled)) in STATES.into_iter().enumerate() {
        let y = 24.0 + row * index as f32;
        put(ui, [0.0, y + (row - space::S4) / 2.0 - 8.0], 76.0, |ui| {
            heading(ui, name)
        });
        put(ui, [0.0, y], ui.available_width(), |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                for (x, own, wrong) in [(0, false, false), (1, true, false), (2, true, true)] {
                    put(ui, [columns[x], 0.0], 120.0, |ui| {
                        let cap = KeyCap::new("Page Down").own(own).wrong(wrong);
                        ui.horizontal(|ui| cap.preview(preview).show(ui));
                    });
                }
            });
        });
        put(ui, [columns[3], y], 264.0, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 0.0;
                for name in samples[index] {
                    KeyCap::new(name).show(ui);
                }
            });
        });
    }

    let below = 24.0 + 5.0 * row + space::S16;
    let boxes = [
        ("Nothing yet", "", Preview::Live, true, false),
        ("It listens", "", Preview::Focus, true, false),
        ("Two keys are held", "", Preview::Pressed, true, false),
        ("It has a key", "Ctrl+Shift+K", Preview::Live, true, false),
        ("The key is no good", "Alt+F4", Preview::Live, true, true),
        ("Disabled", "Mouse4", Preview::Live, false, false),
    ];
    for (index, (name, binding, preview, enabled, wrong)) in boxes.into_iter().enumerate() {
        let (x, y) = (index % 2, index / 2);
        let at = [368.0 * x as f32, below + 92.0 * y as f32];
        put(ui, at, 340.0, |ui| heading(ui, name));
        put(ui, [at[0], at[1] + 24.0], 340.0, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                let capture = KeyCapture::new("New key", binding).wrong(wrong);
                capture.preview(preview).show(ui);
            });
        });
    }
}
