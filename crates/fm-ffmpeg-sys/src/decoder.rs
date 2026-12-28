//! From packets to pictures in RGB.

use std::ffi::c_int;
use std::{ptr, slice};

use crate::input::{Input, Packet, field};
use crate::layout::*;
use crate::library::{Dictionary, Error, Library, check};
use crate::sys::*;

/// Pixels of the largest picture that is decoded, which is a little above 12K.
const MOST_PIXELS: &str = "100000000";
/// Of SIMD in swscale. It may write up to the end of the last block of a row.
const ALIGN: usize = 64;

/// Decodes key frames. The parts of one may be decoded at the same time.
pub struct Decoder {
    library: &'static Library,
    context: *mut AVCodecContext,
    index: usize,
    stream: crate::Stream,
}

/// A decoded picture.
pub struct Frame {
    library: &'static Library,
    frame: *mut AVFrame,
    size: [u32; 2],
    pixel_shape: f64,
    range: i32,
    transfer: i32,
    space: i32,
}

/// Rows of RGBA with padding between them.
pub struct Scaled {
    lines: Vec<Line>,
    row: usize,
    stride: usize,
}

#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct Line([u8; ALIGN]);

impl Decoder {
    /// `edge` is the long edge that is needed. Some old codecs can decode a smaller picture.
    pub fn open(input: &Input<'_>, stream: &crate::Stream, edge: u32) -> Result<Self, Error> {
        let library = input.library();
        let functions = &library.functions;
        let parameters = input.parameters(stream.index).ok_or(Error::INVALID)?;
        // SAFETY: codecs are constants of FFmpeg, and the context is freed in `Drop`.
        let (codec, context) = unsafe {
            let codec = (functions.avcodec_find_decoder)(stream.codec_id);
            if codec.is_null() {
                return Err(Error::INVALID);
            }
            (codec, (functions.avcodec_alloc_context3)(codec))
        };
        if context.is_null() {
            return Err(Error::MEMORY);
        }
        let decoder = Self {
            library,
            context,
            index: stream.index,
            stream: stream.clone(),
        };
        // SAFETY: the codec is valid, and the place is that of a u8.
        let most: u8 = unsafe { field(codec, CODEC_MAX_LOWRES) };
        let long = stream.size[0].max(stream.size[1]);
        let halvings = (0..=u32::from(most).min(3)).rev();
        let lowres = halvings.into_iter().find(|by| long >> by >= edge.max(1));
        let lowres = lowres.unwrap_or(0).to_string();
        let mut options = Dictionary::new(
            library,
            &[
                // For the slices, rows or tiles of a frame, where the file has them. Threads for frames
                // would hold the only one back.
                (c"threads", "4"),
                (c"thread_type", "slice"),
                (c"skip_frame", "nokey"),
                (c"skip_loop_filter", "all"),
                // The grain is left out, since nobody sees it in a small picture.
                (c"export_side_data", "film_grain"),
                (c"flags", "+output_corrupt"),
                (c"lowres", &lowres),
                (c"max_pixels", MOST_PIXELS),
            ],
        );
        // SAFETY: the context and the parameters are valid, and FFmpeg copies the latter.
        unsafe {
            check((functions.avcodec_parameters_to_context)(
                context, parameters,
            ))?;
            check((functions.avcodec_open2)(
                context,
                codec,
                &mut options.entries,
            ))?;
        }
        Ok(decoder)
    }

    /// Decodes one packet by itself.
    pub fn picture(&mut self, input: &Input<'_>, packet: &Packet) -> Result<Option<Frame>, Error> {
        self.decode(input, packet.packet)
    }

    /// Decodes the picture that the container keeps for its stream.
    pub fn stored_picture(&mut self, input: &Input<'_>) -> Result<Option<Frame>, Error> {
        let stream = input.stream(self.index).ok_or(Error::INVALID)?;
        // SAFETY: the stream has a whole packet at this place.
        let packet = unsafe { stream.cast::<u8>().add(STREAM_PICTURE).cast::<AVPacket>() };
        self.decode(input, packet)
    }

    fn decode(
        &mut self,
        input: &Input<'_>,
        packet: *const AVPacket,
    ) -> Result<Option<Frame>, Error> {
        // SAFETY: the context is open, and the packet has a whole key frame.
        let frame = unsafe { Frame::decode(self.library, self.context, packet) }?;
        let Some(mut frame) = frame else {
            return Ok(None);
        };
        // The container knows it when the stream itself says 0 or 2, unspecified.
        if frame.range == 0 {
            frame.range = self.stream.range;
        }
        if matches!(frame.transfer, 0 | 2) {
            frame.transfer = self.stream.transfer;
        }
        // Here 0 is RGB.
        if frame.space == 2 {
            frame.space = self.stream.space;
        }
        frame.pixel_shape = input.pixel_shape(self.index, frame.frame);
        Ok(Some(frame))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: the context is ours and goes once.
        unsafe { (self.library.functions.avcodec_free_context)(&mut self.context) };
    }
}

