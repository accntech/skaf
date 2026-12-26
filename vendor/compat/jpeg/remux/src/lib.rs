//! Bounded, coefficient-preserving remuxing of one baseline JPEG scan.
//!
//! The marker and entropy rules follow T.81 Annexes B, C, F and K.

mod codes;
mod encode;

pub use encode::{ChromaSubsampling, EncodeError, encode_baseline, encode_baseline_low_memory};
mod entropy;

use codes::{Table, optimal};
use entropy::{Cursor, Input, Output};

const DC_TABLES: usize = 4;
const TABLES: usize = 8;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Mode {
    Baseline,
    Extended,
    Bands,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Component {
    pub id: u8,
    pub horizontal: usize,
    pub vertical: usize,
    pub quantization: usize,
}

struct ScanComponent {
    component: usize,
    blocks: usize,
    dc: usize,
    ac: usize,
}

type Tables = [Option<Table>; TABLES];

#[derive(Clone, Copy)]
enum Quantization {
    Narrow([u8; 64]),
    Wide([u16; 64]),
}

pub struct Baseline<'a> {
    pub width: usize,
    pub height: usize,
    pub mcu_columns: usize,
    pub mcu_rows: usize,
    pub restart_interval: usize,
    components: Vec<Component>,
    quantization: [Option<Quantization>; 4],
    scan_order: Vec<ScanComponent>,
    input_codes: Tables,
    mode: Mode,
    source: &'a [u8],
    entropy_start: usize,
    entropy_end: usize,
}

fn be16(bytes: &[u8]) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(
        bytes.get(..2)?.try_into().ok()?,
    )))
}

fn segment(bytes: &[u8], start: usize) -> Option<(u8, usize, &[u8])> {
    let data = bytes.get(start..)?;
    if data.first().copied()? != 255 {
        return None;
    }
    let marker = data.iter().position(|&byte| byte != 255)?;
    let payload = marker + 3;
    let end = (marker + 1).checked_add(be16(data.get(marker + 1..)?)?)?;
    Some((
        data[marker],
        start.checked_add(end)?,
        data.get(payload..end)?,
    ))
}

fn frame(segment: &[u8]) -> Option<(usize, usize, Vec<Component>)> {
    let [8, h_hi, h_lo, w_hi, w_lo, count, entries @ ..] = segment else {
        return None;
    };
    let count = usize::from(*count);
    let width = usize::from(u16::from_be_bytes([*w_hi, *w_lo]));
    let height = usize::from(u16::from_be_bytes([*h_hi, *h_lo]));
    if width == 0 || height == 0 || !(1..=4).contains(&count) || entries.len() != count * 3 {
        return None;
    }
    let mut components: Vec<Component> = Vec::with_capacity(count);
    for &[id, factors, quantization] in entries.as_chunks::<3>().0 {
        let horizontal = usize::from(factors >> 4);
        let vertical = usize::from(factors & 15);
        if !(1..=4).contains(&horizontal)
            || !(1..=4).contains(&vertical)
            || quantization >= 4
            || components.iter().any(|component| component.id == id)
        {
            return None;
        }
        components.push(Component {
            id,
            horizontal,
            vertical,
            quantization: usize::from(quantization),
        });
    }
    Some((width, height, components))
}

fn quantization(
    mut segment: &[u8],
    tables: &mut [Option<Quantization>; 4],
    mode: Mode,
) -> Option<()> {
    if segment.is_empty() {
        return None;
    }
    while let Some((&selector, rest)) = segment.split_first() {
        let slot = tables.get_mut(usize::from(selector & 15))?;
        let (table, remainder) = match selector >> 4 {
            0 => {
                let (narrow, remainder) = rest.split_first_chunk::<64>()?;
                if narrow.contains(&0) {
                    return None;
                }
                (Quantization::Narrow(*narrow), remainder)
            }
            1 if mode != Mode::Baseline => {
                let (words, remainder) = rest.split_first_chunk::<128>()?;
                let wide = std::array::from_fn(|index| {
                    u16::from_be_bytes([words[index * 2], words[index * 2 + 1]])
                });
                if wide.contains(&0) {
                    return None;
                }
                (Quantization::Wide(wide), remainder)
            }
            _ => return None,
        };
        *slot = Some(table);
        segment = remainder;
    }
    Some(())
}

