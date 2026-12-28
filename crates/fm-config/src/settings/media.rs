//! What films, songs, subtitles, pictures, slideshows, models and documents can be set to, from docs/research/09-viewer-gaps.md. Most values wait for the feature that reads them:
//! docs/research/09-viewer-batches-ownership.md names it.

use std::path::PathBuf;

use toml_edit::{Item, Value};

use super::{Field, Ranged, Settings};

/// The sections of this file, called by [`Settings::fields`].
pub(super) fn fields(settings: &mut Settings, see: &mut dyn FnMut(&str, &str, &mut dyn Field)) {
    let Settings {
        viewer,
        image,
        playback,
        subtitles,
        slideshow,
        model,
        documents,
        ..
    } = settings;

    see("viewer", "at_folder_end", &mut viewer.at_folder_end);

    see("image", "auto_save_rotation", &mut image.auto_save_rotation);
    see("image", "play_animations", &mut image.play_animations);
    see("image", "color_format", &mut image.color_format);
    see("image", "raw", &mut image.raw);
    let quality = &mut Whole(&mut image.jpeg_quality, 1, 100);
    see("image", "jpeg_quality", quality);
    see("image", "strip_private_data", &mut image.strip_private_data);

    let one = playback;
    see("playback", "resume", &mut one.resume);
    see("playback", "at_end", &mut one.at_end);
    see("playback", "keep_music", &mut one.keep_music);
    see("playback", "media_keys", &mut one.media_keys);
    see("playback", "remember_speed", &mut one.remember_speed);
    see("playback", "crop_bars", &mut one.crop_bars);
    see("playback", "audio_languages", &mut one.audio_languages);
    see("playback", "frame_folder", &mut one.frame_folder);
    see("playback", "frame_format", &mut one.frame_format);
    see("playback", "device", &mut one.device);
    see("playback", "repeat", &mut one.repeat);
    see("playback", "shuffle", &mut one.shuffle);
    see("playback", "previews", &mut one.previews);
    let width = &mut Whole(&mut one.mini_width, 240, 1920);
    see("playback", "mini_width", width);
    see("playback", "adjust", &mut one.adjust);
    see("playback", "loudness", &mut one.loudness);
    let skip = &mut Whole(&mut one.skip_seconds, 5, 600);
    see("playback", "skip_seconds", skip);
    let up_next = &mut Whole(&mut one.up_next_seconds, 0, 120);
    see("playback", "up_next_seconds", up_next);
    see("playback", "equalizer", &mut one.equalizer);
    see("playback", "night_mode", &mut one.night_mode);
    see("playback", "hardware_decoding", &mut one.hardware_decoding);
    see("playback", "deinterlace", &mut one.deinterlace);
    see("playback", "tone_mapping", &mut one.tone_mapping);
    see("playback", "click", &mut one.click);
    see("playback", "when_paging", &mut one.when_paging);
    see("playback", "skip_silence", &mut one.skip_silence);

    let one = subtitles;
    let scale = &mut Ranged(&mut one.scale, 0.1, 10.0);
    see("subtitles", "scale", scale);
    let position = &mut Ranged(&mut one.position, 0.0, 150.0);
    see("subtitles", "position", position);
    see("subtitles", "font", &mut one.font);
    see("subtitles", "color", &mut one.color);
    see("subtitles", "box", &mut one.boxed);
    see("subtitles", "override_styled", &mut one.override_styled);
    see("subtitles", "languages", &mut one.languages);
    see("subtitles", "show", &mut one.show);
    see("subtitles", "search", &mut one.search);

    let seconds = &mut Whole(&mut slideshow.seconds, 1, 3600);
    see("slideshow", "seconds", seconds);
    see("slideshow", "order", &mut slideshow.order);
    see("slideshow", "loop", &mut slideshow.repeat);
    let fade = &mut Stops(&mut slideshow.fade_ms, &[0, 200, 400, 800]);
    see("slideshow", "fade_ms", fade);

    see("model", "unit", &mut model.unit);
    see("model", "autoplay", &mut model.autoplay);
    see("model", "shot_size", &mut model.shot_size);
    see("model", "shot_background", &mut model.shot_background);
    let turntable = &mut Ranged(&mut model.turntable_seconds, 1.0, 600.0);
    see("model", "turntable_seconds", turntable);
    see("model", "shadow", &mut model.shadow);
    see("model", "background", &mut model.background);
    let overhang = &mut Ranged(&mut model.overhang_degrees, 0.0, 90.0);
    see("model", "overhang_degrees", overhang);

    see("documents", "resume", &mut documents.resume);
    see("documents", "crop_margins", &mut documents.crop_margins);
    see("documents", "dark_page", &mut documents.dark_page);
}

