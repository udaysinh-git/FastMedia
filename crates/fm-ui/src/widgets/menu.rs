use egui::containers::menu::SubMenu;
use egui::{
    Align, CornerRadius, Id, Key, Layout, Popup, PopupAnchor, PopupCloseBehavior, PopupKind,
    RectAlign, Response, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

use super::{Preview, SearchField, Text, separator, shows_focus, state, tooltip};
use crate::t;
use crate::theme::{
    ControlKind, ControlState, Icon, RING, Surface, TextRole, TextStyle, Theme, icon, radius, size,
    space,
};

/// One line of a menu.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry<T> {
    Item(MenuItem<T>),
    /// A line between groups.
    Line,
    SubMenu {
        title: String,
        entries: Vec<MenuEntry<T>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem<T> {
    /// What [`Menu::show`] returns when it is chosen, for instance a command.
    pub action: T,
    pub title: String,
    /// The key that does the same, as the user reads it: `Ctrl+W`.
    pub key: Option<String>,
    pub icon: Option<Icon>,
    pub state: ItemState,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ItemState {
    #[default]
    Enabled,
    /// Enabled, with a check mark or without one.
    Checked(bool),
    /// Shows the reason in place of the key.
    Disabled(String),
}

impl<T> MenuEntry<T> {
    pub fn item(action: T, title: impl Into<String>) -> Self {
        Self::Item(MenuItem {
            action,
            title: title.into(),
            key: None,
            icon: None,
            state: ItemState::Enabled,
        })
    }

    pub fn key(self, key: impl Into<String>) -> Self {
        self.with(|item| item.key = Some(key.into()))
    }

    pub fn icon(self, icon: Icon) -> Self {
        self.with(|item| item.icon = Some(icon))
    }

    pub fn checked(self, checked: bool) -> Self {
        self.with(|item| item.state = ItemState::Checked(checked))
    }

    pub fn disabled(self, reason: impl Into<String>) -> Self {
        self.with(|item| item.state = ItemState::Disabled(reason.into()))
    }

    fn with(mut self, change: impl FnOnce(&mut MenuItem<T>)) -> Self {
        if let Self::Item(item) = &mut self {
            change(item);
        }
        self
    }
}

/// A menu that opens from a button or at the pointer. Arrows, Enter and Esc work in it, it stays
/// inside the window and scrolls when the window is too low for it.
#[must_use = "call show"]
pub struct Menu<'a> {
    popup: Popup<'a>,
    preview: Option<usize>,
    stays_open: bool,
    filter: bool,
}

impl<'a> Menu<'a> {
    /// Below a button, which opens and closes it.
    pub fn button(response: &Response) -> Self {
        Self::new(Popup::from_toggle_button_response(response).gap(space::S4))
    }

    /// At the pointer after a right click. `response` is the area that has the menu.
    pub fn context(response: &Response) -> Self {
        Self::new(Popup::context_menu(response))
    }

    /// Opens and closes with a flag of the caller, for the menu key and for menus of other areas.
    /// `id` keeps its state.
    pub fn at(ui: &Ui, id: Id, anchor: impl Into<PopupAnchor>, open: &'a mut bool) -> Self {
        let popup = Popup::new(id, ui.ctx().clone(), anchor, ui.layer_id());
        Self::new(popup.open_bool(open).gap(space::S4))
    }

    fn new(popup: Popup<'a>) -> Self {
        Self {
            popup: popup
                .kind(PopupKind::Menu)
                .align(RectAlign::BOTTOM_START)
                .layout(Layout::top_down(Align::Min))
                // A click on a disabled row or between the rows does nothing.
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside),
            preview: None,
            stays_open: false,
            filter: false,
        }
    }

    /// A chosen item does not close it, for entries that are ticked one after the other.
    pub fn stays_open(mut self) -> Self {
        self.stays_open = true;
        self
    }

    /// Has a field at the top that narrows the rows down. Enter takes the first one that is left.
    pub fn filter(mut self) -> Self {
        self.filter = true;
        self
    }

    /// For screen readers.
    pub fn name(mut self, name: &str) -> Self {
        self.popup = self.popup.accessible_name(name);
        self
    }

    /// Shows one row as if the pointer were on it.
    #[doc(hidden)]
    pub fn preview(mut self, row: usize) -> Self {
        self.preview = Some(row);
        self
    }

    /// Returns the action of the item that was chosen, once.
    pub fn show<T>(self, entries: &[MenuEntry<T>]) -> Option<&T> {
        self.show_below(entries, |_| {})
    }

    /// The same with something else above the entries.
    pub fn show_below<T>(
        self,
        entries: &[MenuEntry<T>],
        above: impl FnOnce(&mut Ui),
    ) -> Option<&T> {
        let theme = Theme::of(self.popup.ctx());
        let list = List {
            preview: self.preview,
            stays_open: self.stays_open,
            typed: String::new(),
        };
        let ctx = self.popup.ctx().clone();
        let id = self.popup.get_id().with("filter");
        let filter = self.filter;
        let shown = self.popup.frame(theme.raised(space::S4)).show(|ui| {
            use_height(ui);
            ui.set_width(Columns::new(ui, entries).width);
            above(ui);
            if filter {
                filtered(ui, &theme, entries, list, id)
            } else {
                rows(ui, &theme, entries, &list)
            }
        });
        if filter && shown.is_none() {
            // The next time it starts with all of them.
            ctx.data_mut(|data| data.remove::<String>(id));
        }
        if shown
            .as_ref()
            .is_some_and(|shown| shown.response.should_close())
        {
            // Until the next pass a click would go to a menu that is gone, and a slow frame makes that
            // long.
            ctx.request_discard("a menu has closed");
        }
        shown.and_then(|shown| shown.inner)
    }
}

/// The columns of one menu.
struct Columns {
    width: f32,
    /// Icons and check marks have a column when any row has one.
    icons: bool,
}

/// Between a title and its key.
const GAP: f32 = space::S24;

impl Columns {
    fn new<T>(ui: &Ui, entries: &[MenuEntry<T>]) -> Self {
        let measure = |text: &str| {
            let font = TextStyle::Body.font();
            let color = egui::Color32::PLACEHOLDER;
            let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
            galley.size().x
        };
        let mut icons = false;
        let mut widest = 0.0_f32;
        for entry in entries {
            let width = match entry {
                MenuEntry::Line => continue,
                MenuEntry::SubMenu { title, .. } => measure(title) + GAP + size::ICON_ROW,
                MenuEntry::Item(item) => {
                    icons |= item.icon.is_some() || matches!(item.state, ItemState::Checked(_));
                    let right = right_text(item).map_or(0.0, |text| GAP + measure(text));
                    measure(&item.title) + right
                }
            };
            widest = widest.max(width);
        }
        let mut columns = Self { width: 0.0, icons };
        let width = (widest + columns.left() + space::S8).ceil();
        let window = ui.ctx().content_rect().width() - space::S24;
        columns.width = width.clamp(size::MENU_MIN, size::MENU_MAX).min(window);
        columns
    }

    /// Where the titles start.
    fn left(&self) -> f32 {
        if self.icons {
            space::S8 + size::ICON_ROW + space::S8
        } else {
            space::S8
        }
    }
}

fn right_text<T>(item: &MenuItem<T>) -> Option<&str> {
    match &item.state {
        ItemState::Disabled(reason) if !reason.is_empty() => Some(reason),
        _ => item.key.as_deref(),
    }
}

/// How the rows of a menu behave.
struct List {
    preview: Option<usize>,
    stays_open: bool,
    /// Only rows that have these words stay.
    typed: String,
}

impl List {
    /// Every typed word has to start a word of the title.
    fn keeps<T>(&self, entry: &MenuEntry<T>) -> bool {
        if self.typed.trim().is_empty() {
            return true;
        }
        let MenuEntry::Item(item) = entry else {
            return false;
        };
        let title = item.title.to_lowercase();
        let typed = self.typed.to_lowercase();
        let starts = |word: &str| {
            title
                .split_whitespace()
                .any(|known| known.starts_with(word))
        };
        typed.split_whitespace().all(starts)
    }
}

/// The field above the rows. Down goes from it to the first row.
fn filtered<'e, T>(
    ui: &mut Ui,
    theme: &Theme,
    entries: &'e [MenuEntry<T>],
    mut list: List,
    id: Id,
) -> Option<&'e T> {
    let known: Option<String> = ui.data(|data| data.get_temp(id));
    let opened = known.is_none();
    list.typed = known.unwrap_or_default();
    ui.spacing_mut().item_spacing.y = space::S4;
    ui.set_width(Columns::new(ui, entries).width);
    let name = t!("kit-filter");
    let field = SearchField::new(id.with("field"), &name, &mut list.typed).show(ui);
    if opened {
        field.request_focus();
    }
    ui.data_mut(|data| data.insert_temp(id, list.typed.clone()));
    if field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
        let first = entries.iter().find_map(|entry| match entry {
            MenuEntry::Item(item) if !matches!(item.state, ItemState::Disabled(_)) => {
                list.keeps(entry).then_some(&item.action)
            }
            _ => None,
        });
        if first.is_some() {
            ui.close();
            return first;
        }
    }
    if !entries.iter().any(|entry| list.keeps(entry)) {
        let nothing = t!("kit-filter-nothing", text = list.typed.trim());
        let nothing = Text::new(nothing).role(TextRole::Secondary);
        ui.add_space(space::S4);
        ui.horizontal(|ui| {
            ui.add_space(space::S8);
            ui.add(nothing);
        });
        return None;
    }
    rows(ui, theme, entries, &list)
}

