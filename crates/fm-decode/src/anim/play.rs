use fm_core::tune;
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
/// The first frames stay in memory up to this size. An animation that fits is decoded once.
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
    /// All rounds are over. A seek starts again.
    ended: bool,
    /// The thread has nothing more to give.
    gone: bool,
    /// Go on with this frame.
    seek: Option<u32>,
    count: Option<u32>,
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
            give_up(&shared);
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

    fn seek(&mut self, index: u32) {
        let mut state = self.shared.lock();
        if state.gone {
            return;
        }
        state.frames.clear();
        state.seek = Some(index);
        state.ended = false;
        self.shared.room.notify_all();
    }

    fn count(&self) -> Option<u32> {
        self.shared.lock().count
    }
}

fn give_up(shared: &Shared) {
    let mut state = shared.lock();
    state.ended = true;
    state.gone = true;
}

struct Output {
    shared: Arc<Shared>,
    wake: Wake,
}

/// What the thread does next.
enum Want {
    Seek(u32),
    Frame,
    /// There are enough of them.
    Nothing,
}

impl Output {
    fn wants(&self, ahead: usize) -> Result<Want, DecodeError> {
        let mut state = self.shared.lock();
        if self.shared.cancel.is_cancelled() {
            return Err(DecodeError::Cancelled);
        }
        Ok(match state.seek.take() {
            Some(index) => Want::Seek(index),
            None if state.ended || state.frames.len() >= ahead => Want::Nothing,
            None => Want::Frame,
        })
    }

    /// Returns false when another frame was asked for in the meantime.
    fn push(&self, frame: Arc<ReadyFrame>) -> bool {
        let mut state = self.shared.lock();
        if state.seek.is_some() {
            return false;
        }
        state.frames.push_back(frame);
        self.wake_if_awaited(state);
        true
    }

