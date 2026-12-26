//! Binary arithmetic encoder for JBIG2, ITU-T T.88 Annex E.
//! https://www.itu.int/rec/T-REC-T.88-200002-S/en

// Annex E, Table E.1: estimated LPS interval, successor on MPS, successor
// on LPS. Rows 0, 6 and 14 also change which decision is most probable.
const PROBABILITIES: [(u32, u8, u8); 47] = [
    (0x5601, 1, 1),
    (0x3401, 2, 6),
    (0x1801, 3, 9),
    (0x0ac1, 4, 12),
    (0x0521, 5, 29),
    (0x0221, 38, 33),
    (0x5601, 7, 6),
    (0x5401, 8, 14),
    (0x4801, 9, 14),
    (0x3801, 10, 14),
    (0x3001, 11, 17),
    (0x2401, 12, 18),
    (0x1c01, 13, 20),
    (0x1601, 29, 21),
    (0x5601, 15, 14),
    (0x5401, 16, 14),
    (0x5101, 17, 15),
    (0x4801, 18, 16),
    (0x3801, 19, 17),
    (0x3401, 20, 18),
    (0x3001, 21, 19),
    (0x2801, 22, 19),
    (0x2401, 23, 20),
    (0x2201, 24, 21),
    (0x1c01, 25, 22),
    (0x1801, 26, 23),
    (0x1601, 27, 24),
    (0x1401, 28, 25),
    (0x1201, 29, 26),
    (0x1101, 30, 27),
    (0x0ac1, 31, 28),
    (0x09c1, 32, 29),
    (0x08a1, 33, 30),
    (0x0521, 34, 31),
    (0x0441, 35, 32),
    (0x02a1, 36, 33),
    (0x0221, 37, 34),
    (0x0141, 38, 35),
    (0x0111, 39, 36),
    (0x0085, 40, 37),
    (0x0049, 41, 38),
    (0x0025, 42, 39),
    (0x0015, 43, 40),
    (0x0009, 44, 41),
    (0x0005, 45, 42),
    (0x0001, 45, 43),
    (0x5601, 46, 46),
];

pub(super) struct Encoder {
    interval: u32,
    code: u32,
    vacant: u32,
    pending: u8,
    initial_byte: bool,
    output: Vec<u8>,
}

impl Encoder {
    pub(super) fn new() -> Self {
        Self {
            interval: 0x8000,
            code: 0,
            vacant: 12,
            pending: 0,
            initial_byte: true,
            output: Vec::new(),
        }
    }

    // The most recent byte can receive a carry. A byte following 0xff
    // carries seven bits.
    fn emit(&mut self) {
        if self.pending != 0xff && self.code >= 0x0800_0000 {
            self.pending += 1;
            self.code &= 0x07ff_ffff;
        }
        let shift = if self.pending == 0xff { 20 } else { 19 };
        if self.initial_byte {
            self.initial_byte = false;
        } else {
            self.output.push(self.pending);
        }
        self.pending = (self.code >> shift) as u8;
        self.code &= (1 << shift) - 1;
        self.vacant = if shift == 20 { 7 } else { 8 };
    }

    pub(super) fn encode(&mut self, context: &mut u8, black: bool) {
        let index = *context >> 1;
        let mps = *context & 1;
        let (qe, next_mps, next_lps) = PROBABILITIES[usize::from(index)];
        self.interval -= qe;
        if u8::from(black) == mps {
            if self.interval >= 0x8000 {
                self.code += qe;
                return;
            }
            if self.interval < qe {
                self.interval = qe;
            } else {
                self.code += qe;
            }
            *context = (next_mps << 1) | mps;
        } else {
            if self.interval < qe {
                self.code += qe;
            } else {
                self.interval = qe;
            }
            let switch = u8::from(matches!(index, 0 | 6 | 14));
            *context = (next_lps << 1) | (mps ^ switch);
        }
        while self.interval < 0x8000 {
            let amount = self.vacant.min(self.interval.leading_zeros() - 16);
            self.interval <<= amount;
            self.code <<= amount;
            self.vacant -= amount;
            if self.vacant == 0 {
                self.emit();
            }
        }
    }

    pub(super) fn finish(mut self) -> Vec<u8> {
        let upper = self.code + self.interval;
        self.code |= 0xffff;
        if self.code >= upper {
            self.code -= 0x8000;
        }
        for _ in 0..2 {
            self.code <<= self.vacant;
            self.emit();
        }
        self.output.push(self.pending);
        if self.pending != 0xff {
            self.output.push(0xff);
        }
        self.output.push(0xac);
        self.output
    }
}
