//! Reduced JPEG pictures for thumbnails, at 1/8, 1/4 or 1/2 of the size.
//!
//! Such a picture needs the lowest frequencies only. The others have to be read, since nothing in
//! the file says where the next block starts, but their values do not matter: one look into a
//! table steps over as many of them as 12 bits hold. A progressive file has the average of every
//! block in scans of their own, and all other scans are left out.
//!
//! Anything unusual ends with [`Miss::Unknown`], and the general decoder takes over.

use fm_core::Size;

use crate::simd::fast;

/// Why there is no picture.
#[derive(Debug, Eq, PartialEq)]
pub enum Miss {
    /// The caller asked for it.
    Stopped,
    /// Damage, or a kind of file that this decoder does not know.
    Unknown,
}

/// Bits that a look into [`Table::skips`] takes.
const SKIP_BITS: u32 = 12;
/// Bits that a look into [`Table::codes`] takes.
const CODE_BITS: u32 = 10;
/// Coefficients up to the last one of the 4 x 4 lowest frequencies.
const LOW: usize = 25;
/// Column and row of these coefficients in the block, in the order of the file.
const PLACES: [(u8, u8); LOW] = [
    (0, 0),
    (1, 0),
    (0, 1),
    (0, 2),
    (1, 1),
    (2, 0),
    (3, 0),
    (2, 1),
    (1, 2),
    (0, 3),
    (0, 4),
    (1, 3),
    (2, 2),
    (3, 1),
    (4, 0),
    (5, 0),
    (4, 1),
    (3, 2),
    (2, 3),
    (1, 4),
    (0, 5),
    (0, 6),
    (1, 5),
    (2, 4),
    (3, 3),
];

/// Writes the picture with `side` pixels for each block of 8, which is 1, 2 or 4. `size` is that of
/// the whole picture. `out` gets one byte for each pixel of a gray picture and four of a coloured
/// one, whose file has to store YCbCr. `stop` is asked for every row of blocks.
pub fn decode(
    file: &[u8],
    size: Size,
    side: usize,
    is_gray: bool,
    out: &mut [u8],
    stop: &dyn Fn() -> bool,
) -> Result<(), Miss> {
    let frame = fast(
        #[inline(always)]
        || match side {
            1 => read::<1>(file, size, stop),
            2 => read::<2>(file, size, stop),
            4 => read::<4>(file, size, stop),
            _ => Err(Miss::Unknown),
        },
    )?;
    let scaled = |length: u32| (length as usize * side).div_ceil(8);
    let (width, height) = (scaled(size.width), scaled(size.height));
    match (&frame.parts[..], is_gray) {
        ([gray], true) if out.len() == width * height => {
            let rows = gray.samples.chunks_exact(gray.across * side);
            for (out, row) in out.chunks_exact_mut(width).zip(rows) {
                out.copy_from_slice(&row[..width]);
            }
            Ok(())
        }
        ([light, blue, red], false) if out.len() == width * height * 4 => {
            let mut blue = Spread::new(blue, &frame, side, width);
            let mut red = Spread::new(red, &frame, side, width);
            let rows = light.samples.chunks_exact(light.across * side);
            let rows = out.chunks_exact_mut(width * 4).zip(rows);
            fast(
                #[inline(always)]
                || {
                    for (y, (out, light)) in rows.enumerate() {
                        color_row(light, blue.row(y), red.row(y), out);
                    }
                },
            );
            Ok(())
        }
        _ => Err(Miss::Unknown),
    }
}

/// YCbCr as JFIF defines it.
#[inline(always)]
fn color_row(light: &[u8], blue: &[u8], red: &[u8], out: &mut [u8]) {
    let colors = blue.iter().zip(red);
    let pixels = out.as_chunks_mut::<4>().0.iter_mut();
    for ((out, light), (blue, red)) in pixels.zip(light).zip(colors) {
        let light = (i32::from(*light) << 16) + (1 << 15);
        let (blue, red) = (i32::from(*blue) - 128, i32::from(*red) - 128);
        let byte = |value: i32| (value >> 16).clamp(0, 255) as u8;
        *out = [
            byte(light + 91881 * red),
            byte(light - 22554 * blue - 46802 * red),
            byte(light + 116_130 * blue),
            255,
        ];
    }
}

