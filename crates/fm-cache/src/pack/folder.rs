//! The files of one folder: `index`, `tiny`, `160`, `320` and `640`. After a clean-up the names of
//! all but the index end in a number that the index knows, so a new index brings its files along.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use fm_core::trace::{self, Stage};

use super::index::{self, ALIGN, Level, Record};
use super::sum::sum;
use super::{Counts, NewThumb, Tier};

pub(super) const TINY_BYTES: usize = 512;
pub(super) const INDEX: &str = "index";
const NEW_INDEX: &str = "index.new";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Nothing is cleaned up for less.
const WORTH: u64 = 4 << 20;

#[derive(Default)]
pub(super) struct Folder {
    is_loaded: bool,
    generation: u32,
    /// Rises with each change.
    revision: u64,
    pub records: HashMap<Arc<[u8]>, Record>,
    index: Option<File>,
    index_bytes: u64,
    tiny: Option<File>,
    levels: [Option<File>; 3],
}

/// What a clean-up needs. It runs while others go on reading.
pub(super) struct Copy {
    generation: u32,
    revision: u64,
    records: Vec<(Arc<[u8]>, Record)>,
}

fn file_name(name: &str, generation: u32) -> String {
    if generation == 0 {
        name.into()
    } else {
        format!("{name}-{generation}")
    }
}

/// Whether a file of a folder holds this tier.
pub(super) fn is_level(name: &str, tier: Tier) -> bool {
    name.split('-').next() == Some(tier.name())
}

/// Writes at the end and returns where that was. A torn write before it may have left an odd end.
fn append(file: &mut File, align: u64, bytes: &[u8]) -> io::Result<u64> {
    let end = file.seek(SeekFrom::End(0))?;
    let start = end.next_multiple_of(align);
    if start != end {
        file.seek(SeekFrom::Start(start))?;
    }
    file.write_all(bytes)?;
    Ok(start)
}

fn open(path: &Path, writes: bool, counts: &Counts) -> io::Result<File> {
    counts.opens.fetch_add(1, Ordering::Relaxed);
    trace::note(Stage::StoreOpen, 0);
    OpenOptions::new().read(true).write(writes).open(path)
}

fn create(path: &Path, counts: &Counts) -> io::Result<File> {
    counts.opens.fetch_add(1, Ordering::Relaxed);
    trace::note(Stage::StoreOpen, 0);
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn read_all(file: &mut File, counts: &Counts) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(file.metadata()?.len() as usize + 1);
    file.read_to_end(&mut bytes)?;
    counts.read(bytes.len());
    Ok(bytes)
}

