//! The palette: a field above a list of up to ten rows, over everything else in the window. It
//! knows no commands. The caller finds the rows for the text and does what the user has chosen.

use std::ops::Range;
use std::time::Duration;

use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::text_edit::TextEditState;
use egui::{
    Align, Align2, Area, Context, CornerRadius, EventFilter, Frame, Id, Key, Layout, Modifiers,
    Order, Pos2, Rect, Role, Sense, Stroke, TextEdit, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use crate::theme::{TextStyle, Theme, icon, radius, size, space};

const WIDTH: f32 = 560.0;
const TOP: f32 = 72.0;
const FIELD: f32 = 40.0;
const ROW: f32 = 32.0;
const ROWS: usize = 10;
/// Of the free room below the list and beside a narrow palette.
const MARGIN: f32 = space::S16;
/// A screen reader hears the number of rows when nobody has typed for this long.
const SAY_AFTER: f64 = 0.3;

/// What stands at the right of a row.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum RowEnd {
    #[default]
    Nothing,
    Key(String),
    Value(String),
    /// Why it cannot run.
    Reason(String),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PaletteRow {
    pub title: String,
    /// The bytes of the title that the typed text has found.
    pub lit: Vec<Range<usize>>,
    /// Where it belongs, when that is somewhere else.
    pub place: Option<String>,
    pub end: RowEnd,
    /// It leads to a list of choices.
    pub opens: bool,
    pub checked: bool,
    /// Can be chosen but not run.
    pub is_off: bool,
    /// A line above it begins another part.
    pub line: bool,
}

/// What the user does with a row, by its index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaletteAct {
    /// `stays` leaves the palette open.
    Run {
        row: usize,
        stays: bool,
    },
    /// Right at the end of the text.
    Into(usize),
    /// Backspace in an empty field.
    Out,
    /// Alt and Enter.
    Keys(usize),
    Close,
}

/// The palette of one window while it is open.
#[derive(Default)]
pub struct Palette {
    pub text: String,
    /// The row that Enter runs.
    pub chosen: usize,
    first: usize,
    pointer: Option<Pos2>,
    is_shown: bool,
    typed_at: f64,
    /// The part of a notch or of a finger that has not moved the list yet.
    scroll: f32,
}

/// The texts around the rows.
#[derive(Clone, Copy, Debug)]
pub struct PaletteTexts<'a> {
    /// For screen readers.
    pub name: &'a str,
    pub hint: &'a str,
    /// The command whose choices are listed.
    pub parent: Option<&'a str>,
    /// In place of rows.
    pub nothing: &'a str,
    /// The number of rows as a sentence.
    pub count: &'a str,
}

impl Palette {
    /// The field with the text, for the caller that gives the focus back.
    pub fn field() -> Id {
        Id::unique("palette field")
    }

    /// Another list stands below the field.
    pub fn renew(&mut self, text: &str) {
        self.text.clear();
        self.text.push_str(text);
        self.chosen = 0;
        self.first = 0;
        self.is_shown = false;
    }

