//! Turns the picture in a JPEG file by moving its coefficients, so no pixel is computed again.
//!
//! The entropy coded data is read into the coefficients of all blocks and written again as a
//! baseline file with Huffman tables made for it. Whatever looks wrong is an error, since the
//! caller has a way that leaves the data alone.

use std::io::{Error, ErrorKind, Result};

use fm_core::Orientation;

/// Where the coefficients lie in a block of 8 x 8, in the order of the file.
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
/// Of coefficients, 2 bytes each: about 180 megapixels without less colour detail.
const MOST_BLOCKS: usize = 9 << 20;

type Block = [i16; 64];

fn wrong(what: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, what)
}

fn other(what: &'static str) -> Error {
    Error::new(ErrorKind::Unsupported, what)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Component {
    id: u8,
    /// Blocks in one unit of the file, across and down.
    h: usize,
    v: usize,
    table: u8,
    /// Row by row, not in the order of the file.
    quant: Option<[u16; 64]>,
    /// Blocks in a row, with those that fill up the last unit.
    across: usize,
    down: usize,
    blocks: Vec<Block>,
}

/// The coefficients of a file, and its segments with data of other programs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Coefficients {
    pub width: usize,
    pub height: usize,
    components: Vec<Component>,
    /// Marker and contents.
    pub segments: Vec<(u8, Vec<u8>)>,
    /// Something follows the end of the picture, such as a second one.
    pub has_more: bool,
}

/// All codes of a table by their first 16 bits: the length above, the symbol below.
type Lookup = Vec<u16>;

fn lookup(counts: &[u8], symbols: &[u8]) -> Result<Lookup> {
    let mut table = vec![0; 1 << 16];
    let (mut code, mut next) = (0_usize, 0);
    for (length, count) in (1_u16..).zip(counts) {
        for _ in 0..*count {
            let span = 1 << (16 - length);
            let symbol = *symbols.get(next).ok_or_else(|| wrong("Huffman table"))?;
            let places = table.get_mut(code..code + span);
            let places = places.ok_or_else(|| wrong("Huffman table"))?;
            places.fill(length << 8 | u16::from(symbol));
            code += span;
            next += 1;
        }
    }
    Ok(table)
}

/// Bits of one part between two markers.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
    /// Zeros that stand in for data behind the end.
    made_up: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self {
            data,
            at,
            held: 0,
            count: 0,
            made_up: 0,
        }
    }

    fn fill(&mut self) {
        while self.count <= 48 {
            let byte = match (self.data.get(self.at), self.data.get(self.at + 1)) {
                (Some(0xFF), Some(0)) => {
                    self.at += 2;
                    0xFF
                }
                (None, _) | (Some(0xFF), _) => {
                    self.made_up += 8;
                    0
                }
                (Some(byte), _) => {
                    self.at += 1;
                    *byte
                }
            };
            self.held = self.held << 8 | u64::from(byte);
            self.count += 8;
        }
    }

    fn take(&mut self, count: u32) -> Result<i32> {
        if count == 0 {
            return Ok(0);
        }
        if self.count < count {
            self.fill();
        }
        self.count -= count;
        if self.count < self.made_up {
            return Err(wrong("the data ends too early"));
        }
        Ok((self.held >> self.count) as i32 & ((1 << count) - 1))
    }

    fn symbol(&mut self, table: &Lookup) -> Result<u8> {
        if self.count < 16 {
            self.fill();
        }
        let entry = table[(self.held >> (self.count - 16)) as usize & 0xFFFF];
        let length = u32::from(entry >> 8);
        if length == 0 {
            return Err(wrong("unknown code"));
        }
        self.take(length)?;
        Ok(entry as u8)
    }

    /// A number whose size is known.
    fn number(&mut self, size: u8) -> Result<i32> {
        if size > 15 {
            return Err(wrong("number too large"));
        }
        let size = u32::from(size);
        let value = self.take(size)?;
        let is_negative = size > 0 && value < 1 << (size - 1);
        Ok(if is_negative {
            value - (1 << size) + 1
        } else {
            value
        })
    }
}