impl Folder {
    /// Reads the index. A folder without a good one is empty.
    pub fn load(&mut self, dir: &Path, writes: bool, counts: &Counts) {
        if self.is_loaded {
            return;
        }
        self.forget();
        self.is_loaded = true;
        let Ok(mut file) = open(&dir.join(INDEX), writes, counts) else {
            return;
        };
        let bytes = match read_all(&mut file, counts) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::debug!(%error, "cannot read the index of thumbnails");
                return;
            }
        };
        self.index_bytes = bytes.len() as u64;
        let Some((generation, records)) = index::read(&bytes) else {
            // Of another version. The first write starts anew.
            return;
        };
        self.generation = generation;
        self.records = records.into_iter().collect();
        if writes {
            let used = file.metadata().and_then(|about| about.modified()).ok();
            let unused = used.and_then(|at| at.elapsed().ok());
            if unused.is_some_and(|time| time > DAY) {
                // The folder is good without it.
                let _ = file.set_modified(SystemTime::now());
            }
        }
        self.index = Some(file);
    }

    /// Another process has written since this one has read the index.
    pub fn is_old(&self, dir: &Path) -> bool {
        if !self.is_loaded {
            return false;
        }
        let now = fs::metadata(dir.join(INDEX)).map_or(0, |about| about.len());
        now != self.index_bytes
    }

    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn forget(&mut self) {
        *self = Self {
            // What a clean-up has seen before is out of date.
            revision: self.revision + 1,
            ..Self::default()
        };
    }

    /// Leaves out the names of files that are gone. Their pictures go with the next clean-up.
    pub fn forget_files(&mut self, is_gone: impl Fn(&[u8]) -> bool) {
        let before = self.records.len();
        self.records.retain(|name, _| !is_gone(name));
        if self.records.len() != before {
            self.revision += 1;
        }
    }

    /// Reads `bytes` from `offset` on, or up to the end of the file.
    pub fn read_level(
        &mut self,
        dir: &Path,
        tier: Tier,
        offset: u64,
        bytes: usize,
        writes: bool,
        counts: &Counts,
    ) -> io::Result<Vec<u8>> {
        let path = dir.join(file_name(tier.name(), self.generation));
        let place = &mut self.levels[tier.index()];
        let file = match place {
            Some(file) => file,
            None => place.insert(open(&path, writes, counts)?),
        };
        file.seek(SeekFrom::Start(offset))?;
        let mut out = Vec::with_capacity(bytes);
        file.take(bytes as u64).read_to_end(&mut out)?;
        counts.read(out.len());
        Ok(out)
    }

    /// All tiny pictures, by slot.
    pub fn read_tiny(&mut self, dir: &Path, writes: bool, counts: &Counts) -> io::Result<Vec<u8>> {
        let path = dir.join(file_name("tiny", self.generation));
        let file = match &mut self.tiny {
            Some(file) => file,
            None => self.tiny.insert(open(&path, writes, counts)?),
        };
        file.seek(SeekFrom::Start(0))?;
        read_all(file, counts)
    }

    /// Makes the index, when there is none that can be read. Returns the bytes that this took.
    fn begin(&mut self, dir: &Path, note: &[u8], counts: &Counts) -> io::Result<u64> {
        if self.index.is_some() {
            return Ok(0);
        }
        fs::create_dir_all(dir)?;
        let mut file = create(&dir.join(INDEX), counts)?;
        // It is not there, or nobody can read it.
        file.set_len(0)?;
        self.generation = 0;
        for (_, path) in others(dir) {
            fs::remove_file(path)?;
        }
        let head = index::head(self.generation, note);
        file.write_all(&head)?;
        self.index_bytes = head.len() as u64;
        self.index = Some(file);
        Ok(self.index_bytes)
    }

    /// Adds a record to the index. Returns its bytes on disk.
    fn add_record(&mut self, name: &[u8], record: Record) -> io::Result<u64> {
        let bytes = record
            .encode(name)
            .ok_or_else(|| io::Error::other("the name is too long"))?;
        if let Some(file) = &mut self.index {
            let at = append(file, ALIGN as u64, &bytes)?;
            self.index_bytes = at + bytes.len() as u64;
        }
        self.records.insert(name.into(), record);
        self.revision += 1;
        Ok(bytes.len() as u64)
    }

    /// Stores a record without pictures.
    pub fn store_record(
        &mut self,
        dir: &Path,
        note: &[u8],
        name: &[u8],
        record: Record,
        counts: &Counts,
    ) -> io::Result<u64> {
        Ok(self.begin(dir, note, counts)? + self.add_record(name, record)?)
    }

    /// Stores what the record does not have yet: first the pictures, then the record that names
    /// them. Returns the bytes on disk that this took.
    pub fn store(
        &mut self,
        dir: &Path,
        note: &[u8],
        name: &[u8],
        mut record: Record,
        thumb: &NewThumb<'_>,
        counts: &Counts,
    ) -> io::Result<u64> {
        let mut written = self.begin(dir, note, counts)?;
        if record.tiny.is_none() {
            let tiny = thumb.tiny;
            let path = dir.join(file_name("tiny", self.generation));
            let file = match &mut self.tiny {
                Some(file) => file,
                None => self.tiny.insert(create(&path, counts)?),
            };
            let at = append(file, TINY_BYTES as u64, tiny)?;
            let slot = u32::try_from(at / TINY_BYTES as u64).map_err(io::Error::other)?;
            record.tiny = Some((slot, sum(tiny)));
            written += tiny.len() as u64;
        }
        for &(tier, size, blocks) in thumb.levels {
            let place = &mut record.levels[tier.index()];
            if place.is_some() {
                continue;
            }
            let path = dir.join(file_name(tier.name(), self.generation));
            let file = &mut self.levels[tier.index()];
            let file = match file {
                Some(file) => file,
                None => file.insert(create(&path, counts)?),
            };
            let offset = append(file, 16, blocks)?;
            *place = Some(Level {
                offset,
                size,
                sum: sum(blocks),
            });
            written += blocks.len() as u64;
        }
        written += self.add_record(name, record)?;
        Ok(written)
    }

    /// Deletes the file of a tier. Returns its size.
    pub fn drop_level(&mut self, dir: &Path, tier: Tier) -> u64 {
        self.levels[tier.index()] = None;
        for record in self.records.values_mut() {
            record.levels[tier.index()] = None;
        }
        self.revision += 1;
        let mut freed = 0;
        for (name, path) in others(dir) {
            let bytes = fs::metadata(&path).map_or(0, |about| about.len());
            if is_level(&name, tier) && fs::remove_file(&path).is_ok() {
                freed += bytes;
            }
        }
        if freed > 0 {
            // Another process that has the old file open reads the index again, since that has
            // another length now. Its date is the day of the last use and stays.
            let marked = OpenOptions::new()
                .write(true)
                .open(dir.join(INDEX))
                .and_then(|mut file| {
                    let used = file.metadata()?.modified()?;
                    append(&mut file, ALIGN as u64, &[0; ALIGN])?;
                    file.set_modified(used)?;
                    Ok(file.metadata()?.len())
                });
            if let Ok(length) = marked {
                self.index_bytes = length;
                freed = freed.saturating_sub(ALIGN as u64);
            }
        }
        freed
    }

    /// What a clean-up has to copy, when more than 30% of a file is not used any more.
    pub fn worth_a_copy(&self) -> Option<Copy> {
        let waste = Tier::ALL.into_iter().any(|tier| {
            let levels = self.records.values().filter_map(|r| r.levels[tier.index()]);
            let (used, end) = levels.fold((0, 0), |(used, end), level| {
                let bytes = level.bytes();
                (used + bytes, u64::max(end, level.offset + bytes))
            });
            end > WORTH && (end - used.min(end)) * 10 > end * 3
        });
        let records: u64 = self
            .records
            .keys()
            .map(|name| 128 + name.len() as u64)
            .sum();
        let waste = waste || self.index_bytes > (WORTH / 4).max(records * 3);
        waste.then(|| {
            let mut records: Vec<_> = self.records.clone().into_iter().collect();
            records.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            Copy {
                generation: self.generation,
                revision: self.revision,
                records,
            }
        })
    }

    /// Takes the files that [`Copy::write`] has made, unless something was stored in between.
    pub fn take_over(&mut self, dir: &Path, copy: &Copy, counts: &Counts) -> io::Result<()> {
        if self.revision != copy.revision || self.is_old(dir) {
            return Err(io::Error::other("the folder has changed"));
        }
        self.forget();
        fs::rename(dir.join(NEW_INDEX), dir.join(INDEX))?;
        self.load(dir, true, counts);
        for (name, path) in others(dir) {
            let kept = ["tiny", "160", "320", "640"];
            if !kept.map(|n| file_name(n, self.generation)).contains(&name) {
                // A reader may hold it. The next clean-up tries again.
                let _ = fs::remove_file(path);
            }
        }
        Ok(())
    }
}

