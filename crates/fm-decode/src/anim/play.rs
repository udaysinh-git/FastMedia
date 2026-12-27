use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, Frame, FrameReader, FrameStream, Limits, NextFrame,
    ReadyFrame,
};

use crate::thumb::Rows;
use crate::{Prepared, open};

/// Frames that are ready before they are needed.
const AHEAD: usize = 8;
/// The same for large pictures.
const AHEAD_BYTES: usize = 128 << 20;
/// An animation that fits is decoded once.
const KEEP_BYTES: usize = 128 << 20;

type Wake = Arc<dyn Fn() + Send + Sync>;

/// The frames of a file, decoded on a thread that ends when this is dropped.
pub struct Animation {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// There is room for another frame, or nobody wants one any more.
    room: Condvar,
    cancel: Cancel,
}

#[derive(Default)]
struct State {
    frames: VecDeque<Arc<ReadyFrame>>,
    ended: bool,
    /// Somebody was told to wait for the next frame.
    is_awaited: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Animation {
    /// `open` gets the largest size of a file that may be read into memory.
    pub fn start(
        name: String,
        open: impl FnOnce(u64, &Cancel) -> Result<Arc<dyn ByteSource>, DecodeError> + Send + 'static,
        max_side: u32,
        wake: Wake,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let output = Output {
            shared: Arc::clone(&shared),
            wake,
        };
        let run = move || {
            let run = || play(&name, open, max_side, &output);
            // The reader is dropped with everything that a panic has left half done.
            match catch_unwind(AssertUnwindSafe(run)) {
                Ok(Ok(()) | Err(DecodeError::Cancelled)) => {}
                Ok(Err(error)) => tracing::warn!(%error, "an animation stops"),
                Err(_) => tracing::error!("the decoder of an animation crashed"),
            }
            output.end();
        };
        let thread = std::thread::Builder::new().name("animation".into());
        if let Err(error) = thread.spawn(run) {
            tracing::error!(%error, "no thread for an animation");
            shared.lock().ended = true;
        }
        Self { shared }
    }
}

impl Drop for Animation {
    fn drop(&mut self) {
        self.shared.cancel.cancel();
        // With the lock, so that the thread cannot miss it between its check and its wait.
        let _state = self.shared.lock();
        self.shared.room.notify_all();
    }
}

impl FrameStream for Animation {
    fn next_frame(&mut self) -> NextFrame {
        let mut state = self.shared.lock();
        if let Some(frame) = state.frames.pop_front() {
            self.shared.room.notify_all();
            return NextFrame::Ready(frame);
        }
        if state.ended {
            return NextFrame::End;
        }
        state.is_awaited = true;
        NextFrame::Waiting
    }
}

struct Output {
    shared: Arc<Shared>,
    wake: Wake,
}

impl Output {
    /// Waits until there is room.
    fn push(&self, frame: Arc<ReadyFrame>) -> Result<(), DecodeError> {
        let ahead = (AHEAD_BYTES / frame.rows.len().max(1)).clamp(2, AHEAD);
        let mut state = self.shared.lock();
        loop {
            if self.shared.cancel.is_cancelled() {
                return Err(DecodeError::Cancelled);
            }
            if state.frames.len() < ahead {
                break;
            }
            let woken = self.shared.room.wait(state);
            state = woken.unwrap_or_else(PoisonError::into_inner);
        }
        state.frames.push_back(frame);
        self.wake_if_awaited(state);
        Ok(())
    }

    fn end(&self) {
        let mut state = self.shared.lock();
        state.ended = true;
        self.wake_if_awaited(state);
    }