/// Enlarges a plane of colour to the size of the light.
struct Spread<'a> {
    plane: &'a [u8],
    stride: usize,
    /// Pixels with a value of their own.
    width: usize,
    height: usize,
    factor: [usize; 2],
    /// One row before and after the step across.
    mixed: Vec<u16>,
    row: Vec<u8>,
}

impl<'a> Spread<'a> {
    fn new(part: &'a Part, frame: &Frame, side: usize, width: usize) -> Self {
        let factor = [
            frame.most[0] / part.sampling[0],
            frame.most[1] / part.sampling[1],
        ];
        // One more on both sides, so that every pixel has a neighbour.
        let spread = width.div_ceil(factor[0]) * factor[0];
        Self {
            plane: &part.samples,
            stride: part.across * side,
            width: (part.size[0] * side).div_ceil(8),
            height: (part.size[1] * side).div_ceil(8),
            factor,
            mixed: vec![0; width.div_ceil(factor[0]) + 2],
            row: vec![0; spread],
        }
    }

    /// The samples stand in the middle of the pixels that share them.
    fn row(&mut self, y: usize) -> &[u8] {
        let [across, down] = self.factor;
        let last = self.height - 1;
        let near = (y / down).min(last);
        let far = match (down, y % down) {
            (2, 0) => near.saturating_sub(1),
            (2, _) => (near + 1).min(last),
            _ => near,
        };
        let line = |y: usize| &self.plane[y * self.stride..][..self.width];
        let count = self.mixed.len() - 2;
        for ((to, near), far) in self.mixed[1..=count]
            .iter_mut()
            .zip(line(near))
            .zip(line(far))
        {
            *to = u16::from(*near) * 3 + u16::from(*far);
        }
        // Rounding can give one pixel more than the plane has.
        if self.width < count {
            self.mixed[count] = self.mixed[self.width];
        }
        self.mixed[0] = self.mixed[1];
        self.mixed[count + 1] = self.mixed[count];
        if across == 2 {
            for (to, [before, here, after]) in
                { self.row.as_chunks_mut::<2>().0.iter_mut() }.zip(self.mixed.array_windows::<3>())
            {
                let here = here * 3;
                *to = [
                    ((here + before + 8) >> 4) as u8,
                    ((here + after + 7) >> 4) as u8,
                ];
            }
        } else {
            for (to, here) in self.row.chunks_exact_mut(across).zip(&self.mixed[1..]) {
                to.fill(((here + 2) >> 2) as u8);
            }
        }
        &self.row
    }
}

struct Frame {
    parts: Vec<Part>,
    /// Largest sampling factors.
    most: [usize; 2],
    /// Groups of blocks in a row and in a column.
    groups: [usize; 2],
    progressive: bool,
}

/// One component of the picture.
struct Part {
    id: u8,
    sampling: [usize; 2],
    table: usize,
    /// Pixels of this component in the whole picture.
    size: [usize; 2],
    /// Blocks in a row of `samples`, with those beyond the edge.
    across: usize,
    samples: Vec<u8>,
    /// Averages of a progressive file, not multiplied yet.
    averages: Vec<i16>,
    /// The quantization of the scan.
    steps: [i32; LOW],
    /// The lowest bit of the averages that was read, or `None` before the first scan.
    known: Option<u32>,
}

