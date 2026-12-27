use egui::{
    Frame, Id, Margin, Rect, Response, Role, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

use super::{Menu, MenuEntry, Preview, Text, accent, focus_ring, shows_focus, state};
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
}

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

    /// The response is that of the line. It loses the focus on Enter.
    pub fn show(self, ui: &mut Ui) -> Response {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = space::S4;
            let label = Text::new(self.name)
                .style(TextStyle::Small)
                .role(TextRole::Secondary);
            let label = ui.add(label);
            let border = match self.error {
                Some(_) => color.danger,
                None => color.line_strong,
            };
            // The line of text decides the height, so the rest of a control goes around it.
            let above = (theme.control_height() - TextStyle::Body.line_height()) / 2.0;
            let above = (above - theme.line_width()).round() as i8;
            let frame = Frame::NONE
                .fill(color.window)
                .stroke(Stroke::new(theme.line_width(), border))
                .corner_radius(radius::CONTROL)
                .inner_margin(Margin::symmetric(space::S8 as i8, above));
            let hint = egui::RichText::new(self.hint)
                .font(TextStyle::Body.font())
                .color(color.text_muted);
            let edit = TextEdit::singleline(self.text)
                .id(self.id)
                .font(TextStyle::Body.font())
                .text_color(color.text)
                .hint_text(hint)
                .password(self.password)
                .frame(frame)
                .desired_width(f32::INFINITY)
                .min_size(vec2(0.0, theme.control_height()));
            let response = ui.add(edit).labelled_by(label.id);
            if response.has_focus() {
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
}

impl<'a> Select<'a> {
    pub fn new(name: &'a str, choices: &'a [&'a str], chosen: usize) -> Self {
        Self {
            name,
            choices,
            chosen,
        }
    }

    /// Returns the index of another choice, once.
    pub fn show(self, ui: &mut Ui) -> Option<usize> {
        let theme = Theme::of(ui.ctx());
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = space::S4;
            let label = Text::new(self.name)
                .style(TextStyle::Small)
                .role(TextRole::Secondary);
            ui.add(label);
            let size = vec2(ui.available_width(), theme.control_height());
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let text = self.choices.get(self.chosen).copied().unwrap_or_default();
            response.widget_info(|| {
                let mut info = WidgetInfo::labeled(Role::ComboBox, ui.is_enabled(), self.name);
                info.current_text_value = Some(text.to_owned());
                info
            });
            let look = theme.control(
                surface(ui),
                ControlKind::Plain,
                state(&response, Preview::Live),
            );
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
            if shows_focus(&response, Preview::Live) {
                focus_ring(ui, rect, accent(ui));
            }
            let entry = |(index, choice): (usize, &&str)| {
                MenuEntry::item(index, *choice).checked(index == self.chosen)
            };
            let entries: Vec<_> = self.choices.iter().enumerate().map(entry).collect();
            let picked = Menu::button(&response).name(self.name).show(&entries);
            picked.copied().filter(|index| *index != self.chosen)
        })
        .inner
    }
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
}