/// A new popup has 400 points otherwise, and the rows below them would only come by scrolling. Has to
/// come before the contents, since it moves the cursor to the top.
fn use_height(ui: &mut Ui) {
    ui.set_max_height(ui.ctx().content_rect().height() - space::S32);
}

fn rows<'e, T>(
    ui: &mut Ui,
    theme: &Theme,
    entries: &'e [MenuEntry<T>],
    list: &List,
) -> Option<&'e T> {
    let columns = Columns::new(ui, entries);
    let above = ui.cursor().top() - ui.max_rect().top();
    let height = ui.ctx().content_rect().height() - space::S32 - above;
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.set_width(columns.width);
    let mut chosen = None;
    ScrollArea::vertical().max_height(height).show(ui, |ui| {
        for (index, entry) in entries.iter().enumerate() {
            if !list.keeps(entry) {
                continue;
            }
            let preview = if list.preview == Some(index) {
                Preview::Hover
            } else {
                Preview::Live
            };
            match entry {
                MenuEntry::Line => {
                    let size = vec2(columns.width, space::S8 + theme.line_width());
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    separator(ui.painter(), theme, rect.shrink2(vec2(space::S8, 0.0)));
                }
                MenuEntry::Item(item) => {
                    if item_row(ui, theme, &columns, item, preview).clicked() {
                        chosen = Some(&item.action);
                        if !list.stays_open {
                            ui.close();
                        }
                    }
                }
                MenuEntry::SubMenu { title, entries } => {
                    let row = submenu_row(ui, theme, &columns, title, preview);
                    let all = List {
                        preview: None,
                        stays_open: list.stays_open,
                        typed: String::new(),
                    };
                    let shown = SubMenu::new().show(ui, &row, |ui| {
                        use_height(ui);
                        rows(ui, theme, entries, &all)
                    });
                    if let Some(action) = shown.and_then(|shown| shown.inner) {
                        chosen = Some(action);
                    }
                }
            }
        }
    });
    chosen
}

