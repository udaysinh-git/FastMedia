use std::sync::Arc;
use std::thread;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Color32, Context, FallbackRequest, FontData, FontDefinitions, FontFamily, FontId, FontProvider,
    FontTweak, Id,
};
use egui_system_font_provider::SystemFontProvider;
use fm_core::{StartupGuard, Subsystem};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub enum TextStyle {
    /// Dialog titles, headings.
    Title,
    /// Title of a page without media.
    State,
    #[default]
    Body,
    /// Selected names, buttons.
    BodyStrong,
    /// Grid names, info labels, the title strip.
    Small,
    /// Counters, times, sizes, the status bar.
    Figure,
}

/// Which fonts a context gets.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FontStage {
    /// The interface font at weight 400, which is all that the second frame needs.
    First,
    /// Every font of the program, for a start without a picture.
    Bundled,
    /// Also weight 600, the icons and the fallback fonts of the system. After the first picture.
    All,
}

const REGULAR: &str = "source-sans-3";
const STRONG: &str = "source-sans-3-semibold";
const ICONS: &str = "phosphor";
const ICONS_FILL: &str = "phosphor-fill";

static REGULAR_FILE: &[u8] = include_bytes!("../../assets/source-sans/SourceSans3-Regular.ttf");
static STRONG_FILE: &[u8] = include_bytes!("../../assets/source-sans/SourceSans3-Semibold.ttf");
static ICONS_FILE: &[u8] = include_bytes!("../../assets/phosphor/Phosphor.ttf");
static ICONS_FILL_FILE: &[u8] = include_bytes!("../../assets/phosphor/Phosphor-Fill.ttf");

impl TextStyle {
    pub fn font(self) -> FontId {
        let family = match self {
            Self::Title | Self::State | Self::BodyStrong => FontFamily::Name(STRONG.into()),
            Self::Body | Self::Small | Self::Figure => FontFamily::Proportional,
        };
        let size = match self {
            Self::Title => 20.0,
            Self::State => 18.0,
            Self::Body | Self::BodyStrong => 14.0,
            Self::Small => 13.0,
            Self::Figure => 12.0,
        };
        FontId::new(size, family)
    }

    pub fn line_height(self) -> f32 {
        match self {
            Self::Title => 28.0,
            Self::State => 24.0,
            Self::Body | Self::BodyStrong => 20.0,
            Self::Small => 18.0,
            Self::Figure => 16.0,
        }
    }

    /// A text with the line height of the style. It has one line, cut at `width` when it is longer.
    pub fn line(self, text: impl Into<String>, color: Color32, width: f32) -> LayoutJob {
        LayoutJob {
            wrap: TextWrapping::truncate_at_width(width),
            break_on_newline: false,
            ..self.lines(text, color, width)
        }
    }

    /// A text with the line height of the style, wrapped at `width`.
    pub fn lines(self, text: impl Into<String>, color: Color32, width: f32) -> LayoutJob {
        let format = TextFormat {
            line_height: Some(self.line_height()),
            ..TextFormat::simple(self.font(), color)
        };
        LayoutJob {
            wrap: TextWrapping::wrap_at_width(width),
            ..LayoutJob::single_section(text.into(), format)
        }
    }
}

/// The family of the icons.
pub(super) fn icon_family(fill: bool) -> FontFamily {
    FontFamily::Name(if fill { ICONS_FILL } else { ICONS }.into())
}

/// Whether the icons can be drawn in this pass.
pub(super) fn has_icons(ctx: &Context) -> bool {
    ctx.fonts(|fonts| fonts.definitions().font_data.contains_key(ICONS))
}

fn definitions(stage: FontStage) -> FontDefinitions {
    let mut fonts = FontDefinitions::empty();
    let mut add = |name: &str, file: &'static [u8], tweak: FontTweak| {
        let data = FontData::from_static(file).tweak(tweak);
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
    };
    add(REGULAR, REGULAR_FILE, FontTweak::default());
    if stage != FontStage::First {
        add(STRONG, STRONG_FILE, FontTweak::default());
        let unhinted = FontTweak {
            hinting: Some(false),
            ..Default::default()
        };
        add(ICONS, ICONS_FILE, unhinted.clone());
        add(ICONS_FILL, ICONS_FILL_FILE, unhinted);
    }
    // Every family exists from the start, because egui panics at an unknown one.
    let strong = match stage {
        FontStage::First => vec![REGULAR],
        FontStage::Bundled | FontStage::All => vec![STRONG, REGULAR],
    };
    let mut families = vec![
        (FontFamily::Proportional, vec![REGULAR]),
        (FontFamily::Monospace, vec![REGULAR]),
        (FontFamily::Name(STRONG.into()), strong),
    ];
    if stage != FontStage::First {
        families.push((icon_family(false), vec![ICONS]));
        families.push((icon_family(true), vec![ICONS_FILL]));
    }
    fonts.families = families
        .into_iter()
        .map(|(family, names)| (family, names.into_iter().map(str::to_owned).collect()))
        .collect();
    fonts
}

