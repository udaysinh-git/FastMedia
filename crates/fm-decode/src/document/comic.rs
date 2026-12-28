//! Archives of pictures: CBZ, CBR, CB7, CBT and their plain names.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use fm_core::{
    Alpha, ByteSource, DecodeCtx, DecodeError, DecodeReq, Decoded, Decoder, DecoderCaps, DecoderId,
    FormatId, ImageInfo, ImageReader, MediaKind, MemorySource, Size, sniff,
};

use super::file::File;
use super::rar::Rar;
use super::sevenz::SevenZip;
use super::tar::Tar;
use super::zip::Zip;
use super::{Members, most, names, no_page, shelf};
use crate::input;
use crate::registry::{self, Opened};
use crate::rows::still;

pub struct Comic;

impl Decoder for Comic {
    fn id(&self) -> DecoderId {
        DecoderId("archive.pages")
    }

    fn formats(&self) -> &'static [FormatId] {
        &[
            FormatId::Zip,
            FormatId::Rar,
            FormatId::SevenZip,
            FormatId::Tar,
        ]
    }

    fn caps(&self) -> DecoderCaps {
        DecoderCaps::PAGES
    }

    fn open(
        &self,
        src: Arc<dyn ByteSource>,
        ctx: &DecodeCtx,
    ) -> Result<Box<dyn ImageReader>, DecodeError> {
        let head = input::read_head(&*src, ctx)?;
        let format = sniff(&head, None).format;
        let file = File::new(&src, ctx);
        let members: Box<dyn Members> = match format {
            FormatId::Zip => Box::new(Zip::open(&file)?),
            FormatId::Rar => Box::new(Rar::open(&file)?),
            FormatId::SevenZip => Box::new(SevenZip::open(&file)?),
            FormatId::Tar => Box::new(Tar::open(&file)?),
            _ => return Err(DecodeError::unsupported(format, "this is not an archive")),
        };
        let all = members.members();
        let mut pages: Vec<usize> = (0..all.len())
            .filter(|index| all[*index].size > 0 && names::is_page(&all[*index].name))
            .collect();
        pages.sort_by_cached_key(|index| names::order(&all[*index].name));
        if pages.is_empty() {
            let detail = "there are no pictures in the archive";
            return Err(DecodeError::unsupported(format, detail));
        }
        let mut reader = ComicReader {
            key: key(&*src, &*members),
            src,
            members,
            pages,
            page: 0,
            opened: None,
            info: still(format, Size::new(1, 1), Alpha::Opaque),
            grace: file.waited(),
        };
        reader.info.pages = reader.pages.len() as u32;
        match reader.turn_to(0, ctx) {
            // The other pages may be fine. `decode` reports this one.
            Ok(()) | Err(DecodeError::Damaged { .. } | DecodeError::Unsupported { .. }) => {}
            Err(error) => return Err(error),
        }
        Ok(Box::new(reader))
    }
}

/// Tells the archive from all others that were open.
fn key(src: &dyn ByteSource, members: &dyn Members) -> shelf::Key {
    let mut hasher = blake3::Hasher::new();
    hasher.update(format!("{:?} {:?}", src.version(), src.local_path()).as_bytes());
    for member in members.members() {
        hasher.update(member.name.as_bytes());
        hasher.update(&[0]);
        hasher.update(&member.size.to_le_bytes());
    }
    *hasher.finalize().as_bytes()
}

struct ComicReader {
    src: Arc<dyn ByteSource>,
    members: Box<dyn Members>,
    /// Members that are pages, in reading order.
    pages: Vec<usize>,
    key: shelf::Key,
    page: u32,
    /// `None` when the page cannot be read.
    opened: Option<Opened>,
    info: ImageInfo,
    /// Time that was spent waiting for a server, which the decoder of the page gets back.
    grace: Duration,
}