fn item_row<T>(
    ui: &mut Ui,
    theme: &Theme,
    columns: &Columns,
    item: &MenuItem<T>,
    preview: Preview,
) -> Response {
    let (enabled, checked) = match &item.state {
        ItemState::Enabled => (true, None),
        ItemState::Checked(checked) => (true, Some(*checked)),
        ItemState::Disabled(_) => (false, None),
    };
    let left = match checked {
        Some(true) => Some(icon::CHECK),
        Some(false) => None,
        None => item.icon,
    };
    let row = Row {
        title: &item.title,
        left,
        right: right_text(item),
        arrow: false,
    };
    let response = ui
        .add_enabled_ui(enabled, |ui| row.show(ui, theme, columns, preview))
        .inner;
    response.widget_info(|| match checked {
        Some(checked) => {
            WidgetInfo::selected(Role::MenuItemCheckBox, enabled, checked, &item.title)
        }
        None => WidgetInfo::labeled(Role::MenuItem, enabled, &item.title),
    });
    response
}

fn submenu_row(
    ui: &mut Ui,
    theme: &Theme,
    columns: &Columns,
    title: &str,
    preview: Preview,
) -> Response {
    let row = Row {
        title,
        left: None,
        right: None,
        arrow: true,
    };
    let response = row.show(ui, theme, columns, preview);
    response.widget_info(|| WidgetInfo::labeled(Role::MenuItem, true, title));
    response
}

