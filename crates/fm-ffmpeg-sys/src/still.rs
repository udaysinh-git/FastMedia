//! Still pictures whose container is read by somebody else.

use std::ffi::{CStr, c_int};
use std::ptr;

use crate::Frame;
use crate::input::{Packet, field};
use crate::layout::PACKET_DATA;
use crate::library::{Dictionary, Error, Library, check};
use crate::sys::*;

/// Pixels of the largest picture that is decoded.
const MOST_PIXELS: &str = "268435456";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StillCodec {
    /// With start codes, and with the parameter sets in front of every picture.
    Hevc,
    Av1,
    Vp8,
}

impl StillCodec {
    /// Only software: a graphics card needs longer to start than for one picture.
    fn names(self) -> &'static [&'static CStr] {
        match self {
            Self::Hevc => &[c"hevc"],
            Self::Av1 => &[c"libdav1d", c"libaom-av1"],
            Self::Vp8 => &[c"vp8"],
        }
    }
}

/// What the container says about the colours.
#[derive(Clone, Copy, Debug, Default)]
pub struct Colors {
    /// Number of the matrix in H.273.
    pub space: Option<i32>,
    pub is_full_range: Option<bool>,
}

/// Decodes any number of pictures, one after the other.
pub struct StillDecoder {
    library: &'static Library,
    context: *mut AVCodecContext,
}

impl StillDecoder {
    /// More than one thread helps with large pictures, when the file is made for it.
    pub fn open(
        library: &'static Library,
        codec: StillCodec,
        threads: usize,
    ) -> Result<Self, Error> {
        let functions = &library.functions;
        let found = codec.names().iter().find_map(|name| {
            // SAFETY: the name ends with zero.
            let codec = unsafe { (functions.avcodec_find_decoder_by_name)(name.as_ptr()) };
            (!codec.is_null()).then_some(codec)
        });
        let codec = found.ok_or(Error::INVALID)?;
        // SAFETY: codecs are constants of FFmpeg, and the context is freed in `Drop`.
        let context = unsafe { (functions.avcodec_alloc_context3)(codec) };
        if context.is_null() {
            return Err(Error::MEMORY);
        }
        let decoder = Self { library, context };
        let threads = threads.to_string();
        let mut options = Dictionary::new(
            library,
            &[
                (c"threads", &threads),
                // The other kind works on many pictures at the same time.
                (c"thread_type", "slice"),
                // It changes no other pixel of a still picture, and nobody sees it in a small one.
                (c"skip_loop_filter", "all"),
                (c"err_detect", "explode"),
                (c"max_pixels", MOST_PIXELS),
            ],
        );
        // SAFETY: the context and the codec are valid.
        let opened = unsafe { (functions.avcodec_open2)(context, codec, &mut options.entries) };
        check(opened)?;
        Ok(decoder)
    }

    pub fn picture(&mut self, data: &[u8], colors: Colors) -> Result<Option<Frame>, Error> {
        let packet = Packet::new(self.library)?;
        let size = c_int::try_from(data.len()).map_err(|_| Error::INVALID)?;
        // SAFETY: the packet is ours and gets room for `size` bytes, which do not overlap `data`.
        unsafe {
            check((self.library.functions.av_new_packet)(packet.packet, size))?;
            let to: *mut u8 = field(packet.packet, PACKET_DATA);
            ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
        }
        // SAFETY: the context is open, and the packet has the whole picture.
        let frame = unsafe { Frame::decode(self.library, self.context, packet.packet) }?;
        Ok(frame.map(|mut frame| {
            frame.set_colors(colors);
            frame
        }))
    }
}

impl Drop for StillDecoder {
    fn drop(&mut self) {
        // SAFETY: the context is ours and goes once.
        unsafe { (self.library.functions.avcodec_free_context)(&mut self.context) };
    }
}
