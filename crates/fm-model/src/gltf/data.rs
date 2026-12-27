//! Buffers and the numbers in them.

use std::borrow::Cow;

use fm_core::DecodeError;

use super::json::{Accessor, Root};
use crate::{Files, MAX_INDICES};

/// Accessors without data are all 0. A small file must not ask for much of that.
const MAX_ZEROS: usize = 1 << 20;

pub struct Buffers<'a> {
    pub root: &'a Root,
    pub bytes: Vec<Cow<'a, [u8]>>,
}

fn damaged(what: &str) -> DecodeError {
    DecodeError::damaged(format!("glTF: {what}"))
}

/// Equal steps through a part of a buffer.
struct Steps<'a> {
    bytes: &'a [u8],
    stride: usize,
    component: u32,
    normalized: bool,
}

impl Steps<'_> {
    fn number(&self, element: usize, component: usize) -> f32 {
        let at = element * self.stride + component * component_size(self.component).unwrap_or(1);
        let bytes = &self.bytes[at..];
        let (value, full) = match self.component {
            5120 => (f32::from(bytes[0] as i8), 127.0),
            5121 => (f32::from(bytes[0]), 255.0),
            5122 => (f32::from(i16::from_le_bytes([bytes[0], bytes[1]])), 32767.0),
            5123 => (f32::from(u16::from_le_bytes([bytes[0], bytes[1]])), 65535.0),
            5125 => (self.index(element) as f32, 1.0),
            _ => {
                let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
                return f32::from_le_bytes(bytes);
            }
        };
        if self.normalized {
            (value / full).max(-1.0)
        } else {
            value
        }
    }

    fn index(&self, element: usize) -> u32 {
        let bytes = &self.bytes[element * self.stride..];
        match self.component {
            5121 => bytes[0].into(),
            5123 => u16::from_le_bytes([bytes[0], bytes[1]]).into(),
            _ => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        }
    }
}

fn component_size(component: u32) -> Option<usize> {
    match component {
        5120 | 5121 => Some(1),
        5122 | 5123 => Some(2),
        5125 | 5126 => Some(4),
        _ => None,
    }
}

fn width(shape: &str) -> Option<usize> {
    Some(match shape {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        "MAT4" => 16,
        _ => return None,
    })
}

impl<'a> Buffers<'a> {
    pub fn new(
        root: &'a Root,
        binary: Option<&'a [u8]>,
        files: &dyn Files,
    ) -> Result<Self, DecodeError> {
        let read = |(number, buffer): (usize, &super::json::Buffer)| match (&buffer.uri, binary) {
            (Some(uri), _) => resource(uri, files).map(Cow::Owned),
            (None, Some(binary)) if number == 0 => Ok(Cow::Borrowed(binary)),
            // Its views are errors when something uses them.
            _ => Ok(Cow::Borrowed(&[][..])),
        };
        let bytes = root.buffers.iter().enumerate().map(read);
        Ok(Self {
            root,
            bytes: bytes.collect::<Result<_, _>>()?,
        })
    }

    pub fn view(&self, index: usize) -> Result<(&[u8], Option<usize>), DecodeError> {
        let view = self.root.buffer_views.get(index);
        let view = view.ok_or_else(|| damaged("a part of a buffer is not listed"))?;
        let end = view.byte_offset.checked_add(view.byte_length);
        let bytes = self.bytes.get(view.buffer);
        let bytes = end
            .zip(bytes)
            .and_then(|(end, bytes)| bytes.get(view.byte_offset..end));
        let bytes = bytes.ok_or_else(|| damaged("a buffer is too short"))?;
        Ok((bytes, view.byte_stride.filter(|stride| *stride > 0)))
    }