/// Registers fonts. The first call may come from another thread, before the context has a window.
///
/// [`FontStage::All`] returns at once: the list of the system fonts is read on a thread of its own,
/// which asks for a repaint when it is done. Names in other scripts show boxes until then. Icons
/// draw nothing before that stage, so a page may use them at any time.
pub fn install_fonts(ctx: &Context, stage: FontStage) {
    if stage == FontStage::First {
        ctx.set_fonts(definitions(stage));
        return;
    }
    if first_time(ctx, "fm-ui bundled fonts") {
        StartupGuard::global().started(Subsystem::IconFont);
        install_bundled_fonts(ctx);
    }
    if stage == FontStage::Bundled || !first_time(ctx, "fm-ui all fonts") {
        return;
    }
    StartupGuard::global().started(Subsystem::SystemFonts);
    let ctx = ctx.clone();
    let reader = thread::Builder::new()
        .name("system fonts".to_owned())
        .spawn(move || install_system_fonts(&ctx));
    if let Err(error) = reader {
        tracing::warn!("names in other scripts have no font: {error}");
    }
}

/// Every font of the program and none of the system, so that pictures are the same everywhere.
pub fn install_bundled_fonts(ctx: &Context) {
    ctx.set_fonts(definitions(FontStage::All));
}

/// Adds the fonts of the system for characters that ours lack. Waits until the system has listed
/// them, which can take a few hundred milliseconds.
pub fn install_system_fonts(ctx: &Context) {
    let provider = SystemFontProvider::new();
    // Installed right away, the first name in another script would block the interface instead.
    let request = FallbackRequest {
        cluster: "a",
        family: &FontFamily::Proportional,
    };
    let _ = provider.font_for(&request);
    ctx.set_font_providers(vec![Arc::new(provider)]);
}

fn first_time(ctx: &Context, what: &str) -> bool {
    let id = Id::unique(what);
    ctx.data_mut(|data| {
        let first = data.get_temp::<bool>(id).is_none();
        data.insert_temp(id, true);
        first
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::icon;

    fn context(stage: FontStage) -> Context {
        let ctx = Context::default();
        ctx.set_fonts(definitions(stage));
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas();
        ctx
    }

    #[test]
    fn digits_have_one_width() {
        let ctx = context(FontStage::All);
        for style in [TextStyle::Figure, TextStyle::Small, TextStyle::BodyStrong] {
            let font = style.font();
            let widths = ('0'..='9').map(|digit| ctx.fonts_mut(|f| f.glyph_width(&font, digit)));
            let widths: Vec<_> = widths.collect();
            assert!(widths.iter().all(|width| *width == widths[0]), "{widths:?}");
        }
    }

    #[test]
    fn every_style_works_before_the_other_fonts_arrive() {
        let ctx = context(FontStage::First);
        assert!(!has_icons(&ctx));
        for style in [TextStyle::Title, TextStyle::BodyStrong, TextStyle::Body] {
            assert!(ctx.fonts_mut(|fonts| fonts.has_glyphs(&style.font(), "Größe")));
        }
    }

    #[test]
    fn the_fonts_of_the_program_are_installed_once() {
        let ctx = Context::default();
        install_fonts(&ctx, FontStage::First);
        assert!(first_time(&ctx, "other"));
        install_fonts(&ctx, FontStage::Bundled);
        assert!(!first_time(&ctx, "fm-ui bundled fonts"));
        assert!(first_time(&ctx, "fm-ui all fonts"));
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas();
        assert!(has_icons(&ctx));
    }

    #[test]
    fn every_icon_is_in_its_font() {
        let ctx = context(FontStage::All);
        assert!(has_icons(&ctx));
        for (name, icon) in icon::ALL {
            let font = FontId::new(16.0, icon_family(icon.fill));
            let found = ctx.fonts_mut(|fonts| fonts.has_glyph(&font, icon.glyph));
            assert!(found, "{name}");
        }
    }
}
