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
    /// Kind by file extension, used while listing a folder.
    pub fn from_name(name: &str) -> Self {
        FormatId::from_name(name).map_or(Self::Other, FormatId::kind)
    }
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
        Svg: "svg",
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
    }
}