    /// Checks that every element lies inside the buffer.
    fn steps(
        &self,
        view: usize,
        offset: usize,
        (component, normalized): (u32, bool),
        width: usize,
        count: usize,
    ) -> Result<Steps<'_>, DecodeError> {
        let (bytes, stride) = self.view(view)?;
        let size = component_size(component).ok_or_else(|| damaged("unknown kind of number"))?;
        let size = size * width;
        let stride = stride.unwrap_or(size);
        let end = count
            .saturating_sub(1)
            .checked_mul(stride)
            .and_then(|start| start.checked_add(size));
        let bytes = bytes.get(offset..).unwrap_or_default();
        if count > 0 && end.is_none_or(|end| end > bytes.len()) {
            return Err(damaged("a list is longer than its buffer"));
        }
        Ok(Steps {
            bytes,
            stride,
            component,
            normalized,
        })
    }

    pub fn accessor(&self, index: usize) -> Result<&'a Accessor, DecodeError> {
        let accessor = self.root.accessors.get(index);
        accessor.ok_or_else(|| damaged("a list of numbers is not there"))
    }

    /// Components that the file does not have become `fill`.
    pub fn floats<const N: usize>(
        &self,
        index: usize,
        fill: f32,
    ) -> Result<Vec<[f32; N]>, DecodeError> {
        let accessor = self.accessor(index)?;
        let width = width(&accessor.shape).ok_or_else(|| damaged("unknown shape of numbers"))?;
        let kind = (accessor.component_type, accessor.normalized);
        let element = |steps: &Steps<'_>, at: usize| {
            std::array::from_fn(|axis| {
                if axis < width {
                    steps.number(at, axis)
                } else {
                    fill
                }
            })
        };
        let mut values = match accessor.buffer_view {
            Some(view) => {
                let steps = self.steps(view, accessor.byte_offset, kind, width, accessor.count)?;
                (0..accessor.count).map(|at| element(&steps, at)).collect()
            }
            None if accessor.count <= MAX_ZEROS => vec![[0.0; N]; accessor.count],
            None => return Err(damaged("a list has no numbers")),
        };
        if let Some(sparse) = &accessor.sparse {
            let (places, new) = (&sparse.indices, &sparse.values);
            let places = self.steps(
                places.buffer_view,
                places.byte_offset,
                (places.component_type, false),
                1,
                sparse.count,
            )?;
            let new = self.steps(new.buffer_view, new.byte_offset, kind, width, sparse.count)?;
            for at in 0..sparse.count {
                if let Some(value) = values.get_mut(places.index(at) as usize) {
                    *value = element(&new, at);
                }
            }
        }
        Ok(values)
    }

    pub fn indices(&self, index: usize) -> Result<Vec<u32>, DecodeError> {
        let accessor = self.accessor(index)?;
        crate::check_counts(0, accessor.count.min(MAX_INDICES + 1))?;
        let view = accessor.buffer_view;
        let view = view.ok_or_else(|| damaged("the triangles have no numbers"))?;
        if !matches!(accessor.component_type, 5121 | 5123 | 5125) {
            return Err(damaged("the triangles have the wrong kind of numbers"));
        }
        let kind = (accessor.component_type, false);
        let steps = self.steps(view, accessor.byte_offset, kind, 1, accessor.count)?;
        Ok((0..accessor.count).map(|at| steps.index(at)).collect())
    }
}

/// A `data:` address or the name of a file, with its `%20`.
pub fn resource(uri: &str, files: &dyn Files) -> Result<Vec<u8>, DecodeError> {
    let Some(data) = uri.strip_prefix("data:") else {
        return files.read(&unescape(uri));
    };
    let (kind, data) = data
        .split_once(',')
        .ok_or_else(|| damaged("an address has no data"))?;
    if !kind.ends_with(";base64") {
        return Err(damaged("an address has data of an unknown kind"));
    }
    base64(data.as_bytes()).ok_or_else(|| damaged("an address has broken data"))
}

pub fn unescape(uri: &str) -> String {
    let mut out = Vec::with_capacity(uri.len());
    let mut rest = uri.as_bytes();
    while let Some((byte, after)) = rest.split_first() {
        let code = after.get(..2).filter(|_| *byte == b'%');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(code) => {
                out.push(code);
                rest = &after[2..];
            }
            None => {
                out.push(*byte);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0_u32, 0);
    for byte in text {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            byte if byte.is_ascii_whitespace() => continue,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_decoded() {
        assert_eq!(base64(b"SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(base64(b"SGVs bG8h").unwrap(), b"Hello!");
        assert_eq!(base64(b"S*"), None);
        assert_eq!(unescape("a%20b%zz%"), "a b%zz%");
    }
}
