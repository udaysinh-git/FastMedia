use egui::{
    Align, Align2, Frame, Id, Layout, Margin, Rect, Response, Role, Sense, StrokeKind, TextEdit,
    Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use super::line::{field_border, was_hovered};
use super::{Menu, MenuEntry, Preview, Reply, Text, accent, focus_ring, shows_focus, state};
use crate::theme::{
    ControlKind, ControlState, TextRole, TextStyle, Theme, icon, radius, size, space, surface,
};

/// A line of text that the user types, with its name above and what is wrong with it below.
#[must_use = "call show"]
pub struct TextField<'a> {
    id: Id,
    name: &'a str,
    text: &'a mut String,
    hint: &'a str,
    error: Option<&'a str>,
    password: bool,
    label: bool,
    width: f32,
    preview: Preview,
}

/// Width of a choice without its label, as on the settings page.
pub(super) const CHOICE: f32 = 220.0;

impl<'a> TextField<'a> {
    /// `id` keeps the cursor and lets the caller give the field the focus.
    pub fn new(id: Id, name: &'a str, text: &'a mut String) -> Self {
        Self {
            id,
            name,
            text,
            hint: "",
            error: None,
            password: false,
            label: true,
            width: f32::INFINITY,
            preview: Preview::Live,
        }
    }

    /// Shown while the field is empty.
    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = hint;
        self
    }

    pub fn error(mut self, error: Option<&'a str>) -> Self {
        self.error = error;
        self
    }

    /// Shows dots. The text cannot be copied.
    pub fn password(mut self) -> Self {
        self.password = true;
        self
    }

    /// Without the name above, which only screen readers get then. For a row that has it already.
    pub fn without_label(mut self) -> Self {
        self.label = false;
        self
    }

    /// Otherwise it takes the space there is.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// The response is that of the line. It loses the focus on Enter.
    pub fn show(self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let room = vec2(self.width.min(ui.available_width()), theme.control_height());
        // From top to bottom also where the controls of a row go from right to left.
        ui.allocate_ui_with_layout(room, Layout::top_down(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = space::S4;
            let label = self.label.then(|| label(ui, self.name));
            let hovered = self.preview == Preview::Hover || was_hovered(ui, self.id);
            let border = field_border(&theme, &color, self.error.is_some(), hovered);
            // The line of text decides the height, so the rest of a control goes around it.
            let above = (theme.control_height() - TextStyle::Body.line_height()) / 2.0;
            let above = (above - theme.line_width()).round() as i8;
            let left = (space::S8 - theme.line_width()).round();
            let frame = Frame::NONE
                .fill(color.window)
                .stroke(border)
                .corner_radius(radius::CONTROL)
                .inner_margin(Margin::symmetric(left as i8, above));
            let hint = egui::RichText::new(self.hint)
                .font(TextStyle::Body.font())
                .color(color.text_muted);
            let edit = TextEdit::singleline(self.text)
                .id(self.id)
                .font(TextStyle::Body.font())
                .text_color(color.text)
                .hint_text(hint)
                .align(Align2::LEFT_CENTER)
                .password(self.password)
                .frame(frame)
                .desired_width(f32::INFINITY)
                .min_size(vec2(0.0, theme.control_height()));
            let response = ui.add(edit);
            let response = match label {
                Some(label) => response.labelled_by(label.id),
                None => response.accessible_name(self.name),
            };
            if response.has_focus() || self.preview == Preview::Focus {
                focus_ring(ui, response.rect, accent(ui));
            }
            if let Some(error) = self.error {
                let error = Text::new(error)
                    .style(TextStyle::Small)
                    .role(TextRole::Danger);
                ui.add(error.wrap());
            }
            response
        })
        .inner
    }
}

/// One of a few choices, with its name above. The others are in a menu.
#[must_use = "call show"]
pub struct Select<'a> {
    name: &'a str,
    choices: &'a [&'a str],
    chosen: usize,
    label: bool,
    width: Option<f32>,
    preview: Preview,
}

/// With more choices than this, the menu has a field that narrows them down.
const FILTER_FROM: usize = 8;

