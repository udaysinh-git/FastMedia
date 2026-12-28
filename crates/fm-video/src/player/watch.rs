//! What mpv tells about the file and the playback.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fm_core::Orientation;
use fm_mpv_sys::{Format, Value};

use super::control::{Control, Session};
use super::playback::{About, Chapter, StreamFacts, Track, TrackKind};

/// More tracks or chapters than any menu can show.
const MOST_ENTRIES: i64 = 500;

/// The properties that are watched. The number of one is its index here.
pub(super) const WATCHED: [(&str, Format); 13] = [
    ("time-pos", Format::Float),
    ("duration", Format::Float),
    ("pause", Format::Flag),
    ("eof-reached", Format::Flag),
    ("video-params/dw", Format::Int),
    ("video-params/dh", Format::Int),
    ("current-tracks/video/demux-rotation", Format::Int),
    ("volume", Format::Float),
    ("mute", Format::Flag),
    ("speed", Format::Float),
    ("ab-loop-a", Format::Float),
    ("ab-loop-b", Format::Float),
    ("sub-visibility", Format::Flag),
];

/// A change in one of these means that [`About`] has to be read again.
pub(super) const LISTS: [&str; 5] = ["track-list", "aid", "sid", "metadata", "chapter-list"];
/// The number of the first one.
pub(super) const LISTS_FROM: u64 = 100;
/// The number of the first one of [`super::Options::watch`].
pub(super) const OWN_FROM: u64 = 200;

impl Control {
    pub(super) fn read_about(&self, session: &Session) {
        let handle = session.mpv.handle();
        let text = |name: &str| match handle.get(name, Format::Text) {
            Value::Text(text) if !text.trim().is_empty() => Some(text),
            _ => None,
        };
        let int = |name: &str| match handle.get(name, Format::Int) {
            Value::Int(value) => Some(value),
            _ => None,
        };
        let count = |list: &str| {
            let count = int(&format!("{list}/count"));
            count.unwrap_or(0).clamp(0, MOST_ENTRIES)
        };
        let tag = |name: &str| text(&format!("metadata/by-key/{name}"));
        let track = |index: i64| {
            let name = |part: &str| format!("track-list/{index}/{part}");
            let kind = match text(&name("type"))?.as_str() {
                "audio" => TrackKind::Audio,
                "sub" => TrackKind::Subtitle,
                _ => return None,
            };
            // mpv shortens the name of a file beside the film, sometimes to `srt`.
            let file = text(&name("external-filename")).and_then(|file| {
                let name = Path::new(&file).file_name()?;
                Some(name.to_string_lossy().into_owned())
            });
            let is_chosen = handle.get(&name("selected"), Format::Flag) == Value::Flag(true);
            Some(Track {
                kind,
                id: int(&name("id"))?,
                title: file.or_else(|| text(&name("title"))),
                language: text(&name("lang")),
                // The second subtitles have the number 1 here.
                chosen: is_chosen && int(&name("main-selection")).unwrap_or(0) == 0,
            })
        };
        let chapter = |index: i64| {
            let name = |part: &str| format!("chapter-list/{index}/{part}");
            let Value::Float(at) = handle.get(&name("time"), Format::Float) else {
                return None;
            };
            Some(Chapter {
                at: Duration::try_from_secs_f64(at.max(0.0)).ok()?,
                title: text(&name("title")),
            })
        };
        let stream = |index: i64| {
            let name = |part: &str| format!("track-list/{index}/{part}");
            let is_sound = match text(&name("type"))?.as_str() {
                "audio" => true,
                "video" => false,
                _ => return None,
            };
            // The cover of an album counts as a video track.
            if handle.get(&name("albumart"), Format::Flag) == Value::Flag(true) {
                return None;
            }
            Some(StreamFacts {
                is_sound,
                codec: text(&name("codec")),
                frame_rate: match handle.get(&name("demux-fps"), Format::Float) {
                    Value::Float(rate) if rate > 0.0 => Some(rate),
                    _ => None,
                },
                sample_rate: int(&name("demux-samplerate")).filter(|rate| *rate > 0),
                channels: int(&name("demux-channel-count")).filter(|count| *count > 0),
            })
        };
        let about = Arc::new(About {
            title: tag("title"),
            artist: tag("artist").or_else(|| tag("album_artist")),
            album: tag("album"),
            tracks: (0..count("track-list")).filter_map(track).collect(),
            chapters: (0..count("chapter-list")).filter_map(chapter).collect(),
            streams: (0..count("track-list")).filter_map(stream).collect(),
        });
        self.shared
            .update(session.serial, |playback| playback.about = about);
    }

    pub(super) fn refresh(&self, session: &mut Session) {
        for (number, (name, format)) in (0..).zip(WATCHED) {
            let value = session.mpv.handle().get(name, format);
            self.changed(session, number, &value);
        }
        for name in &session.watch {
            let value = session.mpv.handle().get(name, Format::Text);
            self.note(session, name, &value);
        }
    }

    /// Keeps the value of a property of [`super::Options::watch`] or [`super::Command::Read`].
    pub(super) fn note(&self, session: &Session, name: &str, value: &Value) {
        let value = match value {
            Value::Text(text) => Some(text),
            _ => None,
        };
        self.shared.update(session.serial, |playback| {
            if playback.watched.get(name) == value {
                return;
            }
            let watched = Arc::make_mut(&mut playback.watched);
            match value {
                Some(value) => watched.insert(name.to_owned(), value.clone()),
                None => watched.remove(name),
            };
        });
    }

    pub(super) fn changed(&self, session: &mut Session, number: u64, value: &Value) {
        let time = |seconds: f64| Duration::try_from_secs_f64(seconds.max(0.0)).ok();
        let size = &mut session.size;
        self.shared
            .update(session.serial, |playback| match (number, value) {
                (0, Value::Float(at)) => playback.position = time(*at).unwrap_or_default(),
                (1, Value::Float(length)) => playback.duration = time(*length),
                (1, _) => playback.duration = None,
                (2, Value::Flag(paused)) => playback.paused = *paused,
                (3, value) => playback.ended = *value == Value::Flag(true),
                (4 | 5, Value::Int(side)) => {
                    size[number as usize - 4] = *side;
                    let sides = size.map(|side| u32::try_from(side).unwrap_or(0));
                    if !sides.contains(&0) {
                        playback.size = Some(sides);
                    }
                }
                // There is no number without a turn.
                (6, degrees) => {
                    playback.orientation = match degrees {
                        Value::Int(90) => Orientation::Rotate90,
                        Value::Int(180) => Orientation::Rotate180,
                        Value::Int(270) => Orientation::Rotate270,
                        _ => Orientation::Normal,
                    };
                }
                (7, Value::Float(volume)) => playback.volume = *volume as f32,
                (8, Value::Flag(muted)) => playback.muted = *muted,
                (9, Value::Float(speed)) => playback.speed = *speed as f32,
                (10 | 11, value) => {
                    playback.loop_points[number as usize - 10] = match value {
                        Value::Float(at) => time(*at),
                        _ => None,
                    };
                }
                (12, Value::Flag(shown)) => playback.subtitles_shown = *shown,
                _ => {}
            });
    }
}