fn huffman(mut segment: &[u8], tables: &mut Tables, max_table: u8) -> Option<()> {
    if segment.is_empty() {
        return None;
    }
    while let Some((&selector, rest)) = segment.split_first() {
        let class = selector >> 4;
        let slot = selector & 15;
        if class > 1 || slot > max_table {
            return None;
        }
        let (counts, rest) = rest.split_first_chunk::<16>()?;
        let symbols = counts.iter().map(|&n| usize::from(n)).sum::<usize>();
        let (symbols, remainder) = rest.split_at_checked(symbols)?;
        let valid = if class == 0 {
            symbols.iter().all(|&symbol| symbol <= 11)
        } else {
            symbols
                .iter()
                .all(|&symbol| matches!(symbol, 0 | 240) || (1..=10).contains(&(symbol & 15)))
        };
        if !valid {
            return None;
        }
        let index = usize::from(class) * DC_TABLES + usize::from(slot);
        tables[index] = Some(Table::new(*counts, symbols.to_vec())?);
        segment = remainder;
    }
    Some(())
}

fn scan_order(
    header: &[u8],
    components: &[Component],
    codes: &Tables,
    max_table: u8,
    mode: Mode,
) -> Option<Vec<ScanComponent>> {
    let (&count, payload) = header.split_first()?;
    let count = usize::from(count);
    let (selectors, end) = payload.split_at_checked(count * 2)?;
    if count != components.len() || end != [0, 63, 0] {
        return None;
    }
    let mut order = Vec::with_capacity(count);
    let mut seen = [false; 4];
    for (index, &[id, table]) in selectors.as_chunks::<2>().0.iter().enumerate() {
        let component = components.iter().position(|entry| entry.id == id)?;
        if std::mem::replace(&mut seen[component], true)
            || (mode != Mode::Bands && component != index)
        {
            return None;
        }
        let dc = usize::from(table >> 4);
        let ac_slot = usize::from(table & 15);
        if dc > usize::from(max_table) || ac_slot > usize::from(max_table) {
            return None;
        }
        let ac = DC_TABLES + ac_slot;
        codes[dc].as_ref()?;
        codes[ac].as_ref()?;
        let blocks = if count == 1 {
            1
        } else {
            components[component].horizontal * components[component].vertical
        };
        order.push(ScanComponent {
            component,
            blocks,
            dc,
            ac,
        });
    }
    (order.iter().map(|entry| entry.blocks).sum::<usize>() <= 10).then_some(order)
}

impl<'a> Baseline<'a> {
    /// Read a full baseline stream with a single scan and a terminating EOI.
    pub fn parse(data: &'a [u8]) -> Option<Self> {
        Self::parse_with(data, Mode::Baseline)
    }

    /// Read a single-scan 8-bit sequential stream, allowing the extended
    /// Huffman table selectors of SOF1 as well as baseline SOF0.
    pub fn parse_sequential_8bit(data: &'a [u8]) -> Option<Self> {
        Self::parse_with(data, Mode::Extended)
    }

    /// Open the first sequential scan for band reads. This mode also
    /// permits short streams and noncanonical restart numbers, so a
    /// reader can retain the readable bands and recover at later markers.
    pub fn parse_bands(data: &'a [u8]) -> Option<Self> {
        Self::parse_with(data, Mode::Bands)
    }

