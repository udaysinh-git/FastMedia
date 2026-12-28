//! The pages that show every component in every state. The example and the test draw the same.

use egui::{Context, Rect, RichText, Ui, Vec2, pos2, vec2};
use egui_kittest::Harness;
use fm_motion::{MotionMode, Step};
use fm_ui::text::{self, lengthen};
use fm_ui::theme::{
    Canvas, ControlKind, Density, Surface, TextRole, TextStyle, Theme, ThemeKind, icon,
    install_bundled_fonts, install_system_fonts, on_surface, size, space,
};
use fm_ui::widgets::{
    Button, Dialog, DialogButton, IconButton, Menu, MenuEntry, Message, NameLabel, Notice, Notices,
    Preview, Text, plate, text_plate, tooltip_now,
};

#[path = "forms.rs"]
mod forms;

/// One picture.
pub struct Page {
    pub name: &'static str,
    size: Vec2,
    draw: fn(&mut Ui, &Look),
    /// With the fonts of the system, so it is different everywhere.
    pub system_fonts: bool,
}

/// The look of a page in one picture.
#[derive(Clone, Default)]
pub struct Look {
    pub theme: Theme,
    /// The developer language with long texts.
    pub long: bool,
}

pub struct Shot {
    pub page: &'static Page,
    pub variant: &'static str,
    pub scale: f32,
    pub look: Look,
}

pub const PAGES: &[Page] = &[
    Page::new("controls", vec2(760.0, 560.0), controls),
    Page::new("text", vec2(760.0, 560.0), texts),
    Page::new("icons", vec2(760.0, 400.0), icons),
    Page::new("menu", vec2(560.0, 420.0), menu),
    Page::new("dialog", vec2(640.0, 400.0), dialog),
    Page::new("message", vec2(640.0, 400.0), message),
    Page::new("overlay", vec2(900.0, 420.0), overlay),
    Page::new("switches", vec2(760.0, 700.0), forms::switches),
    Page::new("fields", vec2(760.0, 700.0), forms::fields),
    Page::new("lists", vec2(760.0, 1000.0), forms::lists),
    Page::new("keys", vec2(760.0, 600.0), forms::keys),
    Page {
        system_fonts: true,
        ..Page::new("scripts", vec2(760.0, 720.0), scripts)
    },
];

impl Page {
    const fn new(name: &'static str, size: Vec2, draw: fn(&mut Ui, &Look)) -> Self {
        Self {
            name,
            size,
            draw,
            system_fonts: false,
        }
    }
}

/// Every page in the dark theme, and in the variants that change it.
pub fn shots() -> Vec<Shot> {
    let theme = Theme::new;
    let dark = Look::default();
    let light = Look {
        theme: theme(ThemeKind::Light),
        long: false,
    };
    let contrast = Look {
        theme: theme(ThemeKind::HighContrast),
        long: false,
    };
    let touch = Look {
        theme: theme(ThemeKind::Dark).with_density(Density::Touch),
        long: false,
    };
    let long = Look {
        long: true,
        ..Look::default()
    };
    let mut shots = Vec::new();
    for page in PAGES {
        let mut add = |variant, scale, look: &Look| {
            shots.push(Shot {
                page,
                variant,
                scale,
                look: look.clone(),
            });
        };
        add("dark", 1.0, &dark);
        if page.system_fonts {
            add("dark-2x", 2.0, &dark);
            continue;
        }
        add("light", 1.0, &light);
        if page.name != "icons" && page.name != "text" {
            add("contrast", 1.0, &contrast);
            add("touch", 1.0, &touch);
            add("long", 1.0, &long);
        }
        if matches!(page.name, "controls" | "text" | "switches") {
            add("dark-1.5x", 1.5, &dark);
            add("dark-2x", 2.0, &dark);
        }
    }
    shots
}

impl Shot {
    pub fn name(&self) -> String {
        format!("{}-{}", self.page.name, self.variant)
    }