/// What a scan says about itself.
struct Scan {
    /// Index of the component with its tables for DC and AC.
    parts: Vec<(usize, usize, usize)>,
    first: usize,
    last: usize,
    high: u8,
    low: u8,
}

#[derive(Default)]
struct Reader {
    width: usize,
    height: usize,
    is_progressive: bool,
    components: Vec<Component>,
    quant: [Option<[u16; 64]>; 4],
    dc: [Option<Lookup>; 4],
    ac: [Option<Lookup>; 4],
    restart: usize,
    segments: Vec<(u8, Vec<u8>)>,
}

fn small(value: i32) -> Result<i16> {
    i16::try_from(value).map_err(|_| wrong("coefficient too large"))
}

fn two(data: &[u8], at: usize) -> Result<usize> {
    match data.get(at..at + 2) {
        Some(&[high, low]) => Ok(usize::from(high) << 8 | usize::from(low)),
        _ => Err(wrong("the file ends too early")),
    }
}

/// The next marker from `at` on, and where its contents begin.
pub(super) fn marker(data: &[u8], mut at: usize) -> Result<(u8, usize)> {
    loop {
        match data.get(at..at + 2) {
            Some(&[0xFF, code]) if code != 0 && code != 0xFF => return Ok((code, at + 2)),
            Some(_) => at += 1,
            None => return Err(wrong("the file ends too early")),
        }
    }
}

/// Contents of a segment that begins with its length, and where the next one begins.
pub(super) fn segment(data: &[u8], at: usize) -> Result<(&[u8], usize)> {
    let end = at + two(data, at)?;
    let contents = data.get(at + 2..end);
    let contents = contents.ok_or_else(|| wrong("the file ends too early"))?;
    Ok((contents, end))
}

impl Reader {
    fn quant_tables(&mut self, mut data: &[u8]) -> Result<()> {
        while let [head, rest @ ..] = data {
            let is_wide = head >> 4 != 0;
            let length = if is_wide { 128 } else { 64 };
            let values = rest.get(..length).ok_or_else(|| wrong("quantisation"))?;
            let mut table = [0; 64];
            for (index, place) in ZIGZAG.into_iter().enumerate() {
                table[usize::from(place)] = if is_wide {
                    two(values, 2 * index)? as u16
                } else {
                    values[index].into()
                };
            }
            let id = usize::from(head & 15);
            *self
                .quant
                .get_mut(id)
                .ok_or_else(|| wrong("quantisation"))? = Some(table);
            data = &rest[length..];
        }
        Ok(())
    }

    fn huffman_tables(&mut self, mut data: &[u8]) -> Result<()> {
        while let [head, rest @ ..] = data {
            let bad = || wrong("Huffman table");
            let counts = rest.get(..16).ok_or_else(bad)?;
            let count: usize = counts.iter().copied().map(usize::from).sum();
            let symbols = rest.get(16..16 + count).ok_or_else(bad)?;
            let all = if head >> 4 == 0 {
                &mut self.dc
            } else {
                &mut self.ac
            };
            let table = all.get_mut(usize::from(head & 15)).ok_or_else(bad)?;
            *table = Some(lookup(counts, symbols)?);
            data = &rest[16 + count..];
        }
        Ok(())
    }