impl<'a> Select<'a> {
    pub fn new(name: &'a str, choices: &'a [&'a str], chosen: usize) -> Self {
        Self {
            name,
            choices,
            chosen,
            label: true,
            width: None,
            preview: Preview::Live,
        }
    }

    /// Without the name above, which only screen readers get then. It is 220 wide.
    pub fn without_label(mut self) -> Self {
        self.label = false;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    /// Returns the index of another choice, once.
    pub fn show(self, ui: &mut Ui) -> Option<usize> {
        self.pick(ui).value
    }

    /// Like [`Select::show`], with the response of the button.
    pub fn pick(self, ui: &mut Ui) -> Reply<usize> {
        if !self.label {
            return self.button(ui, self.width.unwrap_or(CHOICE));
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = space::S4;
            label(ui, self.name);
            let width = self.width.unwrap_or(f32::INFINITY);
            self.button(ui, width)
        })
        .inner
    }

    fn button(&self, ui: &mut Ui, width: f32) -> Reply<usize> {
        let text = self.choices.get(self.chosen).copied().unwrap_or_default();
        let response = face(ui, self.name, text, width, self.preview);
        let entry = |(index, choice): (usize, &&str)| {
            MenuEntry::item(index, *choice).checked(index == self.chosen)
        };
        let entries: Vec<_> = self.choices.iter().enumerate().map(entry).collect();
        let mut menu = Menu::button(&response).name(self.name);
        if self.choices.len() > FILTER_FROM {
            menu = menu.filter();
        }
        let picked = menu.show(&entries).copied();
        let value = picked.filter(|index| *index != self.chosen);
        Reply { response, value }
    }
}

fn label(ui: &mut Ui, name: &str) -> Response {
    let label = Text::new(name)
        .style(TextStyle::Small)
        .role(TextRole::Secondary);
    ui.add(label)
}

/// The closed form of a choice: its value and a caret that says that a menu opens.
pub(super) fn face(ui: &mut Ui, name: &str, text: &str, width: f32, preview: Preview) -> Response {
    let theme = Theme::of(ui.ctx());
    let size = vec2(width.min(ui.available_width()), theme.control_height());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::ComboBox, ui.is_enabled(), name);
        info.current_text_value = Some(text.to_owned());
        info
    });
    let state = state(&response, preview);
    let look = theme.control(surface(ui), ControlKind::Plain, state);
    let painter = ui.painter();
    painter.rect(
        rect,
        radius::CONTROL,
        look.fill,
        look.border,
        StrokeKind::Inside,
    );
    let room = rect.width() - space::S24 - size::ICON_ROW;
    let galley = painter.layout_job(TextStyle::Body.line(text, look.text, room));
    let at = pos2(
        rect.left() + space::S8,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(at, galley, look.text);
    let caret = pos2(
        rect.right() - space::S8 - size::ICON_ROW / 2.0,
        rect.center().y,
    );
    icon::CARET_DOWN.paint(painter, caret, size::ICON_ROW, look.icon);
    if shows_focus(&response, preview) {
        focus_ring(ui, rect, accent(ui));
    }
    response
}

/// A box with a mark and a text behind it. A click changes `on`.
pub fn check(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let theme = Theme::of(ui.ctx());
    let color = theme.on(surface(ui));
    let left = size::ICON_ROW + space::S8;
    let room = (ui.available_width() - left).max(0.0);
    let galley = ui
        .painter()
        .layout_job(TextStyle::Body.line(text, color.text, room));
    let size = vec2(left + galley.size().x, theme.row_height());
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, text));
    let square = Rect::from_center_size(
        pos2(rect.left() + size::ICON_ROW / 2.0, rect.center().y),
        vec2(size::ICON_ROW, size::ICON_ROW),
    );
    let kind = if *on {
        ControlKind::Primary
    } else {
        ControlKind::Plain
    };
    let state = match state(&response, Preview::Live) {
        ControlState::Pressed => ControlState::Hover,
        state => state,
    };
    let look = theme.control(surface(ui), kind, state);
    let painter = ui.painter();
    painter.rect(
        square,
        radius::COVER,
        look.fill,
        look.border,
        StrokeKind::Inside,
    );
    if *on {
        icon::CHECK.paint(painter, square.center(), space::S12, look.icon);
    }
    let at = pos2(rect.left() + left, rect.center().y - galley.size().y / 2.0);
    painter.galley(at, galley, color.text);
    if shows_focus(&response, Preview::Live) {
        focus_ring(ui, square, accent(ui));
    }
    response
}

