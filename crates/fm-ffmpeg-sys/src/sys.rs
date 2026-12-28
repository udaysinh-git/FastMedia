//! The names of C, as in the headers of FFmpeg.

#![allow(non_camel_case_types, non_snake_case)]

use std::ffi::{c_char, c_int, c_uint, c_void};

macro_rules! opaque {
    ($($name:ident)*) => {
        $(
            /// Only pointers to it exist. Fields are read through [`crate::layout`].
            #[repr(C)]
            pub struct $name {
                _private: [u8; 0],
            }
        )*
    };
}

opaque! {
    AVFormatContext AVInputFormat AVIOContext AVStream AVCodecParameters AVCodecContext AVCodec
    AVPacket AVFrame AVDictionary SwsContext SwsFilter
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AVRational {
    pub num: c_int,
    pub den: c_int,
}

#[repr(C)]
pub struct AVPacketSideData {
    pub data: *mut u8,
    pub size: usize,
    pub kind: c_int,
}

pub const AVMEDIA_TYPE_VIDEO: c_int = 0;
pub const AVMEDIA_TYPE_AUDIO: c_int = 1;
pub const AVDISCARD_ALL: c_int = 48;
pub const AV_DISPOSITION_ATTACHED_PIC: c_int = 0x400;
pub const AVSEEK_FLAG_BACKWARD: c_int = 1;
pub const AVSEEK_SIZE: c_int = 0x10000;
pub const AVSEEK_FORCE: c_int = 0x20000;
pub const AV_PKT_FLAG_KEY: c_int = 1;
pub const AV_PKT_DATA_DISPLAYMATRIX: c_int = 5;
pub const AV_NOPTS_VALUE: i64 = i64::MIN;
pub const AV_TIME_BASE: i64 = 1_000_000;
pub const AV_LOG_QUIET: c_int = -8;
pub const SWS_AREA: c_int = 0x20;
pub const SWS_FULL_CHR_H_INT: c_int = 0x2000;
pub const SWS_ACCURATE_RND: c_int = 0x4_0000;

pub const AVERROR_EOF: c_int = tag(*b"EOF ");
pub const AVERROR_EXIT: c_int = tag(*b"EXIT");
pub const AVERROR_INVALIDDATA: c_int = tag(*b"INDA");
pub const AVERROR_EAGAIN: c_int = if cfg!(target_os = "macos") { -35 } else { -11 };
pub const AVERROR_ENOMEM: c_int = -12;

const fn tag(name: [u8; 4]) -> c_int {
    -i32::from_le_bytes(name)
}

pub type ReadPacket = unsafe extern "C" fn(*mut c_void, *mut u8, c_int) -> c_int;
pub type Seek = unsafe extern "C" fn(*mut c_void, i64, c_int) -> i64;

/// Declares the functions once: as a table of pointers and as the names to look for.
macro_rules! functions {
    ($($library:ident { $(fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)?;)* })*) => {
        /// The functions of the loaded libraries.
        pub struct Functions {
            $($(pub $name: unsafe extern "C" fn($($arg: $ty),*) $(-> $ret)?,)*)*
        }

        /// The libraries that have functions for us.
        pub struct Libraries {
            $(pub $library: libloading::Library,)*
        }

        impl Functions {
            /// # Safety
            /// The libraries have to be those of FFmpeg, and must stay loaded for as long as the
            /// functions are used.
            pub unsafe fn find(libraries: &Libraries) -> Result<Self, libloading::Error> {
                // SAFETY: the types are those of the headers, and the caller keeps the libraries.
                unsafe {
                    Ok(Self { $($($name: *libraries.$library.get(stringify!($name))?,)*)* })
                }
            }
        }
    };
}