/// A whole number with its least and greatest value.
pub(super) struct Whole<'a>(pub &'a mut u32, pub u32, pub u32);

impl Field for Whole<'_> {
    fn read(&mut self, item: &Item) -> bool {
        let Self(target, least, most) = self;
        let value = item.as_integer().and_then(|value| value.try_into().ok());
        match value.filter(|value| (*least..=*most).contains(value)) {
            Some(value) => {
                **target = value;
                true
            }
            None => false,
        }
    }

    fn write(&self) -> Value {
        i64::from(*self.0).into()
    }
}

/// A whole number out of a few.
pub(super) struct Stops<'a>(pub &'a mut u32, pub &'static [u32]);

impl Field for Stops<'_> {
    fn read(&mut self, item: &Item) -> bool {
        let value = item.as_integer().and_then(|value| value.try_into().ok());
        match value.filter(|value| self.1.contains(value)) {
            Some(value) => {
                *self.0 = value;
                true
            }
            None => false,
        }
    }

    fn write(&self) -> Value {
        i64::from(*self.0).into()
    }
}

impl Field for String {
    fn read(&mut self, item: &Item) -> bool {
        item.as_str().map(|text| *self = text.to_owned()).is_some()
    }

    fn write(&self) -> Value {
        self.as_str().into()
    }
}

/// Empty stands for the usual folder.
impl Field for Option<PathBuf> {
    fn read(&mut self, item: &Item) -> bool {
        let Some(text) = item.as_str() else {
            return false;
        };
        *self = Some(text).filter(|text| !text.is_empty()).map(Into::into);
        true
    }

    fn write(&self) -> Value {
        let path = self.as_deref().map(|path| path.to_string_lossy());
        path.unwrap_or_default().into_owned().into()
    }
}

