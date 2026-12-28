//! Stills by FFmpeg, and how long they take next to those of libmpv.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use fm_core::{Cancel, MediaKind, MemorySource, Size};
use fm_video::{
    Extractor, FilmError, FilmStill, Films, Still, film_still, film_still_at, film_still_from,
};

const EDGE: u32 = 160;

fn file(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(name)
}

/// Runs `work` on a thread, so that a stuck library fails the test in time.
fn in_time<T: Send + 'static>(seconds: u64, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, results) = channel();
    thread::spawn(move || sender.send(work()));
    let result = results.recv_timeout(Duration::from_secs(seconds));
    result.expect("an answer in time")
}

/// `None` without FFmpeg, unless it has to be there.
fn present(what: &str, result: Result<FilmStill, FilmError>) -> Option<FilmStill> {
    match result {
        Err(FilmError::Missing(reason)) => {
            let required = env::var("FM_VIDEO_TESTS").is_ok_and(|value| value == "required");
            assert!(!required, "{reason}");
            None
        }
        result => Some(result.unwrap_or_else(|error| panic!("{what}: {error}"))),
    }
}

fn is_flat(still: &Still) -> bool {
    let (pixels, _) = still.pixels.bytes().as_chunks::<4>();
    pixels.iter().all(|pixel| *pixel == pixels[0])
}

fn check_clip(made: &FilmStill) {
    let still = &made.still;
    assert_eq!(made.codec, "hevc");
    assert_eq!(still.full_size, Size::new(320, 180));
    assert_eq!(still.pixels.size(), Size::new(160, 90));
    assert!(!is_flat(still));
    // Red at the lower left, where the white square never comes.
    let [r, g, b, a] = still.pixels.row(85).as_chunks::<4>().0[5];
    assert!(r > 200 && g < 60 && b < 60 && a == 255, "{r} {g} {b} {a}");
    let length = still.duration.expect("a length").as_secs_f64();
    assert!((3.9..4.2).contains(&length), "{length}");
}

#[test]
fn a_time_has_its_own_picture() {
    let at = |seconds| {
        let made = in_time(60, move || {
            let at = Duration::from_secs(seconds);
            film_still_at(&file("clip.mp4"), at, EDGE, &Cancel::new())
        });
        present("clip.mp4", made).map(|made| made.still.pixels.bytes().to_vec())
    };
    let (Some(first), Some(later)) = (at(0), at(3)) else {
        return;
    };
    assert_eq!(first.len(), later.len());
    assert!(first != later, "both show the start");
    assert_eq!(at(3), Some(later));
}

#[test]
fn a_film_and_a_song_give_stills() {
    in_time(60, || {
        let cancel = Cancel::new();
        let film = film_still(&file("clip.mp4"), EDGE, &cancel);
        let Some(film) = present("clip.mp4", film) else {
            return;
        };
        check_clip(&film);

        let bytes = fs::read(file("clip.mp4")).unwrap();
        let source = MemorySource::new(bytes);
        let film = film_still_from(&source, "mp4", MediaKind::Video, EDGE, &cancel);
        check_clip(&present("from memory", film).unwrap());

        let song = film_still(&file("song.mp3"), EDGE, &cancel);
        let song = present("song.mp3", song).unwrap();
        assert_eq!(song.codec, "mp3");
        assert_eq!(song.still.full_size, Size::new(400, 400));
        assert_eq!(song.still.pixels.size(), Size::new(160, 160));
        assert!(!is_flat(&song.still));
        assert!(song.still.duration.is_some());
    });
}

#[test]
fn damaged_files_are_refused() {
    in_time(60, || {
        let cancel = Cancel::new();
        let clip = fs::read(file("clip.mp4")).unwrap();
        let film = film_still(&file("clip.mp4"), EDGE, &cancel);
        if present("clip.mp4", film).is_none() {
            return;
        }
        let make = |bytes: Vec<u8>| {
            let source = MemorySource::new(bytes);
            film_still_from(&source, "mp4", MediaKind::Video, EDGE, &cancel)
        };
        assert!(make(Vec::new()).is_err(), "an empty file");
        assert!(make(b"no film".to_vec()).is_err(), "a text");

        // Cut off and overwritten at many places. A picture may come out, but nothing may crash or
        // hang.
        for part in 1..16 {
            let at = clip.len() * part / 16;
            let _ = make(clip[..at].to_vec());
            let mut other = clip.clone();
            let end = (at + 64).min(other.len());
            for (index, byte) in other[at..end].iter_mut().enumerate() {
                *byte ^= (index * 37 + part) as u8;
            }
            let _ = make(other);
        }

        let gone = Cancel::new();
        gone.cancel();
        let result = film_still(&file("clip.mp4"), EDGE, &gone);
        assert!(matches!(result, Err(FilmError::Cancelled)));
    });
}

