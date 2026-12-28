//! Containers: from an open file to the packets of one stream.

use std::ffi::{CString, c_int, c_void};
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::{ptr, slice};

use crate::layout::*;
use crate::library::{Dictionary, Error, Library, check, constant};
use crate::sys::*;

/// What FFmpeg reads at a time. Larger packets go past this buffer.
const BUFFER: usize = 64 << 10;

/// An open file, read by one thread. Its methods may block, and must not call into FFmpeg.
pub trait Source {
    /// `None` when it is unknown.
    fn size(&mut self) -> Option<u64>;

    /// May give fewer bytes than there is room for. 0 is the end, and `None` a failure, after which
    /// FFmpeg gives up soon.
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Option<usize>;
}

/// An open container.
pub struct Input<'a> {
    library: &'static Library,
    context: *mut AVFormatContext,
    io: *mut AVIOContext,
    reader: *mut Reader<'a>,
    /// The reader is ours, and FFmpeg must not go to other threads with it.
    _source: PhantomData<Box<Reader<'a>>>,
}

struct Reader<'a> {
    source: Box<dyn Source + 'a>,
    offset: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Video,
    Audio,
    Other,
}

/// What the container says about a stream. Zero and `None` stand for unknown.
#[derive(Clone, Debug)]
pub struct Stream {
    pub index: usize,
    pub kind: Kind,
    pub codec_id: i32,
    /// Short name of FFmpeg, such as `h264`.
    pub codec: &'static str,
    pub size: [u32; 2],
    /// In seconds.
    pub duration: Option<f64>,
    /// Clockwise, in degrees from 0 to 359.
    pub rotation: u32,
    /// A cover, or another picture for the whole file.
    pub is_picture: bool,
    pub(crate) range: i32,
    pub(crate) transfer: i32,
    pub(crate) space: i32,
}

/// One piece of a stream, for a picture as a rule.
pub struct Packet {
    pub(crate) library: &'static Library,
    pub(crate) packet: *mut AVPacket,
}

impl<'a> Input<'a> {
    /// Reads the head of the file. `name` helps to tell formats apart, and nothing is opened by it.
    /// `limit` is how many bytes may be read to learn about the streams.
    pub fn open(
        library: &'static Library,
        source: Box<dyn Source + 'a>,
        name: &str,
        limit: u32,
    ) -> Result<Self, Error> {
        let functions = &library.functions;
        let name = CString::new(name).map_err(|_| Error::INVALID)?;
        // SAFETY: FFmpeg owns the buffer from here on, or `Drop` frees it.
        let (context, buffer) = unsafe {
            (
                (functions.avformat_alloc_context)(),
                (functions.av_malloc)(BUFFER).cast::<u8>(),
            )
        };
        let mut input = Self {
            library,
            context,
            io: ptr::null_mut(),
            reader: Box::into_raw(Box::new(Reader { source, offset: 0 })),
            _source: PhantomData,
        };
        if buffer.is_null() {
            return Err(Error::MEMORY);
        }
        // SAFETY: the reader lives until `Drop` has freed this.
        input.io = unsafe {
            (functions.avio_alloc_context)(
                buffer,
                BUFFER as c_int,
                0,
                input.reader.cast(),
                Some(read),
                None,
                Some(seek),
            )
        };
        if input.io.is_null() {
            let mut buffer = buffer;
            // SAFETY: nobody has taken the buffer.
            unsafe { (functions.av_freep)((&raw mut buffer).cast()) };
            return Err(Error::MEMORY);
        }
        if input.context.is_null() {
            return Err(Error::MEMORY);
        }
        let limit = limit.to_string();
        let mut options = Dictionary::new(
            library,
            &[
                (c"probesize", limit.as_str()),
                (c"analyzeduration", "1000000"),
                (c"fpsprobesize", "0"),
                // Lists such as HLS name other files and addresses, which nobody has asked for.
                (c"protocol_whitelist", "none"),
            ],
        );
        // SAFETY: the context is new, and the field takes our reader. When it fails, FFmpeg frees
        // the context and sets the pointer to null.
        let opened = unsafe {
            field_mut::<*mut AVIOContext>(input.context, INPUT_IO).write(input.io);
            (functions.avformat_open_input)(
                &mut input.context,
                name.as_ptr(),
                ptr::null(),
                &mut options.entries,
            )
        };
        check(opened)?;
        Ok(input)
    }