    /// Runs inside a pass of egui. `rows` belong to the text of now, so ask for them again when the
    /// second value is true: the text has changed in this pass.
    pub fn show(
        &mut self,
        ctx: &Context,
        texts: PaletteTexts<'_>,
        rows: &[PaletteRow],
    ) -> (Option<PaletteAct>, bool) {
        let is_new = !std::mem::replace(&mut self.is_shown, true);
        let window = ctx.content_rect();
        let before = self.text.clone();
        let act = Area::new(Id::unique("palette"))
            .order(Order::Foreground)
            .fixed_pos(window.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                // Takes every click, so that nothing below gets one.
                let behind = ui.allocate_rect(window, Sense::click_and_drag());
                self.contents(ui, window, texts, rows, is_new, &behind)
            })
            .inner;
        if is_new {
            // egui hides an area that it has never seen until the next pass, which is this frame.
            ctx.request_discard("the palette is new");
        }
        let changed = before != self.text;
        if changed {
            self.chosen = 0;
            self.first = 0;
            self.typed_at = ctx.input(|input| input.time);
            ctx.request_repaint();
        }
        (act, changed)
    }

    fn contents(
        &mut self,
        ui: &mut Ui,
        window: Rect,
        texts: PaletteTexts<'_>,
        rows: &[PaletteRow],
        is_new: bool,
        behind: &egui::Response,
    ) -> Option<PaletteAct> {
        let theme = Theme::of(ui.ctx());
        let color = &theme.color;
        let line = theme.line_width();
        let row_height = theme.size(ROW);
        let width = WIDTH.min(window.width() - 2.0 * MARGIN);
        // A low window keeps more room for the rows.
        let top = TOP.min(window.height() / 8.0).round();
        let room = window.height() - top - FIELD - MARGIN;
        let most = ((room / row_height) as usize).clamp(1, ROWS);
        let shown = rows.len().clamp(1, most);
        let height = FIELD + line + shown as f32 * row_height + space::S4;
        let left = (window.center().x - width / 2.0).round();
        let whole = Rect::from_min_size(pos2(left, top), vec2(width, height));

        let mut act = self.keys(ui, rows, most, whole);
        if behind.clicked() || behind.secondary_clicked() {
            let at = behind.interact_pointer_pos();
            if at.is_some_and(|at| !whole.contains(at)) {
                act = Some(PaletteAct::Close);
            }
        }

        let frame = theme.raised(0.0);
        ui.painter().add(
            frame
                .shadow
                .as_shape(whole, CornerRadius::same(radius::FLOAT as u8)),
        );
        ui.painter().rect(
            whole,
            radius::FLOAT,
            color.raised,
            frame.stroke,
            egui::StrokeKind::Inside,
        );
        self.field_line(ui, &theme, whole, texts, is_new);
        let below = whole.top() + FIELD;
        ui.painter().hline(
            whole.x_range(),
            below + line / 2.0,
            Stroke::new(line, color.line),
        );
        let list = Rect::from_min_max(pos2(whole.left(), below + line), whole.max);
        if rows.is_empty() {
            let job = TextStyle::Body.line(texts.nothing, color.text_muted, width - space::S24);
            let galley = ui.painter().layout_job(job);
            let at = pos2(
                list.left() + space::S12,
                list.top() + (row_height - galley.size().y) / 2.0,
            );
            ui.painter().galley(at, galley, color.text_muted);
        }
        let pointer = ui.input(|input| input.pointer.latest_pos());
        // A list that appears under a resting pointer keeps its first row.
        let moved = self.pointer.is_some() && pointer != self.pointer;
        self.pointer = pointer;
        for (at, row) in rows.iter().enumerate().skip(self.first).take(most) {
            let y = list.top() + (at - self.first) as f32 * row_height;
            let place = Rect::from_min_size(pos2(list.left(), y), vec2(width, row_height));
            let response = ui.interact(place, behind.id.with(at), Sense::CLICK);
            if response.hovered() && moved {
                self.chosen = at;
            }
            let is_chosen = at == self.chosen;
            response.widget_info(|| {
                let name = spoken(row, at, rows.len());
                WidgetInfo::selected(Role::ListBoxOption, !row.is_off, is_chosen, name)
            });
            paint(ui, &theme, place, row, is_chosen);
            if response.clicked() {
                self.chosen = at;
                let stays = ui.input(|input| input.modifiers.command);
                act = Some(PaletteAct::Run { row: at, stays });
            }
        }
        if rows.len() > shown {
            // Where the list is. The wheel and the keys move it.
            let way = list.shrink2(vec2(space::S2, space::S4));
            let part = shown as f32 / rows.len() as f32;
            let length = (way.height() * part).max(space::S16);
            let free = way.height() - length;
            let from = self.first as f32 / (rows.len() - shown) as f32;
            let bar = Rect::from_min_size(
                pos2(way.right() - space::S4, way.top() + free * from),
                vec2(space::S4, length),
            );
            ui.painter().rect_filled(bar, space::S2, color.line_strong);
        }
        self.say(ui, texts.count, whole);
        act
    }

    /// Takes the keys of the list out of the input before the field sees them.
    fn keys(
        &mut self,
        ui: &Ui,
        rows: &[PaletteRow],
        most: usize,
        whole: Rect,
    ) -> Option<PaletteAct> {
        let len = rows.len();
        self.chosen = self.chosen.min(len.saturating_sub(1));
        let cursor = TextEditState::load(ui.ctx(), Self::field())
            .and_then(|state| state.cursor.char_range())
            .map_or(0, |range| usize::from(range.primary.index));
        let at_end = cursor >= self.text.chars().count();
        let is_over = ui.rect_contains_pointer(whole);
        let (mut act, mut step, mut wheel) = (None, 0_isize, 0.0);
        ui.input_mut(|input| {
            let mut pressed = |mods, key| input.count_and_consume_key(mods, key);
            let none = Modifiers::NONE;
            // The longer ones first, since egui lets more modifiers pass.
            if pressed(Modifiers::ALT, Key::Enter) > 0 {
                act = Some(PaletteAct::Keys(self.chosen));
            } else if pressed(Modifiers::COMMAND, Key::Enter) > 0 {
                act = Some(PaletteAct::Run {
                    row: self.chosen,
                    stays: true,
                });
            } else if pressed(none, Key::Enter) > 0 {
                act = Some(PaletteAct::Run {
                    row: self.chosen,
                    stays: false,
                });
            }
            if pressed(none, Key::Escape) > 0 {
                act = Some(PaletteAct::Close);
            }
            if self.text.is_empty() && pressed(none, Key::Backspace) > 0 {
                act = Some(PaletteAct::Out);
            }
            if len > 0 {
                let len = len as isize;
                let chosen = self.chosen as isize;
                let around =
                    pressed(none, Key::ArrowDown) as isize - pressed(none, Key::ArrowUp) as isize;
                let page =
                    pressed(none, Key::PageDown) as isize - pressed(none, Key::PageUp) as isize;
                let to = (chosen + around).rem_euclid(len);
                step = (to + page * ROWS as isize).clamp(0, len - 1) - chosen;
            }
            if at_end
                && let Some(row) = rows.get(self.chosen)
                && row.opens
                && pressed(none, Key::ArrowRight) > 0
            {
                act = Some(PaletteAct::Into(self.chosen));
            }
            pressed(none, Key::Tab);
            pressed(Modifiers::SHIFT, Key::Tab);
            if is_over {
                wheel = input.smooth_scroll_delta().y;
            }
        });
        let last = len.saturating_sub(most);
        if step != 0 {
            self.chosen = self.chosen.saturating_add_signed(step);
            if self.chosen < self.first {
                self.first = self.chosen;
            } else if self.chosen >= self.first + most {
                self.first = self.chosen + 1 - most;
            }
        } else if wheel != 0.0 {
            self.scroll -= wheel / ROW;
            let whole = self.scroll.trunc();
            self.scroll -= whole;
            self.first = self.first.saturating_add_signed(whole as isize);
        }
        self.first = self.first.min(last);
        act
    }

    fn field_line(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        whole: Rect,
        texts: PaletteTexts<'_>,
        is_new: bool,
    ) {
        let color = &theme.color;
        let middle = whole.top() + FIELD / 2.0;
        let mut left = whole.left() + space::S12;
        let at = pos2(left + size::ICON_ROW / 2.0, middle);
        icon::CARET_RIGHT.paint(ui.painter(), at, size::ICON_ROW, color.text_secondary);
        left += size::ICON_ROW + space::S8;
        if let Some(parent) = texts.parent {
            let job = TextStyle::Body.line(parent, color.text_secondary, whole.width() / 2.0);
            let galley = ui.painter().layout_job(job);
            let at = pos2(left, middle - galley.size().y / 2.0);
            left += galley.size().x + space::S12;
            ui.painter().galley(at, galley, color.text_secondary);
        }
        let place = Rect::from_min_max(
            pos2(left, whole.top()),
            pos2(whole.right() - space::S12, whole.top() + FIELD),
        );
        let id = Self::field();
        let hint = egui::RichText::new(texts.hint)
            .font(TextStyle::Body.font())
            .color(color.text_muted);
        let builder = UiBuilder::new()
            .max_rect(place)
            .id_salt("palette field")
            .layout(Layout::left_to_right(Align::Center));
        let mut child = ui.new_child(builder);
        let edit = TextEdit::singleline(&mut self.text)
            .id(id)
            .font(TextStyle::Body.font())
            .text_color(color.text)
            .hint_text(hint)
            .align(Align2::LEFT_CENTER)
            .event_filter(EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            })
            .frame(Frame::NONE)
            .desired_width(place.width())
            // egui makes a field as high as a button, with the text at its bottom.
            .min_size(place.size());
        let response = child.add(edit).accessible_name(texts.name);
        if is_new {
            // The text that a command has brought stays when the user goes on typing.
            let end = CCursorRange::one(CCursor::new(self.text.chars().count()));
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(end));
            state.store(ui.ctx(), id);
        }
        if !response.has_focus() {
            response.request_focus();
        }
    }

    fn say(&self, ui: &Ui, count: &str, whole: Rect) {
        let now = ui.input(|input| input.time);
        let rest = self.typed_at + SAY_AFTER - now;
        if rest > 0.0 {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(rest));
            return;
        }
        let id = Self::field().with("count");
        let response = ui.interact(whole, id, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, count));
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_live(egui::accesskit::Live::Polite);
        });
    }
}