#[test]
fn many_threads_make_stills() {
    in_time(60, || {
        let films = Films::default();
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let made = film_still(&file("clip.mp4"), EDGE, &Cancel::new());
                    if let Some(made) = present("clip.mp4", made) {
                        check_clip(&made);
                        let still = films.still(&file("clip.mp4"), EDGE, &Cancel::new());
                        assert!(!is_flat(&still.unwrap()));
                    }
                });
            }
        });
    });
}

/// mpv has shown films for longer than we have.
fn check_alike(name: &str, ours: &Still, theirs: &Still) {
    let is_near = |a: u32, b: u32| a.abs_diff(b) <= 1;
    let (a, b) = (ours.full_size, theirs.full_size);
    let alike = is_near(a.width, b.width) && is_near(a.height, b.height);
    assert!(alike, "{name}: {a:?}, mpv {b:?}");
    assert_eq!(ours.orientation, theirs.orientation, "{name}");
    let seconds = |still: &Still| still.duration.unwrap_or_default().as_secs_f64();
    let (a, b) = (seconds(ours), seconds(theirs));
    assert!((a - b).abs() < 0.2, "{name}: {a} s, mpv {b} s");
}

fn median(mut times: Vec<Duration>) -> f64 {
    times.sort_unstable();
    times[times.len() / 2].as_secs_f64() * 1000.0
}

/// Also reads the folder in `FM_FILM_CLIPS`, where CI puts films of several codecs. The times are
/// only written down: on a busy runner they say too little to fail for.
#[test]
fn stills_of_ffmpeg_are_like_those_of_mpv() {
    const ROUNDS: usize = 5;
    const EDGE: u32 = 320;

    let mut clips = vec![file("clip.mp4"), file("song.mp3")];
    if let Some(folder) = env::var_os("FM_FILM_CLIPS") {
        let folder = fs::read_dir(folder).unwrap();
        clips.extend(folder.map(|entry| entry.unwrap().path()));
        clips[2..].sort();
    }
    in_time(400, move || {
        let (mpv, cancel) = (Extractor::new(), Cancel::new());
        let first = film_still(&clips[0], EDGE, &cancel);
        if present("clip.mp4", first).is_none() || mpv.still(&clips[0], EDGE, &cancel).is_err() {
            return;
        }
        let mut table = String::from(
            "| ms per still, median | FFmpeg | open | seek | decode | scale | libmpv |\n\
             | --- | --- | --- | --- | --- | --- | --- |\n",
        );
        for clip in &clips {
            let name = clip.file_name().unwrap_or_default().to_string_lossy();
            let (mut all, mut stages, mut others) = (vec![], [const { vec![] }; 4], vec![]);
            for _ in 0..ROUNDS {
                let start = Instant::now();
                let made = present(&name, film_still(clip, EDGE, &cancel)).unwrap();
                all.push(start.elapsed());
                assert!(!is_flat(&made.still), "{name}");
                let times = made.times;
                let parts = [times.open, times.seek, times.decode, times.scale];
                for (stage, time) in stages.iter_mut().zip(parts) {
                    stage.push(time);
                }
                // mpv can end the whole process, and then this is the last line.
                eprintln!("mpv makes a still of {name}");
                let start = Instant::now();
                let other = mpv.still(clip, EDGE, &cancel);
                others.push(start.elapsed());
                match other {
                    Ok(other) => check_alike(&name, &made.still, &other),
                    Err(error) => eprintln!("mpv, {name}: {error}"),
                }
            }
            let (all, other) = (median(all), median(others));
            let [open, seek, decode, scale] = stages.map(median);
            writeln!(
                table,
                "| {name} | {all:.1} | {open:.1} | {seek:.1} | {decode:.1} | {scale:.1} | {other:.1} |"
            )
            .unwrap();
        }
        eprintln!("{table}");
        // CI keeps this folder.
        let gallery = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
        fs::create_dir_all(&gallery).unwrap();
        fs::write(gallery.join("film-times.md"), &table).unwrap();
    });
}