    pub(crate) fn library(&self) -> &'static Library {
        self.library
    }

    /// Reads and decodes a little to learn what the head of the file does not say.
    pub fn probe(&mut self) -> Result<(), Error> {
        let probe = self.library.functions.avformat_find_stream_info;
        // SAFETY: the file is open. Options for the streams may be left out.
        check(unsafe { probe(self.context, ptr::null_mut()) })
    }

    /// Length of the longest stream in seconds.
    pub fn duration(&self) -> Option<f64> {
        // SAFETY: the file is open, and the place is that of an i64.
        let own: i64 = unsafe { field(self.context, self.library.layout.input_duration) };
        if own > 0 {
            return Some(own as f64 / AV_TIME_BASE as f64);
        }
        let streams = (0..self.stream_count()).filter_map(|index| {
            let stream = self.stream(index)?;
            self.stream_duration(stream)
        });
        streams.reduce(f64::max)
    }

    pub fn streams(&self) -> Vec<Stream> {
        let count = self.stream_count();
        (0..count).filter_map(|index| self.facts(index)).collect()
    }

    fn stream_count(&self) -> usize {
        // SAFETY: the file is open, and the place is that of an unsigned int.
        unsafe { field::<u32, _>(self.context, INPUT_STREAM_COUNT) as usize }
    }

    pub(crate) fn stream(&self, index: usize) -> Option<*mut AVStream> {
        if index >= self.stream_count() {
            return None;
        }
        // SAFETY: FFmpeg has as many pointers there as it says.
        let stream = unsafe {
            let streams: *mut *mut AVStream = field(self.context, INPUT_STREAMS);
            streams.add(index).read()
        };
        (!stream.is_null()).then_some(stream)
    }

    pub(crate) fn parameters(&self, index: usize) -> Option<*mut AVCodecParameters> {
        // SAFETY: the stream is valid for as long as the file is open.
        let codec: *mut AVCodecParameters = unsafe { field(self.stream(index)?, STREAM_CODEC) };
        (!codec.is_null()).then_some(codec)
    }

    fn stream_duration(&self, stream: *mut AVStream) -> Option<f64> {
        // SAFETY: the stream is one of ours, and the places are of these types.
        let (length, base) = unsafe {
            (
                field::<i64, _>(stream, STREAM_DURATION),
                field::<AVRational, _>(stream, STREAM_TIME_BASE),
            )
        };
        (length > 0 && base.num > 0 && base.den > 0)
            .then(|| length as f64 * f64::from(base.num) / f64::from(base.den))
    }

    fn facts(&self, index: usize) -> Option<Stream> {
        let stream = self.stream(index)?;
        let codec = self.parameters(index)?;
        let layout = &self.library.layout;
        // SAFETY: both structs are valid while the file is open, and the places are of these types.
        unsafe {
            let int = |at: usize| field::<c_int, _>(codec, at);
            let side = |at: usize| u32::try_from(int(at)).unwrap_or(0);
            let disposition: c_int = field(stream, STREAM_DISPOSITION);
            let stored: c_int = field(stream, STREAM_PICTURE + PACKET_SIZE);
            let codec_id = int(CODEC_ID);
            Some(Stream {
                index,
                kind: match int(CODEC_TYPE) {
                    AVMEDIA_TYPE_VIDEO => Kind::Video,
                    AVMEDIA_TYPE_AUDIO => Kind::Audio,
                    _ => Kind::Other,
                },
                codec_id,
                codec: constant((self.library.functions.avcodec_get_name)(codec_id)),
                size: [side(layout.codec_width), side(layout.codec_height)],
                duration: self.stream_duration(stream),
                rotation: self.rotation(codec),
                is_picture: disposition & AV_DISPOSITION_ATTACHED_PIC != 0 && stored > 0,
                range: int(layout.codec_range),
                transfer: int(layout.codec_transfer),
                space: int(layout.codec_space),
            })
        }
    }

    /// # Safety
    /// The parameters are those of an open file.
    unsafe fn rotation(&self, codec: *const AVCodecParameters) -> u32 {
        let (layout, functions) = (&self.library.layout, &self.library.functions);
        // SAFETY: the list has as many entries as it says, and the matrix has nine numbers of 32
        // bits, which `size` proves.
        let degrees = unsafe {
            let list: *const AVPacketSideData = field(codec, layout.codec_side_data);
            let count: c_int = field(codec, layout.codec_side_data_count);
            if list.is_null() || count <= 0 {
                return 0;
            }
            let find = functions.av_packet_side_data_get;
            let entry = find(list, count, AV_PKT_DATA_DISPLAYMATRIX);
            if entry.is_null() || (*entry).size < 36 || (*entry).data.is_null() {
                return 0;
            }
            (functions.av_display_rotation_get)((*entry).data.cast())
        };
        // FFmpeg turns against the clock.
        if degrees.is_finite() {
            (-degrees).round().rem_euclid(360.0) as u32
        } else {
            0
        }
    }

    /// Reads no other stream from now on.
    pub fn keep_only(&mut self, index: usize) {
        for other in (0..self.stream_count()).filter(|other| *other != index) {
            if let Some(stream) = self.stream(other) {
                // SAFETY: the field is made for the program to write, and has the size of an int.
                unsafe { field_mut::<c_int>(stream, STREAM_DISCARD).write(AVDISCARD_ALL) };
            }
        }
    }

    /// Goes to the last key frame that is not behind this place.
    pub fn seek(&mut self, index: usize, seconds: f64) -> Result<(), Error> {
        let stream = self.stream(index).ok_or(Error::INVALID)?;
        // SAFETY: the stream is one of ours, and the places are of these types.
        let (start, base) = unsafe {
            (
                field::<i64, _>(stream, STREAM_START),
                field::<AVRational, _>(stream, STREAM_TIME_BASE),
            )
        };
        if base.num <= 0 || base.den <= 0 {
            return Err(Error::INVALID);
        }
        let start = if start == AV_NOPTS_VALUE { 0 } else { start };
        let to = (seconds * f64::from(base.den) / f64::from(base.num)) as i64;
        let (index, to) = (index as c_int, start.saturating_add(to));
        let seek = self.library.functions.av_seek_frame;
        // SAFETY: the file is open.
        check(unsafe { seek(self.context, index, to, AVSEEK_FLAG_BACKWARD) })
    }

    /// Reads the next packet of any stream that is kept. [`Error::END`] at the end.
    pub fn read(&mut self, packet: &mut Packet) -> Result<(), Error> {
        let functions = &self.library.functions;
        // SAFETY: the packet is ours, and is emptied before it is filled again.
        check(unsafe {
            (functions.av_packet_unref)(packet.packet);
            (functions.av_read_frame)(self.context, packet.packet)
        })
    }

    /// Width of a pixel in relation to its height.
    pub(crate) fn pixel_shape(&self, index: usize, frame: *mut AVFrame) -> f64 {
        let Some(stream) = self.stream(index) else {
            return 1.0;
        };
        let guess = self.library.functions.av_guess_sample_aspect_ratio;
        // SAFETY: all three are valid.
        let shape = unsafe { guess(self.context, stream, frame) };
        if shape.num > 0 && shape.den > 0 {
            f64::from(shape.num) / f64::from(shape.den)
        } else {
            1.0
        }
    }
}

