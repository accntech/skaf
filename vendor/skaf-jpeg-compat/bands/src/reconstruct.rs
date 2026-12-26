use crate::Error;

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Copy, Debug)]
pub struct Component {
    pub horizontal: u8,
    pub vertical: u8,
    /// DQT entries in stream order.
    pub quantization: [u16; 64],
}

#[derive(Clone, Copy, Debug)]
pub enum Color {
    Direct,
    Ycbcr,
    CmykInverted,
    Ycck,
}

#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub width: usize,
    pub height: usize,
    pub channels: usize,
    pub mcu_columns: usize,
    pub bands: usize,
    pub band_rows: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Tap {
    pub first: u16,
    pub second: u16,
    pub weight: f32,
}

impl Tap {
    /// Compute a tap for a nonempty JPEG component and valid sampling factors.
    pub fn at(out: usize, length: usize, factor: usize, max_factor: usize) -> Self {
        let denominator = (2 * max_factor) as i32;
        let t = ((2 * out + 1) * factor) as i32 - max_factor as i32;
        let whole = t.div_euclid(denominator);
        let last = length as i32 - 1;
        Self {
            first: whole.clamp(0, last) as u16,
            second: (whole + 1).clamp(0, last) as u16,
            weight: t.rem_euclid(denominator) as f32 / denominator as f32,
        }
    }

    pub fn sample(self, values: &[f32]) -> f32 {
        let first = values[usize::from(self.first)];
        first + (values[usize::from(self.second)] - first) * self.weight
    }
}

#[derive(Debug)]
struct Plane {
    factors: Component,
    width: usize,
    height: usize,
    stride: usize,
    rows_per_mcu: usize,
    horizontal: Vec<Tap>,
}

#[derive(Debug)]
pub struct Plan {
    pub geometry: Geometry,
    color: Color,
    max_vertical: usize,
    planes: Vec<Plane>,
    block_size: usize,
    slots: usize,
    idct: InverseDct,
    reader_bytes: usize,
    map_bytes: usize,
}

impl Plan {
    pub fn new(
        dimensions: (u16, u16),
        shrink: u8,
        components: &[Component],
        color: Color,
        max_alloc: usize,
    ) -> Result<Self, Error> {
        let (full_width, full_height) = (usize::from(dimensions.0), usize::from(dimensions.1));
        let channels = components.len();
        if full_width == 0
            || full_height == 0
            || shrink > 3
            || !matches!(channels, 1..=4)
            || matches!(color, Color::Ycbcr) && channels != 3
            || matches!(color, Color::CmykInverted | Color::Ycck) && channels != 4
            || components.iter().any(|c| {
                !(1..=4).contains(&c.horizontal)
                    || !(1..=4).contains(&c.vertical)
                    || c.quantization.contains(&0)
            })
        {
            return Err(Error::Geometry);
        }
        // Single-component scans code one block per MCU, even when the
        // frame header advertises larger factors.
        let mut factors = [Component {
            horizontal: 1,
            vertical: 1,
            quantization: [1; 64],
        }; 4];
        factors[..channels].copy_from_slice(components);
        if channels == 1 {
            factors[0].horizontal = 1;
            factors[0].vertical = 1;
        }
        let components = &factors[..channels];
        let max_horizontal = usize::from(
            components
                .iter()
                .map(|c| c.horizontal)
                .max()
                .ok_or(Error::Geometry)?,
        );
        let max_vertical = usize::from(
            components
                .iter()
                .map(|c| c.vertical)
                .max()
                .ok_or(Error::Geometry)?,
        );
        let scale = 1 << shrink;
        let block_size = 8 / scale;
        let geometry = Geometry {
            width: full_width.div_ceil(scale),
            height: full_height.div_ceil(scale),
            channels,
            mcu_columns: full_width.div_ceil(8 * max_horizontal),
            bands: full_height.div_ceil(8 * max_vertical),
            band_rows: block_size * max_vertical,
        };
        let slots = if components
            .iter()
            .any(|c| usize::from(c.vertical) < max_vertical)
        {
            3
        } else {
            1
        };

        let mut planes = reserve(channels)?;
        let mut map_bytes = channels * std::mem::size_of::<Plane>();
        let mut reader_bytes = channels * std::mem::size_of::<Vec<f32>>();
        reader_bytes += geometry.width * geometry.band_rows * channels;
        reader_bytes += channels
            * (std::mem::size_of::<Vec<f32>>() + geometry.width * std::mem::size_of::<f32>());
        for factors in components {
            let horizontal = usize::from(factors.horizontal);
            let vertical = usize::from(factors.vertical);
            let width = (full_width * horizontal).div_ceil(max_horizontal * scale);
            let height = (full_height * vertical).div_ceil(max_vertical * scale);
            let stride = geometry.mcu_columns * horizontal * block_size;
            let rows_per_mcu = vertical * block_size;
            reader_bytes += slots * stride * rows_per_mcu * std::mem::size_of::<f32>();
            if horizontal != max_horizontal {
                map_bytes += geometry.width * std::mem::size_of::<Tap>();
            }
            planes.push(Plane {
                factors: *factors,
                width,
                height,
                stride,
                rows_per_mcu,
                horizontal: Vec::new(),
            });
        }
        if map_bytes + reader_bytes > max_alloc {
            return Err(Error::Memory);
        }
        for plane in &mut planes {
            let horizontal = usize::from(plane.factors.horizontal);
            if horizontal != max_horizontal {
                plane.horizontal = reserve(geometry.width)?;
                plane.horizontal.extend(
                    (0..geometry.width)
                        .map(|x| Tap::at(x, plane.width, horizontal, max_horizontal)),
                );
            }
        }
        Ok(Self {
            geometry,
            color,
            max_vertical,
            planes,
            block_size,
            slots,
            idct: InverseDct::new(block_size, 8)?,
            reader_bytes,
            map_bytes,
        })
    }

