use crate::FormatId;

/// Bytes from the start of a file that [`sniff`] can make use of.
pub const SNIFF_LEN: usize = 4096;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Sniffed {
    pub format: FormatId,
    pub basis: SniffBasis,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum SniffBasis {
    Content,
    /// The bytes were not enough to decide.
    Name,
    Nothing,
}

/// Finds the format from the first bytes of a file. The name decides only where the bytes leave
/// more than one answer.
pub fn sniff(head: &[u8], name_hint: Option<&str>) -> Sniffed {
    let head = &head[..head.len().min(SNIFF_LEN)];
    let named = name_hint.and_then(FormatId::from_name);
    if let Some(tiff) = Tiff::new(head) {
        return tiff.format(named);
    }
    if let Some(format) = by_content(head) {
        return Sniffed {
            format,
            basis: SniffBasis::Content,
        };
    }
    match named {
        Some(format) if !head.is_empty() && has_no_signature(format) => Sniffed {
            format,
            basis: SniffBasis::Name,
        },
        _ => Sniffed {
            format: FormatId::Unknown,
            basis: SniffBasis::Nothing,
        },
    }
}

/// Formats without a fixed start. MP3 and MPEG streams are here because they may begin with junk.
fn has_no_signature(format: FormatId) -> bool {
    matches!(
        format,
        FormatId::Tga
            | FormatId::Obj
            | FormatId::Stl
            | FormatId::Gltf
            | FormatId::SplatRaw
            | FormatId::Spz
            | FormatId::Mp3
            | FormatId::Aac
            | FormatId::MpegTs
            | FormatId::MpegPs
            | FormatId::Svg
    )
}

fn by_content(head: &[u8]) -> Option<FormatId> {
    const SIGNATURES: &[(&[u8], FormatId)] = &[
        (b"\xff\xd8\xff", FormatId::Jpeg),
        (b"\x89PNG\r\n\x1a\n", FormatId::Png),
        (b"GIF87a", FormatId::Gif),
        (b"GIF89a", FormatId::Gif),
        (b"qoif", FormatId::Qoi),
        (b"#?RADIANCE", FormatId::Hdr),
        (b"#?RGBE", FormatId::Hdr),
        (b"\xff\x0a", FormatId::Jxl),
        (b"\0\0\0\x0cJXL \r\n\x87\n", FormatId::Jxl),
        (b"\0\0\0\x0cjP  \r\n\x87\n", FormatId::Jpeg2000),
        (b"\xff\x4f\xff\x51", FormatId::Jpeg2000),
        (b"\x76\x2f\x31\x01", FormatId::Exr),
        (b"8BPS\0\x01", FormatId::Psd),
        (b"8BPS\0\x02", FormatId::Psd),
        (b"DDS ", FormatId::Dds),
        (b"\xabKTX 20\xbb\r\n\x1a\n", FormatId::Ktx2),
        (b"FUJIFILMCCD-RAW", FormatId::Raf),
        (b"\x1a\x45\xdf\xa3", FormatId::Matroska),
        (b"FLV\x01", FormatId::Flv),
        (b"\0\0\x01\xba", FormatId::MpegPs),
        (b"\0\0\x01\xb3", FormatId::MpegPs),
        (b"ID3", FormatId::Mp3),
        (b"fLaC", FormatId::Flac),
        (b"OggS", FormatId::Ogg),
        (b"glTF", FormatId::Glb),
        (b"Kaydara FBX Binary", FormatId::Fbx),
        (b"; FBX ", FormatId::Fbx),
        (b"NGSP", FormatId::Spz),
        (b"PK\x03\x04", FormatId::Zip),
        (b"PK\x05\x06", FormatId::Zip),
        (b"7z\xbc\xaf\x27\x1c", FormatId::SevenZip),
        (b"Rar!\x1a\x07", FormatId::Rar),
        (b"%PDF-", FormatId::Pdf),
    ];
    if let Some((_, format)) = SIGNATURES.iter().find(|(s, _)| head.starts_with(s)) {
        return Some(*format);
    }
    if at(head, 4, b"ftyp") {
        return Some(iso_media(head));
    }
    // QuickTime files from before `ftyp` start with any of these boxes, all below 16 MB or
    // with the size 1, which announces a longer size field. `mdat` can have any size.
    let old_quicktime: [&[u8]; 5] = [b"moov", b"wide", b"free", b"skip", b"pnot"];
    if at(head, 4, b"mdat")
        || (head.starts_with(b"\0") && old_quicktime.iter().any(|name| at(head, 4, name)))
    {
        return Some(FormatId::Mov);
    }
    let container = |id: &[u8], names: &[(&[u8], FormatId)]| {
        let form = names.iter().find(|(name, _)| at(head, 8, name));
        form.filter(|_| head.starts_with(id)).map(|(_, f)| *f)
    };
    container(
        b"RIFF",
        &[
            (b"WEBP", FormatId::WebP),
            (b"WAVE", FormatId::Wav),
            (b"AVI ", FormatId::Avi),
        ],
    )
    .or_else(|| container(b"RF64", &[(b"WAVE", FormatId::Wav)]))
    .or_else(|| {
        container(
            b"FORM",
            &[(b"AIFF", FormatId::Aiff), (b"AIFC", FormatId::Aiff)],
        )
    })
    .or_else(|| weak_signature(head))
    .or_else(|| text(head))
}

/// Short signatures, each checked together with something else that has to hold.
fn weak_signature(head: &[u8]) -> Option<FormatId> {
    // The size of the header that follows the 14 byte file header.
    if head.starts_with(b"BM")
        && matches!(
            read_u32(head, 14, false),
            Some(12 | 16 | 40 | 52 | 56 | 64 | 108 | 124)
        )
    {
        return Some(FormatId::Bmp);
    }
    if head.len() > 9
        && (head.starts_with(b"\0\0\x01\0") || head.starts_with(b"\0\0\x02\0"))
        && head[4..6] != [0, 0]
        && head[9] == 0
    {
        return Some(FormatId::Ico);
    }
    // The first half of the object id that starts every ASF file.
    if head.starts_with(b"\x30\x26\xb2\x75\x8e\x66\xcf\x11") {
        // Only the stream headers separate audio from video.
        let video = b"\xc0\xef\x19\xbc\x4d\x5b\xcf\x11";
        let audio = b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11";
        let is_audio = find(head, audio) && !find(head, video);
        return Some(if is_audio {
            FormatId::Wma
        } else {
            FormatId::Asf
        });
    }
    if at(head, 257, b"ustar") {
        return Some(FormatId::Tar);
    }
    if (0..3).all(|packet| head.get(packet * 188) == Some(&0x47)) {
        return Some(FormatId::MpegTs);
    }
    if (0..3).all(|packet| head.get(packet * 192 + 4) == Some(&0x47)) {
        return Some(FormatId::MpegTs);
    }
    if let [b'P', b'1'..=b'7', space, ..] = head
        && space.is_ascii_whitespace()
    {
        return Some(FormatId::Pnm);
    }
    match head {
        // Sync bits, then layer 0, which only AAC uses.
        [0xff, second, ..] if second & 0xf6 == 0xf0 => Some(FormatId::Aac),
        // Sync bits, a version, layer 2 or 3, a bit rate and a sample rate that exist. Layer 1
        // would match the byte order mark of UTF-16 text.
        [0xff, second, third, ..]
            if second & 0xe0 == 0xe0
                && second & 0x18 != 0x08
                && matches!(second & 0x06, 0x02 | 0x04)
                && !matches!(third >> 4, 0 | 15)
                && third & 0x0c != 0x0c =>
        {
            Some(FormatId::Mp3)
        }
        _ => None,
    }
}

fn text(head: &[u8]) -> Option<FormatId> {
    let head = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    if head.starts_with(b"ply\n") || head.starts_with(b"ply\r\n") {
        // The colour coefficient that every Gaussian splat file has and no mesh does.
        let splat = find(head, b"f_dc_0") || find(head, b"packed_position");
        return Some(if splat {
            FormatId::PlySplat
        } else {
            FormatId::Ply
        });
    }
    // Some programs put a few lines in front.
    if find(&head[..head.len().min(1024)], b"%PDF-") {
        return Some(FormatId::Pdf);
    }
    if head.starts_with(b"solid") && find(head, b"facet") {
        return Some(FormatId::Stl);
    }
    if head.trim_ascii_start().starts_with(b"<") && find(head, b"<svg") {
        return Some(FormatId::Svg);
    }
    None
}

/// Reads the brands of an ISO base media file. HEIF files often name a general brand first.
fn iso_media(head: &[u8]) -> FormatId {
    let size = read_u32(head, 0, true).unwrap_or(0) as usize;
    let brands = &head[8..size.clamp(12, head.len().max(12)).min(head.len())];
    let major = brands.get(..4).unwrap_or_default();
    let has = |names: &[&[u8; 4]]| {
        brands
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            // The second field is a version number.
            .any(|(i, brand)| i != 1 && names.contains(&brand))
    };
    match major {
        b"crx " => FormatId::Cr3,
        b"qt  " => FormatId::Mov,
        b"M4A " | b"M4B " => FormatId::M4a,
        _ if has(&[b"avif", b"avis"]) => FormatId::Avif,
        _ if has(&[b"heic", b"heix", b"hevc", b"hevx", b"heim", b"heis"]) => FormatId::Heic,
        b"mif1" | b"msf1" => FormatId::Heic,
        _ => FormatId::Mp4,
    }
}

/// The first directory of a TIFF file. Most camera RAW formats are TIFF files as well.
struct Tiff<'a> {
    head: &'a [u8],
    big_endian: bool,
}

