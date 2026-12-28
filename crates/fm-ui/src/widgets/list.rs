use egui::style::ScrollAnimation;
use egui::{
    CursorIcon, EventFilter, Key, Modifiers, Rect, Response, Role, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use fm_motion::{Animated, MotionMode, Rest, Step, tokens};

use super::{Button, Preview, accent, focus_ring, presses, shows_focus, tooltip};
use crate::t;
use crate::theme::{
    ControlKind, ControlState, TextStyle, Theme, icon, radius, size, space, surface,
};

/// A list that the user puts together: languages in the order of their use, folders, programs.
/// The caller owns the entries and does what the reply says.
///
/// Up and Down choose a row, Alt with them moves it, Delete removes it. Rows can be dragged. The
/// other rows slide out of the way with the steps of the caller, see [`OrderedList::step`].
#[must_use = "call show"]
pub struct OrderedList<'a> {
    name: &'a str,
    items: &'a [String],
    add: &'a str,
    empty: &'a str,
    ordered: bool,
    editable: bool,
    most: usize,
    width: f32,
    step: Step,
    preview: Preview,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListAction {
    /// The button below the list.
    Add,
    /// Enter or a double click on a row of an editable list.
    Edit(usize),
    Remove(usize),
    /// Take the entry out at `from` and put it back in, so that it has the index `to`.
    Move {
        from: usize,
        to: usize,
    },
}

/// What came out of one pass of an [`OrderedList`].
pub struct ListReply {
    /// That of the rows, for the focus.
    pub response: Response,
    pub action: Option<ListAction>,
    /// Rows still slide, so another frame with a new step is needed. It has been asked for.
    pub moving: bool,
}

/// Rows before it scrolls.
const ROWS: usize = 6;
const WIDTH: f32 = 320.0;

#[derive(Clone, Default)]
struct State {
    current: usize,
    held: Option<Held>,
    /// How far each row is drawn from its place.
    offsets: Vec<Animated>,
}

/// The row under the pointer while it is dragged.
#[derive(Clone, Copy)]
struct Held {
    from: usize,
    to: usize,
    /// From the top of the row to the pointer.
    grip: f32,
}

impl<'a> OrderedList<'a> {
    /// `add` is the text of the button below.
    pub fn new(name: &'a str, items: &'a [String], add: &'a str) -> Self {
        Self {
            name,
            items,
            add,
            empty: "",
            ordered: true,
            editable: false,
            most: usize::MAX,
            width: WIDTH,
            // Without a clock every row is at its place at once.
            step: Step {
                dt: 0.0,
                mode: MotionMode::Off,
            },
            preview: Preview::Live,
        }
    }

    /// Stands in a list without entries.
    pub fn empty(mut self, empty: &'a str) -> Self {
        self.empty = empty;
        self
    }

    /// The order means nothing: no numbers, and rows do not move.
    pub fn unordered(mut self) -> Self {
        self.ordered = false;
        self
    }

    /// Enter and a double click give [`ListAction::Edit`].
    pub fn editable(mut self) -> Self {
        self.editable = true;
        self
    }

    /// Nothing can be added from this number of entries on.
    pub fn most(mut self, most: usize) -> Self {
        self.most = most;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// The time of this frame, for the rows that make room.
    pub fn step(mut self, step: Step) -> Self {
        self.step = step;
        self
    }

    /// Hover shows on the second row, pressed shows it dragged.
    #[doc(hidden)]
    pub fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    pub fn show(self, ui: &mut Ui) -> ListReply {
        let theme = Theme::of(ui.ctx());
        let color = theme.on(surface(ui));
        let row = theme.row_height();
        let line = theme.line_width();
        let count = self.items.len();
        let width = self.width.min(ui.available_width());
        let shown = if count > ROWS {
            // A row cut in half shows that there are more.
            ROWS as f32 - 0.5
        } else {
            count.max(1) as f32
        };
        let frame = vec2(width, shown * row + 2.0 * line);
        let whole = vec2(width, frame.y + space::S8 + theme.control_height());
        let (rect, outer) = ui.allocate_exact_size(whole, Sense::hover());
        let frame = Rect::from_min_size(rect.min, frame);

        let id = outer.id.with("rows");
        let mut state: State = ui.data(|data| data.get_temp(id)).unwrap_or_default();
        if state.offsets.len() != count {
            // Entries came or went, so no movement is about the same rows.
            state.offsets = vec![Animated::new(0.0, tokens::REORDER); count];
            state.held = None;
        }
        state.current = state.current.min(count.saturating_sub(1));

        let response = ui.interact(frame, id, Sense::focusable_noninteractive());
        let mut action = None;
        let before = state.current;
        if response.has_focus() {
            action = self.keys(ui, &response, &mut state);
        }

        let border = Stroke::new(line, color.line_strong);
        ui.painter().rect(
            frame,
            radius::CONTROL,
            color.window,
            border,
            StrokeKind::Inside,
        );
        let inner = frame.shrink(line);
        if count == 0 {
            let job = TextStyle::Body.line(self.empty, color.text_muted, width - space::S16);
            let galley = ui.painter().layout_job(job);
            let at = inner.left_center() + vec2(space::S8, -galley.size().y / 2.0);
            ui.painter().galley(at, galley, color.text_muted);
        } else {
            let builder = UiBuilder::new().id_salt(id).max_rect(inner);
            let mut child = ui.new_child(builder);
            child.spacing_mut().item_spacing.y = 0.0;
            let scroll = ScrollArea::vertical()
                .max_height(inner.height())
                .auto_shrink(false);
            let current = match action {
                Some(ListAction::Move { to, .. }) => to,
                _ => state.current,
            };
            scroll.show(&mut child, |ui| {
                let size = vec2(ui.available_width(), row * count as f32);
                let (all, _) = ui.allocate_exact_size(size, Sense::hover());
                let chosen = self.rows(ui, &theme, all, &response, &mut state);
                action = action.or(chosen);
                if current != before {
                    ui.scroll_to_rect(place(all, row, current), None);
                }
            });
        }
        if shows_focus(&response, self.preview) {
            focus_ring(ui, frame, accent(ui));
        }

        let mut below = ui.new_child(UiBuilder::new().id_salt(outer.id.with("add")).max_rect(
            Rect::from_min_max(pos2(rect.left(), frame.bottom() + space::S8), rect.max),
        ));
        let add = Button::new(self.add).icon(icon::PLUS);
        if below.add_enabled(count < self.most, add).clicked() {
            action = Some(ListAction::Add);
        }

        if let Some(ListAction::Move { from, to }) = action {
            // Drawn at the old places once more. The caller has the new order in the next pass.
            reorder(&mut state.offsets, from, to, row);
            state.current = to;
        }
        let mut moving = false;
        for offset in &mut state.offsets {
            moving |= offset.step(self.step.movement(), Rest::PX);
        }
        if moving {
            ui.ctx().request_repaint();
        }
        if let Some(ListAction::Remove(_)) = action {
            response.request_focus();
        }
        let current = self.items.get(state.current);
        response.widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::ListBox, ui.is_enabled(), self.name);
            info.current_text_value = current.cloned();
            info
        });
        ui.data_mut(|data| data.insert_temp(id, state));
        ListReply {
            response,
            action,
            moving,
        }
    }

    fn keys(&self, ui: &Ui, response: &Response, state: &mut State) -> Option<ListAction> {
        ui.memory_mut(|memory| {
            let filter = EventFilter {
                vertical_arrows: true,
                ..Default::default()
            };
            memory.set_focus_lock_filter(response.id, filter);
        });
        let last = self.items.len().checked_sub(1)?;
        let current = state.current;
        let alt = |key| ui.input_mut(|input| input.count_and_consume_key(Modifiers::ALT, key));
        let to = (current + alt(Key::ArrowDown)).min(last);
        let to = to.saturating_sub(alt(Key::ArrowUp));
        if to != current && self.ordered {
            return Some(ListAction::Move { from: current, to });
        }
        if presses(ui, Key::Delete) + presses(ui, Key::Backspace) > 0 {
            return Some(ListAction::Remove(current));
        }
        if self.editable && presses(ui, Key::Enter) > 0 {
            return Some(ListAction::Edit(current));
        }
        let next = (current + presses(ui, Key::ArrowDown)).min(last);
        state.current = next.saturating_sub(presses(ui, Key::ArrowUp));
        if presses(ui, Key::Home) > 0 {
            state.current = 0;
        }
        if presses(ui, Key::End) > 0 {
            state.current = last;
        }
        None
    }

    fn rows(
        &self,
        ui: &mut Ui,
        theme: &Theme,
        all: Rect,
        list: &Response,
        state: &mut State,
    ) -> Option<ListAction> {
        let row = theme.row_height();
        let sense = if self.ordered {
            Sense::CLICK | Sense::DRAG
        } else {
            Sense::CLICK
        };
        let parts: Vec<Response> = (0..self.items.len())
            .map(|index| ui.interact(place(all, row, index), list.id.with(("row", index)), sense))
            .collect();
        let mut action = None;
        for (index, part) in parts.iter().enumerate() {
            if part.clicked() || part.drag_started() {
                state.current = index;
                list.request_focus();
            }
            if part.double_clicked() && self.editable {
                action = Some(ListAction::Edit(index));
            }
            if part.drag_started() {
                let origin = ui.input(|input| input.pointer.press_origin());
                let grip = origin.map_or(row / 2.0, |origin| origin.y - part.rect.top());
                let (from, to) = (index, index);
                state.held = Some(Held { from, to, grip });
            }
        }

        let mut top = None;
        if let Some(mut held) = state.held {
            top = Some(held.from);
            let given_up = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            if given_up {
                held.to = held.from;
            } else if let Some(pointer) = ui.input(|input| input.pointer.latest_pos()) {
                let highest = (all.bottom() - row).max(all.top());
                let y = (pointer.y - held.grip).clamp(all.top(), highest);
                held.to = ((y - all.top()) / row).round() as usize;
                // It hangs on the pointer without a delay.
                state.offsets[held.from].snap(y - parts[held.from].rect.top());
                let at = Rect::from_min_size(pos2(all.left(), y), vec2(all.width(), row));
                ui.scroll_to_rect_animation(at, None, ScrollAnimation::none());
            }
            ui.set_cursor_icon(CursorIcon::Grabbing);
            state.held = Some(held);
            for (index, offset) in state.offsets.iter_mut().enumerate() {
                if index == held.from {
                    continue;
                }
                offset.set_target(if held.from < index && index <= held.to {
                    -row
                } else if held.to <= index && index < held.from {
                    row
                } else {
                    0.0
                });
            }
            if given_up || !parts[held.from].dragged() {
                state.held = None;
                for offset in &mut state.offsets {
                    offset.set_target(0.0);
                }
                if held.from != held.to {
                    let (from, to) = (held.from, held.to);
                    action = Some(ListAction::Move { from, to });
                }
            }
        }

        // The one that moves lies over the others.
        let others = (0..parts.len()).filter(|index| Some(*index) != top);
        for index in others.chain(top) {
            let offset = state.offsets[index].value;
            let look = Row {
                index,
                at: parts[index].rect.translate(vec2(0.0, offset)),
                current: index == state.current && list.has_focus(),
                held: Some(index) == top || index == 1 && self.preview == Preview::Pressed,
            };
            if self.row(ui, theme, &parts[index], &look) {
                state.current = index;
                action = Some(ListAction::Remove(index));
            }
        }
        action
    }

    /// Draws one row and says whether its cross was pressed.
    fn row(&self, ui: &Ui, theme: &Theme, part: &Response, row: &Row) -> bool {
        let color = theme.on(surface(ui));
        let Some(text) = self.items.get(row.index) else {
            return false;
        };
        let hovered = part.contains_pointer() && ui.is_enabled()
            || row.index == 1 && self.preview == Preview::Hover;
        let state = if row.current || row.held {
            ControlState::Pressed
        } else if hovered {
            ControlState::Hover
        } else {
            ControlState::Rest
        };
        part.widget_info(|| {
            WidgetInfo::selected(Role::ListBoxOption, ui.is_enabled(), row.current, text)
        });
        let mut look = theme.control(surface(ui), ControlKind::Quiet, state);
        if row.held {
            look.border = Stroke::new(theme.line_width(), color.text_secondary);
        }
        let at = row.at;
        let painter = ui.painter();
        // The frame has round corners, so a filled row at its end needs them too.
        painter.rect(
            at,
            radius::CONTROL - theme.line_width().min(radius::COVER),
            look.fill,
            look.border,
            StrokeKind::Inside,
        );
        let mut left = at.left() + space::S8;
        if self.ordered {
            let number = (row.index + 1).to_string();
            let galley =
                painter.layout_job(TextStyle::Figure.line(number, color.text_secondary, SIDE));
            let top = at.center().y - galley.size().y / 2.0;
            painter.galley(pos2(left, top), galley, color.text_secondary);
            left += space::S16;
        }
        let cross = Rect::from_center_size(
            pos2(at.right() - space::S16, at.center().y),
            vec2(SIDE, at.height()),
        );
        let room = cross.left() - space::S4 - left;
        let galley = painter.layout_job(TextStyle::Body.line(text, look.text, room));
        let cut = galley.elided;
        let top = at.center().y - galley.size().y / 2.0;
        painter.galley(pos2(left, top), galley, look.text);
        if cut {
            tooltip(part, text, None);
        }
        if row.held {
            return false;
        }

        let button = ui.interact(cross, part.id.with("remove"), Sense::CLICK);
        let name = t!("kit-list-remove", name = text.as_str());
        button.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), &name));
        // Fingers have no hover that could bring it.
        if state != ControlState::Rest || at.height() >= size::TOUCH {
            let over = super::state(&button, Preview::Live);
            let ink = if over == ControlState::Rest {
                color.text_secondary
            } else {
                color.text
            };
            icon::X.paint(painter, cross.center(), size::ICON_ROW, ink);
        }
        button.clicked()
    }
}