#[inline(always)]
fn read<const SIDE: usize>(
    file: &[u8],
    size: Size,
    stop: &dyn Fn() -> bool,
) -> Result<Frame, Miss> {
    let mut quantization = [[0_i32; LOW]; 4];
    let mut average_tables: [Option<Table>; 4] = [const { None }; 4];
    let mut detail_tables: [Option<Table>; 4] = [const { None }; 4];
    let mut frame: Option<Frame> = None;
    let mut interval = 0;
    let mut at = 2;
    if !file.starts_with(&[0xff, 0xd8]) {
        return Err(Miss::Unknown);
    }
    loop {
        let (marker, body) = segment(file, &mut at).ok_or(Miss::Unknown)?;
        match marker {
            0xdb => read_quantization(body, &mut quantization).ok_or(Miss::Unknown)?,
            0xc4 => {
                read_tables(body, &mut average_tables, &mut detail_tables).ok_or(Miss::Unknown)?;
            }
            0xc0..=0xc2 if frame.is_none() => {
                let is_progressive = marker == 0xc2;
                if is_progressive && SIDE > 1 {
                    return Err(Miss::Unknown);
                }
                let read = Frame::read(body, size, SIDE, is_progressive);
                frame = Some(read.ok_or(Miss::Unknown)?);
            }
            0xdd => {
                let bytes = body.first_chunk().ok_or(Miss::Unknown)?;
                interval = u16::from_be_bytes(*bytes).into();
            }
            0xda => {
                let frame = frame.as_mut().ok_or(Miss::Unknown)?;
                let scan = Scan::read(body, frame).ok_or(Miss::Unknown)?;
                // The end of the picture also ends a progressive file.
                if !frame.progressive || scan.first == 0 {
                    for part in &scan.parts {
                        let part = &mut frame.parts[part.index];
                        part.steps = quantization[part.table];
                    }
                    let tables = [&average_tables, &detail_tables];
                    let bits = Bits::new(&file[at..]);
                    if frame.progressive {
                        averages(frame, &scan, tables, bits, interval, stop)?;
                    } else {
                        blocks::<SIDE>(frame, &scan, tables, bits, interval, stop)?;
                    }
                    if frame.parts.iter().all(|part| part.known == Some(0)) {
                        break;
                    }
                }
                at = end_of_scan(file, at);
            }
            // A progressive file whose last bits are missing is still a good thumbnail.
            0xd9 => match &frame {
                Some(frame) if frame.parts.iter().all(|part| part.known.is_some()) => break,
                _ => return Err(Miss::Unknown),
            },
            // Other kinds of compression, and a height that comes later.
            0xc3 | 0xc5..=0xcf | 0xdc | 0xde | 0xdf => return Err(Miss::Unknown),
            _ => {}
        }
    }
    let mut frame = frame.ok_or(Miss::Unknown)?;
    if frame.progressive {
        for part in &mut frame.parts {
            let step = part.steps[0];
            let averages = part.averages.iter();
            part.samples = averages
                .map(|average| sample(i32::from(*average) * step))
                .collect();
        }
    }
    Ok(frame)
}

/// The next marker and what belongs to it. `at` moves behind both.
fn segment<'a>(file: &'a [u8], at: &mut usize) -> Option<(u8, &'a [u8])> {
    loop {
        match *file.get(*at..)? {
            [0xff, 0xff, ..] => *at += 1,
            [0xff, 0x01 | 0xd0..=0xd8, ..] => *at += 2,
            [0xff, 0xd9, ..] => return Some((0xd9, &[])),
            [0xff, marker, high, low, ..] => {
                let length = usize::from(u16::from_be_bytes([high, low]));
                let body = file.get(*at + 4..(*at + 2).checked_add(length)?)?;
                *at += 2 + length;
                return Some((marker, body));
            }
            _ => return None,
        }
    }
}

/// Where the marker behind the data of a scan stands.
fn end_of_scan(file: &[u8], mut at: usize) -> usize {
    loop {
        while let Some(bytes) = file.get(at..).and_then(|rest| rest.first_chunk::<8>())
            && !has_marker_byte(u64::from_ne_bytes(*bytes))
        {
            at += 8;
        }
        match file.get(at..) {
            Some([0xff, 0x00 | 0xd0..=0xd7, ..]) => at += 2,
            Some([0xff, 0xff, ..]) => at += 1,
            Some([0xff, _, ..]) | Some([] | [_]) | None => return at,
            Some(_) => at += 1,
        }
    }
}

/// Whether one of the bytes is 0xff.
#[inline(always)]
fn has_marker_byte(word: u64) -> bool {
    const LOW_BITS: u64 = 0x7f7f_7f7f_7f7f_7f7f;
    const ONES: u64 = 0x0101_0101_0101_0101;
    word & ((word & LOW_BITS) + ONES) & !LOW_BITS != 0
}

