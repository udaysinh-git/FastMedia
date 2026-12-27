//! Play, seek, volume, tracks. The player is in `viewer/video.rs`.

use super::CommandDef;

#[cfg(not(feature = "video"))]
pub const COMMANDS: &[CommandDef] = &[];

#[cfg(feature = "video")]
pub const COMMANDS: &[CommandDef] = films::COMMANDS;

#[cfg(feature = "video")]
mod films {
    use fm_video::Command as Order;

    use crate::commands::{CommandCx, CommandDef, CommandState, Contexts, Outcome, Repeat};

    const fn command(
        name: &'static str,
        repeat: Repeat,
        run: fn(&mut CommandCx<'_>) -> Outcome,
    ) -> CommandDef {
        CommandDef {
            name,
            contexts: Contexts::PLAYBACK,
            repeat,
            menu: None,
            palette: true,
            run,
            state: |_| CommandState::Enabled,
        }
    }

    const fn once(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
        command(name, Repeat::Ignored, run)
    }

    const fn held(name: &'static str, run: fn(&mut CommandCx<'_>) -> Outcome) -> CommandDef {
        command(name, Repeat::Allowed, run)
    }

    /// Those with a number take it as their argument. Seconds may have decimals, volumes are in
    /// percent.
    pub const COMMANDS: &[CommandDef] = &[
        CommandDef {
            state: |cx| CommandState::Checked(cx.window.viewer.film.is_playing()),
            ..once("playback.toggle", |cx| order(cx, Order::TogglePause))
        },
        once("playback.play", |cx| order(cx, Order::Pause(false))),
        once("playback.pause", |cx| order(cx, Order::Pause(true))),
        held("playback.seek", |cx| {
            with(cx, 5.0, |by| Order::Seek { by, exact: false })
        }),
        held("playback.seek_exact", |cx| {
            with(cx, 1.0, |by| Order::Seek { by, exact: true })
        }),
        // The next two are for a timeline: while it is dragged, and for a click or its release.
        once("playback.scrub_to", |cx| {
            needs(cx, |to| Order::SeekTo { to, exact: false })
        }),
        once("playback.seek_to", |cx| {
            needs(cx, |to| Order::SeekTo { to, exact: true })
        }),
        once("playback.start", |cx| {
            let start = Order::SeekTo {
                to: 0.0,
                exact: true,
            };
            order(cx, start)
        }),
        held("playback.next_frame", |cx| {
            order(cx, Order::Frame { back: false })
        }),
        held("playback.previous_frame", |cx| {
            order(cx, Order::Frame { back: true })
        }),
        once("playback.next_chapter", |cx| order(cx, Order::Chapter(1))),
        once("playback.previous_chapter", |cx| {
            order(cx, Order::Chapter(-1))
        }),
        held("playback.slower", |cx| {
            order(cx, Order::MultiplySpeed(1.0 / 1.1))
        }),
        held("playback.faster", |cx| order(cx, Order::MultiplySpeed(1.1))),
        once("playback.half_speed", |cx| {
            order(cx, Order::MultiplySpeed(0.5))
        }),
        once("playback.double_speed", |cx| {
            order(cx, Order::MultiplySpeed(2.0))
        }),
        once("playback.normal_speed", |cx| {
            order(cx, Order::SetSpeed(1.0))
        }),
        held("playback.volume", |cx| with(cx, 2.0, Order::AddVolume)),
        once("playback.set_volume", |cx| needs(cx, Order::SetVolume)),
        once("playback.mute", |cx| order(cx, Order::ToggleMute)),
        once("playback.next_audio", |cx| order(cx, Order::NextAudio)),
        held("playback.audio_delay", |cx| {
            with(cx, 0.1, Order::AddAudioDelay)
        }),
        once("playback.subtitles", |cx| order(cx, Order::ToggleSubtitles)),
        once("playback.next_subtitle", |cx| {
            order(cx, Order::NextSubtitle { back: false })
        }),
        once("playback.previous_subtitle", |cx| {
            order(cx, Order::NextSubtitle { back: true })
        }),
        held("playback.subtitle_delay", |cx| {
            with(cx, 0.1, Order::AddSubtitleDelay)
        }),
        once("playback.loop_file", |cx| order(cx, Order::ToggleLoop)),
        once("playback.loop_point", |cx| order(cx, Order::LoopPoint)),
    ];

    fn order(cx: &mut CommandCx<'_>, order: Order) -> Outcome {
        cx.window.viewer.film.order(order)
    }

    fn number(cx: &CommandCx<'_>) -> Option<f64> {
        let number: f64 = cx.arg?.trim().parse().ok()?;
        number.is_finite().then_some(number)
    }

    fn with(cx: &mut CommandCx<'_>, usual: f64, make: fn(f64) -> Order) -> Outcome {
        let number = number(cx).unwrap_or(usual);
        order(cx, make(number))
    }

    fn needs(cx: &mut CommandCx<'_>, make: fn(f64) -> Order) -> Outcome {
        match number(cx) {
            Some(number) => order(cx, make(number)),
            None => Outcome::Ignored,
        }
    }
}
