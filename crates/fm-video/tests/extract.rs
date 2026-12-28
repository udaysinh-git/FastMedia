//! Stills of the generated clip and of the cover of a song.

use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use fm_core::{Cancel, Size};
use fm_video::{ExtractError, Extractor, Still};

/// Above the limit of the extractor for one file.
const TIMEOUT: Duration = Duration::from_secs(60);

fn file(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(name)
}

/// Runs `work` on a thread, so that a stuck mpv fails the test in time.
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, results) = channel();
    thread::spawn(move || sender.send(work()));
    results.recv_timeout(TIMEOUT).expect("an answer in time")
}

/// `None` without libmpv, unless it has to be there.
fn present(what: &str, result: Result<Still, ExtractError>) -> Option<Still> {
    match result {
        Err(ExtractError::Failed(reason)) if reason.contains("was not found") => {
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

#[test]
fn a_film_and_a_song_give_stills() {
    in_time(|| {
        let (extractor, cancel) = (Extractor::new(), Cancel::new());
        let mut times = Vec::new();
        for (round, name) in ["clip.mp4", "clip.mp4", "song.mp3", "clip.mp4"]
            .into_iter()
            .enumerate()
        {
            let start = Instant::now();
            let Some(still) = present(
                &format!("{round} {name}"),
                extractor.still(&file(name), 160, &cancel),
            ) else {
                return;
            };
            times.push(format!("still {round} of {name}: {:?}\n", start.elapsed()));
            assert!(!is_flat(&still), "{name}");
            if name == "clip.mp4" {
                assert_eq!(still.full_size, Size::new(320, 180));
                assert_eq!(still.pixels.size(), Size::new(160, 90));
                // Red at the lower left, where the white square never comes.
                let [r, g, b, a] = still.pixels.row(85).as_chunks::<4>().0[5];
                assert!(r > 200 && g < 60 && b < 60 && a == 255, "{r} {g} {b} {a}");
                let length = still.duration.unwrap().as_secs_f64();
                assert!((3.9..4.2).contains(&length), "{length}");
            } else {
                assert_eq!(still.full_size, Size::new(400, 400));
                assert_eq!(still.pixels.size(), Size::new(160, 160));
            }
        }

        // CI keeps this folder. The first one includes the start of mpv.
        let gallery = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
        fs::create_dir_all(&gallery).unwrap();
        fs::write(gallery.join("still-times.txt"), times.concat()).unwrap();

        // The worker goes on after a file that is none, and after a cancelled one.
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let broken = folder.join("no film.mp4");
        fs::write(&broken, b"no film").unwrap();
        assert!(extractor.still(&broken, 160, &cancel).is_err());
        let gone = Cancel::new();
        gone.cancel();
        let result = extractor.still(&file("clip.mp4"), 160, &gone);
        assert!(matches!(result, Err(ExtractError::Cancelled)));
        assert!(extractor.still(&file("clip.mp4"), 160, &cancel).is_ok());
    });
}

/// The stripes of `wide_and_hdr_films_have_their_colours` in `player.rs`.
#[test]
fn a_still_of_an_hdr_film_is_not_gray() {
    in_time(|| {
        let still = Extractor::new().still(&file("pq.mp4"), 320, &Cancel::new());
        let Some(still) = present("pq.mp4", still) else {
            return;
        };
        let row = still.pixels.row(90).as_chunks::<4>().0;
        let seen = [40, 120, 200, 280].map(|x: usize| row[x]);
        let wanted = [[111; 3], [231; 3], [255, 0, 52], [251; 3]];
        for (seen_one, wanted) in seen.iter().zip(wanted) {
            let near = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 8;
            assert!(seen_one.iter().zip(&wanted).all(near), "{seen:?}");
        }
    });
}
