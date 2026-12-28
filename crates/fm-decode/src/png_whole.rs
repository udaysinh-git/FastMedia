//! The rows of a PNG that is unpacked in one step. That takes about half the time of unpacking it
//! row by row, and needs memory for all rows. Only for thumbnails, whose limits allow it.

use std::borrow::Cow;

use libdeflater::Decompressor;

pub(crate) struct WholeRows {
    /// Each row begins with the number of its filter.
    raw: Vec<u8>,
    /// Bytes in a row, without that number.
    len: usize,
    /// Bytes in a pixel.
    texel: usize,
    next: usize,
    empty: Vec<u8>,
}

impl WholeRows {
    /// `None` when the file is damaged or has another number of rows. `file` has the whole PNG.
    pub fn new(file: &[u8], len: usize, texel: usize, height: usize) -> Option<Self> {
        let packed = packed(file)?;
        // The header of zlib stands in front, and a sum over all bytes behind.
        let [method, flags, stream @ .., _, _, _, _] = &*packed else {
            return None;
        };
        if method & 15 != 8 || flags & 0x20 != 0 {
            return None;
        }
        let bytes = len.checked_add(1)?.checked_mul(height)?;
        let mut raw = Vec::new();
        raw.try_reserve_exact(bytes).ok()?;
        raw.resize(bytes, 0);
        let made = Decompressor::new()
            .deflate_decompress(stream, &mut raw)
            .ok()?;
        (made == bytes).then(|| Self {
            raw,
            len,
            texel,
            next: 0,
            empty: vec![0; len],
        })
    }

    /// `None` after the last row, and for a filter that does not exist.
    pub fn next(&mut self) -> Option<&[u8]> {
        let line = self.len + 1;
        let (before, rest) = self.raw.split_at_mut_checked(self.next * line)?;
        let (filter, row) = rest.get_mut(..line)?.split_first_mut()?;
        let above = match before.len().checked_sub(self.len) {
            Some(start) => &before[start..],
            None => &self.empty,
        };
        match self.texel {
            1 => unfilter::<1>(*filter, above, row)?,
            2 => unfilter::<2>(*filter, above, row)?,
            3 => unfilter::<3>(*filter, above, row)?,
            4 => unfilter::<4>(*filter, above, row)?,
            6 => unfilter::<6>(*filter, above, row)?,
            8 => unfilter::<8>(*filter, above, row)?,
            _ => return None,
        }
        self.next += 1;
        Some(row)
    }
}

/// The content of all `IDAT` chunks, which follow each other.
fn packed(file: &[u8]) -> Option<Cow<'_, [u8]>> {
    let mut found: Option<Cow<'_, [u8]>> = None;
    let mut rest = file.get(8..)?;
    loop {
        let (len, after) = rest.split_first_chunk::<4>()?;
        let (name, after) = after.split_first_chunk::<4>()?;
        let (data, after) = after.split_at_checked(u32::from_be_bytes(*len) as usize)?;
        match (name, &mut found) {
            (b"IDAT", None) => found = Some(Cow::Borrowed(data)),
            (b"IDAT", Some(found)) => {
                if let Cow::Borrowed(first) = found {
                    let mut all = Vec::new();
                    all.try_reserve_exact(file.len()).ok()?;
                    all.extend_from_slice(first);
                    *found = Cow::Owned(all);
                }
                found.to_mut().extend_from_slice(data);
            }
            (_, Some(_)) => return found,
            _ => {}
        }
        rest = after.get(4..)?;
    }
}

fn unfilter<const N: usize>(filter: u8, above: &[u8], row: &mut [u8]) -> Option<()> {
    let mut left = [0_u8; N];
    let texels = row.as_chunks_mut::<N>().0;
    let tops = above.as_chunks::<N>().0;
    match filter {
        0 => {}
        1 => {
            for texel in texels {
                left = std::array::from_fn(|i| texel[i].wrapping_add(left[i]));
                *texel = left;
            }
        }
        2 => {
            for (value, top) in row.iter_mut().zip(above) {
                *value = value.wrapping_add(*top);
            }
        }
        3 => {
            for (texel, top) in texels.iter_mut().zip(tops) {
                left = std::array::from_fn(|i| {
                    let middle = (u16::from(left[i]) + u16::from(top[i])) / 2;
                    texel[i].wrapping_add(middle as u8)
                });
                *texel = left;
            }
        }
        4 => {
            let mut corner = [0_u8; N];
            for (texel, top) in texels.iter_mut().zip(tops) {
                left = std::array::from_fn(|i| {
                    texel[i].wrapping_add(nearest(left[i], top[i], corner[i]))
                });
                *texel = left;
                corner = *top;
            }
        }
        _ => return None,
    }
    Some(())
}

/// The neighbour that is nearest to `left + top - corner`, as the standard asks for.
fn nearest(left: u8, top: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(top), i16::from(corner));
    let (to_top, to_left) = (b - c, a - c);
    let (far_left, far_top) = (to_top.abs(), to_left.abs());
    let far_corner = (to_top + to_left).abs();
    let other = if far_top <= far_corner { top } else { corner };
    if far_left <= far_top.min(far_corner) {
        left
    } else {
        other
    }
}