impl<'a> Tiff<'a> {
    fn new(head: &'a [u8]) -> Option<Self> {
        // Olympus and Panasonic use other numbers in place of 42. 43 is BigTIFF.
        let big_endian = match head.get(..4)? {
            b"II\x2a\0" | b"II\x2b\0" | b"IIRO" | b"IIRS" | b"IIU\0" => false,
            b"MM\0\x2a" | b"MM\0\x2b" | b"MMOR" => true,
            _ => return None,
        };
        Some(Self { head, big_endian })
    }

    fn format(&self, named: Option<FormatId>) -> Sniffed {
        let by = |format, basis| Sniffed { format, basis };
        match &self.head[..4] {
            b"IIRO" | b"IIRS" | b"MMOR" => return by(FormatId::Orf, SniffBasis::Content),
            b"IIU\0" => return by(FormatId::Rw2, SniffBasis::Content),
            _ => {}
        }
        if at(self.head, 8, b"CR\x02") {
            return by(FormatId::Cr2, SniffBasis::Content);
        }
        const NEW_SUBFILE_TYPE: u16 = 254;
        const MAKE: u16 = 271;
        const DNG_VERSION: u16 = 50706;
        if self.value(DNG_VERSION).is_some() {
            return by(FormatId::Dng, SniffBasis::Content);
        }
        if let Some(raw) = named.filter(|f| f.is_tiff_based_raw()) {
            return by(raw, SniffBasis::Name);
        }
        // A photo whose first picture is only a small version is a RAW file with a wrong name.
        if self.value(NEW_SUBFILE_TYPE) == Some(1) {
            let make = self
                .value(MAKE)
                .and_then(|offset| self.head.get(offset as usize..))
                .unwrap_or_default();
            let makes: [(&[u8], FormatId); 4] = [
                (b"NIKON", FormatId::Nef),
                (b"SONY", FormatId::Arw),
                (b"PENTAX", FormatId::Pef),
                (b"SAMSUNG", FormatId::Srw),
            ];
            if let Some((_, raw)) = makes.iter().find(|(name, _)| make.starts_with(name)) {
                return by(*raw, SniffBasis::Content);
            }
        }
        by(FormatId::Tiff, SniffBasis::Content)
    }