impl Drop for Input<'_> {
    fn drop(&mut self) {
        let functions = &self.library.functions;
        // SAFETY: all of it was made in `open` and is freed once. FFmpeg takes null, leaves an IO of
        // the program alone, and may have put another buffer into it. The reader goes last.
        unsafe {
            (functions.avformat_close_input)(&mut self.context);
            if !self.io.is_null() {
                (functions.av_freep)(field_mut::<*mut u8>(self.io, IO_BUFFER).cast());
                (functions.avio_context_free)(&mut self.io);
            }
            drop(Box::from_raw(self.reader));
        }
    }
}

impl Packet {
    pub fn new(library: &'static Library) -> Result<Self, Error> {
        // SAFETY: the function takes nothing.
        let packet = unsafe { (library.functions.av_packet_alloc)() };
        if packet.is_null() {
            return Err(Error::MEMORY);
        }
        Ok(Self { library, packet })
    }

    pub fn stream(&self) -> usize {
        // SAFETY: the packet is ours, and the place is that of an int.
        let index: c_int = unsafe { field(self.packet, PACKET_STREAM) };
        usize::try_from(index).unwrap_or(usize::MAX)
    }

    pub fn is_key(&self) -> bool {
        // SAFETY: as above.
        let flags: c_int = unsafe { field(self.packet, PACKET_FLAGS) };
        flags & AV_PKT_FLAG_KEY != 0
    }