    fn frame(&mut self, data: &[u8]) -> Result<()> {
        let bad = || wrong("frame");
        if !self.components.is_empty() {
            return Err(other("several frames"));
        }
        let [bits, _, _, _, _, count, parts @ ..] = data else {
            return Err(bad());
        };
        if *bits != 8 {
            return Err(other("not 8 bits"));
        }
        (self.height, self.width) = (two(data, 1)?, two(data, 3)?);
        let (parts, _) = parts.as_chunks::<3>();
        if self.height == 0 || self.width == 0 || *count == 0 || parts.len() != usize::from(*count)
        {
            return Err(bad());
        }
        let is_alone = parts.len() == 1;
        for [id, sampling, table] in parts {
            // The sampling of a single component means nothing.
            let (h, v) = if is_alone {
                (1, 1)
            } else {
                (usize::from(sampling >> 4), usize::from(sampling & 15))
            };
            if !(1..=4).contains(&h) || !(1..=4).contains(&v) {
                return Err(bad());
            }
            self.components.push(Component {
                id: *id,
                h,
                v,
                table: *table,
                quant: None,
                across: 0,
                down: 0,
                blocks: Vec::new(),
            });
        }
        let units = self.units();
        let mut all = 0;
        for part in &mut self.components {
            (part.across, part.down) = (units.0 * part.h, units.1 * part.v);
            all += part.across * part.down;
            if all > MOST_BLOCKS {
                return Err(other("too large"));
            }
            part.blocks = vec![[0; 64]; part.across * part.down];
        }
        Ok(())
    }

    /// The most blocks of one component in a unit.
    fn most(&self) -> (usize, usize) {
        most(&self.components)
    }

    fn units(&self) -> (usize, usize) {
        let (h, v) = self.most();
        (self.width.div_ceil(8 * h), self.height.div_ceil(8 * v))
    }

    fn scan(&mut self, data: &[u8], at: usize) -> Result<usize> {
        let bad = || wrong("scan");
        let (head, start) = segment(data, at)?;
        let [count, rest @ ..] = head else {
            return Err(bad());
        };
        let count = usize::from(*count);
        let (parts, rest) = rest.split_at_checked(2 * count).ok_or_else(bad)?;
        let &[first, last, both] = rest else {
            return Err(bad());
        };
        let mut scan = Scan {
            parts: Vec::new(),
            first: first.into(),
            last: last.into(),
            high: both >> 4,
            low: both & 15,
        };
        if !self.is_progressive {
            (scan.first, scan.last, scan.high, scan.low) = (0, 63, 0, 0);
        }
        let is_dc = scan.first == 0;
        let fits = scan.last < 64
            && scan.first <= scan.last
            && scan.low < 14
            && (!self.is_progressive || is_dc == (scan.last == 0))
            && (is_dc || count == 1);
        if !fits {
            return Err(bad());
        }
        for [id, tables] in parts.as_chunks::<2>().0 {
            let part = self.components.iter().position(|part| part.id == *id);
            let part = part.ok_or_else(bad)?;
            let (dc, ac) = (usize::from(tables >> 4), usize::from(tables & 15));
            if dc > 3 || ac > 3 {
                return Err(bad());
            }
            scan.parts.push((part, dc, ac));
            let component = &mut self.components[part];
            if component.quant.is_none() {
                let table = self.quant.get(usize::from(component.table));
                component.quant = *table.ok_or_else(bad)?;
            }
        }
        if scan.parts.is_empty() {
            return Err(bad());
        }
        self.blocks(&scan, data, start)
    }