    /// Value or offset of a tag, if the directory lies inside the sniffed bytes.
    fn value(&self, tag: u16) -> Option<u32> {
        // BigTIFF has another layout, and no camera writes it.
        if self.head[2..4].contains(&43) {
            return None;
        }
        let directory = read_u32(self.head, 4, self.big_endian)? as usize;
        let count = read_u16(self.head, directory, self.big_endian)?;
        (0..usize::from(count))
            .map_while(|i| directory.checked_add(2 + i * 12))
            .map_while(|entry| Some((entry, read_u16(self.head, entry, self.big_endian)?)))
            .find(|(_, found)| *found == tag)
            .and_then(|(entry, _)| read_u32(self.head, entry + 8, self.big_endian))
    }
}

fn at(head: &[u8], offset: usize, bytes: &[u8]) -> bool {
    head.get(offset..).is_some_and(|h| h.starts_with(bytes))
}

fn find(head: &[u8], bytes: &[u8]) -> bool {
    head.windows(bytes.len()).any(|w| w == bytes)
}

fn read_u16(head: &[u8], offset: usize, big_endian: bool) -> Option<u16> {
    let bytes = *head.get(offset..)?.first_chunk()?;
    Some(if big_endian {
        u16::from_be_bytes(bytes)
    } else {
        u16::from_le_bytes(bytes)
    })
}