struct Row<'a> {
    title: &'a str,
    left: Option<Icon>,
    right: Option<&'a str>,
    /// Opens another menu.
    arrow: bool,
}

impl Row<'_> {
    fn show(self, ui: &mut Ui, theme: &Theme, columns: &Columns, preview: Preview) -> Response {
        let size = vec2(columns.width, theme.row_height());
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let submenu = SubMenu::id_from_widget_id(response.id);
        let focus = shows_focus(&response, preview);
        let state = match state(&response, preview) {
            // The row stays marked while its menu is open.
            ControlState::Rest if focus || self.arrow && is_open(ui, submenu) => {
                ControlState::Hover
            }
            state => state,
        };
        let look = theme.control(Surface::Window, ControlKind::Quiet, state);
        let painter = ui.painter();
        painter.rect(
            rect,
            radius::CONTROL,
            look.fill,
            look.border,
            StrokeKind::Inside,
        );
        if focus {
            // Inside, since the next row begins at the edge.
            let ring = Stroke::new(RING, theme.color.accent);
            let radius = CornerRadius::from(radius::CONTROL);
            painter.rect_stroke(rect, radius, ring, StrokeKind::Inside);
        }

        let middle = rect.center().y;
        let mut right = rect.right() - space::S8;
        if self.arrow {
            let center = pos2(right - size::ICON_ROW / 2.0 + space::S4, middle);
            icon::CARET_RIGHT.paint(painter, center, size::ICON_ROW, look.icon);
            right -= size::ICON_ROW + space::S8;
        }
        if let Some(text) = self.right {
            // Muted text is too weak on a pressed row.
            let color = match state {
                ControlState::Rest => theme.color.text_muted,
                _ => theme.color.text_secondary,
            };
            let width = columns.width / 2.0;
            let galley = painter.layout_job(TextStyle::Body.line(text, color, width));
            right -= galley.size().x;
            painter.galley(pos2(right, middle - galley.size().y / 2.0), galley, color);
            right -= space::S8;
        }
        if let Some(icon) = self.left {
            let center = pos2(rect.left() + space::S8 + size::ICON_ROW / 2.0, middle);
            icon.paint(painter, center, size::ICON_ROW, look.icon);
        }
        let left = rect.left() + columns.left();
        let galley = painter.layout_job(TextStyle::Body.line(self.title, look.text, right - left));
        let (cut, height) = (galley.elided, galley.size().y);
        painter.galley(pos2(left, middle - height / 2.0), galley, look.text);
        if cut {
            tooltip(&response, self.title, None);
        }
        response
    }
}

