use egui::Color32;

use super::ThemeKind;

/// sRGB. The two canvas colours are plain numbers, since the renderer clears the window with them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Colors {
    /// Behind the media in a window.
    pub canvas: [u8; 3],
    /// Behind the media in full screen.
    pub canvas_full: [u8; 3],
    /// Background of the browser, header.
    pub window: Color32,
    /// Sidebar, pinned panels, status bar.
    pub panel: Color32,
    /// Menus, dialogs, fields.
    pub raised: Color32,
    pub hover: Color32,
    /// Also a selected row.
    pub pressed: Color32,
    /// Separators, the part of a timeline that is not played.
    pub line: Color32,
    /// Borders of fields and buttons. Too weak on `pressed`.
    pub line_strong: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    /// Hints. Too weak on `pressed`.
    pub text_muted: Color32,
    /// Outline of the chosen item, focus ring, links, the played part of a timeline.
    pub accent: Color32,
    /// The one primary button.
    pub accent_fill: Color32,
    pub accent_fill_hover: Color32,
    pub accent_fill_pressed: Color32,
    pub on_accent: Color32,
    /// Error text and icons.
    pub danger: Color32,
    pub danger_fill: Color32,
    pub danger_fill_hover: Color32,
    pub danger_fill_pressed: Color32,
    pub on_danger: Color32,
    pub ok: Color32,
    /// Unpinned panels and plates over the media.
    pub overlay: Color32,
    /// Behind dialogs.
    pub scrim: Color32,
}

const fn grey(level: u8) -> Color32 {
    Color32::from_gray(level)
}

const PENCIL: Color32 = Color32::from_rgb(0xF0, 0xB4, 0x29);
/// `#141414` at 92%.
const OVERLAY: Color32 = Color32::from_rgba_unmultiplied_const(0x14, 0x14, 0x14, 235);
/// Black at 40%.
const SCRIM: Color32 = Color32::from_black_alpha(102);

impl Colors {
    pub(super) fn new(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::Dark => Self::dark(),
            ThemeKind::Light => Self::light(),
            ThemeKind::HighContrast => Self::high_contrast(),
        }
    }

    pub(super) fn take_accent(&mut self, name: &str, is_light: bool) {
        let Some(accent) = super::named_accent(name) else {
            return;
        };
        let toward = |end: u8, part: f32| {
            let [r, g, b, _] = accent.to_array();
            let mix = |from: u8| {
                let from = f32::from(from);
                (from + (f32::from(end) - from) * part).round() as u8
            };
            Color32::from_rgb(mix(r), mix(g), mix(b))
        };
        self.accent_fill = accent;
        self.accent_fill_hover = toward(0xFF, 0.2);
        self.accent_fill_pressed = toward(0x00, 0.08);
        // Text and lines on a light ground.
        self.accent = if is_light { toward(0x00, 0.6) } else { accent };
    }

    pub(super) const fn dark() -> Self {
        Self {
            canvas: [0x18; 3],
            canvas_full: [0x00; 3],
            window: grey(0x20),
            panel: grey(0x26),
            raised: grey(0x2E),
            hover: grey(0x36),
            pressed: grey(0x40),
            line: grey(0x3A),
            line_strong: grey(0x80),
            text: grey(0xED),
            text_secondary: grey(0xB8),
            text_muted: grey(0xA0),
            accent: PENCIL,
            accent_fill: PENCIL,
            accent_fill_hover: Color32::from_rgb(0xF7, 0xC6, 0x54),
            accent_fill_pressed: Color32::from_rgb(0xD9, 0x9C, 0x12),
            on_accent: grey(0x1A),
            danger: Color32::from_rgb(0xFF, 0x8A, 0x7A),
            danger_fill: Color32::from_rgb(0xB3, 0x26, 0x1E),
            danger_fill_hover: Color32::from_rgb(0xC6, 0x33, 0x2A),
            danger_fill_pressed: Color32::from_rgb(0x95, 0x1D, 0x16),
            on_danger: grey(0xFF),
            ok: Color32::from_rgb(0x7C, 0xCB, 0x98),
            overlay: OVERLAY,
            scrim: SCRIM,
        }
    }

    const fn light() -> Self {
        Self {
            canvas: [0xE6; 3],
            window: grey(0xF2),
            panel: grey(0xEA),
            raised: grey(0xFA),
            hover: grey(0xDE),
            pressed: grey(0xD0),
            line: grey(0xCF),
            line_strong: grey(0x73),
            text: grey(0x1A),
            text_secondary: grey(0x47),
            text_muted: grey(0x55),
            accent: Color32::from_rgb(0x6E, 0x4A, 0x00),
            danger: Color32::from_rgb(0xA3, 0x20, 0x1A),
            ok: Color32::from_rgb(0x1B, 0x5E, 0x35),
            ..Self::dark()
        }
    }

    /// Black, white, `#C8C8C8` and `#FFD24A` only. States show as lines, since a grey fill would
    /// be a fifth colour.
    const fn high_contrast() -> Self {
        const BLACK: Color32 = grey(0x00);
        const WHITE: Color32 = grey(0xFF);
        const SILVER: Color32 = grey(0xC8);
        const YELLOW: Color32 = Color32::from_rgb(0xFF, 0xD2, 0x4A);
        Self {
            canvas: [0x00; 3],
            canvas_full: [0x00; 3],
            window: BLACK,
            panel: BLACK,
            raised: BLACK,
            hover: BLACK,
            pressed: BLACK,
            line: SILVER,
            line_strong: WHITE,
            text: WHITE,
            text_secondary: WHITE,
            text_muted: SILVER,
            accent: YELLOW,
            accent_fill: YELLOW,
            accent_fill_hover: WHITE,
            accent_fill_pressed: SILVER,
            on_accent: BLACK,
            danger: YELLOW,
            danger_fill: BLACK,
            danger_fill_hover: BLACK,
            danger_fill_pressed: BLACK,
            on_danger: WHITE,
            ok: WHITE,
            overlay: BLACK,
            scrim: SCRIM,
        }
    }
}