fn read_u32(head: &[u8], offset: usize, big_endian: bool) -> Option<u32> {
    let bytes = *head.get(offset..)?.first_chunk()?;
    Some(if big_endian {
        u32::from_be_bytes(bytes)
    } else {
        u32::from_le_bytes(bytes)
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn format(head: &[u8], name: &str) -> FormatId {
        sniff(head, Some(name)).format
    }

    fn tiff(entries: &[(u16, u32)], tail: &[u8]) -> Vec<u8> {
        let mut file = b"II\x2a\0\x08\0\0\0".to_vec();
        file.extend((entries.len() as u16).to_le_bytes());
        for (tag, value) in entries {
            file.extend(tag.to_le_bytes());
            file.extend([4, 0, 1, 0, 0, 0]);
            file.extend(value.to_le_bytes());
        }
        file.extend(tail);
        file
    }

    #[test]
    fn content_wins_over_the_name() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        let found = sniff(png, Some("photo.jpg"));
        assert_eq!(found.format, FormatId::Png);
        assert_eq!(found.basis, SniffBasis::Content);
        assert_eq!(format(b"no picture at all", "photo.jpg"), FormatId::Unknown);
        assert_eq!(format(b"", "a.obj"), FormatId::Unknown);
    }

    #[test]
    fn heif_brands_are_told_apart() {
        let avif = b"\0\0\0\x1cftypmif1\0\0\0\0mif1avifmiaf";
        let heic = b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic";
        assert_eq!(format(avif, "a.heic"), FormatId::Avif);
        assert_eq!(format(heic, "a.avif"), FormatId::Heic);
        assert_eq!(
            format(b"\0\0\0\x18ftypcrx \0\0\0\x01crx isom", ""),
            FormatId::Cr3
        );
        assert_eq!(format(b"\0\0\0\x14ftypisom\0\0\0\0mp42", ""), FormatId::Mp4);
        // The brand after the end of the box belongs to something else.
        assert_eq!(format(b"\0\0\0\x10ftypisom\0\0\0\0avif", ""), FormatId::Mp4);
        assert_eq!(format(b"\0\0\0\0ftyp", ""), FormatId::Mp4);
    }

    #[test]
    fn raw_files_are_told_from_tiff() {
        let plain = tiff(&[(256, 100)], b"");
        assert_eq!(format(&plain, "a.tif"), FormatId::Tiff);
        assert_eq!(format(&plain, "a.nef"), FormatId::Nef);
        let dng = tiff(&[(256, 100), (50706, 0x0401)], b"");
        assert_eq!(format(&dng, "a.tif"), FormatId::Dng);
        let mut big = dng.clone();
        big[2] = 43;
        assert_eq!(format(&big, "a.tif"), FormatId::Tiff);
        let nikon = tiff(&[(254, 1), (271, 34)], b"NIKON CORPORATION\0");
        assert_eq!(format(&nikon, "a.tif"), FormatId::Nef);
        assert_eq!(
            format(b"II\x2a\0\x10\0\0\0CR\x02\0", "a.tif"),
            FormatId::Cr2
        );
    }

    #[test]
    fn containers_and_weak_signatures() {
        assert_eq!(format(b"RIFF\0\0\0\0WEBPVP8 ", ""), FormatId::WebP);
        assert_eq!(format(b"RIFF\0\0\0\0WAVEfmt ", ""), FormatId::Wav);
        assert_eq!(format(b"FORM\0\0\0\0AIFFCOMM", ""), FormatId::Aiff);
        assert_eq!(format(b"RF64\xff\xff\xff\xffWAVEds64", ""), FormatId::Wav);
        assert_eq!(format(b"\0\0\0\x08wide\0\0\0\0mdat", ""), FormatId::Mov);
        assert_eq!(format(b"\0\x12\x34\x56moov", "a.mov"), FormatId::Mov);
        assert_eq!(format(b"\xff\xfea\0b\0", "a.txt"), FormatId::Unknown);
        assert_eq!(format(b"\xff\xfb\x90\x64", ""), FormatId::Mp3);
        assert_eq!(format(b"\xff\xf1\x50\x80", ""), FormatId::Aac);
        assert_eq!(format(b"P6\n1 1\n255\n", ""), FormatId::Pnm);
        assert_eq!(format(b"BM is a text", "a.txt"), FormatId::Unknown);
        let mut stream = vec![0; 188 * 3];
        stream.iter_mut().step_by(188).for_each(|b| *b = 0x47);
        assert_eq!(format(&stream, ""), FormatId::MpegTs);
    }

    #[test]
    fn text_formats() {
        let mesh = b"ply\nformat ascii 1.0\nelement vertex 1\nproperty float x\n";
        let splat = b"ply\nformat binary_little_endian 1.0\nproperty float f_dc_0\n";
        assert_eq!(format(mesh, "a.ply"), FormatId::Ply);
        assert_eq!(format(splat, "a.ply"), FormatId::PlySplat);
        let svg = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"\">";
        assert_eq!(format(svg, "a.xml"), FormatId::Svg);
        let found = sniff(b"v 0 0 0\n", Some("a.obj"));
        assert_eq!(found.format, FormatId::Obj);
        assert_eq!(found.basis, SniffBasis::Name);
    }

    proptest! {
        #[test]
        fn never_panics(
            start in prop::sample::select(vec![
                &b""[..], b"II\x2a\0", b"MM\0\x2a", b"\0\0\0\x18ftyp", b"RIFF", b"BM", b"\xff",
            ]),
            rest in prop::collection::vec(any::<u8>(), 0..600),
        ) {
            let head = [start, &rest].concat();
            sniff(&head, Some("a.nef"));
        }
    }
}