    /// Reads the data of a scan. Returns where it ends.
    fn blocks(&mut self, scan: &Scan, data: &[u8], start: usize) -> Result<usize> {
        let (most_h, most_v) = self.most();
        // Which blocks of a component follow each other: all of a unit, or one after the other.
        let (across, down, together) = if let [(part, ..)] = scan.parts[..] {
            let part = &self.components[part];
            let across = (self.width * part.h).div_ceil(most_h).div_ceil(8);
            let down = (self.height * part.v).div_ceil(most_v).div_ceil(8);
            (across, down, false)
        } else {
            let units = self.units();
            (units.0, units.1, true)
        };
        let mut bits = Bits::new(data, start);
        let mut before = [0_i32; 4];
        let mut run = 0_u32;
        let mut number = 0_u8;
        for unit in 0..across * down {
            if self.restart > 0 && unit > 0 && unit % self.restart == 0 {
                let (code, next) = marker(data, bits.at)?;
                if code != 0xD0 + number {
                    return Err(wrong("restart"));
                }
                number = (number + 1) % 8;
                bits = Bits::new(data, next);
                before = [0; 4];
                run = 0;
            }
            let (x, y) = (unit % across, unit / across);
            for (order, &(part, dc, ac)) in scan.parts.iter().enumerate() {
                let component = &mut self.components[part];
                let (h, v) = if together {
                    (component.h, component.v)
                } else {
                    (1, 1)
                };
                for inside in 0..h * v {
                    let at = (y * v + inside / h) * component.across + x * h + inside % h;
                    let block = &mut component.blocks[at];
                    let last = before.get_mut(order).ok_or_else(|| wrong("scan"))?;
                    if scan.first == 0 {
                        if scan.high == 0 {
                            let table = self.dc[dc].as_ref().ok_or_else(|| wrong("no table"))?;
                            let size = bits.symbol(table)?;
                            *last += bits.number(size)?;
                            block[0] = small(*last)?
                                .checked_mul(1 << scan.low)
                                .ok_or_else(|| wrong("coefficient too large"))?;
                        } else {
                            block[0] |= (bits.take(1)? as i16) << scan.low;
                        }
                    }
                    if scan.last > 0 {
                        let table = self.ac[ac].as_ref().ok_or_else(|| wrong("no table"))?;
                        if scan.high == 0 {
                            read_ac(block, &mut bits, table, scan, &mut run)?;
                        } else {
                            refine_ac(block, &mut bits, table, scan, &mut run)?;
                        }
                    }
                }
            }
        }
        Ok(bits.at)
    }
}

/// `run` counts the blocks that have nothing more in this scan.
fn read_ac(
    block: &mut Block,
    bits: &mut Bits<'_>,
    table: &Lookup,
    scan: &Scan,
    run: &mut u32,
) -> Result<()> {
    if *run > 0 {
        *run -= 1;
        return Ok(());
    }
    let mut at = scan.first.max(1);
    while at <= scan.last {
        let symbol = bits.symbol(table)?;
        let (zeros, size) = (symbol >> 4, symbol & 15);
        if size == 0 {
            if zeros < 15 {
                *run = (1 << zeros) - 1 + bits.take(zeros.into())? as u32;
                return Ok(());
            }
            at += 16;
            continue;
        }
        at += usize::from(zeros);
        let place = ZIGZAG.get(at).ok_or_else(|| wrong("too many numbers"))?;
        block[usize::from(*place)] = small(bits.number(size)? << scan.low)?;
        at += 1;
    }
    Ok(())
}

/// One more bit for the coefficients of a progressive file.
fn refine_ac(
    block: &mut Block,
    bits: &mut Bits<'_>,
    table: &Lookup,
    scan: &Scan,
    run: &mut u32,
) -> Result<()> {
    let bit = 1_i16 << scan.low;
    let refine = |value: &mut i16, bits: &mut Bits<'_>| -> Result<()> {
        if bits.take(1)? == 1 && *value & bit == 0 {
            *value += if *value < 0 { -bit } else { bit };
        }
        Ok(())
    };
    let mut at = scan.first;
    if *run == 0 {
        while at <= scan.last {
            let symbol = bits.symbol(table)?;
            let (mut zeros, size) = (symbol >> 4, symbol & 15);
            let mut new = 0;
            match size {
                0 if zeros < 15 => {
                    *run = (1 << zeros) + bits.take(zeros.into())? as u32;
                    break;
                }
                0 => {}
                1 => new = if bits.take(1)? == 1 { bit } else { -bit },
                _ => return Err(wrong("number too large")),
            }
            while at <= scan.last {
                let value = &mut block[usize::from(ZIGZAG[at])];
                at += 1;
                if *value != 0 {
                    refine(value, bits)?;
                } else if zeros == 0 {
                    *value = new;
                    break;
                } else {
                    zeros -= 1;
                }
            }
        }
    }
    if *run > 0 {
        *run -= 1;
        for place in &ZIGZAG[at..scan.last + 1] {
            let value = &mut block[usize::from(*place)];
            if *value != 0 {
                refine(value, bits)?;
            }
        }
    }
    Ok(())
}

