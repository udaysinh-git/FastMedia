use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::path::Path;

/// 8-bit RGBA without padding between rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

impl Image {
    pub fn from_fn(width: u32, height: u32, mut pixel: impl FnMut(u32, u32) -> [u8; 4]) -> Self {
        let pixels = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .map(|(x, y)| pixel(x, y));
        Self {
            width,
            height,
            pixels: pixels.collect(),
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "({x}, {y}) is outside the picture"
        );
        self.pixels[(y * self.width + x) as usize]
    }

    pub fn bytes(&self) -> &[u8] {
        self.pixels.as_flattened()
    }

    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let mut reader = png::Decoder::new(BufReader::new(File::open(path)?)).read_info()?;
        let info = reader.info();
        if (info.color_type, info.bit_depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
            return Err(io::Error::other("references must be 8-bit RGBA"));
        }
        let (width, height) = (info.width, info.height);
        let mut bytes = vec![0; width as usize * height as usize * 4];
        reader.next_frame(&mut bytes)?;
        let (pixels, _) = bytes.as_chunks::<4>();
        Ok(Self {
            width,
            height,
            pixels: pixels.to_vec(),
        })
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        let file = BufWriter::new(File::create(path)?);
        let mut encoder = png::Encoder::new(file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(self.bytes())?;
        Ok(writer.finish()?)
    }
}