    fn parse_with(data: &'a [u8], mode: Mode) -> Option<Self> {
        if !data.starts_with(&[255, 216]) {
            return None;
        }
        let ends_with_eoi = data.ends_with(&[255, 217]);
        let header_limit = if ends_with_eoi {
            data.len() - 2
        } else if mode == Mode::Bands {
            data.len()
        } else {
            return None;
        };
        let mut offset = 2;
        let mut frame_spec = None;
        let mut quant = [None; 4];
        let mut codes = std::array::from_fn(|_| None);
        let mut restart_interval = 0;
        let max_table = if mode == Mode::Baseline { 1 } else { 3 };
        loop {
            let (marker, end, payload) = segment(&data[..header_limit], offset)?;
            match marker {
                0xc0 | 0xc1
                    if frame_spec.is_none() && (marker == 0xc0 || mode != Mode::Baseline) =>
                {
                    frame_spec = Some(frame(payload)?)
                }
                0xdb => quantization(payload, &mut quant, mode)?,
                0xc4 => huffman(payload, &mut codes, max_table)?,
                0xdd if payload.len() == 2 => restart_interval = be16(payload)?,
                0xe0..=0xef | 0xfe => {}
                0xda => {
                    let (width, height, components) = frame_spec?;
                    for component in &components {
                        quant[component.quantization].as_ref()?;
                    }
                    let scan_order = scan_order(payload, &components, &codes, max_table, mode)?;
                    let x_scale = if components.len() == 1 {
                        1
                    } else {
                        components.iter().map(|c| c.horizontal).max()?
                    };
                    let y_scale = if components.len() == 1 {
                        1
                    } else {
                        components.iter().map(|c| c.vertical).max()?
                    };
                    let payload = data.get(end..header_limit)?;
                    // A band reader need not inspect later entropy data before
                    // header inspection, a first-row read or a restart seek.
                    let occupied = payload
                        .iter()
                        .rposition(|&byte| byte != 255)
                        .map_or(0, |index| index + 1);
                    return Some(Self {
                        width,
                        height,
                        mcu_columns: width.div_ceil(8 * x_scale),
                        mcu_rows: height.div_ceil(8 * y_scale),
                        restart_interval,
                        components,
                        quantization: quant,
                        scan_order,
                        input_codes: codes,
                        mode,
                        source: data,
                        entropy_start: end,
                        entropy_end: end + occupied,
                    });
                }
                _ => return None,
            }
            offset = end;
        }
    }

    pub fn components(&self) -> &[Component] {
        &self.components
    }

    /// The quantization table is in JPEG's serialized zigzag order.
    pub fn quantization_table(&self, index: usize) -> Option<&[u8; 64]> {
        match self.quantization.get(index)?.as_ref()? {
            Quantization::Narrow(table) => Some(table),
            Quantization::Wide(_) => None,
        }
    }

    /// Return a quantization table with its sample width preserved.
    pub fn quantization_table_16(&self, index: usize) -> Option<[u16; 64]> {
        Some(match self.quantization.get(index)?.as_ref()? {
            Quantization::Narrow(table) => table.map(u16::from),
            Quantization::Wide(table) => *table,
        })
    }