/// Two parts of a form in one row. The first one takes `share` of the width.
pub fn side_by_side<L, R>(
    ui: &mut Ui,
    share: f32,
    left: impl FnOnce(&mut Ui) -> L,
    right: impl FnOnce(&mut Ui) -> R,
) -> (L, R) {
    let room = ui.available_rect_before_wrap();
    let middle = room.left() + ((room.width() - space::S12) * share).floor();
    let part = |ui: &mut Ui, from: f32, to: f32, name: &str| {
        let rect = Rect::from_min_max(pos2(from, room.top()), pos2(to, room.bottom()));
        ui.new_child(UiBuilder::new().max_rect(rect).id_salt(name))
    };
    let mut first = part(ui, room.left(), middle, "left");
    let left = left(&mut first);
    let mut second = part(ui, middle + space::S12, room.right(), "right");
    let right = right(&mut second);
    let used = first.min_rect().union(second.min_rect());
    ui.allocate_rect(used, Sense::hover());
    (left, right)
}

#[cfg(test)]
mod tests {
    use egui::Key;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    #[derive(Default)]
    struct State {
        text: String,
        entered: bool,
        chosen: usize,
        on: bool,
    }

    fn harness() -> Harness<'static, State> {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, state: &mut State| {
                    let id = Id::unique("host");
                    let field = TextField::new(id, "Host", &mut state.text);
                    let response = field.hint("nas.local").error(Some("Needed")).show(ui);
                    let enter = ui.input(|input| input.key_pressed(Key::Enter));
                    state.entered |= response.lost_focus() && enter;
                    let choices = ["copyparty", "SFTP"];
                    if let Some(index) = Select::new("Type", &choices, state.chosen).show(ui) {
                        state.chosen = index;
                    }
                    check(ui, &mut state.on, "HTTPS");
                },
                State::default(),
            );
        harness.run();
        harness
    }

    #[test]
    fn a_field_takes_text_and_enter() {
        let mut harness = harness();
        harness.get_by_label("Host").focus();
        harness.run();
        harness.get_by_label("Host").type_text("nas");
        harness.run();
        assert_eq!(harness.state().text, "nas");
        harness.key_press(Key::Enter);
        harness.run();
        assert!(harness.state().entered);
    }

    #[test]
    fn a_choice_and_a_check_follow_the_pointer() {
        let mut harness = harness();
        harness
            .get_by_role_and_label(Role::ComboBox, "Type")
            .click();
        harness.run();
        harness.get_by_label("SFTP").click();
        harness.run();
        assert_eq!(harness.state().chosen, 1);
        harness.get_by_label("HTTPS").click();
        harness.run();
        assert!(harness.state().on);
    }

    fn bare(show: impl FnMut(&mut Ui, &mut State) + 'static) -> Harness<'static, State> {
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(show, State::default());
        harness.run();
        harness
    }

    #[test]
    fn controls_without_a_label_keep_their_names() {
        let mut harness = bare(|ui, state| {
            // As in a row, where the control stands at the right.
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let field = TextField::new(Id::unique("bare"), "Filter", &mut state.text);
                field.without_label().width(200.0).show(ui);
                let choices = ["Name", "Size"];
                let select = Select::new("Sort by", &choices, state.chosen);
                if let Some(index) = select.without_label().show(ui) {
                    state.chosen = index;
                }
            });
        });
        let select = harness.get_by_label("Sort by");
        assert_eq!(select.rect().width(), CHOICE);
        assert_eq!(harness.get_by_label("Filter").rect().width(), 200.0);
        select.click();
        harness.run();
        harness.get_by_label("Size").click();
        harness.run();
        assert_eq!(harness.state().chosen, 1);
    }

    #[test]
    fn a_long_choice_is_narrowed_down_by_typing() {
        let mut harness = bare(|ui, state| {
            let choices = [
                "Czech",
                "Danish",
                "Dutch",
                "English",
                "French",
                "German",
                "Greek",
                "Swiss German",
                "Polish",
            ];
            let select = Select::new("Language", &choices, state.chosen).without_label();
            state.chosen = select.show(ui).unwrap_or(state.chosen);
        });
        harness.get_by_label("Language").click();
        harness.run();
        let field = harness.get_by_role(Role::TextInput);
        assert!(field.is_focused());
        field.type_text("ger");
        harness.run();
        assert!(harness.query_by_label("Czech").is_none());
        assert!(harness.query_by_label("Swiss German").is_some());
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(harness.state().chosen, 5);
        assert!(harness.query_by_label("Swiss German").is_none());
    }
}
