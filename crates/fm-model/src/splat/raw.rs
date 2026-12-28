//! `.splat`: 32 bytes for each splat, without a header and without harmonics.

use std::io::Read;

use fm_core::{Cancel, DecodeError, FormatId};

use super::{Head, Part, Sink, Splat, count_of, records};

const SIZE: usize = 32;

pub fn stream(
    source: &mut dyn Read,
    length: Option<u64>,
    sink: &mut dyn Sink,
    cancel: &Cancel,
) -> Result<bool, DecodeError> {
    // Only the length says how many there are.
    let length = length.ok_or_else(|| DecodeError::damaged("the length is not known"))?;
    let count = count_of(length / SIZE as u64)?;
    sink.begin(&Head {
        format: FormatId::SplatRaw,
        count,
        degree: 0,
        antialiased: false,
        is_y_down: true,
    })?;
    let is_whole = records(source, count, SIZE, cancel, |first, bytes| {
        let base = bytes.as_chunks::<SIZE>().0.iter();
        sink.add(Part {
            first,
            base: base.map(|record| read(record).pack()).collect(),
            harmonics: Vec::new(),
        })
    })?;
    Ok(is_whole && length.is_multiple_of(SIZE as u64))
}

fn read(record: &[u8; SIZE]) -> Splat {
    let words = record.as_chunks::<4>().0;
    let float = |at: usize| f32::from_le_bytes(words[at]);
    let [r, g, b, opacity] = words[6].map(|value| f32::from(value) / 255.0);
    Splat {
        position: [float(0), float(1), float(2)],
        scale: [float(3), float(4), float(5)].map(|scale| scale.max(1e-9).ln()),
        rotation: words[7].map(|value| (f32::from(value) - 128.0) / 128.0),
        color: [r, g, b],
        opacity,
    }
}