    pub fn harness(&self) -> Harness<'static> {
        let look = self.look.clone();
        let theme = look.theme.clone();
        let system_fonts = self.page.system_fonts;
        let draw = self.page.draw;
        let mut builder = Harness::builder()
            .with_size(self.page.size)
            .with_pixels_per_point(self.scale)
            .with_render_cursor(false)
            .with_context_setup(move |ctx| {
                install_bundled_fonts(ctx);
                if system_fonts {
                    install_system_fonts(ctx);
                }
                theme.apply(ctx);
            });
        if system_fonts {
            // Which scripts a system can draw is the question of the page.
            builder = builder.allow_missing_glyphs();
        }
        let mut harness = builder.build_ui(move |ui| {
            // egui_kittest leaves a margin, the page has its own.
            let all = ui.ctx().content_rect();
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(all.shrink(space::S24)));
            ui.set_clip_rect(all);
            ui.painter().rect_filled(all, 0.0, look.theme.color.window);
            draw(&mut ui, &look);
        });
        harness.run();
        harness
    }
}

impl Look {
    /// A text of the page in the language of the picture.
    fn say(&self, text: &str) -> String {
        if self.long {
            lengthen(text)
        } else {
            text.to_owned()
        }
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add(
        Text::new(text)
            .style(TextStyle::Small)
            .role(TextRole::Muted),
    );
}

const STATES: [(&str, Preview, bool); 5] = [
    ("Rest", Preview::Live, true),
    ("Hover", Preview::Hover, true),
    ("Pressed", Preview::Pressed, true),
    ("Focus", Preview::Focus, true),
    ("Disabled", Preview::Live, false),
];

fn controls(ui: &mut Ui, look: &Look) {
    let column = ui.available_width() / 5.0;
    let row = look.theme.control_height() + space::S12;
    let start = ui.max_rect().min;
    let cell = |ui: &mut Ui, x: usize, y: f32, add: &mut dyn FnMut(&mut Ui)| {
        let min = pos2(start.x + column * x as f32, start.y + y);
        let rect = Rect::from_min_size(min, vec2(column - space::S8, row));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| add(ui));
    };
    for (x, (name, ..)) in STATES.iter().enumerate() {
        cell(ui, x, 0.0, &mut |ui| heading(ui, name));
    }
    let kinds = [
        ("Save", ControlKind::Primary),
        ("Open folder", ControlKind::Plain),
        ("Undo", ControlKind::Quiet),
        ("Delete", ControlKind::Danger),
    ];
    let mut y = 28.0;
    for (text, kind) in kinds {
        for (x, (_, preview, enabled)) in STATES.into_iter().enumerate() {
            cell(ui, x, y, &mut |ui| {
                let text = look.say(text);
                let button = Button::new(&text).kind(kind).preview(preview);
                ui.add_enabled(enabled, button);
            });
        }
        y += row;
    }
    for (x, (_, preview, enabled)) in STATES.into_iter().enumerate() {
        cell(ui, x, y, &mut |ui| {
            ui.horizontal(|ui| {
                if look.theme.density == Density::Touch {
                    ui.spacing_mut().item_spacing.x = 0.0;
                }
                for button in [
                    IconButton::new(icon::PLAY, "Play").large(),
                    IconButton::new(icon::SKIP_FORWARD, "Next"),
                    IconButton::new(icon::PUSH_PIN_FILL, "Pinned").on(true),
                ] {
                    ui.add_enabled(enabled, button.preview(preview));
                }
            });
        });
    }
    y += row.max(size::PLAY_BUTTON + space::S16);
    cell(ui, 0, y, &mut |ui| heading(ui, "With an icon"));
    cell(ui, 2, y, &mut |ui| heading(ui, "In the title strip"));
    cell(ui, 3, y, &mut |ui| heading(ui, "On a plate"));
    y += 24.0;
    cell(ui, 0, y, &mut |ui| {
        ui.horizontal(|ui| {
            ui.set_max_width(2.0 * column);
            let (open, add) = (look.say("Open"), look.say("Add place"));
            let open = Button::new(&open).icon(icon::FOLDER_OPEN);
            ui.add(open.kind(ControlKind::Primary));
            ui.add(Button::new(&add).icon(icon::PLUS));
        });
    });
    cell(ui, 2, y, &mut |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (icon, name) in [
                (icon::MINUS, "Minimize"),
                (icon::SQUARE, "Maximize"),
                (icon::X, "Close"),
            ] {
                ui.add(IconButton::new(icon, name).small());
            }
        });
    });
    cell(ui, 3, y, &mut |ui| {
        ui.set_max_width(2.0 * column);
        plate(ui, space::S8, |ui| {
            // Centres the small buttons beside the large one from the first on.
            ui.spacing_mut().interact_size.y = size::PLAY_BUTTON;
            ui.horizontal(|ui| {
                ui.add(IconButton::new(icon::SKIP_BACK, "Previous"));
                ui.add(IconButton::new(icon::PAUSE_FILL, "Pause").large());
                ui.add(IconButton::new(icon::SKIP_FORWARD, "Next").preview(Preview::Hover));
                ui.add(IconButton::new(icon::SPEAKER_HIGH, "Sound").preview(Preview::Focus));
            });
        });
    });
    y += row + space::S16;
    cell(ui, 0, y, &mut |ui| heading(ui, "Tooltips"));
    y += 24.0;
    cell(ui, 0, y, &mut |ui| {
        let name = look.say("Full screen");
        let button = ui.add(IconButton::new(icon::CORNERS_OUT, &name).preview(Preview::Focus));
        tooltip_now(&button, &name, Some("F11"));
    });
    cell(ui, 2, y, &mut |ui| {
        let label = NameLabel::new("Lisbon, Miradouro da Senhora do Monte 0412.jpg").width(180.0);
        let label = ui.add(label);
        let full = "Lisbon, Miradouro da Senhora do Monte 0412.jpg";
        tooltip_now(&label, full, None);
    });
}

