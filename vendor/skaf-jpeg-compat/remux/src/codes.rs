use std::{cmp::Reverse, collections::BinaryHeap};

use crate::entropy::Input;

#[derive(Clone, Copy, Default)]
pub(crate) struct Code {
    pub(crate) bits: u16,
    pub(crate) len: u8,
}

pub(crate) struct Table {
    pub(crate) counts: [u8; 16],
    pub(crate) symbols: Vec<u8>,
    first: [u32; 16],
    offsets: [usize; 16],
    lookahead: [u16; 256],
    pub(crate) codes: [Code; 256],
}

impl Table {
    pub(crate) fn new(counts: [u8; 16], symbols: Vec<u8>) -> Option<Self> {
        let mut first = [0; 16];
        let mut offsets = [0; 16];
        let mut lookahead = [0; 256];
        let mut codes = [Code::default(); 256];
        let mut prefix = 0;
        let mut offset = 0;
        if symbols.is_empty() {
            return None;
        }
        for (depth, &count) in counts.iter().enumerate() {
            let len = depth + 1;
            let end = prefix + u32::from(count);
            if count > 0 && end >= (1 << len) {
                return None;
            }
            first[depth] = prefix;
            offsets[depth] = offset;
            for code in prefix..end {
                let symbol = *symbols.get(offset)?;
                let entry = &mut codes[usize::from(symbol)];
                if entry.len != 0 {
                    return None;
                }
                *entry = Code {
                    bits: code as u16,
                    len: len as u8,
                };
                if len <= 8 {
                    let suffix = 8 - len;
                    for slot in
                        &mut lookahead[(code as usize) << suffix..((code + 1) as usize) << suffix]
                    {
                        *slot = (len as u16) << 8 | u16::from(symbol);
                    }
                }
                offset += 1;
            }
            prefix = end << 1;
        }
        (offset == symbols.len()).then_some(Self {
            counts,
            symbols,
            first,
            offsets,
            lookahead,
            codes,
        })
    }

    pub(crate) fn decode(&self, bits: &mut Input<'_>) -> Option<u8> {
        if let Some(byte) = bits.peek_byte() {
            let entry = self.lookahead[usize::from(byte)];
            if entry != 0 {
                bits.discard((entry >> 8) as u8);
                return Some(entry as u8);
            }
        }
        let mut value = 0;
        for (depth, &count) in self.counts.iter().enumerate() {
            value = (value << 1) | u32::from(bits.read(1)?);
            if let Some(delta) = value.checked_sub(self.first[depth])
                && delta < u32::from(count)
            {
                return self
                    .symbols
                    .get(self.offsets[depth] + delta as usize)
                    .copied();
            }
        }
        None
    }
}

/// Build a length-limited canonical table using T.81 Annex K. The added
/// symbol reserves a codeword of all ones so the true alphabet has none.
pub(crate) fn optimal(frequencies: &[u64; 256]) -> Option<Table> {
    const PADDING: usize = 256;
    const LIMIT: usize = 16;
    let mut parents = [None; 513];
    let mut queue = BinaryHeap::new();
    let mut alphabet = Vec::new();
    for (symbol, frequency) in frequencies.iter().copied().enumerate() {
        if frequency != 0 {
            queue.push((Reverse(frequency), symbol, symbol));
            alphabet.push(symbol);
        }
    }
    if alphabet.is_empty() {
        return None;
    }
    queue.push((Reverse(1), PADDING, PADDING));
    let mut next_node = PADDING + 1;
    while queue.len() > 1 {
        let (Reverse(a_cost), a_order, a_node) = queue.pop()?;
        let (Reverse(b_cost), _, b_node) = queue.pop()?;
        parents[a_node] = Some(next_node);
        parents[b_node] = Some(next_node);
        queue.push((Reverse(a_cost.checked_add(b_cost)?), a_order, next_node));
        next_node += 1;
    }

    let mut lengths = [0; 257];
    let mut populations = [0_u16; 257];
    for symbol in alphabet.iter().copied().chain([PADDING]) {
        let mut current = symbol;
        while let Some(parent) = parents[current] {
            lengths[symbol] += 1;
            current = parent;
        }
        populations[lengths[symbol]] += 1;
    }
    for depth in (LIMIT + 1..populations.len()).rev() {
        while populations[depth] != 0 {
            let donor = (1..depth - 1)
                .rev()
                .find(|&level| populations[level] != 0)?;
            populations[depth] = populations[depth].checked_sub(2)?;
            populations[depth - 1] += 1;
            populations[donor] -= 1;
            populations[donor + 1] += 2;
        }
    }
    let longest = (1..=LIMIT).rev().find(|&length| populations[length] != 0)?;
    populations[longest] -= 1;
    alphabet.sort_unstable_by_key(|&symbol| (lengths[symbol], symbol));
    let mut counts = [0_u8; LIMIT];
    for (count, &population) in counts.iter_mut().zip(&populations[1..=LIMIT]) {
        *count = u8::try_from(population).ok()?;
    }
    Table::new(
        counts,
        alphabet.into_iter().map(|symbol| symbol as u8).collect(),
    )
}
