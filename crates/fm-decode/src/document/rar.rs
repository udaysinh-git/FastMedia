//! RAR 4 and 5 through `unrar-rs`, a port of UnRAR that reads from any source.

use std::io::BufReader;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use fm_core::{DecodeError, FormatId};
use unrar_rs::{Limits, RarArchive, RarError};

use super::file::{File, Gather};
use super::{DICTIONARY, MAX_MEMBERS, Member, Members, names};

/// Time for the pages behind the wanted one.
pub const AHEAD: Duration = Duration::from_millis(400);
const BUFFER: usize = 64 << 10;

pub struct Rar(Vec<Member>);

impl Rar {
    pub fn open(file: &File) -> Result<Self, DecodeError> {
        let archive = open(file)?;
        let members = archive.entries().take(MAX_MEMBERS).map(|info| {
            let is_file = !info.is_directory && !info.is_symlink && !info.is_hardlink;
            Member {
                name: info.name,
                // It is missing when the archive was written from a stream.
                size: info.unpacked_size.unwrap_or(1) * u64::from(is_file),
                locked: info.is_encrypted,
            }
        });
        Ok(Self(members.collect()))
    }
}

fn open(file: &File) -> Result<RarArchive, DecodeError> {
    let reader = BufReader::with_capacity(BUFFER, file.clone());
    let archive = RarArchive::open(reader);
    let mut archive = archive.map_err(|e| file.reason(error(e)))?;
    let mut limits = Limits::default();
    limits.max_dict_size = DICTIONARY;
    archive.set_limits(limits);
    // The decode threads are ours, and each has one page to make.
    archive.set_max_decode_threads(NonZeroUsize::new(1));
    archive.set_inline_hashing(true);
    Ok(archive)
}

fn error(error: RarError) -> DecodeError {
    match error {
        RarError::EncryptedArchive
        | RarError::EncryptedMember { .. }
        | RarError::InvalidPassword
        | RarError::WrongPassword { .. } => DecodeError::NeedsPassword,
        RarError::UnsupportedFormat { .. }
        | RarError::UnsupportedCompression { .. }
        | RarError::UnsupportedEncryption { .. }
        | RarError::UnsupportedFilter { .. }
        | RarError::MissingVolume { .. } => {
            DecodeError::unsupported(FormatId::Rar, error.to_string())
        }
        RarError::DictionaryTooLarge { size, max } => DecodeError::TooLarge {
            needed: size,
            allowed: max,
        },
        error => DecodeError::damaged(error.to_string()),
    }
}

impl Members for Rar {
    fn members(&self) -> &[Member] {
        &self.0
    }

    fn read(
        &self,
        file: &File,
        wanted: usize,
        ahead: bool,
        most: u64,
        take: &mut dyn FnMut(usize, Vec<u8>),
    ) -> Result<(), DecodeError> {
        let mut archive = open(file)?;
        let is_solid = archive.is_solid();
        let mut left = most;
        let mut since = Instant::now();
        let first = if is_solid { 0 } else { wanted };
        for (index, member) in self.0.iter().enumerate().skip(first) {
            if index > wanted && !(is_solid && ahead && since.elapsed() < AHEAD) {
                break;
            }
            if member.size == 0 {
                continue;
            }
            let keep = names::is_page(&member.name);
            let mut out = Gather::new(file, &mut left, most, keep);
            let result = archive
                .by_index(index)
                .and_then(|entry| entry.copy_to(&mut out));
            let bytes = out.bytes;
            match result {
                Ok(_) if keep => take(index, bytes),
                Ok(_) => {}
                // The wanted page is there.
                Err(_) if index > wanted => break,
                Err(own) => return Err(file.reason(error(own))),
            }
            if index == wanted {
                since = Instant::now();
            }
        }
        Ok(())
    }
}