fn texts(ui: &mut Ui, look: &Look) {
    let line = |ui: &mut Ui, style: TextStyle, text: &str, right: &str| {
        ui.horizontal(|ui| {
            ui.set_min_height(style.line_height() + space::S4);
            ui.scope(|ui| {
                ui.set_width(400.0);
                ui.add(Text::new(look.say(text)).style(style));
            });
            ui.add(
                Text::new(right)
                    .style(TextStyle::Figure)
                    .role(TextRole::Muted),
            );
        });
    };
    ui.spacing_mut().interact_size.y = 0.0;
    ui.spacing_mut().item_spacing.y = 0.0;
    for (style, name) in [
        (TextStyle::Title, "Title 20 / 28, 600"),
        (TextStyle::State, "State 18 / 24, 600"),
        (TextStyle::BodyStrong, "Body strong 14 / 20, 600"),
        (TextStyle::Body, "Body 14 / 20, 400"),
        (TextStyle::Small, "Small 13 / 18, 400"),
        (TextStyle::Figure, "Figure 12 / 16, 400"),
    ] {
        line(ui, style, "This folder has no media", name);
    }
    ui.add_space(space::S16);
    for (role, name) in [
        (TextRole::Primary, "Primary: selected names and values"),
        (TextRole::Secondary, "Secondary: labels and supporting text"),
        (TextRole::Muted, "Muted: hints"),
        (TextRole::Accent, "Accent: the rating and what is in use"),
        (TextRole::Danger, "Danger: what went wrong"),
        (TextRole::Ok, "Ok: saved"),
    ] {
        ui.add(Text::new(name).role(role));
    }
    ui.add_space(space::S16);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S24;
        for text in [
            text::counter(37, 412, true),
            text::counter(37, 412, false),
            text::dimensions(6000, 4000),
            text::file_size(11_800_000),
            text::duration(std::time::Duration::from_secs(724)),
            text::duration(std::time::Duration::from_secs(6130)),
        ] {
            ui.add(Text::new(text).style(TextStyle::Figure));
        }
    });
    ui.add_space(space::S16);
    let name = "2025-03-14 Lisbon, Miradouro da Senhora do Monte, evening light 0412.jpeg";
    for width in [440.0, 300.0, 200.0, 120.0, 60.0] {
        ui.add(NameLabel::new(name).width(width));
    }
    ui.add_space(space::S8);
    ui.scope(|ui| {
        ui.set_max_width(300.0);
        ui.add(Text::new(
            "A text that is no file name is cut at the end of its line.",
        ));
        let wrapped = "A text in a dialog has as many lines as it needs and wraps between words.";
        ui.add(Text::new(wrapped).role(TextRole::Secondary).wrap());
    });
}

fn icons(ui: &mut Ui, look: &Look) {
    let cell = vec2(118.0, 26.0);
    let start = ui.max_rect().min;
    let columns = (ui.available_width() / cell.x) as usize;
    for (index, (name, icon)) in icon::ALL.iter().enumerate() {
        let (x, y) = (index % columns, index / columns);
        let min = start + vec2(x as f32 * cell.x, y as f32 * cell.y);
        let color = look.theme.color.text_secondary;
        let center = min + vec2(8.0, cell.y / 2.0);
        icon.paint(ui.painter(), center, size::ICON_ROW, color);
        let rect = Rect::from_min_size(min + vec2(24.0, 4.0), cell - vec2(28.0, 4.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            let name = Text::new(*name).style(TextStyle::Figure);
            ui.add(name.role(TextRole::Muted));
        });
    }
}