fn most(components: &[Component]) -> (usize, usize) {
    let h = components.iter().map(|part| part.h).max();
    let v = components.iter().map(|part| part.v).max();
    (h.unwrap_or(1), v.unwrap_or(1))
}

impl Coefficients {
    /// The error is `Unsupported` for files that are fine, but of another kind.
    pub fn read(data: &[u8]) -> Result<Self> {
        if !data.starts_with(b"\xFF\xD8") {
            return Err(other("not a JPEG file"));
        }
        let mut reader = Reader::default();
        let mut at = 2;
        loop {
            let (code, start) = marker(data, at)?;
            match code {
                0xD9 => {
                    at = start;
                    break;
                }
                // A restart that no scan has asked for, and codes without contents.
                0x01 | 0xD0..=0xD8 => return Err(wrong("marker")),
                0xDA => {
                    at = reader.scan(data, start)?;
                    continue;
                }
                _ => {}
            }
            let (contents, end) = segment(data, start)?;
            at = end;
            match code {
                0xC0..=0xC2 => {
                    reader.is_progressive = code == 0xC2;
                    reader.frame(contents)?;
                }
                0xC4 => reader.huffman_tables(contents)?,
                0xDB => reader.quant_tables(contents)?,
                0xDD => reader.restart = two(contents, 0)?,
                0xE0..=0xEF | 0xFE => reader.segments.push((code, contents.to_owned())),
                _ => return Err(other("another kind of compression")),
            }
        }
        let is_complete = reader.components.iter().all(|part| part.quant.is_some());
        if reader.components.is_empty() || !is_complete {
            return Err(wrong("no picture"));
        }
        // They get tables of their own when they are written.
        for (id, part) in (0..).zip(&mut reader.components) {
            part.table = id;
        }
        Ok(Self {
            width: reader.width,
            height: reader.height,
            components: reader.components,
            segments: reader.segments,
            has_more: data[at..].iter().any(|byte| *byte != 0),
        })
    }

    /// Makes the picture what `orient` shows of it. `false` when the last row or column of blocks
    /// is not full and would have to come first. Then nothing is different.
    pub fn turn(&mut self, orient: Orientation) -> bool {
        use Orientation::{
            FlipH, FlipV, Normal, Rotate90, Rotate180, Rotate270, Transpose, Transverse,
        };
        // Whether columns and rows of the stored picture run the other way.
        let (back_x, back_y) = match orient {
            Normal | Transpose => (false, false),
            FlipH | Rotate270 => (true, false),
            FlipV | Rotate90 => (false, true),
            Rotate180 | Transverse => (true, true),
        };
        let (h, v) = most(&self.components);
        if back_x && !self.width.is_multiple_of(8 * h)
            || back_y && !self.height.is_multiple_of(8 * v)
        {
            return false;
        }
        let swaps = orient.swaps_axes();
        // For each place in a new block the old one, and whether its sign changes.
        let places: [(usize, bool); 64] = std::array::from_fn(|new| {
            let (x, y) = if swaps {
                (new / 8, new % 8)
            } else {
                (new % 8, new / 8)
            };
            let changes = (back_x && x % 2 == 1) != (back_y && y % 2 == 1);
            (y * 8 + x, changes)
        });
        for part in &mut self.components {
            let (old_across, old_down) = (part.across, part.down);
            if swaps {
                (part.across, part.down) = (old_down, old_across);
                (part.h, part.v) = (part.v, part.h);
                if let Some(old) = part.quant {
                    part.quant = Some(places.map(|(place, _)| old[place]));
                }
            }
            let old = std::mem::take(&mut part.blocks);
            part.blocks = Vec::with_capacity(old.len());
            for row in 0..part.down {
                for column in 0..part.across {
                    let (x, y) = if swaps { (row, column) } else { (column, row) };
                    let x = if back_x { old_across - 1 - x } else { x };
                    let y = if back_y { old_down - 1 - y } else { y };
                    let block = &old[y * old_across + x];
                    let turned = places.map(|(place, changes)| {
                        let value = block[place];
                        if changes { value.wrapping_neg() } else { value }
                    });
                    part.blocks.push(turned);
                }
            }
        }
        if swaps {
            (self.width, self.height) = (self.height, self.width);
        }
        true
    }

