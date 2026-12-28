/// What an item is, for icons, filters and the choice of viewer.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    Model,
    Splat,
    Archive,
    Document,
    Folder,
    Other,
}

impl MediaKind {
    /// Kind by file extension, used while listing a folder. Where [`is_shared_name`] holds and the
    /// first bytes are at hand, [`Self::from_start`] knows better.
    pub fn from_name(name: &str) -> Self {
        // TypeScript is far more common than films that end like this.
        if has_extension(name, &["ts"]) {
            return Self::Other;
        }
        FormatId::from_name(name).map_or(Self::Other, FormatId::kind)
    }

    /// Kind by file extension and the first [`SNIFF_LEN`](crate::SNIFF_LEN) bytes, for names that files of another
    /// kind have as well.
    pub fn from_start(name: &str, head: &[u8]) -> Self {
        match FormatId::from_name(name) {
            Some(FormatId::MpegTs) if !is_transport_stream(head) => Self::Other,
            // What a compiler writes has zeros within its header. A model is text.
            Some(FormatId::Obj) if head.contains(&0) => Self::Other,
            format => format.map_or(Self::Other, FormatId::kind),
        }
    }
}

/// Whether common files that are no media have this extension too: TypeScript (`ts`, `mts`) and what
/// a compiler writes (`obj`).
pub fn is_shared_name(name: &str) -> bool {
    has_extension(name, &["ts", "mts", "obj"])
}

fn has_extension(name: &str, extensions: &[&str]) -> bool {
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|found| extensions.iter().any(|one| found.eq_ignore_ascii_case(one)))
}

/// Every packet begins with the same byte. A recording may begin within a packet, and those of
/// cameras have 4 more bytes in front of each.
fn is_transport_stream(head: &[u8]) -> bool {
    const SYNC: u8 = 0x47;
    const PACKETS: usize = 3;
    [188, 192].into_iter().any(|length| {
        (0..length).any(|first| {
            let mut starts = head.iter().skip(first).step_by(length);
            starts.len() >= PACKETS && starts.all(|byte| *byte == SYNC)
        })
    })
}

macro_rules! formats {
    ($($kind:ident { $($format:ident: $($ext:literal)|*,)* })*) => {
        /// A file format, as found by [`crate::sniff`].
        #[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
        #[non_exhaustive]
        pub enum FormatId {
            $($($format,)*)*
            Unknown,
        }

        impl FormatId {
            pub const ALL: &[Self] = &[$($(Self::$format,)*)* Self::Unknown];

            pub const fn kind(self) -> MediaKind {
                match self {
                    $($(Self::$format => MediaKind::$kind,)*)*
                    Self::Unknown => MediaKind::Other,
                }
            }

            fn from_extension(ext: &str) -> Option<Self> {
                match ext {
                    $($($($ext => Some(Self::$format),)*)*)*
                    _ => None,
                }
            }
        }
    };
}