    /// Waits until there is something to do.
    fn wait(&self, ahead: usize) {
        let mut state = self.shared.lock();
        while !self.shared.cancel.is_cancelled()
            && state.seek.is_none()
            && (state.ended || state.frames.len() >= ahead)
        {
            let woken = self.shared.room.wait(state);
            state = woken.unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The interface shows the number, so it is told of it.
    fn count(&self, count: Option<u32>) {
        self.shared.lock().count = count;
        (self.wake)();
    }

    /// The last round is over.
    fn rest(&self) {
        let mut state = self.shared.lock();
        if state.seek.is_none() {
            state.ended = true;
            self.wake_if_awaited(state);
        }
    }

    fn end(&self) {
        let mut state = self.shared.lock();
        state.ended = true;
        state.gone = true;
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

/// The frames of a file by their number. The first ones stay in memory, the others are decoded
/// again in each round.
struct Reel<'a> {
    frames: Box<dyn FrameReader>,
    cancel: &'a Cancel,
    limits: &'a Limits,
    kept: Vec<Arc<ReadyFrame>>,
    bytes: usize,
    /// There is no room for more in `kept`.
    is_full: bool,
    /// The frame that the reader gives next.
    at: u32,
    /// The first frame behind `kept`, which was decoded before its time.
    spare: Option<Arc<ReadyFrame>>,
    count: Option<u32>,
}

enum Found {
    Frame(Arc<ReadyFrame>),
    /// Others had to be decoded first. Ask again.
    Later,
    /// There is no such frame.
    End,
}

impl Reel<'_> {
    fn decode(&mut self) -> Result<Option<Arc<ReadyFrame>>, DecodeError> {
        if self.at >= self.limits.max_frames {
            self.count = Some(self.at);
            return Ok(None);
        }
        // Each frame has the time that a whole picture has.
        let limits = Limits {
            deadline: Limits::for_open().deadline,
            ..self.limits.clone()
        };
        let ctx = DecodeCtx::new(self.cancel, &limits);
        let next = self.frames.next(&ctx);
        let next = next.and_then(|frame| {
            let frame = frame.map(|frame| ready(&frame, self.at, self.cancel));
            frame.transpose()
        });
        let frame = match next {
            // What was good is repeated, as browsers do it.
            Err(error) if self.at >= 2 && !matches!(error, DecodeError::Cancelled) => {
                tracing::warn!(%error, count = self.at, "an animation is damaged");
                None
            }
            next => next?,
        };
        let Some(frame) = frame else {
            self.count = Some(self.at);
            return Ok(None);
        };
        if self.at as usize == self.kept.len() && !self.is_full {
            let bytes = self.bytes + frame.rows.len();
            if bytes > KEEP_BYTES && self.kept.len() >= 2 {
                self.is_full = true;
            } else {
                self.bytes = bytes;
                self.kept.push(Arc::clone(&frame));
            }
        }
        self.at += 1;
        Ok(Some(frame))
    }

    fn rewind(&mut self) -> Result<(), DecodeError> {
        self.spare = None;
        self.at = 0;
        self.frames.rewind()
    }

    /// Decodes one frame at most.
    fn find(&mut self, index: u32) -> Result<Found, DecodeError> {
        if let Some(kept) = self.kept.get(index as usize) {
            return Ok(Found::Frame(Arc::clone(kept)));
        }
        if self.count.is_some_and(|count| index >= count) {
            return Ok(Found::End);
        }
        if let Some(spare) = self.spare.take_if(|spare| spare.index == index) {
            return Ok(Found::Frame(spare));
        }
        if self.at > index {
            self.rewind()?;
        }
        Ok(match self.decode()? {
            Some(frame) if frame.index == index => Found::Frame(frame),
            Some(_) => Found::Later,
            None => Found::End,
        })
    }

    /// Something for later while there is time: the rest of a short animation, whose length is
    /// known then, or the way to the first frame that is not in memory. Returns false when nothing
    /// is left to do.
    fn prepare(&mut self, next: u32) -> Result<bool, DecodeError> {
        let kept = self.kept.len() as u32;
        if !self.is_full {
            if self.count.is_some() {
                return Ok(false);
            }
            let frame = self.decode()?;
            self.spare = frame.filter(|_| self.is_full);
            return Ok(true);
        }
        let first = self.spare.as_ref().map_or(self.at, |spare| spare.index);
        if first > kept && next <= kept {
            self.rewind()?;
        } else if first < kept {
            self.decode()?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}

fn play(
    name: &str,
    source: impl FnOnce(u64, &Cancel) -> Result<Arc<dyn ByteSource>, DecodeError>,
    max_side: u32,
    output: &Output,
) -> Result<(), DecodeError> {
    let (cancel, limits) = (&output.shared.cancel, &Limits::for_open());
    let source = source(limits.max_input_bytes, cancel)?;
    let opened = open(&source, Some(name), &DecodeCtx::new(cancel, limits))?;
    if opened.reader.info().size.long_edge() > max_side {
        return Ok(());
    }
    let Some(frames) = opened.reader.frames() else {
        return Ok(());
    };
    let promised = frames.info().frames;
    let mut reel = Reel {
        frames,
        cancel,
        limits,
        kept: Vec::new(),
        bytes: 0,
        is_full: false,
        at: 0,
        spare: None,
        count: None,
    };
    while reel.kept.len() < 2 {
        // A file with one frame is a still picture, which is on screen already.
        if reel.decode()?.is_none() {
            return Ok(());
        }
    }
    let large = reel.kept[0].rows.len().max(1);
    let ahead = (AHEAD_BYTES / large).clamp(2, AHEAD);
    let mut told = promised;
    output.count(told);
    let (mut next, mut round) = (0, 1_u32);
    loop {
        match output.wants(ahead)? {
            Want::Seek(index) => (next, round) = (index, 1),
            Want::Frame => match reel.find(next)? {
                Found::Frame(frame) => next += u32::from(output.push(frame)),
                Found::Later => {}
                Found::End => {
                    let loops = reel.frames.info().loops;
                    let is_endless = tune::ANIMATION_LOOPS.choice() == 1;
                    if is_endless || loops.is_none_or(|loops| round < loops) {
                        round = round.saturating_add(1);
                        next = 0;
                    } else {
                        output.rest();
                    }
                }
            },
            Want::Nothing => {
                if !reel.prepare(next)? {
                    output.wait(ahead);
                }
            }
        }
        let count = reel.count.or(promised);
        if count != told {
            told = count;
            output.count(count);
        }
    }
}

fn ready(frame: &Frame, index: u32, cancel: &Cancel) -> Result<Arc<ReadyFrame>, DecodeError> {
    let pixels = &frame.pixels;
    let prepared = Prepared::new(pixels)?;
    let mut rows = Rows::default();
    prepared.write(pixels, &mut rows, cancel)?;
    Ok(Arc::new(ReadyFrame {
        index,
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

    #[test]
    fn a_seek_gives_any_frame_also_after_the_end() {
        let (mut stream, woken) = start("animated.png");
        while take(&mut stream, &woken).is_some() {}
        assert_eq!(stream.count(), Some(2));
        for wanted in [1, 0, 1] {
            stream.seek(wanted);
            let frame = take(&mut stream, &woken).unwrap();
            assert_eq!(frame.index, wanted);
        }
    }
}
