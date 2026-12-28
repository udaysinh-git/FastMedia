//! 7z through `sevenz-rust2`.

use std::io::{self, BufReader};
use std::time::Instant;

use fm_core::{DecodeError, FormatId};
use sevenz_rust2::{Archive, BlockDecoder, Error, Password};

use super::file::{File, Gather};
use super::rar::AHEAD;
use super::{DICTIONARY, MAX_MEMBERS, Member, Members, names};
use crate::rows::cut_off;

const BUFFER: usize = 64 << 10;

pub struct SevenZip {
    archive: Archive,
    members: Vec<Member>,
}

impl SevenZip {
    pub fn open(file: &File) -> Result<Self, DecodeError> {
        let mut reader = BufReader::with_capacity(BUFFER, file.clone());
        let limit = (DICTIONARY >> 10) as usize;
        let archive = Archive::read_with_memory_limit(&mut reader, &Password::empty(), limit);
        let archive = archive.map_err(|e| file.reason(error(e)))?;
        let files = archive.files.iter().enumerate().take(MAX_MEMBERS);
        let members = files.map(|(index, entry)| Member {
            name: entry.name().to_owned(),
            size: if entry.has_stream() && !entry.is_directory() {
                entry.size()
            } else {
                0
            },
            locked: archive.is_file_encrypted(index),
        });
        let members = members.collect();
        Ok(Self { archive, members })
    }
}

fn error(error: Error) -> DecodeError {
    match error {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => DecodeError::NeedsPassword,
        Error::UnsupportedCompressionMethod(_)
        | Error::Unsupported(_)
        | Error::UnsupportedVersion { .. }
        | Error::ExternalUnsupported => {
            DecodeError::unsupported(FormatId::SevenZip, error.to_string())
        }
        Error::MaxMemLimited { max_kb, actaul_kb } => DecodeError::TooLarge {
            needed: (actaul_kb as u64).saturating_mul(1024),
            allowed: (max_kb as u64).saturating_mul(1024),
        },
        error => DecodeError::damaged(error.to_string()),
    }
}

impl Members for SevenZip {
    fn members(&self) -> &[Member] {
        &self.members
    }

    fn read(
        &self,
        file: &File,
        wanted: usize,
        ahead: bool,
        most: u64,
        take: &mut dyn FnMut(usize, Vec<u8>),
    ) -> Result<(), DecodeError> {
        let map = &self.archive.stream_map;
        let block = map.file_block_index.get(wanted).copied().flatten();
        let block = block.ok_or_else(cut_off)?;
        let mut next = *map.block_first_file_index.get(block).ok_or_else(cut_off)?;
        let mut reader = BufReader::with_capacity(BUFFER, file.clone());
        let password = Password::empty();
        let decoder = BlockDecoder::new(1, block, &self.archive, &password, &mut reader);
        let mut left = most;
        // When the wanted page was there.
        let mut found = None::<Instant>;
        let result = decoder.for_each_entries(&mut |entry, data| {
            let index = next;
            next += 1;
            let keep = entry.has_stream() && names::is_page(entry.name());
            let mut out = Gather::new(file, &mut left, most, keep);
            io::copy(data, &mut out)?;
            if keep {
                take(index, out.bytes);
            }
            if index == wanted {
                found = Some(Instant::now());
            }
            Ok(found.is_none_or(|since| ahead && since.elapsed() < AHEAD))
        });
        match (found, result) {
            (Some(_), _) => Ok(()),
            (None, Err(own)) => Err(file.reason(error(own))),
            (None, Ok(_)) => Err(cut_off()),
        }
    }
}