/// `Show subtitles, V, 1 of 6`
fn spoken(row: &PaletteRow, at: usize, len: usize) -> String {
    let mut parts = vec![row.title.clone()];
    parts.extend(row.place.clone());
    if let RowEnd::Key(text) | RowEnd::Value(text) | RowEnd::Reason(text) = &row.end {
        parts.push(text.clone());
    }
    parts.push(format!("{} / {len}", at + 1));
    parts.join(", ")
}

fn paint(ui: &Ui, theme: &Theme, place: Rect, row: &PaletteRow, is_chosen: bool) {
    let color = &theme.color;
    let painter = ui.painter();
    if is_chosen {
        let back = place.shrink2(vec2(space::S4, 0.0));
        painter.rect_filled(back, radius::CONTROL, color.pressed);
    }
    if row.line {
        let stroke = Stroke::new(theme.line_width(), color.line);
        painter.hline(place.x_range(), place.top(), stroke);
    }
    // The weak ink cannot be read on the chosen row.
    let weak = if is_chosen {
        color.text_secondary
    } else {
        color.text_muted
    };
    let middle = place.center().y;
    let mut right = place.right() - space::S12;
    if row.opens {
        let at = pos2(right - size::ICON_ROW / 2.0, middle);
        icon::CARET_RIGHT.paint(painter, at, size::ICON_ROW, color.text_secondary);
        right -= size::ICON_ROW + space::S4;
    }
    let half = place.width() / 2.0;
    let mut end = |text: &str, style: TextStyle, ink| {
        let galley = painter.layout_job(style.line(text, ink, half));
        right -= galley.size().x;
        let at = pos2(right, middle - galley.size().y / 2.0);
        painter.galley(at, galley, ink);
        right -= space::S12;
    };
    match &row.end {
        RowEnd::Nothing => {}
        RowEnd::Key(text) | RowEnd::Value(text) => {
            end(text, TextStyle::Figure, color.text_secondary);
        }
        RowEnd::Reason(text) => end(text, TextStyle::Small, weak),
    }
    let mut left = place.left() + space::S12;
    if row.checked {
        let at = pos2(left + size::ICON_ROW / 2.0, middle);
        icon::CHECK.paint(painter, at, size::ICON_ROW, color.text);
    }
    left += size::ICON_ROW + space::S8;
    let galley = painter.layout_job(title(row, color, weak, right - left));
    let used = galley.size();
    painter.galley(pos2(left, middle - used.y / 2.0), galley, color.text);
    if let Some(place) = &row.place {
        let left = left + used.x + space::S12;
        if right - left > space::S48 {
            let galley = painter.layout_job(TextStyle::Small.line(place, weak, right - left));
            let at = pos2(left, middle - galley.size().y / 2.0);
            painter.galley(at, galley, weak);
        }
    }
}