fn read_quantization(mut body: &[u8], tables: &mut [[i32; LOW]; 4]) -> Option<()> {
    while let [head, rest @ ..] = body {
        let table = tables.get_mut(usize::from(head & 15))?;
        let width = if head >> 4 == 0 { 1 } else { 2 };
        let values = rest.get(..64 * width)?;
        for (step, bytes) in table.iter_mut().zip(values.chunks_exact(width)) {
            *step = bytes
                .iter()
                .fold(0, |sum, byte| sum << 8 | i32::from(*byte));
        }
        body = &rest[64 * width..];
    }
    Some(())
}

fn read_tables(
    mut body: &[u8],
    averages: &mut [Option<Table>; 4],
    details: &mut [Option<Table>; 4],
) -> Option<()> {
    while let [head, rest @ ..] = body {
        let counts = rest.first_chunk::<16>()?;
        let total: usize = counts.iter().map(|count| usize::from(*count)).sum();
        let symbols = rest.get(16..16 + total)?;
        let is_detail = match head >> 4 {
            0 => false,
            1 => true,
            _ => return None,
        };
        let tables = if is_detail {
            &mut *details
        } else {
            &mut *averages
        };
        let table = Table::new(counts, symbols, is_detail)?;
        *tables.get_mut(usize::from(head & 15))? = Some(table);
        body = &rest[16 + total..];
    }
    Some(())
}

/// A Huffman code.
struct Table {
    /// Length and symbol for the next [`CODE_BITS`] bits, 0 when the code is longer.
    codes: Box<[u16; 1 << CODE_BITS]>,
    /// The largest code of each length, -1 for none, and what leads from a code to its symbol.
    largest: [i32; 17],
    offset: [i32; 17],
    symbols: [u8; 256],
    /// For the next [`SKIP_BITS`] bits: how many of them are whole coefficients, how far those
    /// lead, and whether the block ends then. 0 when not even one fits.
    skips: Vec<Skip>,
}

/// Four bits for the length, seven for the coefficients and one for the end of the block.
#[derive(Clone, Copy, Default)]
struct Skip(u16);

impl Skip {
    fn new(length: u32, coefficients: u32, is_end: bool) -> Self {
        Self((length | coefficients << 4 | u32::from(is_end) << 11) as u16)
    }

    #[inline(always)]
    fn length(self) -> u32 {
        u32::from(self.0) & 15
    }

    #[inline(always)]
    fn coefficients(self) -> u32 {
        u32::from(self.0) >> 4 & 127
    }

    #[inline(always)]
    fn is_end(self) -> bool {
        self.0 >> 11 != 0
    }
}

impl Table {
    fn new(counts: &[u8; 16], symbols: &[u8], is_detail: bool) -> Option<Self> {
        let mut table = Self {
            codes: Box::new([0; 1 << CODE_BITS]),
            largest: [-1; 17],
            offset: [0; 17],
            symbols: [0; 256],
            skips: Vec::new(),
        };
        table
            .symbols
            .get_mut(..symbols.len())?
            .copy_from_slice(symbols);
        let (mut code, mut index) = (0_u32, 0_usize);
        for (length, count) in (1_u32..).zip(counts) {
            let count = u32::from(*count);
            if code + count > 1 << length {
                return None;
            }
            table.offset[length as usize] = index as i32 - code as i32;
            if count > 0 {
                table.largest[length as usize] = (code + count - 1) as i32;
            }
            for _ in 0..count {
                if length <= CODE_BITS {
                    let entry = (length << 8) as u16 | u16::from(symbols[index]);
                    let start = (code << (CODE_BITS - length)) as usize;
                    table.codes[start..start + (1 << (CODE_BITS - length))].fill(entry);
                }
                code += 1;
                index += 1;
            }
            code <<= 1;
        }
        if is_detail {
            table.skips = (0..1 << SKIP_BITS).map(|bits| table.skip(bits)).collect();
        }
        Some(table)
    }