    pub fn halo(&self) -> bool {
        self.slots > 1
    }

    pub fn reader_bytes(&self) -> usize {
        self.reader_bytes
    }

    pub fn map_bytes(&self) -> usize {
        self.map_bytes
    }

    pub fn reader(&self) -> Result<Rows<'_>, Error> {
        let mut samples = reserve(self.planes.len())?;
        for plane in &self.planes {
            let len = self.slots * plane.stride * plane.rows_per_mcu;
            let mut sample = reserve(len)?;
            sample.resize(len, 128.0);
            samples.push(sample);
        }
        let Geometry {
            width,
            channels,
            band_rows,
            ..
        } = self.geometry;
        let mut lines = reserve(channels)?;
        for _ in 0..channels {
            let mut line = reserve(width)?;
            line.resize(width, 0.0);
            lines.push(line);
        }
        let mut output = reserve(width * channels * band_rows)?;
        output.resize(width * channels * band_rows, 0);
        Ok(Rows {
            plan: self,
            rows: [None; 3],
            samples,
            lines,
            output,
        })
    }
}

fn reserve<T>(count: usize) -> Result<Vec<T>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_| Error::Memory)?;
    Ok(out)
}

pub struct Rows<'p> {
    plan: &'p Plan,
    rows: [Option<usize>; 3],
    samples: Vec<Vec<f32>>,
    lines: Vec<Vec<f32>>,
    output: Vec<u8>,
}

