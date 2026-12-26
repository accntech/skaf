//! Field positions and flags from the Word Plcfld records.
use crate::stream::{Source, long};

#[derive(Clone, Copy, Default)]
pub(super) struct Flags {
    pub locked: bool,
    pub flip_code_visibility: bool,
    pub dirty: bool,
    pub private_result: bool,
}

struct Control {
    cp: usize,
    marker: u8,
    flags: u8,
    matching_end: Option<usize>,
}

#[derive(Default)]
pub(super) struct Fields(Vec<Control>);

impl Fields {
    pub fn load(source: &Source) -> Option<Self> {
        let mut controls = Vec::<Control>::new();
        // Field positions are relative to the corresponding story.
        for (story, index) in [(0, 16), (1, 18), (2, 17), (4, 48), (5, 57), (6, 59)] {
            let table = source.record(index).ok()?;
            if table.is_empty() {
                continue;
            }
            let count = table.len().checked_sub(4)?;
            if !count.is_multiple_of(6) || count / 6 + controls.len() > 300_000 {
                return None;
            }
            let entries = count / 6;
            let storage_start: usize = source.lengths[..story].iter().sum();
            let (positions, records) = table.split_at(4 * (entries + 1));
            let mut previous = None;
            let mut open = Vec::with_capacity(8);
            for (index, &[raw, flags]) in records.as_chunks::<2>().0.iter().enumerate() {
                let cp = long(positions, 4 * index).ok()?;
                if cp >= source.lengths[story] || previous.is_some_and(|last| cp <= last) {
                    return None;
                }
                previous = Some(cp);
                let marker = raw & 31;
                let absolute = storage_start.checked_add(cp)?;
                match marker {
                    0x13 if open.len() < 64 => open.push(controls.len()),
                    0x14 if !open.is_empty() => (),
                    0x15 => {
                        let start = open.pop()?;
                        controls.get_mut(start)?.matching_end = Some(absolute);
                    }
                    _ => return None,
                }
                controls.push(Control { cp: absolute, marker, flags, matching_end: None });
            }
            if !open.is_empty() || previous.is_some_and(|last| long(positions, entries * 4).is_ok_and(|guard| guard <= last)) {
                return None;
            }
        }
        Some(Self(controls))
    }

    // The second byte of a begin marker is a field type, independent
    // of the language Word used for the instruction text.
    pub fn keyword(&self, start: usize) -> Option<&'static str> {
        let begin = self.control(start)?;
        match (begin.marker, begin.flags) {
            (0x13, 13) => Some("TOC"),
            (0x13, 58) => Some("EMBED"),
            (0x13, 88) => Some("HYPERLINK"),
            _ => None,
        }
    }

    pub fn listed(&self, cp: usize) -> bool {
        self.control(cp).is_some()
    }

    fn control(&self, cp: usize) -> Option<&Control> {
        self.0.binary_search_by_key(&cp, |item| item.cp).ok().and_then(|index| self.0.get(index))
    }

    pub fn matching_end(&self, cp: usize, nested: bool) -> Option<(usize, Flags)> {
        let end = self.control(cp)?.matching_end?;
        Some((end, self.end(end, nested)?))
    }

    pub fn end(&self, cp: usize, nested: bool) -> Option<Flags> {
        let Some(control) = self.control(cp) else {
            // Some index-related field kinds are not listed in the PLC.
            return Some(Flags::default());
        };
        if control.marker != 0x15 || control.flags & 0x02 != 0 || (control.flags & 0x40 != 0 && !nested) {
            return None;
        }
        Some(Flags {
            private_result: control.flags & 0x20 != 0,
            locked: control.flags & 0x10 != 0,
            dirty: control.flags & 0x04 != 0,
            flip_code_visibility: control.flags & 1 != 0,
        })
    }
}