    /// Length and symbol of the code at the start of `bits`, which has 16.
    #[inline(always)]
    fn find(&self, bits: u32) -> Option<(u32, u8)> {
        let entry = self.codes[(bits >> (16 - CODE_BITS)) as usize & ((1 << CODE_BITS) - 1)];
        if entry != 0 {
            return Some((u32::from(entry >> 8), entry as u8));
        }
        self.find_long(bits)
    }

    #[cold]
    fn find_long(&self, bits: u32) -> Option<(u32, u8)> {
        (CODE_BITS + 1..=16).find_map(|length| {
            let code = (bits >> (16 - length)) as i32;
            if code > self.largest[length as usize] {
                return None;
            }
            let index = usize::try_from(code + self.offset[length as usize]).ok()?;
            Some((length, *self.symbols.get(index)?))
        })
    }

    fn skip(&self, bits: u32) -> Skip {
        let (mut used, mut coefficients) = (0, 0);
        while used < SKIP_BITS {
            let rest = bits << (16 - SKIP_BITS + used) & 0xffff;
            let Some((length, symbol)) = self.find(rest) else {
                break;
            };
            let (run, size) = (u32::from(symbol >> 4), u32::from(symbol & 15));
            let next = used + length + size;
            if next > SKIP_BITS {
                break;
            }
            if size == 0 && run != 15 {
                return Skip::new(next, coefficients, true);
            }
            if coefficients + run + 1 > 64 {
                break;
            }
            used = next;
            coefficients += run + 1;
        }
        Skip::new(used, coefficients, false)
    }
}

impl Frame {
    fn read(body: &[u8], size: Size, side: usize, progressive: bool) -> Option<Self> {
        let [8, h1, h0, w1, w0, count, parts @ ..] = body else {
            return None;
        };
        let (width, height) = (
            usize::from(u16::from_be_bytes([*w1, *w0])),
            usize::from(u16::from_be_bytes([*h1, *h0])),
        );
        let same = Size::new(width as u32, height as u32) == size && !size.is_empty();
        let parts = parts.as_chunks::<3>().0;
        if !same || parts.len() != usize::from(*count) || !matches!(count, 1 | 3) {
            return None;
        }
        let sampling = |byte: u8| [usize::from(byte >> 4), usize::from(byte & 15)];
        let mut most = [1; 2];
        for [_, factors, _] in parts {
            for (most, factor) in most.iter_mut().zip(sampling(*factors)) {
                if !matches!(factor, 1 | 2 | 4) {
                    return None;
                }
                *most = factor.max(*most);
            }
        }
        let [across, down] = most;
        let groups = [width.div_ceil(8 * across), height.div_ceil(8 * down)];
        let mut read = Vec::new();
        for [id, factors, table] in parts {
            let sampling = sampling(*factors);
            let row = groups[0] * sampling[0];
            let blocks = row * (groups[1] * sampling[1]);
            let (averages, samples) = if progressive {
                (blocks, 0)
            } else {
                (0, blocks * side * side)
            };
            read.push(Part {
                id: *id,
                sampling,
                table: usize::from(*table).min(4),
                size: [
                    (width * sampling[0]).div_ceil(across),
                    (height * sampling[1]).div_ceil(down),
                ],
                across: row,
                samples: crate::linear::zeroed(samples).ok()?,
                averages: crate::linear::zeroed(averages).ok()?,
                steps: [0; LOW],
                known: None,
            });
        }
        let is_known = |part: &Part| part.table < 4;
        // The light has all pixels in every file that this decoder takes.
        (read.iter().all(is_known) && read[0].sampling == most).then_some(Self {
            parts: read,
            most,
            groups,
            progressive,
        })
    }
}

struct Scan {
    parts: Vec<ScanPart>,
    /// The first coefficient, 0 for the average.
    first: u8,
    /// Whether an earlier scan had higher bits.
    refines: bool,
    /// The lowest bit that the scan has.
    bit: u32,
}

#[derive(Clone, Copy)]
struct ScanPart {
    index: usize,
    average: usize,
    detail: usize,
    last: i32,
}