/// The files beside the index.
fn others(dir: &Path) -> Vec<(String, PathBuf)> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    files
        .map(|file| (file.file_name().to_string_lossy().into_owned(), file.path()))
        .filter(|(name, _)| name != INDEX)
        .collect()
}

impl Copy {
    /// Writes everything anew in the order of the names, so that one screen is one piece of a file.
    pub fn write(&self, dir: &Path, note: &[u8], counts: &Counts) -> io::Result<()> {
        let next = self.generation + 1;
        let fresh = |name: &str| {
            let path = dir.join(file_name(name, next));
            let _ = fs::remove_file(&path);
            create(&path, counts)
        };
        let old = |name: &str| open(&dir.join(file_name(name, self.generation)), false, counts);
        let mut records: Vec<Record> = self.records.iter().map(|(_, r)| r.clone()).collect();
        if let Ok(mut from) = old("tiny") {
            let mut to = io::BufWriter::new(fresh("tiny")?);
            let mut slots = 0;
            let mut bytes = [0; TINY_BYTES];
            for record in &mut records {
                let Some((slot, checksum)) = record.tiny.take() else {
                    continue;
                };
                from.seek(SeekFrom::Start(u64::from(slot) * TINY_BYTES as u64))?;
                if from.read_exact(&mut bytes).is_ok() && sum(&bytes) == checksum {
                    to.write_all(&bytes)?;
                    record.tiny = Some((slots, checksum));
                    slots += 1;
                }
            }
            to.flush()?;
        }
        for tier in Tier::ALL {
            let Ok(mut from) = old(tier.name()) else {
                for record in &mut records {
                    record.levels[tier.index()] = None;
                }
                continue;
            };
            let mut to = io::BufWriter::with_capacity(1 << 20, fresh(tier.name())?);
            let mut end = 0;
            for record in &mut records {
                let Some(level) = record.levels[tier.index()].take() else {
                    continue;
                };
                let mut bytes = vec![0; level.bytes() as usize];
                from.seek(SeekFrom::Start(level.offset))?;
                if from.read_exact(&mut bytes).is_ok() && sum(&bytes) == level.sum {
                    to.write_all(&bytes)?;
                    record.levels[tier.index()] = Some(Level {
                        offset: end,
                        ..level
                    });
                    end += bytes.len() as u64;
                }
            }
            to.flush()?;
        }
        let mut index = index::head(next, note);
        for ((name, _), record) in self.records.iter().zip(&records) {
            index.extend(record.encode(name).unwrap_or_default());
        }
        fs::write(dir.join(NEW_INDEX), index)
    }
}