/// How one row is drawn.
struct Row {
    index: usize,
    at: Rect,
    current: bool,
    held: bool,
}

/// Of the cross.
const SIDE: f32 = 24.0;

fn place(all: Rect, row: f32, index: usize) -> Rect {
    let top = all.top() + row * index as f32;
    Rect::from_min_size(pos2(all.left(), top), vec2(all.width(), row))
}

/// Gives every row its new index and leaves it where it is on screen, from where it slides home.
fn reorder(offsets: &mut Vec<Animated>, from: usize, to: usize, row: f32) {
    if from >= offsets.len() || to >= offsets.len() {
        return;
    }
    for (index, offset) in offsets.iter_mut().enumerate() {
        offset.value += index as f32 * row;
    }
    let moved = offsets.remove(from);
    offsets.insert(to, moved);
    for (index, offset) in offsets.iter_mut().enumerate() {
        offset.value -= index as f32 * row;
        offset.set_target(0.0);
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;

    struct Bench {
        items: Vec<String>,
        actions: Vec<ListAction>,
        passes: u32,
    }

    fn harness(count: usize) -> Harness<'static, Bench> {
        let names = ["Deutsch", "English", "Portugues", "Nederlands", "Polski"];
        let bench = Bench {
            items: names
                .iter()
                .cycle()
                .take(count)
                .map(|name| (*name).to_owned())
                .collect(),
            actions: Vec::new(),
            passes: 0,
        };
        let mut harness = Harness::builder()
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(200)
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                |ui, bench: &mut Bench| {
                    bench.passes += 1;
                    let list = OrderedList::new("Languages", &bench.items, "Add a language")
                        .editable()
                        .most(9)
                        .step(Step {
                            dt: 1.0 / 60.0,
                            mode: MotionMode::On,
                        });
                    let Some(action) = list.show(ui).action else {
                        return;
                    };
                    bench.actions.push(action);
                    match action {
                        ListAction::Move { from, to } => {
                            let item = bench.items.remove(from);
                            bench.items.insert(to, item);
                        }
                        ListAction::Remove(index) => {
                            bench.items.remove(index);
                        }
                        ListAction::Add | ListAction::Edit(_) => {}
                    }
                },
                bench,
            );
        harness.run();
        harness
    }

    #[test]
    fn the_keys_move_edit_and_remove() {
        let mut harness = harness(3);
        harness.key_press(Key::Tab);
        harness.run();
        harness.key_press(Key::ArrowDown);
        harness.run();
        harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
        harness.run();
        assert_eq!(harness.state().items, ["English", "Deutsch", "Portugues"]);
        harness.key_press(Key::Enter);
        harness.run();
        harness.key_press(Key::Delete);
        harness.run();
        assert_eq!(harness.state().items, ["Deutsch", "Portugues"]);
        let wanted = [
            ListAction::Move { from: 1, to: 0 },
            ListAction::Edit(0),
            ListAction::Remove(0),
        ];
        assert_eq!(harness.state().actions, wanted);
    }

    #[test]
    fn a_drag_moves_a_row_and_then_nothing_is_drawn() {
        let mut harness = harness(3);
        let from = harness.get_by_label("Deutsch").rect().center();
        let to = harness.get_by_label("Portugues").rect().center();
        harness.drag_at(from);
        harness.step();
        harness.hover_at(from + vec2(0.0, 10.0));
        harness.step();
        harness.hover_at(to);
        harness.step();
        harness.drop_at(to);
        harness.run();
        assert_eq!(harness.state().items, ["English", "Portugues", "Deutsch"]);
        let passes = harness.state().passes;
        harness.run();
        assert!(harness.state().passes - passes <= 2, "it rests");
    }

    #[test]
    fn the_buttons_add_and_remove() {
        let mut harness = harness(2);
        harness.get_by_label("Remove English").click();
        harness.run();
        harness.get_by_label("Add a language").click();
        harness.run();
        assert_eq!(
            harness.state().actions,
            [ListAction::Remove(1), ListAction::Add]
        );
    }

    #[test]
    fn a_full_list_takes_no_more() {
        let mut harness = harness(9);
        harness.get_by_label("Add a language").click();
        harness.run();
        assert!(harness.state().actions.is_empty());
    }

    #[test]
    fn a_new_order_starts_where_the_rows_were() {
        let mut offsets = vec![Animated::new(0.0, tokens::REORDER); 3];
        reorder(&mut offsets, 0, 2, 28.0);
        let values: Vec<f32> = offsets.iter().map(|offset| offset.value).collect();
        assert_eq!(values, [28.0, 28.0, -56.0]);
        assert!(offsets.iter().all(|offset| offset.target == 0.0));
    }
}