impl Scan {
    fn read(body: &[u8], frame: &Frame) -> Option<Self> {
        let (count, rest) = body.split_first()?;
        let (parts, rest) = rest.split_at_checked(usize::from(*count) * 2)?;
        let &[first, last, bits, ..] = rest else {
            return None;
        };
        let parts = { parts.as_chunks::<2>().0.iter() }.map(|[id, tables]| {
            Some(ScanPart {
                index: frame.parts.iter().position(|part| part.id == *id)?,
                average: usize::from(tables >> 4).min(3),
                detail: usize::from(tables & 15).min(3),
                last: 0,
            })
        });
        let parts = parts.collect::<Option<Vec<_>>>()?;
        let is_whole = first == 0 && last == 63 && bits == 0;
        let is_average = first == 0 && last == 0;
        if parts.is_empty() || !(is_whole || frame.progressive && (is_average || first > 0)) {
            return None;
        }
        if frame.progressive && is_whole {
            return None;
        }
        Some(Self {
            parts,
            first,
            refines: bits >> 4 != 0,
            bit: u32::from(bits & 15),
        })
    }
}

/// The bits of a scan, the next one in the highest place.
#[derive(Clone)]
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    bits: u64,
    count: u32,
    /// Zeros at the end that are not in the file.
    made_up: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            at: 0,
            bits: 0,
            count: 0,
            made_up: 0,
        }
    }

    /// At least 32 bits after this.
    #[inline(always)]
    fn fill(&mut self) {
        if self.count >= 32 {
            return;
        }
        if let Some(bytes) = self.data.get(self.at..).and_then(|d| d.first_chunk::<8>()) {
            let word = u64::from_be_bytes(*bytes);
            if !has_marker_byte(word) {
                // The bits below `count` are those of the next bytes, so the next call writes the
                // same ones over them.
                self.bits |= word >> self.count;
                self.at += (63 - self.count as usize) >> 3;
                self.count |= 56;
                return;
            }
        }
        self.fill_slowly();
    }

    #[cold]
    fn fill_slowly(&mut self) {
        while self.count <= 56 {
            let byte = match self.data.get(self.at..) {
                Some([0xff, 0x00, ..]) => {
                    self.at += 2;
                    0xff
                }
                // A marker ends the data.
                Some([0xff, ..] | []) | None => {
                    self.made_up += 8;
                    0
                }
                Some([byte, ..]) => {
                    self.at += 1;
                    *byte
                }
            };
            self.bits |= u64::from(byte) << (56 - self.count);
            self.count += 8;
        }
    }

    #[inline(always)]
    fn drop(&mut self, count: u32) {
        self.bits <<= count;
        self.count -= count;
    }

    /// Whether every bit so far was in the file.
    #[inline(always)]
    fn is_real(&self) -> bool {
        self.count >= self.made_up
    }

    #[inline(always)]
    fn symbol(&mut self, table: &Table) -> Option<u8> {
        let (length, symbol) = table.find((self.bits >> 48) as u32)?;
        self.drop(length);
        Some(symbol)
    }

    /// A number of `size` bits, up to 15, whose highest bit is the sign.
    #[inline(always)]
    fn number(&mut self, size: u32) -> i32 {
        if size == 0 {
            return 0;
        }
        let raw = (self.bits >> (64 - size)) as i32;
        self.drop(size);
        if raw < 1 << (size - 1) {
            raw - (1 << size) + 1
        } else {
            raw
        }
    }

    #[inline(always)]
    fn difference(&mut self, table: &Table) -> Option<i32> {
        self.fill();
        let size = u32::from(self.symbol(table)?);
        (size < 16).then(|| self.number(size))
    }

    /// Reads the rest of a block from coefficient `at` on and keeps nothing.
    #[inline(always)]
    fn skip(&mut self, table: &Table, mut at: u32) -> Option<()> {
        let skips: &[Skip; 1 << SKIP_BITS] = table.skips.as_slice().try_into().ok()?;
        while at < 64 {
            self.fill();
            let skip = skips[(self.bits >> (64 - SKIP_BITS)) as usize];
            let next = at + skip.coefficients();
            // Beyond the last coefficient the bits belong to the next block.
            if skip.length() != 0 && next + u32::from(skip.is_end()) <= 64 {
                self.drop(skip.length());
                if skip.is_end() {
                    return Some(());
                }
                at = next;
                continue;
            }
            let symbol = self.symbol(table)?;
            let (run, size) = (u32::from(symbol >> 4), u32::from(symbol & 15));
            if size == 0 && run != 15 {
                return Some(());
            }
            self.drop(size);
            at += run + 1;
        }
        (at == 64).then_some(())
    }

    /// Goes to the start of the next interval.
    #[inline(always)]
    fn restart(&mut self) -> Option<()> {
        if !self.is_real() || self.count - self.made_up >= 8 {
            return None;
        }
        while let Some([0xff, 0xff, ..]) = self.data.get(self.at..) {
            self.at += 1;
        }
        let Some([0xff, 0xd0..=0xd7, ..]) = self.data.get(self.at..) else {
            return None;
        };
        *self = Self {
            at: self.at + 2,
            ..Self::new(self.data)
        };
        Some(())
    }
}