fn menu(ui: &mut Ui, look: &Look) {
    let more = look.say("More");
    let button = ui.add(IconButton::new(icon::DOTS_THREE, &more).preview(Preview::Pressed));
    let say = |text| look.say(text);
    let entries = [
        MenuEntry::item(0, say("Open"))
            .icon(icon::FOLDER_OPEN)
            .key("Ctrl+O"),
        MenuEntry::item(1, say("Copy picture"))
            .icon(icon::COPY)
            .key("Ctrl+C"),
        MenuEntry::Line,
        MenuEntry::item(2, say("Filmstrip")).checked(true).key("T"),
        MenuEntry::item(3, say("Loop")).checked(false).key("L"),
        MenuEntry::item(4, say("Save")).disabled(say("Nothing changed")),
        MenuEntry::SubMenu {
            title: say("Rotate"),
            entries: Vec::new(),
        },
        MenuEntry::Line,
        MenuEntry::item(5, say("Move to trash"))
            .icon(icon::TRASH)
            .key("Delete"),
        MenuEntry::item(6, say("A command whose title is far too long for one row")),
    ];
    let mut open = true;
    let menu = Menu::at(ui, egui::Id::unique("gallery menu"), &button, &mut open);
    menu.name("More").preview(1).show(&entries);
}

fn dialog(ui: &mut Ui, look: &Look) {
    canvas(ui, Canvas::Theme, look);
    let (cancel, delete) = (look.say("Cancel"), look.say("Delete for good"));
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&delete, ControlKind::Danger),
    ];
    let title = look.say("Delete 1 file from nas?");
    let dialog = Dialog::new(egui::Id::unique("gallery dialog"), &title, &buttons, 0);
    dialog.show(ui.ctx(), |ui| {
        let text = "This server has no trash. DSC_0412.jpg in Photos / 2025 / Lisbon will be gone.";
        let text = Text::new(look.say(text)).role(TextRole::Secondary);
        ui.add(text.wrap());
    });
}

fn message(ui: &mut Ui, look: &Look) {
    let message = Message {
        icon: Some(icon::FILE_X),
        title: look.say("This picture is damaged"),
        text: Some(look.say("DSC_0412.jpg could not be read to the end.")),
        detail: Some(look.say("Unexpected end of file at byte 1482240")),
        actions: vec![look.say("Try again"), look.say("Copy details")],
    };
    message.show(ui);
}

/// A canvas from black to white, on which every plate has to be readable.
fn overlay(ui: &mut Ui, look: &Look) {
    let all = ui.ctx().content_rect();
    let choices = [
        Canvas::Black,
        Canvas::Dark,
        Canvas::MidGrey,
        Canvas::Light,
        Canvas::White,
    ];
    let width = all.width() / choices.len() as f32;
    let fill = |canvas: Canvas| {
        let [r, g, b] = canvas.color(&look.theme);
        egui::Color32::from_rgb(r, g, b)
    };
    for (index, canvas) in choices.into_iter().enumerate() {
        let min = all.min + vec2(width * index as f32, 0.0);
        let part = Rect::from_min_size(min, vec2(width, all.height()));
        ui.painter().rect_filled(part, 0.0, fill(canvas));
    }
    let row = |ui: &mut Ui, y: f32, add: &mut dyn FnMut(&mut Ui)| {
        for index in 0..choices.len() {
            let min = all.min + vec2(width * index as f32 + space::S16, y);
            let rect = Rect::from_min_size(min, vec2(width - space::S24, 56.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| add(ui));
        }
    };
    row(ui, 24.0, &mut |ui| {
        text_plate(ui, &look.say("DSC_0412.jpg  37 / 412"));
    });
    row(ui, 72.0, &mut |ui| {
        plate(ui, space::S8, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S4;
                ui.add(IconButton::new(icon::PLAY, "Play"));
                ui.add(IconButton::new(icon::SPEAKER_HIGH, "Sound").on(true));
                ui.add(IconButton::new(icon::CORNERS_OUT, "Full").preview(Preview::Focus));
            });
        });
    });
    row(ui, 152.0, &mut |ui| {
        on_surface(ui, Surface::Overlay, |ui| {
            plate(ui, space::S12, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(Text::new("Primary"));
                ui.add(Text::new("Secondary").role(TextRole::Secondary));
                ui.add(Text::new("Muted").role(TextRole::Muted));
                ui.add(Text::new("Accent").role(TextRole::Accent));
            });
        });
    });
    let (text, action) = (
        look.say("Moved DSC_0412.jpg to the trash"),
        look.say("Undo"),
    );
    show_notice(ui.ctx(), Notice::new(text).action(action).stays(), 24.0);
}