impl Rows<'_> {
    pub fn clear(&mut self) {
        self.rows.fill(None);
    }

    pub fn begin(&mut self, line: usize) -> Result<(), Error> {
        if line >= self.plan.geometry.bands {
            return Err(Error::Geometry);
        }
        let slot = line % self.plan.slots;
        self.rows[slot] = Some(line);
        for (plane, data) in self.plan.planes.iter().zip(&mut self.samples) {
            let block = plane.rows_per_mcu * plane.stride;
            data[slot * block..][..block].fill(128.0);
        }
        Ok(())
    }

    pub(crate) fn reset_mcu(&mut self, line: usize, mcu_x: usize) {
        let slot = line % self.plan.slots;
        for (plane, data) in self.plan.planes.iter().zip(&mut self.samples) {
            let cols = usize::from(plane.factors.horizontal) * self.plan.block_size;
            for y in 0..plane.rows_per_mcu {
                let start = (slot * plane.rows_per_mcu + y) * plane.stride + mcu_x * cols;
                data[start..][..cols].fill(128.0);
            }
        }
    }

    /// Install one decoded block. The scan supplies zigzag coefficients.
    /// Blocks skipped by a tolerant scan remain at the level-shift centre.
    pub fn block(
        &mut self,
        line: usize,
        mcu_x: usize,
        component: usize,
        part: usize,
        coefficients: &[i16; 64],
    ) -> Result<(), Error> {
        let slot = line % self.plan.slots;
        if self.rows[slot] != Some(line) || mcu_x >= self.plan.geometry.mcu_columns {
            return Err(Error::MissingLine);
        }
        let plane = self.plan.planes.get(component).ok_or(Error::Geometry)?;
        let across = usize::from(plane.factors.horizontal);
        if part >= across * usize::from(plane.factors.vertical) {
            return Err(Error::Geometry);
        }
        let size = self.plan.block_size;
        let start = (slot * plane.rows_per_mcu + part / across * size) * plane.stride
            + (mcu_x * across + part % across) * size;
        let mut restored = [0.0; 64];
        self.plan.idct.block(
            &coefficients.map(i32::from),
            &plane.factors.quantization,
            &mut restored,
        );
        let plane_samples = &mut self.samples[component];
        for (y, row) in restored.chunks_exact(size).take(size).enumerate() {
            plane_samples[start + y * plane.stride..][..size].copy_from_slice(row);
        }
        Ok(())
    }

    pub fn band(&mut self, index: usize) -> Result<&[u8], Error> {
        let Geometry {
            width,
            height,
            channels,
            bands,
            band_rows,
            ..
        } = self.plan.geometry;
        if index >= bands {
            return Err(Error::Geometry);
        }
        let first = index * band_rows;
        let rows = band_rows.min(height - first);
        for out_y in 0..rows {
            let y = first + out_y;
            for ((plane, data), line) in self
                .plan
                .planes
                .iter()
                .zip(&self.samples)
                .zip(&mut self.lines)
            {
                let tap = Tap::at(
                    y,
                    plane.height,
                    usize::from(plane.factors.vertical),
                    self.plan.max_vertical,
                );
                let top = source_row(
                    plane,
                    data,
                    &self.rows,
                    self.plan.slots,
                    usize::from(tap.first),
                )?;
                let bottom = if tap.weight == 0.0 {
                    top
                } else {
                    source_row(
                        plane,
                        data,
                        &self.rows,
                        self.plan.slots,
                        usize::from(tap.second),
                    )?
                };
                resample_line(&plane.horizontal, line, top, bottom, tap.weight);
            }
            let out = &mut self.output[out_y * width * channels..][..width * channels];
            match (channels, self.plan.color) {
                (1, _) => emit::<1>(out, &self.lines, Color::Direct),
                (2, _) => emit::<2>(out, &self.lines, Color::Direct),
                (3, Color::Ycbcr) => emit::<3>(out, &self.lines, Color::Ycbcr),
                (3, _) => emit::<3>(out, &self.lines, Color::Direct),
                (4, Color::Ycck) => emit::<4>(out, &self.lines, Color::Ycck),
                (4, Color::CmykInverted) => emit::<4>(out, &self.lines, Color::CmykInverted),
                _ => emit::<4>(out, &self.lines, Color::Direct),
            }
        }
        Ok(&self.output[..rows * width * channels])
    }
}

fn resample_line(
    taps: &[Tap],
    output: &mut [f32],
    top: &[f32],
    bottom: &[f32],
    bottom_weight: f32,
) {
    match (taps.is_empty(), bottom_weight == 0.0) {
        (true, true) => output.copy_from_slice(top),
        (true, false) => {
            for ((sample, &top), &bottom) in output.iter_mut().zip(top).zip(bottom) {
                *sample = top + (bottom - top) * bottom_weight;
            }
        }
        (false, true) => {
            for (sample, tap) in output.iter_mut().zip(taps) {
                *sample = tap.sample(top);
            }
        }
        (false, false) => {
            for (sample, tap) in output.iter_mut().zip(taps) {
                let a = tap.sample(top);
                let b = tap.sample(bottom);
                *sample = a + (b - a) * bottom_weight;
            }
        }
    }
}