functions! {
    avutil {
        fn avutil_version() -> c_uint;
        fn av_log_set_level(level: c_int);
        fn av_strerror(errnum: c_int, errbuf: *mut c_char, errbuf_size: usize) -> c_int;
        fn av_malloc(size: usize) -> *mut c_void;
        fn av_freep(ptr: *mut c_void);
        fn av_dict_set(
            pm: *mut *mut AVDictionary,
            key: *const c_char,
            value: *const c_char,
            flags: c_int,
        ) -> c_int;
        fn av_dict_free(m: *mut *mut AVDictionary);
        fn av_frame_alloc() -> *mut AVFrame;
        fn av_frame_free(frame: *mut *mut AVFrame);
        fn av_get_pix_fmt(name: *const c_char) -> c_int;
        fn av_display_rotation_get(matrix: *const i32) -> f64;
    }
    avcodec {
        fn avcodec_version() -> c_uint;
        fn avcodec_get_name(id: c_int) -> *const c_char;
        fn avcodec_find_decoder(id: c_int) -> *const AVCodec;
        fn avcodec_find_decoder_by_name(name: *const c_char) -> *const AVCodec;
        fn avcodec_alloc_context3(codec: *const AVCodec) -> *mut AVCodecContext;
        fn avcodec_free_context(avctx: *mut *mut AVCodecContext);
        fn avcodec_parameters_to_context(
            codec: *mut AVCodecContext,
            par: *const AVCodecParameters,
        ) -> c_int;
        fn avcodec_open2(
            avctx: *mut AVCodecContext,
            codec: *const AVCodec,
            options: *mut *mut AVDictionary,
        ) -> c_int;
        fn avcodec_send_packet(avctx: *mut AVCodecContext, avpkt: *const AVPacket) -> c_int;
        fn avcodec_receive_frame(avctx: *mut AVCodecContext, frame: *mut AVFrame) -> c_int;
        fn avcodec_flush_buffers(avctx: *mut AVCodecContext);
        fn av_packet_alloc() -> *mut AVPacket;
        fn av_new_packet(pkt: *mut AVPacket, size: c_int) -> c_int;
        fn av_packet_free(pkt: *mut *mut AVPacket);
        fn av_packet_unref(pkt: *mut AVPacket);
        fn av_packet_side_data_get(
            sd: *const AVPacketSideData,
            nb_sd: c_int,
            kind: c_int,
        ) -> *const AVPacketSideData;
    }
    avformat {
        fn avformat_version() -> c_uint;
        fn avformat_alloc_context() -> *mut AVFormatContext;
        fn avformat_open_input(
            ps: *mut *mut AVFormatContext,
            url: *const c_char,
            fmt: *const AVInputFormat,
            options: *mut *mut AVDictionary,
        ) -> c_int;
        fn avformat_find_stream_info(
            ic: *mut AVFormatContext,
            options: *mut *mut AVDictionary,
        ) -> c_int;
        fn avformat_close_input(s: *mut *mut AVFormatContext);
        fn av_read_frame(s: *mut AVFormatContext, pkt: *mut AVPacket) -> c_int;
        fn av_seek_frame(
            s: *mut AVFormatContext,
            stream_index: c_int,
            timestamp: i64,
            flags: c_int,
        ) -> c_int;
        fn av_guess_sample_aspect_ratio(
            format: *mut AVFormatContext,
            stream: *mut AVStream,
            frame: *mut AVFrame,
        ) -> AVRational;
        fn avio_alloc_context(
            buffer: *mut u8,
            buffer_size: c_int,
            write_flag: c_int,
            opaque: *mut c_void,
            read_packet: Option<ReadPacket>,
            write_packet: Option<ReadPacket>,
            seek: Option<Seek>,
        ) -> *mut AVIOContext;
        fn avio_context_free(s: *mut *mut AVIOContext);
    }
    swscale {
        fn swscale_version() -> c_uint;
        fn sws_getContext(
            src_w: c_int,
            src_h: c_int,
            src_format: c_int,
            dst_w: c_int,
            dst_h: c_int,
            dst_format: c_int,
            flags: c_int,
            src_filter: *mut SwsFilter,
            dst_filter: *mut SwsFilter,
            param: *const f64,
        ) -> *mut SwsContext;
        fn sws_freeContext(sws_context: *mut SwsContext);
        fn sws_getCoefficients(colorspace: c_int) -> *const c_int;
        fn sws_setColorspaceDetails(
            c: *mut SwsContext,
            inv_table: *const c_int,
            src_range: c_int,
            table: *const c_int,
            dst_range: c_int,
            brightness: c_int,
            contrast: c_int,
            saturation: c_int,
        ) -> c_int;
        fn sws_scale(
            c: *mut SwsContext,
            src_slice: *const *const u8,
            src_stride: *const c_int,
            src_slice_y: c_int,
            src_slice_h: c_int,
            dst: *const *mut u8,
            dst_stride: *const c_int,
        ) -> c_int;
    }
}
