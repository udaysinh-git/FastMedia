//! The theme as a style of egui, for the parts that egui draws itself: labels, scroll bars, text
//! fields and popups.

use egui::style::{Selection, WidgetVisuals};
use egui::{CornerRadius, Margin, Stroke, Style, Visuals, vec2};

use super::{
    ControlKind, ControlState, RING, SHADOW, Surface, TOOLTIP_DELAY, TextStyle, Theme, ThemeKind,
    radius, size, space,
};

pub(super) fn style(theme: &Theme) -> Style {
    let color = &theme.color;
    let line = Stroke::new(theme.line_width(), color.line);
    let mut style = Style {
        text_styles: [
            (egui::TextStyle::Heading, TextStyle::Title),
            (egui::TextStyle::Body, TextStyle::Body),
            (egui::TextStyle::Button, TextStyle::BodyStrong),
            (egui::TextStyle::Small, TextStyle::Small),
            (egui::TextStyle::Monospace, TextStyle::Figure),
        ]
        .map(|(theirs, ours)| (theirs, ours.font()))
        .into(),
        visuals: match theme.kind {
            ThemeKind::Light => Visuals::light(),
            ThemeKind::Dark | ThemeKind::HighContrast => Visuals::dark(),
        },
        // Hover, press and selection change at once, and popups have no fade in.
        animation_time: 0.0,
        ..Default::default()
    };

    let spacing = &mut style.spacing;
    spacing.item_spacing = vec2(space::S8, space::S8);
    spacing.window_margin = Margin::same(space::S24 as i8);
    spacing.menu_margin = Margin::same(space::S4 as i8);
    spacing.button_padding = vec2(space::S12, space::S4);
    spacing.interact_size = vec2(theme.control_height(), theme.control_height());
    spacing.icon_width = size::ICON_ROW;
    spacing.tooltip_width = size::MENU_MAX;

    let interaction = &mut style.interaction;
    interaction.tooltip_delay = TOOLTIP_DELAY;
    interaction.selectable_labels = false;

    let widget = |state| {
        let look = theme.control(Surface::Window, ControlKind::Plain, state);
        WidgetVisuals {
            bg_fill: look.fill,
            weak_bg_fill: look.fill,
            bg_stroke: look.border,
            corner_radius: CornerRadius::same(radius::CONTROL as u8),
            fg_stroke: Stroke::new(theme.line_width(), look.text),
            expansion: 0.0,
        }
    };
    let visuals = &mut style.visuals;
    let widgets = &mut visuals.widgets;
    widgets.inactive = widget(ControlState::Rest);
    widgets.hovered = widget(ControlState::Hover);
    widgets.active = widget(ControlState::Pressed);
    widgets.open = widget(ControlState::Pressed);
    widgets.noninteractive = WidgetVisuals {
        bg_fill: color.window,
        weak_bg_fill: color.window,
        bg_stroke: line,
        ..widget(ControlState::Rest)
    };
    visuals.selection = Selection {
        bg_fill: color.pressed,
        stroke: Stroke::new(RING, color.accent),
    };
    visuals.weak_text_color = Some(color.text_muted);
    visuals.hyperlink_color = color.accent;
    visuals.warn_fg_color = color.accent;
    visuals.error_fg_color = color.danger;
    visuals.faint_bg_color = color.panel;
    visuals.extreme_bg_color = color.raised;
    visuals.panel_fill = color.window;
    visuals.window_fill = color.raised;
    visuals.window_stroke = line;
    visuals.window_corner_radius = CornerRadius::same(radius::FLOAT as u8);
    visuals.window_shadow = SHADOW;
    visuals.menu_corner_radius = CornerRadius::same(radius::FLOAT as u8);
    visuals.popup_shadow = SHADOW;
    visuals.disabled_alpha = 0.4;
    style
}
