use crate::Error;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SeekPoint {
    pub band: usize,
    /// Offset immediately after the restart marker, relative to scan data.
    pub offset: usize,
}

#[derive(Debug, Default)]
pub struct RestartIndex {
    points: Vec<SeekPoint>,
}

impl RestartIndex {
    pub fn scan(
        entropy: &[u8],
        columns: usize,
        bands: usize,
        interval: usize,
        memory: usize,
    ) -> Result<Self, Error> {
        if columns == 0 || bands == 0 {
            return Err(Error::Geometry);
        }
        let total = columns.checked_mul(bands).ok_or(Error::Geometry)?;
        let mut points = Vec::new();
        if interval == 0 || interval >= total {
            return Ok(Self { points });
        }
        let mut cursor = 0;
        let mut mcu = interval;
        while let Some(next_ff) = entropy[cursor..].iter().position(|&v| v == 255) {
            cursor += next_ff + 1;
            while entropy.get(cursor) == Some(&255) {
                cursor += 1;
            }
            match entropy.get(cursor) {
                Some(0) => cursor += 1,
                Some(0xd0..=0xd7) => {
                    cursor += 1;
                    if mcu.is_multiple_of(columns) {
                        let bytes = std::mem::size_of::<SeekPoint>();
                        let cap = memory / bytes;
                        if points.len() >= cap {
                            return Err(Error::Memory);
                        }
                        if points.len() == points.capacity() {
                            let next = points.capacity().saturating_mul(2).max(4).min(cap);
                            points
                                .try_reserve_exact(next - points.len())
                                .map_err(|_| Error::Memory)?;
                        }
                        points.push(SeekPoint {
                            band: mcu / columns,
                            offset: cursor,
                        });
                    }
                    let Some(next) = mcu.checked_add(interval).filter(|&next| next < total) else {
                        break;
                    };
                    mcu = next;
                }
                _ => break,
            }
        }
        Ok(Self { points })
    }

    pub fn bands(&self) -> impl ExactSizeIterator<Item = usize> + '_ {
        let count = self.points.len() + 1;
        (0..count).map(|i| if i == 0 { 0 } else { self.points[i - 1].band })
    }

    pub fn start_for(&self, band: usize, halo: bool) -> Result<SeekPoint, Error> {
        if band == 0 {
            return Ok(SeekPoint::default());
        }
        let i = self
            .points
            .binary_search_by_key(&band, |point| point.band)
            .map_err(|_| Error::Seek)?;
        if halo {
            Ok(i.checked_sub(1)
                .map_or_else(SeekPoint::default, |i| self.points[i]))
        } else {
            Ok(self.points[i])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_restarts_at_mcu_row_boundaries_become_seek_points() {
        let bytes = [
            7, 0xff, 0, 8, 0xff, 0xd1, 9, 0xff, 0xff, 0xd2, 10, 0xff, 0xd3, 11, 0xff, 0xd9,
        ];
        let ix = RestartIndex::scan(&bytes, 3, 5, 2, 256).unwrap();
        assert_eq!(ix.bands().collect::<Vec<_>>(), [0, 2]);
        assert_eq!(
            ix.start_for(2, false),
            Ok(SeekPoint {
                band: 2,
                offset: 13
            })
        );
        assert_eq!(ix.start_for(2, true), Ok(SeekPoint::default()));
        assert_eq!(ix.start_for(1, false), Err(Error::Seek));
        assert_eq!(
            RestartIndex::scan(&bytes, 3, 5, 2, 0).unwrap_err(),
            Error::Memory
        );
    }

    #[test]
    fn scan_stops_at_first_structural_marker() {
        let scan = [0xff, 0xd0, 0xff, 0xda, 0xff, 0xd1];
        let ix = RestartIndex::scan(&scan, 1, 16, 1, 256).unwrap();
        assert_eq!(ix.bands().collect::<Vec<_>>(), [0, 1]);
    }
}