impl Frame {
    /// Decodes one packet by itself.
    ///
    /// # Safety
    /// `context` is an open decoder and `packet` is valid.
    pub(crate) unsafe fn decode(
        library: &'static Library,
        context: *mut AVCodecContext,
        packet: *const AVPacket,
    ) -> Result<Option<Self>, Error> {
        let functions = &library.functions;
        // SAFETY: the context is open, and the packet lives until the picture is there. Without the
        // null after it, a decoder keeps the picture until more packets arrive.
        unsafe {
            (functions.avcodec_flush_buffers)(context);
            check((functions.avcodec_send_packet)(context, packet))?;
            check((functions.avcodec_send_packet)(context, ptr::null()))?;
        }
        // SAFETY: the function takes nothing.
        let frame = unsafe { (functions.av_frame_alloc)() };
        if frame.is_null() {
            return Err(Error::MEMORY);
        }
        let mut frame = Self {
            library,
            frame,
            size: [0; 2],
            pixel_shape: 1.0,
            range: 0,
            transfer: 0,
            space: 0,
        };
        // SAFETY: both are valid.
        let received = unsafe { (functions.avcodec_receive_frame)(context, frame.frame) };
        match received {
            AVERROR_EOF | AVERROR_EAGAIN => return Ok(None),
            code => check(code)?,
        }
        let layout = &library.layout;
        let int = |at: usize| -> c_int {
            // SAFETY: the frame is valid, and all places asked for are those of an int.
            unsafe { field(frame.frame, at) }
        };
        let side = |at: usize| u32::try_from(int(at)).unwrap_or(0);
        let size = [side(FRAME_WIDTH), side(FRAME_HEIGHT)];
        if size.contains(&0) {
            return Err(Error::INVALID);
        }
        let (range, transfer) = (int(layout.frame_range), int(layout.frame_transfer));
        let space = int(layout.frame_space);
        frame.size = size;
        (frame.range, frame.transfer, frame.space) = (range, transfer, space);
        Ok(Some(frame))
    }

    /// Takes the place of what the stream says about its colours.
    pub(crate) fn set_colors(&mut self, colors: crate::Colors) {
        if let Some(is_full) = colors.is_full_range {
            self.range = if is_full { 2 } else { 1 };
        }
        match colors.space {
            Some(space) if space != 2 => self.space = space,
            // As in other readers of still pictures.
            _ if self.space == 2 => self.space = 6,
            _ => {}
        }
    }

    /// Of the decoded picture, which can be smaller than the film.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Width of a pixel in relation to its height.
    pub fn pixel_shape(&self) -> f64 {
        self.pixel_shape
    }

    /// Number of the transfer function in H.273: 16 for PQ, 18 for HLG.
    pub fn transfer(&self) -> i32 {
        self.transfer
    }

    /// In RGBA with the full range, in the primaries and the transfer function of the film. `deep`
    /// gives 16 bits per channel, little endian, in place of 8.
    pub fn scaled(&self, to: [u32; 2], deep: bool) -> Result<Scaled, Error> {
        let functions = &self.library.functions;
        let side = |side: u32| c_int::try_from(side).map_err(|_| Error::INVALID);
        let [width, height] = [side(self.size[0])?, side(self.size[1])?];
        let [to_width, to_height] = [side(to[0])?, side(to[1])?];
        let (format, bytes) = if deep {
            (self.library.rgba16, 8)
        } else {
            (self.library.rgba, 4)
        };
        let row = to[0] as usize * bytes;
        let stride = row.next_multiple_of(ALIGN) + ALIGN;
        let mut lines = Vec::new();
        let count = stride / ALIGN * (to[1] as usize + 1);
        lines.try_reserve_exact(count).map_err(|_| Error::MEMORY)?;
        lines.resize(count, Line([0; ALIGN]));
        // SAFETY: the frame is valid, and the place is that of an int.
        let from: c_int = unsafe { field(self.frame, FRAME_FORMAT) };
        // SAFETY: the function takes any numbers and gives null for those it does not know. The
        // filters may be left out.
        let scaler = unsafe {
            (functions.sws_getContext)(
                width,
                height,
                from,
                to_width,
                to_height,
                format,
                // Without the other two green is a step too dark and colours are coarse.
                SWS_AREA | SWS_FULL_CHR_H_INT | SWS_ACCURATE_RND,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if scaler.is_null() {
            return Err(Error::INVALID);
        }
        let space = match self.space {
            // As in mpv, for films that do not say it.
            2 | 3 if width >= 1280 || height > 576 => 1,
            2 | 3 => 5,
            space => space,
        };
        let target = [
            lines.as_mut_ptr().cast::<u8>(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        ];
        let strides = [stride as c_int, 0, 0, 0];
        // SAFETY: the tables are constants of FFmpeg. The planes and strides are those of a decoded
        // frame of this size and format, and the target has a spare row and spare room in each row.
        let rows = unsafe {
            let coefficients = functions.sws_getCoefficients;
            // Formats without a choice refuse this and need nothing.
            (functions.sws_setColorspaceDetails)(
                scaler,
                coefficients(space),
                c_int::from(self.range == 2),
                coefficients(1),
                1,
                0,
                1 << 16,
                1 << 16,
            );
            let base = self.frame.cast::<u8>();
            let rows = (functions.sws_scale)(
                scaler,
                base.add(FRAME_DATA).cast(),
                base.add(FRAME_STRIDES).cast(),
                0,
                height,
                target.as_ptr(),
                strides.as_ptr(),
            );
            (functions.sws_freeContext)(scaler);
            rows
        };
        check(rows)?;
        if rows == 0 {
            return Err(Error::INVALID);
        }
        Ok(Scaled { lines, row, stride })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: the frame is ours and goes once.
        unsafe { (self.library.functions.av_frame_free)(&mut self.frame) };
    }
}

impl Scaled {
    /// The rows without padding. One spare row follows after the last.
    pub fn rows(&self) -> impl Iterator<Item = &[u8]> {
        // SAFETY: a line is nothing but its bytes.
        let bytes = unsafe {
            slice::from_raw_parts(self.lines.as_ptr().cast::<u8>(), self.lines.len() * ALIGN)
        };
        bytes.chunks_exact(self.stride).map(|row| &row[..self.row])
    }
}
