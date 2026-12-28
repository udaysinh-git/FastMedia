//! Gives files to real workers: good ones, and ones that end a worker in every way.
#![allow(clippy::unwrap_used)] // Clippy spares only the test functions themselves.

use std::env;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use fm_core::{
    ByteSource, Cancel, DecodeCtx, DecodeError, DecodeReq, Decoded, FormatId, ImageReader, Limits,
    MemorySource, PixelBuf, Size,
};
use fm_isolate::{FilmAsk, Host, Remote};
use fm_testkit::corpus;

/// More than any of these files takes on a busy machine.
const LONG: Duration = Duration::from_secs(60);

fn host() -> Host {
    Host::new(env!("CARGO_BIN_EXE_fm-worker").into())
}

fn limits(time: Duration) -> Limits {
    Limits {
        deadline: Instant::now() + time,
        ..Limits::for_open()
    }
}

/// A drawing with a word for the worker.
fn drawing(word: &str) -> Arc<dyn ByteSource> {
    let text = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><!-- fastmedia-test:{word} -->
        <rect width="8" height="8" fill="red"/></svg>"#
    );
    Arc::new(MemorySource::new(text.into_bytes()))
}

fn open(
    host: &Host,
    file: &Arc<dyn ByteSource>,
    name: &str,
    format: FormatId,
) -> Result<Remote, DecodeError> {
    let (cancel, limits) = (Cancel::new(), limits(LONG));
    let ctx = DecodeCtx::new(&cancel, &limits);
    let opened = host.open(file, Some(name), format, &ctx);
    opened.expect("a worker starts")
}

fn decode(reader: &mut dyn ImageReader, request: &DecodeReq) -> Result<Decoded, DecodeError> {
    let (cancel, limits) = (Cancel::new(), limits(LONG));
    reader.decode(request, &DecodeCtx::new(&cancel, &limits))
}

fn assert_works(host: &Host) {
    let mut remote = open(host, &drawing("nothing"), "a.svg", FormatId::Svg).unwrap();
    let picture = decode(&mut *remote.reader, &DecodeReq::FULL).unwrap();
    assert_eq!(picture.base.bytes()[..4], [255, 0, 0, 255]);
}

fn assert_equal(name: &str, there: &PixelBuf, here: &PixelBuf) {
    assert_eq!(there.size(), here.size(), "{name}");
    assert_eq!(there.format, here.format, "{name}");
    assert_eq!(there.alpha, here.alpha, "{name}");
    assert_eq!(there.color, here.color, "{name}");
    for y in 0..here.height {
        assert!(there.row(y) == here.row(y), "{name}: row {y} differs");
    }
}

const PICTURES: [(&str, FormatId); 17] = [
    ("photo.heic", FormatId::Heic),
    ("photo.avif", FormatId::Avif),
    ("lossy.webp", FormatId::WebP),
    ("lossless-alpha.webp", FormatId::WebP),
    ("turned.webp", FormatId::WebP),
    ("photo.jxl", FormatId::Jxl),
    ("lossless.jxl", FormatId::Jxl),
    ("strips.tif", FormatId::Tiff),
    ("tiles.tif", FormatId::Tiff),
    ("rgba.exr", FormatId::Exr),
    ("rgb.psd", FormatId::Psd),
    ("cmyk16.psd", FormatId::Psd),
    ("drawing.svg", FormatId::Svg),
    ("documents/pages.pdf", FormatId::Pdf),
    ("documents/comic.cbz", FormatId::Zip),
    ("documents/comic.cbr", FormatId::Rar),
    ("documents/comic.cb7", FormatId::SevenZip),
];

#[test]
fn a_worker_decodes_what_this_process_decodes() {
    let host = host();
    let (cancel, limits) = (Cancel::new(), limits(LONG));
    let ctx = DecodeCtx::new(&cancel, &limits);
    for (name, format) in PICTURES {
        let file: Arc<dyn ByteSource> = corpus(name);
        let mut here = fm_decode::open(&file, Some(name), &ctx).unwrap();
        let mut there = open(&host, &file, name, format).unwrap();
        assert_eq!(there.decoder, here.decoder.0, "{name}");
        let [old, new] = [here.reader.info(), there.reader.info()];
        assert_eq!(format!("{old:?}"), format!("{new:?}"), "{name}");
        let last = old.pages.saturating_sub(1);
        for page in [0, last] {
            here.reader.turn_to(page, &ctx).unwrap();
            there.reader.turn_to(page, &ctx).unwrap();
            for request in [DecodeReq::FULL, DecodeReq::fit(Size::new(40, 40))] {
                let request = DecodeReq { page, ..request };
                let old = here.reader.decode(&request, &ctx).unwrap();
                let new = there.reader.decode(&request, &ctx).unwrap();
                assert_equal(name, &new.base, &old.base);
                assert_eq!(new.orientation, old.orientation, "{name}");
                assert_eq!(new.full_size, old.full_size, "{name}");
                assert_eq!(new.gain_map.is_some(), old.gain_map.is_some(), "{name}");
            }
        }
    }
}