type Tables<'a> = [&'a [Option<Table>; 4]; 2];

/// Calls `block` with the component and the number of every block of a scan, in the order of the
/// file.
#[inline(always)]
fn each_block(
    frame: &mut Frame,
    scan: &mut [ScanPart],
    bits: &mut Bits,
    interval: usize,
    stop: &dyn Fn() -> bool,
    mut block: impl FnMut(&mut Part, &mut ScanPart, usize, &mut Bits) -> Option<()>,
) -> Result<(), Miss> {
    let is_single = scan.len() == 1;
    // A scan of one component has no blocks beyond the edge.
    let [across, down] = match scan {
        [single] => frame.parts[single.index].size.map(|size| size.div_ceil(8)),
        _ => frame.groups,
    };
    let mut until_restart = interval;
    for y in 0..down {
        if stop() {
            return Err(Miss::Stopped);
        }
        for x in 0..across {
            if interval > 0 {
                if until_restart == 0 {
                    bits.restart().ok_or(Miss::Unknown)?;
                    scan.iter_mut().for_each(|part| part.last = 0);
                    until_restart = interval;
                }
                until_restart -= 1;
            }
            for scanned in &mut *scan {
                let part = &mut frame.parts[scanned.index];
                let [wide, high] = if is_single { [1; 2] } else { part.sampling };
                for row in 0..high {
                    let first = (y * high + row) * part.across + x * wide;
                    for index in first..first + wide {
                        block(part, scanned, index, bits).ok_or(Miss::Unknown)?;
                    }
                }
            }
        }
        if !bits.is_real() {
            return Err(Miss::Unknown);
        }
    }
    Ok(())
}

/// A scan of a progressive file with the averages of the blocks.
#[inline(always)]
fn averages(
    frame: &mut Frame,
    scan: &Scan,
    [tables, _]: Tables,
    mut bits: Bits,
    interval: usize,
    stop: &dyn Fn() -> bool,
) -> Result<(), Miss> {
    let mut parts = Vec::new();
    for scanned in &scan.parts {
        let part = &mut frame.parts[scanned.index];
        if scan.refines != part.known.is_some()
            || !scan.refines && tables[scanned.average].is_none()
        {
            return Err(Miss::Unknown);
        }
        part.known = Some(scan.bit);
        parts.push(*scanned);
    }
    let bit = scan.bit;
    let bits = &mut bits;
    if scan.refines {
        return each_block(
            frame,
            &mut parts,
            bits,
            interval,
            stop,
            |part, _, at, bits| {
                bits.fill();
                part.averages[at] |= ((bits.bits >> 63) as i16) << bit;
                bits.drop(1);
                Some(())
            },
        );
    }
    each_block(
        frame,
        &mut parts,
        bits,
        interval,
        stop,
        |part, scanned, at, bits| {
            let table = tables[scanned.average].as_ref()?;
            scanned.last = scanned.last.wrapping_add(bits.difference(table)?);
            part.averages[at] = (scanned.last << bit) as i16;
            Some(())
        },
    )
}