    /// A complete file.
    pub fn write(&self) -> Result<Vec<u8>> {
        let parts = &self.components;
        let units: usize = parts.iter().map(|part| part.h * part.v).sum();
        if parts.len() > 4 || units > 10 {
            return Err(other("too many blocks in a unit"));
        }
        let mut out = b"\xFF\xD8".to_vec();
        for (code, contents) in &self.segments {
            put_segment(&mut out, *code, contents)?;
        }
        let mut is_wide = false;
        for (id, part) in (0_u8..).zip(parts) {
            let table = part.quant.as_ref().ok_or_else(|| wrong("quantisation"))?;
            let wide = table.iter().any(|value| *value > 255);
            is_wide |= wide;
            let mut contents = vec![u8::from(wide) << 4 | id];
            for place in ZIGZAG {
                let [high, low] = table[usize::from(place)].to_be_bytes();
                contents.extend(wide.then_some(high));
                contents.push(low);
            }
            put_segment(&mut out, 0xDB, &contents)?;
        }
        let side = |side: usize| (side as u16).to_be_bytes();
        let mut frame = vec![8];
        frame.extend(side(self.height));
        frame.extend(side(self.width));
        frame.push(parts.len() as u8);
        let mut scan = vec![parts.len() as u8];
        for (id, part) in (0_u8..).zip(parts) {
            frame.extend([part.id, (part.h << 4 | part.v) as u8, id]);
            let table = id.min(1);
            scan.extend([part.id, table << 4 | table]);
        }
        scan.extend([0, 63, 0]);
        put_segment(&mut out, if is_wide { 0xC1 } else { 0xC0 }, &frame)?;

        let mut counts = [[[0_u32; 257]; 2]; 2];
        self.symbols(|table, kind, symbol, _, _| counts[table][kind][usize::from(symbol)] += 1)?;
        let mut codes = [[[(0_u16, 0_u8); 256]; 2]; 2];
        for table in 0..parts.len().min(2) {
            for kind in 0..2 {
                let (lengths, symbols) = best_codes(&mut counts[table][kind]);
                let mut contents = vec![(kind << 4 | table) as u8];
                contents.extend(lengths);
                contents.extend(&symbols);
                put_segment(&mut out, 0xC4, &contents)?;
                let mut code = 0_u16;
                let mut symbols = symbols.into_iter();
                for (length, count) in (1_u8..).zip(lengths) {
                    for symbol in symbols.by_ref().take(count.into()) {
                        codes[table][kind][usize::from(symbol)] = (code, length);
                        code += 1;
                    }
                    code <<= 1;
                }
            }
        }
        put_segment(&mut out, 0xDA, &scan)?;
        let (mut held, mut count) = (0_u64, 0_u32);
        self.symbols(|table, kind, symbol, value, size| {
            let (code, length) = codes[table][kind][usize::from(symbol)];
            held = held << length | u64::from(code);
            held = held << size | u64::from(value);
            count += u32::from(length) + u32::from(size);
            while count >= 8 {
                count -= 8;
                let byte = (held >> count) as u8;
                out.push(byte);
                if byte == 0xFF {
                    out.push(0);
                }
            }
        })?;
        if count > 0 {
            let byte = (held << (8 - count)) as u8 | (0xFF >> count);
            out.push(byte);
            if byte == 0xFF {
                out.push(0);
            }
        }
        out.extend(b"\xFF\xD9");
        Ok(out)
    }

