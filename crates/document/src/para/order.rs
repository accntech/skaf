//! File formats can use the entire u32 range for stacking positions. The
//! editor reserves zero for absent values, so find a vacant slot near MAX.
//! A ten-digit value needs ten input bytes. Allocate only pages that are hit.
#[derive(Clone, Copy, Default, Debug)]
pub struct FileOrders {
    boundary: u32,
}

impl FileOrders {
    pub fn model_order(self, value: Option<u32>) -> u32 {
        value.map_or(0, |n| self.file_order(n).saturating_add(1))
    }

    pub fn file_order(self, n: u32) -> u32 {
        if u32::MAX - n < self.boundary { n.saturating_sub(1) } else { n }
    }
}

const WORDS: usize = 128;
const PAGE: usize = WORDS * 64;
pub struct FileOrderScan {
    capacity: usize,
    pages: Vec<Option<Box<[u64; WORDS]>>>,
}
impl FileOrderScan {
    pub const MAX_SOURCE_BYTES: u64 = 2 << 30;
    pub fn new(bytes: u64) -> Result<Self, String> {
        if bytes > Self::MAX_SOURCE_BYTES {
            return Err("Drawing order input exceeds 2 GiB".into());
        }
        let capacity = (bytes / 10) as usize + 1;
        let mut pages = Vec::new();
        pages.try_reserve_exact(capacity.div_ceil(PAGE)).map_err(|_| "Cannot reserve drawing order index")?;
        Ok(Self { capacity, pages })
    }
    pub fn observe(&mut self, n: u32) {
        let index = (!n) as usize;
        if index >= self.capacity {
            return;
        }
        let page = index / PAGE;
        if self.pages.len() <= page {
            self.pages.resize_with(page + 1, || None);
        }
        let flags = self.pages[page].get_or_insert_with(|| Box::new([0; WORDS]));
        flags[(index % PAGE) / 64] |= 1_u64 << (index % 64);
    }
    pub fn finish(self) -> Result<FileOrders, String> {
        let mut occupied = 0;
        'scan: for slot in self.pages {
            let Some(bits) = slot else {
                break;
            };
            for flags in bits.iter() {
                occupied += flags.trailing_ones() as usize;
                if *flags != u64::MAX {
                    break 'scan;
                }
            }
        }
        if occupied >= self.capacity {
            return Err("More drawing orders than the scanned input permits".into());
        }
        Ok(FileOrders { boundary: occupied as u32 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_values_require_no_bitmap_pages() -> Result<(), String> {
        let mut scan = FileOrderScan::new(FileOrderScan::MAX_SOURCE_BYTES)?;
        for n in [0, 1, 100, 500_000] {
            scan.observe(n);
        }
        assert!(scan.pages.is_empty());
        let map = scan.finish()?;
        assert_eq!(map.model_order(None), 0);
        assert_eq!(map.model_order(Some(0)), 1);
        assert_eq!(map.model_order(Some(500_000)), 500_001);
        Ok(())
    }

    #[test]
    fn a_gap_across_pages_keeps_duplicate_orders_equal() -> Result<(), String> {
        let mut scan = FileOrderScan::new((PAGE as u64 + 20) * 10)?;
        let top = u32::MAX;
        let gap = top - PAGE as u32 - 2;
        for n in (gap + 1..=top).rev().chain([top, gap - 1]) {
            scan.observe(n);
        }
        let map = scan.finish()?;
        assert_eq!(map.model_order(Some(top)), top);
        assert_eq!(map.file_order(gap + 1), gap);
        assert_eq!(map.file_order(gap - 1), gap - 1);
        Ok(())
    }

    #[test]
    fn rejects_unsupported_length_or_a_full_index() -> Result<(), String> {
        assert!(FileOrderScan::new(u64::MAX).is_err());
        let mut scan = FileOrderScan::new(9)?;
        scan.observe(u32::MAX);
        assert!(scan.finish().is_err());
        Ok(())
    }
}
