//! Where the fields are that no function of FFmpeg gives, in bytes from the start of their struct.
//! For systems with 64 bits, on which the C compilers in use agree.

const _: () = assert!(size_of::<usize>() == 8);

/// `AVIOContext`, the same in all versions.
pub const IO_BUFFER: usize = 8;

/// `AVPacket`, the same in all versions.
pub const PACKET_PTS: usize = 8;
pub const PACKET_DTS: usize = 16;
pub const PACKET_DATA: usize = 24;
pub const PACKET_SIZE: usize = 32;
pub const PACKET_STREAM: usize = 36;
pub const PACKET_FLAGS: usize = 40;

/// `AVStream`, the same in all versions.
pub const STREAM_CODEC: usize = 16;
pub const STREAM_TIME_BASE: usize = 32;
pub const STREAM_START: usize = 40;
pub const STREAM_DURATION: usize = 48;
pub const STREAM_DISPOSITION: usize = 64;
pub const STREAM_DISCARD: usize = 68;
/// A whole `AVPacket`.
pub const STREAM_PICTURE: usize = 96;

/// `AVFormatContext`, up to here the same in all versions.
pub const INPUT_IO: usize = 32;
pub const INPUT_STREAM_COUNT: usize = 44;
pub const INPUT_STREAMS: usize = 48;

/// `AVCodec`, the same in all versions.
pub const CODEC_MAX_LOWRES: usize = 28;

/// `AVFrame`, up to here the same in all versions.
pub const FRAME_DATA: usize = 0;
pub const FRAME_STRIDES: usize = 64;
pub const FRAME_WIDTH: usize = 104;
pub const FRAME_HEIGHT: usize = 108;
pub const FRAME_FORMAT: usize = 116;

/// `AVCodecParameters`, up to here the same in all versions.
pub const CODEC_TYPE: usize = 0;
pub const CODEC_ID: usize = 4;

/// The rest, which differs.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Major versions of the libraries that belong together.
    pub avutil: u32,
    pub swresample: u32,
    pub avcodec: u32,
    pub avformat: u32,
    pub swscale: u32,

    /// `AVFormatContext`
    pub input_duration: usize,

    /// `AVCodecParameters`
    pub codec_side_data: usize,
    pub codec_side_data_count: usize,
    pub codec_width: usize,
    pub codec_height: usize,
    pub codec_range: usize,
    pub codec_transfer: usize,
    pub codec_space: usize,

    /// `AVFrame`
    pub frame_range: usize,
    pub frame_transfer: usize,
    pub frame_space: usize,
}

/// The newest first, which is also the one that is shipped.
pub const LAYOUTS: [Layout; 4] = [
    // 9.x
    Layout {
        avutil: 61,
        swresample: 7,
        avcodec: 63,
        avformat: 63,
        swscale: 10,
        ..NEW
    },
    // 8.x
    NEW,
    // 7.x
    Layout {
        avutil: 59,
        swresample: 5,
        avcodec: 61,
        avformat: 61,
        swscale: 8,
        frame_range: 296,
        frame_transfer: 304,
        frame_space: 308,
        ..NEW
    },
    // 6.1. A 6.0 has no function for the side data of a stream and is refused for that.
    Layout {
        avutil: 58,
        swresample: 4,
        avcodec: 60,
        avformat: 60,
        swscale: 7,
        input_duration: 72,
        codec_side_data: 176,
        codec_side_data_count: 184,
        codec_width: 56,
        codec_height: 60,
        codec_range: 76,
        codec_transfer: 84,
        codec_space: 88,
        frame_range: 320,
        frame_transfer: 328,
        frame_space: 332,
    },
];

const NEW: Layout = Layout {
    avutil: 60,
    swresample: 6,
    avcodec: 62,
    avformat: 62,
    swscale: 9,
    input_duration: 104,
    codec_side_data: 32,
    codec_side_data_count: 40,
    codec_width: 72,
    codec_height: 76,
    codec_range: 100,
    codec_transfer: 108,
    codec_space: 112,
    frame_range: 280,
    frame_transfer: 288,
    frame_space: 292,
};
