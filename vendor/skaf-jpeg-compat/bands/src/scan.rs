use crate::{Color, Component, Error, Geometry, Plan, RestartIndex, Rows};
use skaf_jpeg_remux::{Baseline, Scan};

pub struct JpegBands<'a> {
    jpeg: Baseline<'a>,
    plan: Plan,
    index: RestartIndex,
    index_budget: usize,
}

impl<'a> JpegBands<'a> {
    pub fn new(
        bytes: &'a [u8],
        shrink: u8,
        adobe_transform: Option<u8>,
        max_pixels: u64,
        max_alloc: usize,
    ) -> Result<Self, Error> {
        let jpeg = Baseline::parse_bands(bytes).ok_or(Error::Format)?;
        if jpeg.width as u64 * jpeg.height as u64 > max_pixels {
            return Err(Error::Memory);
        }
        let mut components = [Component {
            horizontal: 0,
            vertical: 0,
            quantization: [0; 64],
        }; 4];
        let tags = jpeg.components();
        for (tag, component) in tags.iter().zip(&mut components) {
            component.horizontal = tag.horizontal as u8;
            component.vertical = tag.vertical as u8;
            component.quantization = jpeg
                .quantization_table_16(tag.quantization)
                .ok_or(Error::Format)?;
        }
        let color = match (tags.len(), adobe_transform) {
            (3, Some(0)) => Color::Direct,
            (3, _) if !tags.iter().map(|tag| tag.id).eq(*b"RGB") => Color::Ycbcr,
            (4, Some(2)) => Color::Ycck,
            (4, _) => Color::CmykInverted,
            _ => Color::Direct,
        };
        let plan = Plan::new(
            (jpeg.width as u16, jpeg.height as u16),
            shrink,
            &components[..tags.len()],
            color,
            max_alloc,
        )?;
        let index_budget = max_alloc - plan.reader_bytes() - plan.map_bytes();
        if (plan.geometry.mcu_columns, plan.geometry.bands) != (jpeg.mcu_columns, jpeg.mcu_rows) {
            return Err(Error::Geometry);
        }
        Ok(Self {
            jpeg,
            plan,
            index: RestartIndex::default(),
            index_budget,
        })
    }

    pub fn geometry(&self) -> Geometry {
        self.plan.geometry
    }

    pub fn halo(&self) -> bool {
        self.plan.halo()
    }

    pub fn reader_bytes(&self) -> usize {
        self.plan.reader_bytes()
    }

    pub fn map_bytes(&self) -> usize {
        self.plan.map_bytes()
    }

    pub fn find_seek_points(&mut self) -> Result<(), Error> {
        self.index = RestartIndex::default();
        self.index = RestartIndex::scan(
            self.jpeg.entropy(),
            self.jpeg.mcu_columns,
            self.jpeg.mcu_rows,
            self.jpeg.restart_interval,
            self.index_budget,
        )?;
        Ok(())
    }

    pub fn seek_points(&self) -> impl ExactSizeIterator<Item = usize> + '_ {
        self.index.bands()
    }

    pub fn reader(&self) -> Result<BandReader<'_>, Error> {
        Ok(BandReader {
            image: self,
            scan: self.jpeg.scan(),
            rows: self.plan.reader()?,
            next_output: 0,
            next_input: 0,
            damaged: false,
            stalled: false,
            recover_restarts: true,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Band<'a> {
    pub index: usize,
    pub y: u32,
    pub rows: u32,
    pub samples: &'a [u8],
}

pub struct BandReader<'a> {
    image: &'a JpegBands<'a>,
    scan: Scan<'a, 'a>,
    rows: Rows<'a>,
    next_output: usize,
    next_input: usize,
    damaged: bool,
    stalled: bool,
    recover_restarts: bool,
}

impl BandReader<'_> {
    pub fn seek(&mut self, band: usize) -> Result<(), Error> {
        let point = self.image.index.start_for(band, self.image.halo())?;
        let mut scan = self.image.jpeg.scan();
        if point.band != 0 {
            scan.seek_restart(point.band * self.image.jpeg.mcu_columns, point.offset)
                .ok_or(Error::Seek)?;
        }
        self.scan = scan;
        self.rows.clear();
        self.next_input = point.band;
        self.next_output = band;
        self.stalled = false;
        Ok(())
    }

    pub fn set_restart_recovery(&mut self, enabled: bool) {
        self.recover_restarts = enabled;
    }

    pub fn damaged(&self) -> bool {
        self.damaged
    }

    pub fn next_band(&mut self) -> Result<Option<Band<'_>>, Error> {
        let geometry = self.image.geometry();
        let index = self.next_output;
        if index == geometry.bands {
            return Ok(None);
        }
        let last = (index + usize::from(self.image.halo())).min(geometry.bands - 1);
        while self.next_input <= last {
            let line = self.next_input;
            self.decode_line(line)?;
            self.next_input += 1;
        }
        self.next_output += 1;
        let y = index * geometry.band_rows;
        let rows = (geometry.height - y).min(geometry.band_rows);
        let samples = self.rows.band(index)?;
        Ok(Some(Band {
            index,
            y: y as u32,
            rows: rows as u32,
            samples,
        }))
    }

    fn decode_line(&mut self, line: usize) -> Result<(), Error> {
        self.rows.begin(line)?;
        if self.stalled {
            return Ok(());
        }
        let columns = self.image.geometry().mcu_columns;
        for x in 0..columns {
            let mcu = line * columns + x;
            if mcu < self.scan.next_mcu() {
                continue;
            }
            let mut written = Ok(());
            let complete = self.scan.read_mcu(|component, part, coefficients| {
                if written.is_ok() {
                    written = self.rows.block(line, x, component, part, coefficients);
                }
            });
            written?;
            if complete != Some(true) {
                // Remove any prefix of this MCU that decoded before the
                // interrupted block. Other MCUs on the row keep their data.
                self.rows.reset_mcu(line, x);
                self.damaged = true;
                let interval = self.image.jpeg.restart_interval;
                if self.recover_restarts
                    && let Some(chunk) = mcu.checked_div(interval)
                    && self.scan.resync_restart((chunk + 1) * interval).is_some()
                {
                    continue;
                }
                self.stalled = true;
                break;
            }
        }
        if line + 1 == self.image.geometry().bands && self.scan.finish().is_none() {
            self.damaged = true;
        }
        Ok(())
    }
}