    /// In the unit of the stream.
    pub fn time(&self) -> Option<i64> {
        // SAFETY: as above, for an i64.
        let [shown, decoded]: [i64; 2] = unsafe {
            [
                field(self.packet, PACKET_PTS),
                field(self.packet, PACKET_DTS),
            ]
        };
        [shown, decoded].into_iter().find(|t| *t != AV_NOPTS_VALUE)
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: the packet is ours and goes once.
        unsafe { (self.library.functions.av_packet_free)(&mut self.packet) };
    }
}

/// # Safety
/// `base` points to a struct of FFmpeg with a `T` at this place.
pub(crate) unsafe fn field<T: Copy, B>(base: *const B, at: usize) -> T {
    // SAFETY: up to the caller.
    unsafe { base.cast::<u8>().add(at).cast::<T>().read() }
}

/// # Safety
/// As for [`field`].
pub(crate) unsafe fn field_mut<T>(base: *mut impl Sized, at: usize) -> *mut T {
    // SAFETY: up to the caller.
    unsafe { base.cast::<u8>().add(at).cast::<T>() }
}

/// A panic must not run through the C code.
fn guarded<T>(work: impl FnOnce() -> Option<T>) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(None)
}

unsafe extern "C" fn read(opaque: *mut c_void, buf: *mut u8, len: c_int) -> c_int {
    let Ok(len) = usize::try_from(len) else {
        return AVERROR_INVALIDDATA;
    };
    // SAFETY: FFmpeg passes the reader of `open`, on the thread that called it, and room for `len`
    // bytes, which it does not promise to be initialised.
    let (reader, buf) = unsafe {
        ptr::write_bytes(buf, 0, len);
        (
            &mut *opaque.cast::<Reader<'_>>(),
            slice::from_raw_parts_mut(buf, len),
        )
    };
    match guarded(|| reader.source.read(reader.offset, buf)) {
        Some(0) => AVERROR_EOF,
        Some(count) => {
            let count = count.min(len);
            reader.offset += count as u64;
            count as c_int
        }
        None => AVERROR_EXIT,
    }
}

unsafe extern "C" fn seek(opaque: *mut c_void, offset: i64, whence: c_int) -> i64 {
    // SAFETY: as in `read`.
    let reader = unsafe { &mut *opaque.cast::<Reader<'_>>() };
    let mut size = || guarded(|| reader.source.size()).and_then(|size| i64::try_from(size).ok());
    let to = match whence & !AVSEEK_FORCE {
        AVSEEK_SIZE => return size().unwrap_or(AVERROR_INVALIDDATA.into()),
        0 => Some(offset),
        1 => i64::try_from(reader.offset)
            .ok()
            .and_then(|now| now.checked_add(offset)),
        2 => size().and_then(|size| size.checked_add(offset)),
        _ => None,
    };
    match to.map(u64::try_from) {
        Some(Ok(to)) => {
            reader.offset = to;
            to as i64
        }
        _ => AVERROR_INVALIDDATA.into(),
    }
}