#[inline]
fn emit<const CHANNELS: usize>(output: &mut [u8], lines: &[Vec<f32>], color: Color) {
    let lines: [&[f32]; CHANNELS] = std::array::from_fn(|channel| lines[channel].as_slice());
    for (x, pixel) in output.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
        let mut values = [0.0; 4];
        for (value, source) in values.iter_mut().zip(lines) {
            *value = source[x];
        }
        convert(color, &mut values);
        for (dest, value) in pixel.iter_mut().zip(values) {
            *dest = value.round().clamp(0.0, 255.0) as u8;
        }
    }
}

fn source_row<'a>(
    plane: &Plane,
    values: &'a [f32],
    rows: &[Option<usize>; 3],
    slots: usize,
    y: usize,
) -> Result<&'a [f32], Error> {
    let line = y / plane.rows_per_mcu;
    let slot = line % slots;
    if rows[slot] != Some(line) {
        return Err(Error::MissingLine);
    }
    let row = slot * plane.rows_per_mcu + y % plane.rows_per_mcu;
    Ok(&values[row * plane.stride..][..plane.width])
}

fn convert(color: Color, values: &mut [f32; 4]) {
    match color {
        Color::Direct => return,
        Color::CmykInverted => {
            *values = values.map(|sample| 255.0 - sample);
            return;
        }
        Color::Ycck => values[3] = 255.0 - values[3],
        Color::Ycbcr => {}
    }
    let [level, blue, red, _] = *values;
    let blue = blue - 128.0;
    let red = red - 128.0;
    values[0] = level + 1.402 * red;
    values[1] = level - 0.344_136 * blue - 0.714_136 * red;
    values[2] = level + 1.772 * blue;
}

#[derive(Debug)]
pub struct InverseDct {
    basis_transposed: [[f32; 8]; 8],
    basis: [[f32; 8]; 8],
    size: usize,
    max: f32,
    centre: f32,
}

impl InverseDct {
    /// Construct a block transform. Input coefficients and quantizers are in zigzag order.
    pub fn new(size: usize, precision: u8) -> Result<Self, Error> {
        if !matches!(size, 1 | 2 | 4 | 8) || !(2..=16).contains(&precision) {
            return Err(Error::Geometry);
        }
        let basis = std::array::from_fn(|x| {
            std::array::from_fn(|frequency| {
                let theta = (2 * x + 1) as f32 * frequency as f32 * core::f32::consts::PI
                    / (2 * size) as f32;
                let coefficient = if frequency == 0 {
                    core::f32::consts::FRAC_1_SQRT_2
                } else {
                    1.0
                };
                coefficient * 0.5 * theta.cos()
            })
        });
        let levels = 1u32 << precision;
        let basis_transposed = std::array::from_fn(|u| std::array::from_fn(|x| basis[x][u]));
        Ok(Self {
            basis_transposed,
            basis,
            size,
            max: (levels - 1) as f32,
            centre: (levels / 2) as f32,
        })
    }

    /// Write one square block in row order, retaining sample fractions for interpolation.
    pub fn block(&self, coefficients: &[i32; 64], quantizers: &[u16; 64], output: &mut [f32; 64]) {
        idct_block(self, coefficients, quantizers, output);
    }
}

fn idct_block(
    transform: &InverseDct,
    coefficients: &[i32; 64],
    quantizers: &[u16; 64],
    output: &mut [f32; 64],
) {
    if transform.size == 1
        || coefficients[1..]
            .iter()
            .all(|&coefficient| coefficient == 0)
    {
        let dc = transform.centre + coefficients[0] as f32 * f32::from(quantizers[0]) * 0.125;
        output[..transform.size * transform.size].fill(dc.clamp(0.0, transform.max));
        return;
    }
    match transform.size {
        2 => block_with_size::<2>(transform, coefficients, quantizers, output),
        4 => block_with_size::<4>(transform, coefficients, quantizers, output),
        _ => block_with_size::<8>(transform, coefficients, quantizers, output),
    }
}