    fn wake_if_awaited(&self, mut state: MutexGuard<'_, State>) {
        let is_awaited = std::mem::take(&mut state.is_awaited);
        drop(state);
        if is_awaited {
            (self.wake)();
        }
    }
}

fn play(
    name: &str,
    source: impl FnOnce(u64, &Cancel) -> Result<Arc<dyn ByteSource>, DecodeError>,
    max_side: u32,
    output: &Output,
) -> Result<(), DecodeError> {
    let (cancel, limits) = (&output.shared.cancel, Limits::for_open());
    let source = source(limits.max_input_bytes, cancel)?;
    let opened = open(&source, Some(name), &DecodeCtx::new(cancel, &limits))?;
    if opened.reader.info().size.long_edge() > max_side {
        return Ok(());
    }
    let Some(mut frames) = opened.reader.frames() else {
        return Ok(());
    };
    // Each frame has the time that a whole picture has.
    let next = |frames: &mut dyn FrameReader| -> Result<_, DecodeError> {
        let ctx = DecodeCtx::new(cancel, &limits);
        let frame = frames.next(&ctx)?;
        frame.map(|frame| ready(&frame, cancel)).transpose()
    };

    let Some(first) = next(&mut *frames)? else {
        return Ok(());
    };
    // A file with one frame is a still picture, which is on screen already.
    let Some(second) = next(&mut *frames)? else {
        return Ok(());
    };
    let mut kept = Some(Vec::new());
    let mut bytes = 0;
    let mut count = 0_u32;
    let mut give = |frame: Arc<ReadyFrame>| {
        bytes += frame.rows.len();
        count += 1;
        if bytes > KEEP_BYTES {
            kept = None;
        }
        if let Some(kept) = &mut kept {
            kept.push(Arc::clone(&frame));
        }
        output.push(frame).map(|()| count)
    };
    give(first)?;
    let mut count = give(second)?;
    while count < limits.max_frames {
        match next(&mut *frames) {
            Ok(Some(frame)) => count = give(frame)?,
            Ok(None) => break,
            Err(DecodeError::Cancelled) => return Err(DecodeError::Cancelled),
            // What was good is repeated, as browsers do it.
            Err(error) => {
                tracing::warn!(%error, count, "an animation is damaged");
                break;
            }
        }
    }

    let loops = frames.info().loops;
    let more = |round: u32| loops.is_none_or(|loops| round < loops);
    let mut round = 1;
    while more(round) {
        if let Some(kept) = &kept {
            for frame in kept {
                output.push(Arc::clone(frame))?;
            }
        } else {
            frames.rewind()?;
            for _ in 0..count {
                let Some(frame) = next(&mut *frames)? else {
                    break;
                };
                output.push(frame)?;
            }
        }
        round = round.saturating_add(1);
    }
    Ok(())
}

fn ready(frame: &Frame, cancel: &Cancel) -> Result<Arc<ReadyFrame>, DecodeError> {
    let pixels = &frame.pixels;
    let prepared = Prepared::new(pixels)?;
    let mut rows = Rows::default();
    prepared.write(pixels, &mut rows, cancel)?;
    Ok(Arc::new(ReadyFrame {
        size: pixels.size(),
        format: prepared.format,
        alpha: prepared.alpha,
        to_working: prepared.to_working,
        rows: rows.0,
        delay: frame.delay,
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use fm_core::Size;

    use super::*;

    fn start(name: &'static str) -> (Animation, Receiver<()>) {
        let (sender, woken) = channel();
        let wake = Arc::new(move || _ = sender.send(()));
        let open = move |_, _: &Cancel| Ok(fm_testkit::corpus(name) as Arc<dyn ByteSource>);
        (Animation::start(name.into(), open, 8192, wake), woken)
    }

    fn take(stream: &mut Animation, woken: &Receiver<()>) -> Option<Arc<ReadyFrame>> {
        loop {
            match stream.next_frame() {
                NextFrame::Ready(frame) => return Some(frame),
                NextFrame::End => return None,
                NextFrame::Waiting => {
                    let limit = Duration::from_secs(20);
                    woken.recv_timeout(limit).expect("a frame in time");
                }
            }
        }
    }

    /// The second frame of each file is the first one, mirrored.
    #[test]
    fn frames_repeat_with_their_delay() {
        for name in ["animated.gif", "animated.png", "animated.webp"] {
            let (mut stream, woken) = start(name);
            let first = take(&mut stream, &woken).unwrap();
            assert_eq!(first.size, Size::new(61, 47), "{name}");
            assert_eq!(first.delay, Duration::from_millis(100), "{name}");
            let second = take(&mut stream, &woken).unwrap();
            let pixel = |frame: &ReadyFrame, x: usize| {
                let at = (23 * 61 + x) * 4;
                <[u8; 4]>::try_from(&frame.rows[at..at + 4]).unwrap()
            };
            assert_ne!(pixel(&first, 10), pixel(&second, 10), "{name}");
            assert_eq!(pixel(&first, 10), pixel(&second, 50), "{name}");
        }
    }

    #[test]
    fn a_number_of_rounds_ends_and_one_frame_is_no_animation() {
        // Two rounds of two frames.
        let (mut stream, woken) = start("animated.png");
        let mut count = 0;
        while take(&mut stream, &woken).is_some() {
            count += 1;
        }
        assert_eq!(count, 4);
        let (mut stream, woken) = start("still.gif");
        assert!(take(&mut stream, &woken).is_none());
    }
}