    /// Goes through the data of the only scan: the table, 0 for DC or 1 for AC, the symbol, and
    /// the bits after it with their count.
    fn symbols(&self, mut put: impl FnMut(usize, usize, u8, u16, u8)) -> Result<()> {
        let (h, v) = most(&self.components);
        let across = self.width.div_ceil(8 * h);
        let down = self.height.div_ceil(8 * v);
        let mut before = [0_i32; 4];
        for unit in 0..across * down {
            let (x, y) = (unit % across, unit / across);
            for (index, part) in self.components.iter().enumerate() {
                let table = index.min(1);
                for inside in 0..part.h * part.v {
                    let row = y * part.v + inside / part.h;
                    let block = &part.blocks[row * part.across + x * part.h + inside % part.h];
                    let dc = i32::from(block[0]);
                    let (size, bits) = split(dc - before[index], 11)?;
                    before[index] = dc;
                    put(table, 0, size, bits, size);
                    let mut zeros = 0_u8;
                    for place in &ZIGZAG[1..] {
                        let value = block[usize::from(*place)];
                        if value == 0 {
                            zeros += 1;
                            continue;
                        }
                        while zeros > 15 {
                            put(table, 1, 0xF0, 0, 0);
                            zeros -= 16;
                        }
                        let (size, bits) = split(value.into(), 10)?;
                        put(table, 1, zeros << 4 | size, bits, size);
                        zeros = 0;
                    }
                    if zeros > 0 {
                        put(table, 1, 0, 0, 0);
                    }
                }
            }
        }
        Ok(())
    }
}

/// How many bits a number needs, and the bits. Baseline files have an upper limit.
fn split(value: i32, most: u8) -> Result<(u8, u16)> {
    let size = (32 - value.unsigned_abs().leading_zeros()) as u8;
    if size > most {
        return Err(other("coefficient too large"));
    }
    let bits = if value < 0 {
        value + (1 << size) - 1
    } else {
        value
    };
    Ok((size, bits as u16))
}

pub(super) fn put_segment(out: &mut Vec<u8>, code: u8, contents: &[u8]) -> Result<()> {
    let length = u16::try_from(contents.len() + 2).map_err(|_| other("segment too long"))?;
    out.extend([0xFF, code]);
    out.extend(length.to_be_bytes());
    out.extend(contents);
    Ok(())
}

/// Codes of at most 16 bits for symbols that come this often: how many there are of each length,
/// and the symbols. From section K.2 of the standard.
fn best_codes(counts: &mut [u32; 257]) -> ([u8; 16], Vec<u8>) {
    let mut lengths = [0_usize; 257];
    let mut next = [None::<usize>; 257];
    // Stands for the code of ones alone, which no symbol may have.
    counts[256] = 1;
    loop {
        let rarest = |not: Option<usize>| {
            let all = (0..257)
                .rev()
                .filter(|at| counts[*at] > 0 && Some(*at) != not);
            all.min_by_key(|at| counts[*at])
        };
        let Some(first) = rarest(None) else { break };
        let Some(second) = rarest(Some(first)) else {
            break;
        };
        counts[first] += counts[second];
        counts[second] = 0;
        let mut at = first;
        loop {
            lengths[at] += 1;
            match next[at] {
                Some(following) => at = following,
                None => break,
            }
        }
        next[at] = Some(second);
        let mut at = Some(second);
        while let Some(here) = at {
            lengths[here] += 1;
            at = next[here];
        }
    }
    // A chain of 257 cannot get longer than that.
    let mut of_length = [0_u32; 258];
    for length in lengths {
        of_length[length] += 1;
    }
    for length in (17..258).rev() {
        while of_length[length] > 0 {
            let mut shorter = length - 2;
            while of_length[shorter] == 0 {
                shorter -= 1;
            }
            of_length[length] -= 2;
            of_length[length - 1] += 1;
            of_length[shorter + 1] += 2;
            of_length[shorter] -= 1;
        }
    }
    if let Some(longest) = (1..=16).rev().find(|length| of_length[*length] > 0) {
        of_length[longest] -= 1;
    }
    let mut symbols: Vec<u8> = (0..=255)
        .filter(|at| lengths[usize::from(*at)] > 0)
        .collect();
    symbols.sort_by_key(|at| lengths[usize::from(*at)]);
    (std::array::from_fn(|at| of_length[at + 1] as u8), symbols)
}