fn show_notice(ctx: &Context, notice: Notice, bottom: f32) {
    let now = std::time::Instant::now();
    let mut notices = Notices::default();
    notices.push(notice, now);
    // Without fades it is there at once.
    let step = Step {
        dt: 0.0,
        mode: MotionMode::Off,
    };
    let _ = notices.step(now, step);
    let _ = notices.show(ctx, bottom);
}

fn canvas(ui: &Ui, canvas: Canvas, look: &Look) {
    let [r, g, b] = canvas.color(&look.theme);
    let all = ui.ctx().content_rect();
    ui.painter()
        .rect_filled(all, 0.0, egui::Color32::from_rgb(r, g, b));
}

/// P7: file names that need the fonts of the system. The left column is what the kit draws, the
/// right one is the same text as egui draws it.
fn scripts(ui: &mut Ui, _: &Look) {
    const NAMES: &[(&str, &str)] = &[
        ("Arabic", "صورة العائلة.jpg"),
        ("Arabic", "رحلة إلى البحر 2025 (3).jpg"),
        ("Arabic, vowels", "مُحَمَّد.png"),
        ("Persian", "عکس‌های تابستان ۱۴۰۴.png"),
        ("Arabic, digits", "صورة ٢٠٢٥.png"),
        ("Hebrew", "תמונה מהחוף.jpg"),
        ("Hebrew, mixed", "IMG 0412 חוף הים final.jpg"),
        ("Hindi", "हिन्दी छुट्टियाँ.jpg"),
        ("Hindi", "क्षेत्र की तस्वीर ५.png"),
        ("Tamil", "விடுமுறை படங்கள்.jpg"),
        ("Thai", "ภาพถ่ายที่ทะเล.jpg"),
        ("Chinese, simple", "里斯本的夜晚 照片.jpg"),
        ("Chinese, trad.", "臺灣國慶煙火.jpg"),
        ("Japanese", "リスボンの夜 写真.jpg"),
        ("Korean", "리스본의 밤.jpg"),
        ("Greek, Cyrillic", "Λισαβόνα Лиссабон.jpg"),
        ("Vietnamese", "Kỳ nghỉ ở Đà Nẵng.jpg"),
        ("Emoji", "Beach 🏖️ party 🎉.jpg"),
        ("Emoji, joined", "👨‍👩‍👧 👍🏽 🇵🇹 ❤️.png"),
        ("Decomposed", "Cafe\u{301} Mu\u{308}nchen.jpg"),
    ];
    let start = ui.max_rect().min;
    let columns = [0.0, 120.0, 380.0, 580.0];
    let put = |ui: &mut Ui, x: usize, y: f32, add: &mut dyn FnMut(&mut Ui)| {
        let min = start + vec2(columns[x], y);
        let rect = Rect::from_min_size(min, vec2(240.0, 28.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| add(ui));
    };
    let titles = ["Script", "Kit, 14 px", "Kit, cut at 110", "egui"];
    for (x, title) in titles.into_iter().enumerate() {
        put(ui, x, 0.0, &mut |ui| heading(ui, title));
    }
    for (index, (script, name)) in NAMES.iter().enumerate() {
        let y = 32.0 + 32.0 * index as f32;
        put(ui, 0, y, &mut |ui| heading(ui, script));
        put(ui, 1, y, &mut |ui| {
            ui.add(NameLabel::new(name).style(TextStyle::Body));
        });
        put(ui, 2, y, &mut |ui| {
            let label = NameLabel::new(name).style(TextStyle::Body);
            ui.add(label.width(110.0));
        });
        put(ui, 3, y, &mut |ui| {
            ui.label(RichText::new(*name));
        });
    }
}