impl ComicReader {
    /// The bytes of the picture on a page.
    fn unpack(&mut self, page: u32, ctx: &DecodeCtx) -> Result<(Bytes, usize), DecodeError> {
        let member = self.pages.get(page as usize).copied();
        let member = member.ok_or_else(|| no_page(page))?;
        let about = &self.members.members()[member];
        if about.locked {
            return Err(DecodeError::NeedsPassword);
        }
        if let Some(bytes) = shelf::get(&self.key, member) {
            return Ok((bytes, member));
        }
        let most = most(ctx.limits);
        if about.size > most {
            return Err(DecodeError::TooLarge {
                needed: about.size,
                allowed: most,
            });
        }
        let file = File::new(&self.src, ctx);
        // The first page is mostly read for a thumbnail, which has no use for the others.
        let is_reading = page > 0;
        let mut found: Vec<(usize, Bytes)> = Vec::new();
        self.members
            .read(&file, member, is_reading, most, &mut |member, bytes| {
                found.push((member, bytes.into()));
            })?;
        self.grace += file.waited();
        shelf::put(&self.key, &found, member, is_reading);
        let bytes = found.into_iter().find(|(index, _)| *index == member);
        let (_, bytes) = bytes.ok_or_else(|| no_page(page))?;
        Ok((bytes, member))
    }

    /// Runs `f` with the picture on the current page.
    fn with_page<T>(
        &mut self,
        ctx: &DecodeCtx,
        f: impl FnOnce(&mut dyn ImageReader, &DecodeCtx) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        if self.opened.is_none() {
            self.turn_to(self.page, ctx)?;
        }
        let page = self.page;
        let opened = self.opened.as_mut().ok_or_else(|| no_page(page))?;
        extended(ctx, self.grace, |ctx| f(&mut *opened.reader, ctx))
    }
}

/// Runs `f` with a deadline that is `more` later.
fn extended<T>(ctx: &DecodeCtx, more: Duration, f: impl FnOnce(&DecodeCtx) -> T) -> T {
    let mut limits = ctx.limits.clone();
    limits.deadline += more;
    f(&DecodeCtx {
        limits: &limits,
        ..*ctx
    })
}

impl ImageReader for ComicReader {
    fn info(&self) -> &ImageInfo {
        &self.info
    }

    fn turn_to(&mut self, page: u32, ctx: &DecodeCtx) -> Result<(), DecodeError> {
        if page == self.page && self.opened.is_some() {
            return Ok(());
        }
        self.page = page;
        self.opened = None;
        let (bytes, member) = self.unpack(page, ctx)?;
        let name = &self.members.members()[member].name;
        let head = &bytes[..bytes.len().min(fm_core::SNIFF_LEN)];
        let format = sniff(head, Some(name)).format;
        // An archive that names itself like a picture would open itself for ever.
        if format.kind() != MediaKind::Image {
            let detail = format!("{name} is not a picture");
            return Err(DecodeError::unsupported(format, detail));
        }
        let source: Arc<dyn ByteSource> = Arc::new(MemorySource::new(bytes));
        let opened = extended(ctx, self.grace, |ctx| {
            registry::open(&source, Some(name), ctx)
        })?;
        self.info = ImageInfo {
            format: self.info.format,
            pages: self.info.pages,
            // Pages stand still.
            frames: Some(1),
            ..opened.reader.info().clone()
        };
        self.opened = Some(opened);
        Ok(())
    }

    fn preview(&mut self, min_edge: u32, ctx: &DecodeCtx) -> Result<Option<Decoded>, DecodeError> {
        self.with_page(ctx, |reader, ctx| reader.preview(min_edge, ctx))
    }

    fn decode(&mut self, req: &DecodeReq, ctx: &DecodeCtx) -> Result<Decoded, DecodeError> {
        self.turn_to(req.page, ctx)?;
        let req = DecodeReq { page: 0, ..*req };
        self.with_page(ctx, |reader, ctx| reader.decode(&req, ctx))
    }
}