formats! {
    Image {
        Jpeg: "jpg" | "jpeg" | "jpe" | "jfif" | "mpo",
        Png: "png" | "apng",
        Gif: "gif",
        WebP: "webp",
        Bmp: "bmp" | "dib",
        Ico: "ico" | "cur",
        Tga: "tga",
        Pnm: "pnm" | "pbm" | "pgm" | "ppm" | "pam",
        Qoi: "qoi",
        Hdr: "hdr" | "rgbe",
        Tiff: "tif" | "tiff",
        Avif: "avif" | "avifs",
        Heic: "heic" | "heif" | "hif",
        Jxl: "jxl",
        Svg: "svg" | "svgz",
        Exr: "exr",
        Psd: "psd" | "psb",
        Dds: "dds",
        Ktx2: "ktx2",
        Jpeg2000: "jp2" | "j2k" | "jpf" | "jpx",
        Dng: "dng",
        Cr2: "cr2",
        Cr3: "cr3",
        Nef: "nef" | "nrw",
        Arw: "arw" | "srf" | "sr2",
        Raf: "raf",
        Rw2: "rw2",
        Orf: "orf",
        Pef: "pef",
        Srw: "srw",
    }
    Video {
        Mp4: "mp4" | "m4v" | "3gp",
        Mov: "mov" | "qt",
        Matroska: "mkv" | "webm" | "mk3d",
        Avi: "avi",
        MpegTs: "ts" | "m2ts" | "mts",
        MpegPs: "mpg" | "mpeg" | "vob",
        Flv: "flv",
        Asf: "wmv" | "asf",
    }
    Audio {
        Mp3: "mp3",
        Aac: "aac",
        Flac: "flac",
        Ogg: "ogg" | "oga" | "opus",
        Wav: "wav",
        M4a: "m4a" | "m4b",
        Aiff: "aif" | "aiff",
        Wma: "wma",
    }
    Model {
        Gltf: "gltf",
        Glb: "glb",
        Obj: "obj",
        Stl: "stl",
        Ply: "ply",
        Fbx: "fbx",
    }
    Splat {
        PlySplat:,
        SplatRaw: "splat",
        Spz: "spz",
    }
    Archive {
        Zip: "zip" | "cbz",
        SevenZip: "7z" | "cb7",
        Rar: "rar" | "cbr",
        Tar: "tar" | "cbt",
    }
    Document {
        Pdf: "pdf",
    }
}

impl FormatId {
    /// Format by file extension, without a look at the content.
    pub fn from_name(name: &str) -> Option<Self> {
        let (stem, ext) = name.rsplit_once('.')?;
        // ".png" is a hidden file without an extension.
        if stem.is_empty() || ext.len() > 5 {
            return None;
        }
        Self::from_extension(&ext.to_ascii_lowercase())
    }

    /// What a camera writes before it makes a picture.
    pub const fn is_raw(self) -> bool {
        self.is_tiff_based_raw() || matches!(self, Self::Cr3 | Self::Raf)
    }

    pub(crate) const fn is_tiff_based_raw(self) -> bool {
        matches!(
            self,
            Self::Dng
                | Self::Cr2
                | Self::Nef
                | Self::Arw
                | Self::Rw2
                | Self::Orf
                | Self::Pef
                | Self::Srw
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_give_formats() {
        assert_eq!(FormatId::from_name("A.B.JPeG"), Some(FormatId::Jpeg));
        assert_eq!(FormatId::from_name("photo"), None);
        assert_eq!(FormatId::from_name(".png"), None);
        assert_eq!(MediaKind::from_name("clip.webm"), MediaKind::Video);
        assert_eq!(MediaKind::from_name("scan.spz"), MediaKind::Splat);
        assert_eq!(MediaKind::from_name("notes.txt"), MediaKind::Other);
        assert_eq!(MediaKind::from_name("main.ts"), MediaKind::Other);
        assert_eq!(MediaKind::from_name("00012.MTS"), MediaKind::Video);
    }

    #[test]
    fn the_first_bytes_tell_films_and_models_from_source_code() {
        let packets = |length: usize, first: usize| -> Vec<u8> {
            let byte = |at| if at % length == first { 0x47 } else { 0xff };
            (0..4096).map(byte).collect()
        };
        for (length, first) in [(188, 0), (188, 57), (192, 4)] {
            let kind = MediaKind::from_start("a.ts", &packets(length, first));
            assert_eq!(kind, MediaKind::Video, "{length} {first}");
        }
        let code = "import { Grid } from './Grid';\n".repeat(200);
        for name in ["a.ts", "b.MTS"] {
            assert!(is_shared_name(name));
            assert_eq!(
                MediaKind::from_start(name, code.as_bytes()),
                MediaKind::Other
            );
            assert_eq!(MediaKind::from_start(name, b""), MediaKind::Other);
        }
        let compiled = b"\x64\x86\x05\0\0\0\0\0";
        assert_eq!(MediaKind::from_start("a.obj", compiled), MediaKind::Other);
        assert_eq!(
            MediaKind::from_start("a.obj", b"v 0 0 1\n"),
            MediaKind::Model
        );
        assert!(!is_shared_name("ts") && !is_shared_name("a.jpg"));
    }
}