/// An enum of the names in the file. The first one is the default.
macro_rules! named {
    ($(#[$about:meta])* $type:ident { $first:ident = $first_name:literal, $($other:ident = $name:literal),+ $(,)? }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
        pub enum $type {
            #[default]
            $first,
            $($other,)+
        }

        choice!($type { $first = $first_name, $($other = $name),+ });
    };
}

named!(
    /// What a press at the end of the folder leads to. `viewer.wrap_at_end` still decides until
    /// the walk through folders reads this.
    AtFolderEnd {
        Wrap = "wrap",
        Hint = "hint",
        NextFolder = "next_folder",
    }
);

named!(
    /// How the inspector writes a colour.
    ColorFormat {
        Hex = "hex",
        Rgb = "rgb",
        Hsl = "hsl",
    }
);

named!(RawDetail {
    Preview = "preview",
    DevelopAt100 = "develop_at_100",
    Develop = "develop",
});

named!(
    /// At the end of a film or a song. With `SongsGoOn` the next song starts by itself, and a film
    /// stops unless it was put into the queue.
    AtEnd {
        SongsGoOn = "songs_go_on",
        NextSameKind = "next_same_kind",
        Stop = "stop",
        RepeatFile = "repeat_file",
        RepeatFolder = "repeat_folder",
    }
);

named!(RememberSpeed {
    Never = "never",
    PerFile = "per_file",
    Always = "always",
});

named!(
    /// `Manual` waits for the key.
    CropBars {
        Manual = "manual",
        Off = "off",
        Automatic = "automatic",
    }
);

named!(FrameFormat {
    Png = "png",
    Jpg = "jpg",
});

named!(Repeat {
    Off = "off",
    One = "one",
    Folder = "folder",
});

named!(
    /// Small pictures over the timeline. `Local` leaves out films on servers.
    Previews {
        Local = "local",
        Always = "always",
        Off = "off",
    }
);

named!(Adjust {
    PerFile = "per_file",
    ForAll = "for_all",
});

named!(Loudness {
    Off = "off",
    Track = "track",
    Album = "album",
});

named!(Deinterlace {
    Off = "off",
    Auto = "auto",
    On = "on",
});

named!(ToneMapping {
    Automatic = "automatic",
    Soft = "soft",
    Clip = "clip",
});

named!(
    /// A click on a film.
    FilmClick {
        Controller = "controller",
        Pause = "pause",
        Nothing = "nothing",
    }
);

named!(
    /// A film that comes by going through a folder.
    WhenPaging {
        Play = "play",
        Paused = "paused",
        Muted = "muted",
    }
);

named!(ShowSubtitles {
    Auto = "auto",
    Always = "always",
    ForcedOnly = "forced_only",
});

named!(
    /// Files beside the film.
    SubtitleSearch {
        Exact = "exact",
        Fuzzy = "fuzzy",
        Off = "off",
    }
);

named!(SlideshowOrder {
    Folder = "folder",
    Random = "random",
});

named!(ModelUnit {
    Ask = "ask",
    Mm = "mm",
    Cm = "cm",
    Inch = "inch",
    M = "m",
});

named!(ShotSize {
    Window = "window",
    FourK = "4k",
});

named!(ModelBackground {
    Canvas = "canvas",
    Grey = "grey",
    Environment = "environment",
});

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackSettings {
    /// Films go on where they were left.
    pub resume: bool,
    pub at_end: AtEnd,
    /// A song plays on in the browser.
    pub keep_music: bool,
    /// The keys of the keyboard work while another program has the focus.
    pub media_keys: bool,
    pub remember_speed: RememberSpeed,
    pub crop_bars: CropBars,
    /// The first one that a file has is chosen.
    pub audio_languages: Vec<String>,
    /// `None` is the folder `FastMedia` in the pictures of the user.
    pub frame_folder: Option<PathBuf>,
    pub frame_format: FrameFormat,
    /// The name that mpv gives the device, or `auto`.
    pub device: String,
    pub repeat: Repeat,
    pub shuffle: bool,
    pub previews: Previews,
    /// In logical pixels.
    pub mini_width: u32,
    pub adjust: Adjust,
    pub loudness: Loudness,
    pub skip_seconds: u32,
    /// Zero shows no card.
    pub up_next_seconds: u32,
    /// The name of a preset.
    pub equalizer: String,
    pub night_mode: bool,
    pub hardware_decoding: bool,
    pub deinterlace: Deinterlace,
    pub tone_mapping: ToneMapping,
    pub click: FilmClick,
    pub when_paging: WhenPaging,
    pub skip_silence: bool,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            resume: true,
            at_end: AtEnd::default(),
            keep_music: true,
            media_keys: true,
            remember_speed: RememberSpeed::default(),
            crop_bars: CropBars::default(),
            audio_languages: Vec::new(),
            frame_folder: None,
            frame_format: FrameFormat::default(),
            device: "auto".into(),
            repeat: Repeat::default(),
            shuffle: false,
            previews: Previews::default(),
            mini_width: 480,
            adjust: Adjust::default(),
            loudness: Loudness::default(),
            skip_seconds: 85,
            up_next_seconds: 10,
            equalizer: "flat".into(),
            night_mode: false,
            hardware_decoding: true,
            deinterlace: Deinterlace::default(),
            tone_mapping: ToneMapping::default(),
            click: FilmClick::default(),
            when_paging: WhenPaging::default(),
            skip_silence: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubtitleSettings {
    pub scale: f32,
    /// 100 is the lower edge.
    pub position: f32,
    /// Empty for the usual one.
    pub font: String,
    /// Such as `#ffffff`. Empty for the usual one.
    pub color: String,
    /// A box behind the text.
    pub boxed: bool,
    /// Changes subtitles that bring their own look too.
    pub override_styled: bool,
    pub languages: Vec<String>,
    pub show: ShowSubtitles,
    pub search: SubtitleSearch,
}

impl Default for SubtitleSettings {
    fn default() -> Self {
        Self {
            scale: 1.0,
            position: 100.0,
            font: String::new(),
            color: String::new(),
            boxed: false,
            override_styled: false,
            languages: Vec::new(),
            show: ShowSubtitles::default(),
            search: SubtitleSearch::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlideshowSettings {
    /// For one picture.
    pub seconds: u32,
    pub order: SlideshowOrder,
    /// `loop` in the file.
    pub repeat: bool,
    pub fade_ms: u32,
}

impl Default for SlideshowSettings {
    fn default() -> Self {
        Self {
            seconds: 5,
            order: SlideshowOrder::default(),
            repeat: true,
            fade_ms: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelSettings {
    pub unit: ModelUnit,
    pub autoplay: bool,
    pub shot_size: ShotSize,
    /// False makes the background of a saved view transparent.
    pub shot_background: bool,
    /// For one turn.
    pub turntable_seconds: f32,
    pub shadow: bool,
    pub background: ModelBackground,
    pub overhang_degrees: f32,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            unit: ModelUnit::default(),
            autoplay: true,
            shot_size: ShotSize::default(),
            shot_background: true,
            turntable_seconds: 20.0,
            shadow: true,
            background: ModelBackground::default(),
            overhang_degrees: 45.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentSettings {
    /// A document opens on the page where it was left.
    pub resume: bool,
    pub crop_margins: bool,
    pub dark_page: bool,
}

impl Default for DocumentSettings {
    fn default() -> Self {
        Self {
            resume: true,
            crop_margins: false,
            dark_page: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_of_every_form_are_read_and_written() {
        let text = "[playback]\nresume = false\nat_end = \"stop\"\nskip_seconds = 90\n\
                    audio_languages = [\"ja\", \"en\"]\nframe_folder = \"frames\"\n\
                    [subtitles]\nscale = 1.5\nfont = \"Inter\"\n[slideshow]\nfade_ms = 400\n\
                    loop = false\n[model]\nshot_size = \"4k\"\n[documents]\ndark_page = true\n\
                    [image]\njpeg_quality = 80\n";
        let (settings, messages) = Settings::parse(text);
        assert_eq!(messages, [""; 0]);
        let playback = &settings.playback;
        assert!(!playback.resume && settings.documents.dark_page);
        assert!(!settings.slideshow.repeat);
        assert_eq!(playback.at_end, AtEnd::Stop);
        assert_eq!(playback.audio_languages, ["ja", "en"]);
        assert_eq!(playback.frame_folder, Some("frames".into()));
        assert_eq!(
            (playback.skip_seconds, settings.image.jpeg_quality),
            (90, 80)
        );
        assert_eq!(settings.slideshow.fade_ms, 400);
        assert_eq!(settings.model.shot_size, ShotSize::FourK);

        let folder = tempfile::tempdir().unwrap();
        let paths = crate::Paths {
            config: folder.path().to_owned(),
            ..crate::Paths::default()
        };
        settings.save(&paths).unwrap();
        assert_eq!(Settings::load(&paths), (settings, Vec::new()));
    }

    #[test]
    fn values_that_do_not_fit_are_named() {
        let text = "[playback]\nskip_seconds = 1\naudio_languages = [1]\n[slideshow]\n\
                    fade_ms = 300\n[subtitles]\nfont = 2\n";
        let (settings, messages) = Settings::parse(text);
        assert_eq!(settings, Settings::default());
        assert_eq!(messages.len(), 4, "{messages:?}");
    }
}