/// Ratio of WCAG 2, from 1 to 21, of two opaque colours.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |color: Color32| {
        let [r, g, b] = [color.r(), color.g(), color.b()].map(|value| {
            let value = f32::from(value) / 255.0;
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a step of the one decimal in the spec.
    const ROUNDING: f32 = 0.05;

    fn canvas(colors: &Colors) -> Color32 {
        let [r, g, b] = colors.canvas;
        Color32::from_rgb(r, g, b)
    }

    fn surfaces(colors: &Colors) -> [(&'static str, Color32); 6] {
        [
            ("canvas", canvas(colors)),
            ("window", colors.window),
            ("panel", colors.panel),
            ("raised", colors.raised),
            ("hover", colors.hover),
            ("pressed", colors.pressed),
        ]
    }

    fn at_least(limit: f32, name: &str, front: Color32, surface: (&str, Color32)) {
        let ratio = contrast(front, surface.1);
        assert!(
            ratio >= limit - ROUNDING,
            "{name} on {} is {ratio:.2}:1, below {limit}:1",
            surface.0
        );
    }

    #[test]
    fn the_formula_gives_the_known_ends() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast(Color32::RED, Color32::RED) - 1.0).abs() < 0.01);
    }

    #[test]
    fn contrast_is_as_the_spec_says() {
        for colors in [Colors::dark(), Colors::light(), Colors::high_contrast()] {
            for surface in surfaces(&colors) {
                let weak = colors == Colors::dark() && surface.0 == "pressed";
                at_least(8.8, "text", colors.text, surface);
                at_least(5.2, "text_secondary", colors.text_secondary, surface);
                let muted = if weak { 4.0 } else { 4.6 };
                at_least(muted, "text_muted", colors.text_muted, surface);
                let line = if weak { 2.6 } else { 3.0 };
                at_least(line, "line_strong", colors.line_strong, surface);
            }
            for fill in [
                colors.accent_fill,
                colors.accent_fill_hover,
                colors.accent_fill_pressed,
            ] {
                at_least(7.2, "on_accent", colors.on_accent, ("accent_fill", fill));
            }
        }
    }

    #[test]
    fn each_accent_can_be_read() {
        for name in ["blue", "green", "orange", "grey"] {
            for (mut colors, is_light) in [(Colors::dark(), false), (Colors::light(), true)] {
                colors.take_accent(name, is_light);
                for surface in surfaces(&colors).into_iter().take(4) {
                    at_least(4.0, name, colors.accent, surface);
                }
                for fill in [
                    colors.accent_fill,
                    colors.accent_fill_hover,
                    colors.accent_fill_pressed,
                ] {
                    at_least(4.5, "on_accent", colors.on_accent, (name, fill));
                }
            }
        }
    }

    #[test]
    fn contrast_of_colours_without_a_number_in_the_spec() {
        for colors in [Colors::dark(), Colors::light(), Colors::high_contrast()] {
            for surface in surfaces(&colors).into_iter().take(4) {
                at_least(4.5, "danger", colors.danger, surface);
                at_least(4.5, "ok", colors.ok, surface);
                at_least(4.5, "accent", colors.accent, surface);
            }
            for fill in [
                colors.danger_fill,
                colors.danger_fill_hover,
                colors.danger_fill_pressed,
            ] {
                at_least(4.5, "on_danger", colors.on_danger, ("danger_fill", fill));
            }
        }
    }

    #[test]
    fn an_overlay_is_readable_on_a_white_picture() {
        let dark = Colors::dark();
        let plate = Color32::WHITE.blend(dark.overlay);
        assert!(plate.r().abs_diff(0x27) <= 1, "{plate:?}");
        at_least(12.8, "text", dark.text, ("overlay", plate));
        at_least(5.7, "text_muted", dark.text_muted, ("overlay", plate));
    }

    #[test]
    fn surfaces_do_not_tint_the_picture() {
        for colors in [Colors::dark(), Colors::light(), Colors::high_contrast()] {
            let mut greys: Vec<_> = surfaces(&colors).into_iter().collect();
            greys.extend([
                ("line", colors.line),
                ("line_strong", colors.line_strong),
                ("text", colors.text),
                ("text_secondary", colors.text_secondary),
                ("text_muted", colors.text_muted),
                ("overlay", colors.overlay),
                ("scrim", colors.scrim),
            ]);
            for (name, color) in greys {
                assert!(color.r() == color.g() && color.g() == color.b(), "{name}");
            }
        }
    }
}