#[cfg(test)]
mod tests {
    use fm_testkit::corpus_bytes;

    use super::*;

    const ALL: [Orientation; 8] = [
        Orientation::Normal,
        Orientation::FlipH,
        Orientation::Rotate180,
        Orientation::FlipV,
        Orientation::Transpose,
        Orientation::Rotate90,
        Orientation::Transverse,
        Orientation::Rotate270,
    ];

    /// `b.jpg` is progressive, and `tile.jpg` has restarts.
    #[test]
    fn four_turns_give_the_same_coefficients() {
        for name in ["a.jpg", "b.jpg", "tile.jpg"] {
            let start = Coefficients::read(&corpus_bytes(name)).unwrap();
            for turn in [Orientation::Rotate90, Orientation::Rotate270] {
                let mut picture = start.clone();
                for _ in 0..4 {
                    assert!(picture.turn(turn), "{name}");
                    let read = Coefficients::read(&picture.write().unwrap()).unwrap();
                    assert!(picture == read, "{name} is another one after writing");
                    picture = read;
                }
                assert!(picture == start, "{name}");
            }
        }
    }

    #[test]
    fn a_turned_file_shows_the_turned_pixels() {
        use fm_core::{Cancel, DecodeCtx, DecodeReq, Limits, MemorySource};
        use std::sync::Arc;

        let pixels = |file: Vec<u8>| {
            let (cancel, limits) = (Cancel::new(), Limits::for_open());
            let ctx = DecodeCtx::new(&cancel, &limits);
            let source: Arc<dyn fm_core::ByteSource> = Arc::new(MemorySource::new(file));
            let mut opened = fm_decode::open(&source, None, &ctx).unwrap();
            let picture = opened.reader.decode(&DecodeReq::FULL, &ctx).unwrap();
            fm_decode::to_srgb(&picture.base, &ctx).unwrap()
        };
        let file = corpus_bytes("a.jpg");
        let start = Coefficients::read(&file).unwrap();
        for orient in ALL {
            let wanted = fm_decode::turned(pixels(file.clone()), orient).unwrap();
            let mut picture = start.clone();
            assert!(picture.turn(orient));
            let seen = pixels(picture.write().unwrap());
            assert_eq!(seen.size(), wanted.size());
            // The transform back rounds in another order. Colour between two samples too.
            let bytes = seen.bytes().iter().zip(wanted.bytes());
            let differs = bytes.map(|(a, b)| u64::from(a.abs_diff(*b)));
            let mean = differs.sum::<u64>() as f64 / seen.bytes().len() as f64;
            assert!(mean < 1.0, "{orient:?}: {mean}");
        }
    }

    #[test]
    fn a_half_block_at_the_edge_cannot_come_first() {
        for name in ["odd.jpg", "gray.jpg", "cmyk.jpg", "rgb.jpg"] {
            let start = Coefficients::read(&corpus_bytes(name)).unwrap();
            let mut picture = start.clone();
            assert!(!picture.turn(Orientation::Rotate90), "{name}");
            assert!(picture == start);
            assert!(picture.turn(Orientation::Transpose), "{name}");
            assert!(picture.turn(Orientation::Transpose), "{name}");
            assert!(picture == start);
        }
    }

    #[test]
    fn cut_files_are_refused() {
        for name in ["a.jpg", "b.jpg", "tile.jpg"] {
            let file = corpus_bytes(name);
            for end in (0..file.len()).step_by(997) {
                assert!(Coefficients::read(&file[..end]).is_err(), "{name} {end}");
            }
        }
    }
}