#[test]
fn thumbnails_are_the_same_and_leave_the_worker_small() {
    let host = host();
    let cancel = Cancel::new();
    let limits = Limits {
        deadline: Instant::now() + LONG,
        ..Limits::for_thumbnail()
    };
    let ctx = DecodeCtx::new(&cancel, &limits);
    // The others may be decoded by a library that this process does not use.
    for (name, format) in PICTURES.into_iter().skip(6) {
        let file: Arc<dyn ByteSource> = corpus(name);
        let mut here = fm_decode::open(&file, Some(name), &ctx).unwrap();
        let mut there = open(&host, &file, name, format).unwrap();
        let old = fm_decode::decode_thumb(&mut *here.reader, 24, &ctx).unwrap();
        let new = fm_decode::decode_thumb(&mut *there.reader, 24, &ctx).unwrap();
        assert_equal(name, &new.pixels, &old.pixels);
        assert_eq!(new.full_size, old.full_size, "{name}");
        if old.full_size.long_edge() > 48 {
            let request = DecodeReq::fit(Size::new(48, 48));
            let small = there.reader.decode(&request, &ctx).unwrap();
            assert_eq!(small.base.size().long_edge(), 24, "{name}");
        }
    }
}

/// A file that is read in parts, as large ones are.
struct Parts(Arc<MemorySource>);

impl ByteSource for Parts {
    fn len(&self) -> Option<u64> {
        ByteSource::len(&*self.0)
    }

    fn version(&self) -> &fm_core::Version {
        self.0.version()
    }

    fn read_at(
        &self,
        offset: u64,
        buf: &mut [u8],
        cancel: &Cancel,
    ) -> Result<usize, fm_core::VfsError> {
        // Fewer bytes than were asked for, as a server gives them.
        let most = buf.len().min(5000);
        self.0.read_at(offset, &mut buf[..most], cancel)
    }
}

#[test]
fn a_worker_asks_for_the_parts_of_a_file() {
    let host = host();
    for (name, format) in PICTURES {
        let whole: Arc<dyn ByteSource> = corpus(name);
        let parts: Arc<dyn ByteSource> = Arc::new(Parts(corpus(name)));
        let [old, new] = [whole, parts].map(|file| {
            let mut remote = open(&host, &file, name, format).unwrap();
            decode(&mut *remote.reader, &DecodeReq::FULL).unwrap()
        });
        assert_equal(name, &new.base, &old.base);
    }
}

#[test]
fn an_animation_runs_in_a_worker() {
    let host = host();
    let (cancel, limits) = (Cancel::new(), limits(LONG));
    let ctx = DecodeCtx::new(&cancel, &limits);
    for (name, format) in [
        ("animated.webp", FormatId::WebP),
        ("animated.avif", FormatId::Avif),
    ] {
        let file: Arc<dyn ByteSource> = corpus(name);
        let here = fm_decode::open(&file, Some(name), &ctx).unwrap().reader;
        let mut here = here.frames().unwrap();
        let there = open(&host, &file, name, format).unwrap().reader;
        let mut there = there.frames().unwrap();
        assert_eq!(there.info().size, here.info().size);
        let mut count = 0;
        while let Some(old) = here.next(&ctx).unwrap() {
            let new = there.next(&ctx).unwrap().unwrap();
            assert_eq!((new.start, new.delay), (old.start, old.delay), "{name}");
            assert_equal(name, &new.pixels, &old.pixels);
            count += 1;
        }
        assert!(count > 1, "{name}");
        assert!(there.next(&ctx).unwrap().is_none());
        there.rewind().unwrap();
        assert_eq!(there.next(&ctx).unwrap().unwrap().index, 0);
    }
}

#[test]
fn a_dead_worker_is_one_failed_file() {
    let host = host();
    for word in ["abort", "overflow", "alloc"] {
        let result = open(&host, &drawing(word), "bad.svg", FormatId::Svg);
        let error = result.err();
        assert!(
            matches!(error, Some(DecodeError::Crashed)),
            "{word}: {error:?}"
        );
        assert_works(&host);
    }
}

