#[derive(Clone, Copy, Default)]
pub(crate) struct Cursor {
    pub(crate) byte: usize,
    pending: u32,
    remaining: u8,
}

pub(crate) struct Input<'a> {
    data: &'a [u8],
    pub(crate) cursor: Cursor,
}

impl<'a> Input<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            cursor: Cursor::default(),
        }
    }

    pub(crate) fn rewind_to(&mut self, byte: usize) {
        self.cursor = Cursor {
            byte,
            ..Default::default()
        };
    }

    fn refill(&mut self, count: u8) -> Option<()> {
        while self.cursor.remaining < count {
            let byte = *self.data.get(self.cursor.byte)?;
            let next = self.cursor.byte + 1;
            self.cursor.byte = if byte == 255 {
                if *self.data.get(next)? != 0 {
                    return None;
                }
                next + 1
            } else {
                next
            };
            self.cursor.pending = (self.cursor.pending << 8) | u32::from(byte);
            self.cursor.remaining += 8;
        }
        Some(())
    }

    pub(crate) fn peek_byte(&mut self) -> Option<u8> {
        self.refill(8)?;
        Some((self.cursor.pending >> (self.cursor.remaining - 8)) as u8)
    }

    pub(crate) fn discard(&mut self, count: u8) {
        self.cursor.remaining -= count;
    }

    pub(crate) fn read(&mut self, count: u8) -> Option<u16> {
        self.refill(count)?;
        self.discard(count);
        let mask = (1 << count) - 1;
        Some(((self.cursor.pending >> self.cursor.remaining) & mask) as u16)
    }

    fn flush_padding(&mut self) -> Option<()> {
        let remaining = self.cursor.remaining;
        let mask = (1 << remaining) - 1;
        if remaining > 7 || self.cursor.pending & mask != mask {
            return None;
        }
        self.cursor.remaining = 0;
        Some(())
    }

    pub(crate) fn restart(&mut self, expected: Option<u8>) -> Option<()> {
        self.flush_padding()?;
        let remaining = self.data.get(self.cursor.byte..)?;
        if remaining.first().copied()? != 255 {
            return None;
        }
        let offset = remaining.iter().position(|&byte| byte != 255)?;
        let marker = remaining[offset];
        if !(0xd0..=0xd7).contains(&marker) || expected.is_some_and(|expected| expected != marker) {
            return None;
        }
        self.rewind_to(self.cursor.byte + offset + 1);
        Some(())
    }

    pub(crate) fn following_restart(&self) -> Option<usize> {
        let data = self.data.get(self.cursor.byte..)?;
        for (index, pair) in data.windows(2).enumerate() {
            if pair[0] != 255 || matches!(pair[1], 0 | 255) {
                continue;
            }
            return (0xd0..=0xd7)
                .contains(&pair[1])
                .then_some(self.cursor.byte + index + 2);
        }
        None
    }

    pub(crate) fn finish(&mut self, tolerant: bool) -> Option<()> {
        self.flush_padding()?;
        let tail = self.data.get(self.cursor.byte..)?;
        if tolerant
            && tail.first() == Some(&255)
            && tail.iter().find(|&&byte| byte != 255) == Some(&217)
        {
            return Some(());
        }
        tail.is_empty().then_some(())
    }
}

pub(crate) struct Output {
    pub(crate) bytes: Vec<u8>,
    pending: u64,
    count: u8,
    limit: usize,
}

impl Output {
    pub(crate) fn new(bytes: Vec<u8>, limit: usize) -> Self {
        Self {
            bytes,
            pending: 0,
            count: 0,
            limit,
        }
    }

    pub(crate) fn reserve(&mut self, additional: usize) -> Option<()> {
        if self.bytes.len().checked_add(additional)? > self.limit {
            return None;
        }
        if self.bytes.capacity() - self.bytes.len() < additional {
            let growth = self.bytes.capacity().max(additional).max(512);
            let extra = growth.min(self.limit - self.bytes.len());
            self.bytes.try_reserve_exact(extra).ok()?;
        }
        Some(())
    }

    pub(crate) fn append(&mut self, bytes: &[u8]) -> Option<()> {
        self.reserve(bytes.len())?;
        self.bytes.extend_from_slice(bytes);
        Some(())
    }

    pub(crate) fn push(&mut self, bits: u32, count: u8) -> Option<()> {
        self.pending = (self.pending << count) | u64::from(bits);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.pending >> self.count) as u8;
            if byte == 255 {
                self.append(&[255, 0])?;
            } else {
                self.append(&[byte])?;
            }
        }
        Some(())
    }

    pub(crate) fn end_interval(&mut self) -> Option<()> {
        let padding = (8 - self.count) % 8;
        self.push((1 << padding) - 1, padding)
    }
}