fn is_open(ui: &Ui, submenu: Id) -> bool {
    let layer = egui::LayerId::new(PopupKind::Menu.order(), submenu);
    ui.ctx()
        .memory(|memory| memory.areas().visible_last_frame(&layer))
}

#[cfg(test)]
mod tests {
    use egui::Key;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;
    use crate::theme::install_bundled_fonts;
    use crate::widgets::Button;

    fn entries() -> Vec<MenuEntry<&'static str>> {
        vec![
            MenuEntry::item("next", "Next").key("Page Down"),
            MenuEntry::item("strip", "Filmstrip").checked(true),
            MenuEntry::Line,
            MenuEntry::item("save", "Save").disabled("Nothing changed"),
            MenuEntry::SubMenu {
                title: "Rotate".to_owned(),
                entries: vec![MenuEntry::item("left", "Left").key("L")],
            },
        ]
    }

    fn harness() -> Harness<'static, Vec<&'static str>> {
        let entries = entries();
        Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                move |ui, chosen: &mut Vec<&'static str>| {
                    let button = ui.add(Button::new("More"));
                    chosen.extend(Menu::button(&button).name("More").show(&entries));
                },
                Vec::new(),
            )
    }

    #[test]
    fn a_click_chooses_and_closes() {
        let mut harness = harness();
        assert!(harness.query_by_label("Next").is_none());
        harness.get_by_label("More").click();
        harness.run();
        harness.get_by_label("Next").click();
        harness.run();
        assert_eq!(*harness.state(), ["next"]);
        assert!(harness.query_by_label("Next").is_none());
    }

    #[test]
    fn a_disabled_row_does_nothing_and_the_menu_stays() {
        let mut harness = harness();
        harness.get_by_label("More").click();
        harness.run();
        harness.get_by_label("Save").click();
        harness.run();
        assert!(harness.state().is_empty());
        assert!(harness.query_by_label("Save").is_some());
    }

    #[test]
    fn the_keys_reach_an_item() {
        let mut harness = harness();
        harness.key_press(Key::Tab);
        harness.run();
        harness.key_press(Key::Enter);
        harness.run();
        harness.key_press(Key::ArrowDown);
        harness.run();
        harness.key_press(Key::ArrowDown);
        harness.run();
        harness.key_press(Key::Enter);
        harness.run();
        assert_eq!(*harness.state(), ["strip"]);
    }

    #[test]
    fn the_keys_work_in_a_menu_without_a_button() {
        let entries = entries();
        let mut harness = Harness::builder()
            .with_context_setup(|ctx| {
                install_bundled_fonts(ctx);
                Theme::default().apply(ctx);
            })
            .build_ui_state(
                move |ui, (open, chosen): &mut (bool, Vec<&'static str>)| {
                    let id = Id::unique("menu");
                    let menu = Menu::at(ui, id, pos2(20.0, 20.0), open);
                    chosen.extend(menu.show(&entries));
                },
                (true, Vec::new()),
            );
        harness.run();
        for key in [Key::ArrowDown, Key::ArrowDown, Key::Enter] {
            harness.key_press(key);
            harness.run();
        }
        assert_eq!(*harness.state(), (false, vec!["strip"]));
        harness.state_mut().0 = true;
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        assert_eq!(*harness.state(), (false, vec!["strip"]));
    }

    #[test]
    fn esc_closes() {
        let mut harness = harness();
        harness.get_by_label("More").click();
        harness.run();
        harness.key_press(Key::Escape);
        harness.run();
        assert!(harness.state().is_empty());
        assert!(harness.query_by_label("Next").is_none());
    }

    #[test]
    fn a_submenu_opens_to_the_side() {
        let mut harness = harness();
        harness.get_by_label("More").click();
        harness.run();
        harness.get_by_label("Rotate").hover();
        harness.run();
        harness.get_by_label("Left").click();
        harness.run();
        assert_eq!(*harness.state(), ["left"]);
        assert!(harness.query_by_label("Rotate").is_none());
    }
}