/// The letters that were found are brighter than the others.
fn title(
    row: &PaletteRow,
    color: &crate::theme::Colors,
    weak: egui::Color32,
    width: f32,
) -> LayoutJob {
    let rest = match (row.is_off, row.lit.is_empty()) {
        (true, _) => weak,
        (false, true) => color.text,
        (false, false) => color.text_secondary,
    };
    let lit = if row.is_off {
        color.text_secondary
    } else {
        color.text
    };
    let mut job = TextStyle::Body.line("", rest, width.max(1.0));
    let format = job.sections.first().map(|section| section.format.clone());
    let format = format.unwrap_or_default();
    job.sections.clear();
    let mut add = |range: Range<usize>, color| {
        if let Some(part) = row.title.get(range).filter(|part| !part.is_empty()) {
            let mut format = format.clone();
            format.color = color;
            job.append(part, 0.0, format);
        }
    };
    let mut at = 0;
    for range in &row.lit {
        add(at..range.start, rest);
        add(range.clone(), lit);
        at = range.end;
    }
    add(at..row.title.len(), rest);
    job
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;

    use super::*;
    use crate::theme::install_bundled_fonts;

    #[derive(Default)]
    struct State {
        palette: Palette,
        acts: Vec<PaletteAct>,
    }

    fn harness() -> Harness<'static, State> {
        let rows: Vec<_> = (0..14)
            .map(|at| PaletteRow {
                title: format!("Row {at}"),
                opens: at == 1,
                ..PaletteRow::default()
            })
            .collect();
        let mut harness = Harness::builder()
            .with_size([800.0, 600.0])
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                move |ui, state: &mut State| {
                    let texts = PaletteTexts {
                        name: "Commands",
                        hint: "",
                        parent: None,
                        nothing: "Nothing",
                        count: "14 rows",
                    };
                    let (act, _) = state.palette.show(ui.ctx(), texts, &rows);
                    state.acts.extend(act);
                },
                State::default(),
            );
        harness.run_steps(3);
        harness
    }

    fn press(harness: &mut Harness<'static, State>, mods: Modifiers, key: Key) {
        harness.key_press_modifiers(mods, key);
        harness.run_steps(2);
    }

    #[test]
    fn the_keys_move_run_and_close() {
        let mut harness = harness();
        press(&mut harness, Modifiers::NONE, Key::ArrowUp);
        assert_eq!(harness.state().palette.chosen, 13);
        assert_eq!(harness.state().palette.first, 4);
        press(&mut harness, Modifiers::NONE, Key::ArrowDown);
        assert_eq!(harness.state().palette.chosen, 0);
        press(&mut harness, Modifiers::NONE, Key::PageDown);
        assert_eq!(harness.state().palette.chosen, 10);
        press(&mut harness, Modifiers::NONE, Key::PageUp);
        press(&mut harness, Modifiers::NONE, Key::ArrowDown);
        press(&mut harness, Modifiers::NONE, Key::ArrowRight);
        press(&mut harness, Modifiers::NONE, Key::Enter);
        press(&mut harness, Modifiers::COMMAND, Key::Enter);
        press(&mut harness, Modifiers::ALT, Key::Enter);
        press(&mut harness, Modifiers::NONE, Key::Backspace);
        press(&mut harness, Modifiers::NONE, Key::Escape);
        let run = |stays| PaletteAct::Run { row: 1, stays };
        let expected = [
            PaletteAct::Into(1),
            run(false),
            run(true),
            PaletteAct::Keys(1),
            PaletteAct::Out,
            PaletteAct::Close,
        ];
        assert_eq!(harness.state().acts, expected);
    }

    #[test]
    fn typing_starts_again_at_the_first_row() {
        let mut harness = harness();
        press(&mut harness, Modifiers::NONE, Key::ArrowDown);
        harness.event(egui::Event::Text("zoom".into()));
        harness.run_steps(2);
        assert_eq!(harness.state().palette.text, "zoom");
        assert_eq!(harness.state().palette.chosen, 0);
    }
}