    pub fn entropy(&self) -> &'a [u8] {
        &self.source[self.entropy_start..self.entropy_end]
    }

    pub fn scan(&self) -> Scan<'_, 'a> {
        Scan {
            jpeg: self,
            input: Input::new(self.entropy()),
            index: 0,
            dc: [0; 4],
            marker_consumed: false,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Checkpoint {
    cursor: Cursor,
    index: usize,
    dc: [i16; 4],
    marker_consumed: bool,
}

pub struct Scan<'b, 'a> {
    jpeg: &'b Baseline<'a>,
    input: Input<'a>,
    index: usize,
    dc: [i16; 4],
    marker_consumed: bool,
}

fn signed(bits: u16, len: u8) -> i16 {
    let bits = bits as i16;
    if len != 0 && bits < 1 << (len - 1) {
        bits + 1 - (1 << len)
    } else {
        bits
    }
}

fn block(
    input: &mut Input<'_>,
    dc: &Table,
    ac: &Table,
    previous: i16,
    mut coefficient_bits: impl FnMut(usize, u8, u16) -> Option<()>,
) -> Option<i16> {
    let dc_size = dc.decode(input)?;
    let bits = input.read(dc_size)?;
    let current = previous + signed(bits, dc_size);
    if !(-1024..=1023).contains(&current) {
        return None;
    }
    coefficient_bits(0, dc_size, bits)?;
    let mut coefficient = 1;
    while coefficient < 64 {
        let token = ac.decode(input)?;
        if token == 0 {
            break;
        }
        if token == 240 {
            coefficient += 16;
            if coefficient > 64 {
                return None;
            }
            continue;
        }
        coefficient += usize::from(token >> 4);
        if coefficient >= 64 {
            return None;
        }
        let size = token & 15;
        coefficient_bits(coefficient, size, input.read(size)?)?;
        coefficient += 1;
    }
    Some(current)
}

impl Scan<'_, '_> {
    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            cursor: self.input.cursor,
            index: self.index,
            dc: self.dc,
            marker_consumed: self.marker_consumed,
        }
    }

    /// Restore a checkpoint taken from another reader for the same image.
    pub fn restore(&mut self, at: Checkpoint) -> Option<()> {
        if at.index > self.total_mcus() || at.cursor.byte > self.jpeg.entropy().len() {
            return None;
        }
        self.index = at.index;
        self.input.cursor = at.cursor;
        self.dc = at.dc;
        self.marker_consumed = at.marker_consumed;
        Some(())
    }

    pub fn next_mcu(&self) -> usize {
        self.index
    }

    fn total_mcus(&self) -> usize {
        self.jpeg.mcu_columns * self.jpeg.mcu_rows
    }

    pub fn restart_marker(&self, mcu: usize) -> Option<u8> {
        let interval = self.jpeg.restart_interval;
        (mcu > 0 && interval > 0 && mcu.is_multiple_of(interval))
            .then(|| 0xd0 + (((mcu / interval) - 1) & 7) as u8)
    }

    /// Move to the byte immediately after the indexed restart marker.
    pub fn seek_restart(&mut self, mcu: usize, offset: usize) -> Option<()> {
        let marker = self.restart_marker(mcu)?;
        let bytes = self.jpeg.entropy().get(offset.checked_sub(2)?..offset)?;
        let matches = if self.jpeg.mode == Mode::Bands {
            bytes[0] == 255 && (0xd0..=0xd7).contains(&bytes[1])
        } else {
            bytes == [255, marker]
        };
        if mcu >= self.total_mcus() || !matches {
            return None;
        }
        self.index = mcu;
        self.input.rewind_to(offset);
        self.dc = [0; 4];
        self.marker_consumed = true;
        Some(())
    }

    /// Recover a damaged band scan at its next genuine restart marker.
    /// The requested MCU is the interval boundary reached after skipping
    /// the unread part of the damaged interval.
    pub fn resync_restart(&mut self, mcu: usize) -> Option<usize> {
        if self.jpeg.mode != Mode::Bands || mcu < self.index {
            return None;
        }
        let offset = self.input.following_restart()?;
        self.seek_restart(mcu, offset)?;
        Some(offset)
    }

    /// Resume immediately after the next restart marker and return the
    /// corresponding MCU index. Missing MCUs between the failed read
    /// and this index belong to the damaged interval.
    pub fn resync_after_damage(&mut self) -> Option<usize> {
        let interval = self.jpeg.restart_interval;
        if interval == 0 {
            return None;
        }
        let mcu = if self.restart_marker(self.index).is_some() && !self.marker_consumed {
            self.index
        } else {
            (self.index / interval + 1) * interval
        };
        self.resync_restart(mcu)?;
        Some(mcu)
    }

    /// Read the next MCU. Component blocks and their coefficients use scan
    /// order and JPEG zigzag order respectively.
    pub fn read_mcu(&mut self, mut visit: impl FnMut(usize, usize, &[i16; 64])) -> Option<bool> {
        let tables = &self.jpeg.input_codes;
        self.walk_mcu(|entry, index, previous, input| {
            let dc = tables[entry.dc].as_ref()?;
            let ac = tables[entry.ac].as_ref()?;
            let mut coefficients = [0; 64];
            let current = block(input, dc, ac, previous, |index, len, bits| {
                coefficients[index] = signed(bits, len);
                Some(())
            })?;
            coefficients[0] = current;
            visit(entry.component, index, &coefficients);
            Some(current)
        })
    }

    fn walk_tokens(
        &mut self,
        mut emit: impl FnMut(usize, u8, u8, u16) -> Option<()>,
    ) -> Option<bool> {
        let tables = &self.jpeg.input_codes;
        self.walk_mcu(|entry, _, previous, input| {
            let dc = tables[entry.dc].as_ref()?;
            let ac = tables[entry.ac].as_ref()?;
            let mut next = 1;
            let current = block(input, dc, ac, previous, |index, len, bits| {
                if index == 0 {
                    return emit(entry.dc, len, len, bits);
                }
                let mut zeroes = index - next;
                while zeroes >= 16 {
                    emit(entry.ac, 240, 0, 0)?;
                    zeroes -= 16;
                }
                next = index + 1;
                emit(entry.ac, ((zeroes as u8) << 4) | len, len, bits)
            })?;
            if next < 64 {
                emit(entry.ac, 0, 0, 0)?;
            }
            Some(current)
        })
    }

    fn walk_mcu(
        &mut self,
        mut visit: impl FnMut(&ScanComponent, usize, i16, &mut Input<'_>) -> Option<i16>,
    ) -> Option<bool> {
        if self.index == self.total_mcus() {
            return Some(false);
        }
        if let Some(marker) = self.restart_marker(self.index) {
            if !self.marker_consumed {
                self.input
                    .restart((self.jpeg.mode != Mode::Bands).then_some(marker))?;
                self.marker_consumed = true;
            }
            self.dc = [0; 4];
        }
        for entry in &self.jpeg.scan_order {
            let previous = &mut self.dc[entry.component];
            for index in 0..entry.blocks {
                *previous = visit(entry, index, *previous, &mut self.input)?;
            }
        }
        self.index += 1;
        self.marker_consumed = false;
        Some(true)
    }

    /// Check that the last MCU is followed only by legal bit padding.
    pub fn finish(&mut self) -> Option<()> {
        if self.index != self.total_mcus() {
            return None;
        }
        self.input.finish(self.jpeg.mode == Mode::Bands)
    }
}

fn append_tables(tables: &Tables, out: &mut Output) -> Option<()> {
    for slot in 0..DC_TABLES {
        for class in 0..2 {
            if let Some(table) = &tables[slot + class * DC_TABLES] {
                let length = u16::try_from(table.symbols.len() + 19).ok()?;
                out.append(&[255, 0xc4])?;
                out.append(&length.to_be_bytes())?;
                out.append(&[((class as u8) << 4) | slot as u8])?;
                out.append(&table.counts)?;
                out.append(&table.symbols)?;
            }
        }
    }
    Some(())
}

fn append_header(jpeg: &Baseline<'_>, tables: &Tables, out: &mut Output) -> Option<()> {
    out.append(&[255, 216])?;
    let mut offset = 2;
    let mut inserted = false;
    while offset < jpeg.entropy_start {
        let (marker, end, _) = segment(jpeg.source, offset)?;
        if marker == 0xc4 {
            if !inserted {
                append_tables(tables, out)?;
                inserted = true;
            }
        } else {
            out.append(jpeg.source.get(offset..end)?)?;
        }
        offset = end;
    }
    Some(())
}

/// Rewrite a single baseline scan with image-specific canonical Huffman
/// tables. Every quantized coefficient, restart interval, and metadata
/// segment is retained. Memory use scales with the returned JPEG.
pub fn optimize_baseline_scan(data: &[u8]) -> Option<Vec<u8>> {
    let jpeg = Baseline::parse(data)?;
    let mut frequencies = [[0_u64; 256]; TABLES];
    let mut scan = jpeg.scan();
    while scan.walk_tokens(|table, symbol, _, _| {
        frequencies[table][usize::from(symbol)] += 1;
        Some(())
    })? {}
    scan.finish()?;
    let mut tables = std::array::from_fn(|_| None);
    for (table, frequencies) in tables.iter_mut().zip(&frequencies) {
        if frequencies.iter().any(|&count| count != 0) {
            *table = Some(optimal(frequencies)?);
        }
    }

    // Announce an input-relative bound before growing the output. The
    // valid recoding changes only the Huffman symbol and stuffing bytes.
    let limit = data.len().saturating_mul(4).saturating_add(4096);
    let mut output = Output::new(Vec::new(), limit);
    append_header(&jpeg, &tables, &mut output)?;
    let mut scan = jpeg.scan();
    while scan.next_mcu() < scan.total_mcus() {
        if let Some(marker) = scan.restart_marker(scan.next_mcu()) {
            output.end_interval()?;
            output.append(&[255, marker])?;
        }
        scan.walk_tokens(|table, symbol, len, bits| {
            let code = tables[table].as_ref()?.codes[usize::from(symbol)];
            output.push(
                (u32::from(code.bits) << len) | u32::from(bits),
                code.len + len,
            )
        })?;
    }
    output.end_interval()?;
    output.append(&[255, 217])?;
    Some(output.bytes)
}