#[test]
fn a_worker_that_hangs_is_ended() {
    let host = host();
    let file = drawing("hang");
    let (cancel, limits) = (Cancel::new(), limits(Duration::from_secs(5)));
    let begun = Instant::now();
    let result = host.open(
        &file,
        None,
        FormatId::Svg,
        &DecodeCtx::new(&cancel, &limits),
    );
    let error = result.unwrap().err();
    assert!(matches!(error, Some(DecodeError::TimedOut)), "{error:?}");
    assert!(begun.elapsed() < Duration::from_secs(20));
    assert_works(&host);
}

#[test]
fn a_cancel_ends_a_worker_that_does_not_listen() {
    let host = host();
    assert_works(&host);
    let cancel = Cancel::new();
    let stop = cancel.clone();
    let stopper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        stop.cancel();
    });
    let limits = limits(LONG);
    let begun = Instant::now();
    let file = drawing("hang");
    let result = host.open(
        &file,
        None,
        FormatId::Svg,
        &DecodeCtx::new(&cancel, &limits),
    );
    let error = result.unwrap().err();
    assert!(matches!(error, Some(DecodeError::Cancelled)), "{error:?}");
    assert!(begun.elapsed() < Duration::from_secs(10));
    stopper.join().unwrap();
    assert_works(&host);
}

/// The worker tries to write a file into the temporary folder and aborts when it can.
#[test]
fn a_worker_cannot_write_files() {
    let result = open(&host(), &drawing("write"), "a.svg", FormatId::Svg);
    assert!(result.is_ok(), "{:?}", result.err());
}

#[test]
fn damaged_files_have_an_error_and_no_dead_worker() {
    let host = host();
    for (name, format) in PICTURES {
        let bytes = corpus(name).whole().unwrap();
        for part in [bytes.len() / 2, 40.min(bytes.len())] {
            let cut: Arc<dyn ByteSource> = Arc::new(MemorySource::new(bytes[..part].to_vec()));
            let picture = open(&host, &cut, name, format)
                .and_then(|mut remote| decode(&mut *remote.reader, &DecodeReq::FULL));
            let is_dead = matches!(picture, Err(DecodeError::Crashed | DecodeError::TimedOut));
            assert!(!is_dead, "{name}, {part} bytes");
        }
    }
}

#[test]
fn many_files_at_the_same_time() {
    let host = host();
    let files = [
        ("photo.jxl", FormatId::Jxl),
        ("lossy.webp", FormatId::WebP),
        ("bad.svg", FormatId::Svg),
        ("drawing.svg", FormatId::Svg),
    ];
    thread::scope(|scope| {
        for turn in 0..12 {
            let host = &host;
            scope.spawn(move || {
                for step in 0..8 {
                    let (name, format) = files[(turn + step) % files.len()];
                    let is_bad = name == "bad.svg";
                    let file: Arc<dyn ByteSource> = if is_bad {
                        drawing("abort")
                    } else {
                        corpus(name)
                    };
                    let (cancel, limits) = (Cancel::new(), Limits::for_thumbnail());
                    let limits = Limits {
                        deadline: Instant::now() + LONG,
                        ..limits
                    };
                    let ctx = DecodeCtx::new(&cancel, &limits);
                    let picture = host.open(&file, Some(name), format, &ctx).unwrap();
                    let request = DecodeReq::fit(Size::new(64, 64));
                    let picture =
                        picture.and_then(|mut remote| remote.reader.decode(&request, &ctx));
                    assert_eq!(picture.is_err(), is_bad, "{name}: {:?}", picture.err());
                }
            });
        }
    });
}

#[test]
fn without_a_program_there_is_no_answer() {
    let host = Host::new("there-is-no-such-program".into());
    let (cancel, limits) = (Cancel::new(), limits(LONG));
    let ctx = DecodeCtx::new(&cancel, &limits);
    let opened = host.open(&drawing("nothing"), None, FormatId::Svg, &ctx);
    assert!(opened.is_none());
}

#[test]
fn films_and_songs_have_a_picture() {
    if env::var("FM_VIDEO_TESTS").as_deref() != Ok("required") {
        return;
    }
    let host = host();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/fm-video/tests");
    for (name, extension) in [("clip.mp4", "mp4"), ("song.mp3", "mp3")] {
        let bytes = std::fs::read(folder.join(name)).unwrap();
        let ask = FilmAsk {
            extension: extension.into(),
            is_song: extension == "mp3",
            edge: 160,
            place: 10.0,
        };
        let (cancel, limits) = (Cancel::new(), limits(LONG));
        let file = Parts(Arc::new(MemorySource::new(bytes)));
        let film = host.film(&file, ask, &limits, &cancel).unwrap();
        let film = film.unwrap_or_else(|error| panic!("{name}: {error}"));
        let edge = film.pixels.size().long_edge();
        assert!((1..=160).contains(&edge), "{name}: {edge}");
    }
}
