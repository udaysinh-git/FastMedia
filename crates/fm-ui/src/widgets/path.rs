use egui::{Align, Layout, Role, Sense, Ui, UiBuilder, WidgetInfo, vec2};

use super::{Button, IconButton, Preview, Reply, tooltip};
use crate::t;
use crate::text::fit_name;
use crate::theme::{TextStyle, Theme, icon, size, space, surface};

/// A file or a folder that the user picks in the dialog of the system. The path is cut in the
/// middle and is not typed.
#[must_use = "call show"]
pub struct PathField<'a> {
    name: &'a str,
    path: &'a str,
    empty: &'a str,
    missing: bool,
    width: f32,
    preview: Preview,
}

/// What the user wants from a [`PathField`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathAction {
    /// Open the dialog of the system.
    Choose,
    /// Show it in the file manager.
    Open,
}

/// With both buttons.
const WIDTH: f32 = 360.0;

impl<'a> PathField<'a> {
    /// An empty path means that none is set.
    pub fn new(name: &'a str, path: &'a str) -> Self {
        Self {
            name,
            path,
            empty: "",
            missing: false,
            width: WIDTH,
            preview: Preview::Live,
        }
    }

    /// Stands there while no path is set, such as `The usual place`.
    pub fn empty(mut self, empty: &'a str) -> Self {
        self.empty = empty;
        self
    }

    /// There is nothing at this path now. It stays set, and shows as an error.
    pub fn missing(mut self, missing: bool) -> Self {
        self.missing = missing;
        self
    }

    /// The widest it may get, with its buttons.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// The response is that of the button that opens the dialog.
    pub fn show(self, ui: &mut Ui) -> Reply<PathAction> {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let style = TextStyle::Body;
        let height = theme.control_height();
        let choose = t!("kit-path-choose");
        let measure = |text: &str, style: TextStyle| {
            let job = style.line(text, color.text, f32::INFINITY);
            ui.painter().layout_job(job).size().x.ceil()
        };
        let set = !self.path.is_empty();
        let missing = set && self.missing;
        let mark = if missing {
            size::ICON_ROW + space::S8
        } else {
            0.0
        };
        let button = measure(&choose, TextStyle::BodyStrong) + 2.0 * space::S12;
        let buttons = button + space::S8 + if set { height + space::S4 } else { 0.0 };
        let room = self.width.min(ui.available_width()) - buttons - mark;
        let room = room.max(space::S48);
        let (text, cut) = if set {
            let fitted = fit_name(ui.ctx(), self.path, style, room);
            (fitted.text.to_string(), fitted.cut)
        } else {
            (self.empty.to_owned(), false)
        };
        let ink = if missing {
            color.danger
        } else if set {
            color.text
        } else {
            color.text_muted
        };
        let galley = ui.painter().layout_job(style.line(text, ink, room));
        let label = galley.size().x.ceil() + mark;
        let (rect, _) = ui.allocate_exact_size(vec2(label + buttons, height), Sense::hover());

        let mut place = rect;
        place.max.x = place.min.x + label;
        let shown = ui.interact(
            place,
            ui.unique_id().with(("path", self.name)),
            Sense::hover(),
        );
        shown.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Label, ui.is_enabled(), self.path);
            info.current_text_value = Some(if set { self.path } else { self.empty }.to_owned());
            info
        });
        let painter = ui.painter();
        if missing {
            let center = place.left_center() + vec2(size::ICON_ROW / 2.0, 0.0);
            icon::WARNING.paint(painter, center, size::ICON_ROW, ink);
        }
        let at = place.left_center() + vec2(mark, -galley.size().y / 2.0);
        painter.galley(at, galley, ink);
        if missing {
            tooltip(&shown, &t!("kit-path-missing", path = self.path), None);
        } else if cut {
            tooltip(&shown, self.path, None);
        }

        let layout = Layout::right_to_left(Align::Center);
        let mut ends = ui.new_child(
            UiBuilder::new()
                .id_salt("buttons")
                .max_rect(rect)
                .layout(layout),
        );
        ends.spacing_mut().item_spacing.x = space::S4;
        let title = format!("{}: {choose}", self.name);
        let button = Button::new(&choose).preview(self.preview);
        let response = ends.add(button).accessible_name(title);
        let mut value = response.clicked().then_some(PathAction::Choose);
        if set {
            let open = t!("kit-path-open");
            let button = IconButton::new(icon::ARROW_SQUARE_OUT, &open);
            // What is not there cannot be shown.
            if ends.add_enabled(!missing, button).clicked() {
                value = Some(PathAction::Open);
            }
        }
        Reply { response, value }
    }
}

#[cfg(test)]
mod tests {
    use egui::Key;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    fn harness(path: &'static str, missing: bool) -> Harness<'static, Vec<PathAction>> {
        Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                move |ui, got: &mut Vec<PathAction>| {
                    let field = PathField::new("Frames", path).empty("The usual place");
                    got.extend(field.missing(missing).show(ui).value);
                },
                Vec::new(),
            )
    }

    #[test]
    fn both_buttons_work_with_the_pointer_and_the_keys() {
        let mut harness = harness("D:/Pictures/FastMedia", false);
        harness.get_by_label("Show in the file manager").click();
        harness.run();
        harness.get_by_label("Frames: Choose").focus();
        harness.run();
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(*harness.state(), [PathAction::Open, PathAction::Choose]);
    }

    #[test]
    fn a_missing_folder_can_only_be_replaced() {
        let mut harness = harness("E:/Old", true);
        harness.get_by_label("Show in the file manager").click();
        harness.run();
        assert!(harness.state().is_empty());
        harness.get_by_label("Frames: Choose").click();
        harness.run();
        assert_eq!(*harness.state(), [PathAction::Choose]);
    }
}