fn block_with_size<const N: usize>(
    transform: &InverseDct,
    coefficients: &[i32; 64],
    quantizers: &[u16; 64],
    output: &mut [f32; 64],
) {
    let mut dequantized = [[0.0; N]; N];
    let mut used = [0; N];
    for ((&at, &coefficient), &quantizer) in ZIGZAG.iter().zip(coefficients).zip(quantizers) {
        let (v, u) = (at / 8, at % 8);
        if coefficient != 0 && u < N && v < N {
            dequantized[v][u] = coefficient as f32 * f32::from(quantizer);
            used[v] = used[v].max(u + 1);
        }
    }

    let mut horizontal = [[0.0; N]; N];
    for ((row, source), count) in horizontal.iter_mut().zip(dequantized).zip(used) {
        for (coefficient, frequency) in source.iter().zip(&transform.basis_transposed).take(count) {
            for (value, kernel) in row.iter_mut().zip(frequency) {
                *value += coefficient * kernel;
            }
        }
    }

    for (row, kernel) in output
        .as_chunks_mut::<N>()
        .0
        .iter_mut()
        .zip(&transform.basis)
        .take(N)
    {
        let mut values = [0.0; N];
        for ((source, coefficient), count) in horizontal.iter().zip(kernel).zip(used) {
            if count != 0 {
                for (value, sample) in values.iter_mut().zip(source) {
                    *value += sample * coefficient;
                }
            }
        }
        for (sample, value) in row.iter_mut().zip(values) {
            *sample = (transform.centre + value).clamp(0.0, transform.max);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(horizontal: u8, vertical: u8) -> Component {
        Component {
            horizontal,
            vertical,
            quantization: [1; 64],
        }
    }

    #[test]
    fn one_component_uses_one_block_mcus_at_every_scale() {
        for shrink in 0..=3 {
            let plan =
                Plan::new((10, 13), shrink, &[component(2, 3)], Color::Direct, 32768).unwrap();
            assert_eq!(plan.geometry.mcu_columns, 2);
            let mut rows = plan.reader().unwrap();
            rows.begin(0).unwrap();
            rows.begin(1).unwrap();
            let mut coefficients = [0; 64];
            coefficients[0] = 80;
            rows.block(1, 0, 0, 0, &coefficients).unwrap();
            let out = rows.band(1).unwrap();
            assert_eq!(
                out.len(),
                5usize.div_ceil(1 << shrink) * 10usize.div_ceil(1 << shrink)
            );
            assert_eq!(out[0], 138);
            assert_eq!(out[plan.geometry.width - 1], 128);
        }
    }

    #[test]
    fn chroma_interpolates_between_mcu_rows_and_seek_requires_a_halo() {
        let plan = Plan::new(
            (23, 35),
            0,
            &[component(2, 2), component(1, 1), component(1, 1)],
            Color::Direct,
            64 << 10,
        )
        .unwrap();
        assert!(plan.halo());
        let mut rows = plan.reader().unwrap();
        rows.begin(0).unwrap();
        assert_eq!(rows.band(0), Err(Error::MissingLine));
        rows.begin(1).unwrap();
        let mut dc = [0; 64];
        dc[0] = 80;
        for x in 0..2 {
            rows.block(1, x, 1, 0, &dc).unwrap();
        }
        let top = rows.band(0).unwrap();
        assert_eq!(&top[..3], &[128, 128, 128]);
        assert_eq!(&top[15 * 23 * 3..][..3], &[128, 131, 128]);
        rows.begin(2).unwrap();
        let mid = rows.band(1).unwrap();
        assert_eq!(&mid[..3], &[128, 136, 128]);
        let last = rows.band(2).unwrap();
        assert_eq!(last.len(), 3 * 23 * 3);
    }

    #[test]
    fn cap_scales_with_width_and_mcu_height() {
        let component = [component(1, 1)];
        let first = Plan::new((4096, 32), 0, &component, Color::Direct, 256 << 10).unwrap();
        let second = Plan::new((4096, 65000), 0, &component, Color::Direct, 256 << 10).unwrap();
        assert_eq!(first.reader_bytes(), second.reader_bytes());
        let bytes = first.reader_bytes() + first.map_bytes();
        assert!(matches!(
            Plan::new((4096, 32), 0, &component, Color::Direct, bytes - 1),
            Err(Error::Memory)
        ));
        assert!(Plan::new((4096, 32), 0, &component, Color::Direct, bytes).is_ok());
    }
}