/// A scan with whole blocks.
#[inline(always)]
fn blocks<const SIDE: usize>(
    frame: &mut Frame,
    scan: &Scan,
    [averages, details]: Tables,
    mut bits: Bits,
    interval: usize,
    stop: &dyn Fn() -> bool,
) -> Result<(), Miss> {
    let mut parts = Vec::new();
    for scanned in &scan.parts {
        frame.parts[scanned.index].known = Some(0);
        parts.push(*scanned);
    }
    let bits = &mut bits;
    each_block(
        frame,
        &mut parts,
        bits,
        interval,
        stop,
        |part, scanned, at, bits| {
            let average = averages[scanned.average].as_ref()?;
            let detail = details[scanned.detail].as_ref()?;
            scanned.last = scanned.last.wrapping_add(bits.difference(average)?);
            let average = scanned.last.wrapping_mul(part.steps[0]);
            if SIDE == 1 {
                bits.skip(detail, 1)?;
                part.samples[at] = sample(average);
                return Some(());
            }
            let mut low = [[0_i32; 4]; 4];
            low[0][0] = average.clamp(-1 << 20, 1 << 20);
            bits.low::<SIDE>(detail, &part.steps, &mut low)?;
            let stride = part.across * SIDE;
            let first = at / part.across * SIDE * stride + at % part.across * SIDE;
            let rows = part.samples[first..].chunks_mut(stride);
            if SIDE == 2 {
                let [[a, b, ..], [c, d, ..], ..] = low;
                let values = [
                    [a + b + c + d, a - b + c - d],
                    [a + b - c - d, a - b - c + d],
                ];
                for (row, values) in rows.zip(values) {
                    row[..2].copy_from_slice(&values.map(sample));
                }
            } else {
                for (row, values) in rows.zip(waves(&low)) {
                    row[..4].copy_from_slice(&values.map(|value| sample(value as i32)));
                }
            }
            Some(())
        },
    )
}

impl Bits<'_> {
    /// Reads a block behind its average. `to` gets the lowest frequencies, row by row.
    #[inline(always)]
    fn low<const SIDE: usize>(
        &mut self,
        table: &Table,
        steps: &[i32; LOW],
        to: &mut [[i32; 4]; 4],
    ) -> Option<()> {
        let last = if SIDE == 2 { 4 } else { LOW - 1 };
        let mut at = 1;
        while at <= last {
            self.fill();
            let symbol = self.symbol(table)?;
            let (run, size) = (usize::from(symbol >> 4), u32::from(symbol & 15));
            if size == 0 {
                if run != 15 {
                    return Some(());
                }
                at += 16;
                continue;
            }
            at += run;
            let value = self.number(size);
            if let (Some((x, y)), Some(step)) = (PLACES.get(at), steps.get(at)) {
                let (x, y) = (usize::from(*x), usize::from(*y));
                if x < SIDE && y < SIDE {
                    to[y][x] = value.wrapping_mul(*step).clamp(-1 << 20, 1 << 20);
                }
            }
            at += 1;
        }
        self.skip(table, at as u32)
    }
}

/// The inverse transform of the 4 x 4 lowest frequencies.
#[inline(always)]
fn waves(low: &[[i32; 4]; 4]) -> [[f32; 4]; 4] {
    const LONG: f32 = 1.306_563;
    const SHORT: f32 = 0.541_196_1;
    let line = |[a, b, c, d]: [f32; 4]| {
        let (sum, difference) = (a + c, a - c);
        let (outer, inner) = (b * LONG + d * SHORT, b * SHORT - d * LONG);
        [
            sum + outer,
            difference + inner,
            difference - inner,
            sum - outer,
        ]
    };
    let rows = low.map(|row| line(row.map(|value| value as f32)));
    let columns: [[f32; 4]; 4] = std::array::from_fn(|x| line(std::array::from_fn(|y| rows[y][x])));
    std::array::from_fn(|y| std::array::from_fn(|x| columns[x][y]))
}

/// The byte of a value that is eight times too large and has 0 in the middle.
#[inline(always)]
fn sample(value: i32) -> u8 {
    ((value.saturating_add(4) >> 3).saturating_add(128)).clamp(0, 255) as u8
}
