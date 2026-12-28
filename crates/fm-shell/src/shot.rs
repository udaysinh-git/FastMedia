//! Writes a frame of a window as a PNG file, for scripts.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use fm_gpu::{GpuContext, wgpu};

/// A shot comes after all frames that wait for the GPU. A runner has none, and there a frame of a film
/// that fills the window takes up to a second, so more than ten seconds of work can wait (row 404 of
/// bugs.md).
const BEHIND: Duration = Duration::from_secs(60);

/// Texels of eight bits, rows without padding.
pub(crate) struct Shot {
    pub size: [u32; 2],
    /// Red, green, blue.
    pub pixels: Vec<u8>,
}

/// A texture that takes the place of the swapchain image.
pub(crate) fn target(
    gpu: &GpuContext,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shot"),
        size: extent(size),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn extent([width, height]: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

/// Waits for the GPU. Only tests do that on the interface thread.
pub(crate) fn read(gpu: &GpuContext, texture: &wgpu::Texture) -> Result<Shot, String> {
    let size = [texture.width(), texture.height()];
    let swapped = match texture.format().remove_srgb_suffix() {
        wgpu::TextureFormat::Bgra8Unorm => true,
        wgpu::TextureFormat::Rgba8Unorm => false,
        other => return Err(format!("no shots of {other:?} windows")),
    };
    let row = (size[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("shot"),
        size: u64::from(row) * u64::from(size[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        extent(size),
    );
    gpu.queue.submit([encoder.finish()]);
    let (sender, receiver) = channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |mapped| {
            let _ = sender.send(mapped);
        });
    let waited = gpu.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(BEHIND),
    });
    waited.map_err(|error| error.to_string())?;
    let mapped = receiver.recv_timeout(Duration::from_secs(1));
    let mapped = mapped.map_err(|error| error.to_string())?;
    mapped.map_err(|error| error.to_string())?;
    let bytes = buffer.slice(..).get_mapped_range();
    let bytes = bytes.map_err(|error| error.to_string())?;
    let mut pixels = Vec::with_capacity(size[0] as usize * size[1] as usize * 3);
    for row in bytes.chunks_exact(row as usize) {
        for [a, g, b, _] in row[..size[0] as usize * 4].as_chunks::<4>().0 {
            pixels.extend(if swapped { [*b, *g, *a] } else { [*a, *g, *b] });
        }
    }
    Ok(Shot { size, pixels })
}

/// PNG without compression, so that it takes no other crate.
pub(crate) fn save(file: &Path, shot: &Shot) -> io::Result<()> {
    let mut out = BufWriter::new(File::create(file)?);
    write(&mut out, shot)?;
    out.flush()
}

fn write(out: &mut impl Write, shot: &Shot) -> io::Result<()> {
    let [width, height] = shot.size;
    out.write_all(b"\x89PNG\r\n\x1a\n")?;
    let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
    // Eight bits, RGB.
    header.extend([8, 2, 0, 0, 0]);
    chunk(out, *b"IHDR", &header)?;
    let mut rows = Vec::with_capacity(shot.pixels.len() + height as usize);
    for row in shot.pixels.chunks_exact(width as usize * 3) {
        rows.push(0);
        rows.extend_from_slice(row);
    }
    let mut data = vec![0x78, 0x01];
    let mut blocks = rows.chunks(0xFFFF).peekable();
    while let Some(block) = blocks.next() {
        let len = block.len() as u16;
        data.push(u8::from(blocks.peek().is_none()));
        data.extend(len.to_le_bytes());
        data.extend((!len).to_le_bytes());
        data.extend_from_slice(block);
    }
    data.extend(adler(&rows).to_be_bytes());
    chunk(out, *b"IDAT", &data)?;
    chunk(out, *b"IEND", &[])
}

fn chunk(out: &mut impl Write, kind: [u8; 4], data: &[u8]) -> io::Result<()> {
    out.write_all(&(data.len() as u32).to_be_bytes())?;
    out.write_all(&kind)?;
    out.write_all(data)?;
    out.write_all(&crc(kind.iter().chain(data)).to_be_bytes())
}

fn crc<'a>(bytes: impl Iterator<Item = &'a u8>) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|index| {
        (0..8).fold(index as u32, |value, _| {
            (value >> 1) ^ (0xEDB8_8320 * (value & 1))
        })
    });
    !bytes.fold(!0, |crc, byte| {
        (crc >> 8) ^ table[((crc ^ u32::from(*byte)) & 0xFF) as usize]
    })
}

fn adler(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // The sums cannot overflow within this many bytes.
    for part in bytes.chunks(5552) {
        for byte in part {
            a += u32::from(*byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksums_are_those_of_the_standards() {
        assert_eq!(crc(b"123456789".iter()), 0xCBF4_3926);
        assert_eq!(adler(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn a_shot_can_be_read_back() {
        let shot = Shot {
            size: [200, 150],
            pixels: (0..200 * 150 * 3)
                .map(|index| (index % 251) as u8)
                .collect(),
        };
        let mut file = Vec::new();
        write(&mut file, &shot).unwrap();
        let source: std::sync::Arc<dyn fm_core::ByteSource> =
            std::sync::Arc::new(fm_core::MemorySource::new(file));
        let (cancel, limits) = (fm_core::Cancel::new(), fm_core::Limits::for_open());
        let ctx = fm_core::DecodeCtx::new(&cancel, &limits);
        let mut reader = fm_engine::open(&source, Some("a.png"), &ctx)
            .unwrap()
            .reader;
        let request = fm_core::DecodeReq::fit(fm_core::Size::new(200, 150));
        let image = reader.decode(&request, &ctx).unwrap();
        let first = image.base.row(149).as_chunks::<4>().0[0];
        assert_eq!(first[..3], shot.pixels[149 * 600..][..3]);
    }
}
