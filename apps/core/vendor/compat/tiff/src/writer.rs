//! Serialize TIFF directories and their already encoded strip or tile data.
use std::{borrow::Cow, collections::BTreeMap};

use crate::{ByteOrder, TiffError, Value};

#[derive(Clone, Debug, PartialEq)]
pub enum ImageData {
    Strips {
        rows_per_strip: u32,
        strips: Vec<Vec<u8>>,
    },
    Tiles {
        tile_width: u32,
        tile_height: u32,
        tiles: Vec<Vec<u8>>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IfdBuilder {
    pub entries: BTreeMap<u16, Value>,
    pub sub_ifds: Vec<IfdBuilder>,
    pub children: BTreeMap<u16, IfdBuilder>,
    pub image: Option<ImageData>,
}

impl IfdBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, tag: u16, value: Value) -> &mut Self {
        self.entries.insert(tag, value);
        self
    }

    pub fn with(mut self, tag: u16, value: Value) -> Self {
        self.set(tag, value);
        self
    }

    pub fn set_child(&mut self, tag: u16, child: Self) -> &mut Self {
        self.children.insert(tag, child);
        self
    }

    pub fn add_sub_ifd(&mut self, sub: Self) -> &mut Self {
        self.sub_ifds.push(sub);
        self
    }

    pub fn set_image(&mut self, image: ImageData) -> &mut Self {
        self.image = Some(image);
        self
    }
}

type Result<T> = std::result::Result<T, TiffError>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TiffWriter {
    pub order: ByteOrder,
    pub bigtiff: bool,
}

impl TiffWriter {
    pub fn new(order: ByteOrder, bigtiff: bool) -> Self {
        Self { order, bigtiff }
    }

    pub fn write(&self, chain: &[IfdBuilder]) -> Result<Vec<u8>> {
        if chain.is_empty() {
            return Err(TiffError::Invalid(
                "expected at least one TIFF directory".into(),
            ));
        }
        let mut bytes = match self.order {
            ByteOrder::Little => b"II".to_vec(),
            ByteOrder::Big => b"MM".to_vec(),
        };
        self.order
            .put_u16(&mut bytes, if self.bigtiff { 43 } else { 42 });
        if self.bigtiff {
            self.order.put_u16(&mut bytes, 8);
            self.order.put_u16(&mut bytes, 0);
        }
        let mut previous = bytes.len();
        bytes.resize(previous + self.width(), 0);
        let mut writer = Document {
            format: *self,
            bytes,
        };
        for directory in chain {
            let (start, next) = writer.directory(directory, 0)?;
            let mut pointer = Vec::new();
            writer.word(&mut pointer, start)?;
            writer.bytes[previous..previous + pointer.len()].copy_from_slice(&pointer);
            previous = next;
        }
        Ok(writer.bytes)
    }

    const fn width(self) -> usize {
        if self.bigtiff { 8 } else { 4 }
    }
}

struct Document {
    format: TiffWriter,
    bytes: Vec<u8>,
}

impl Document {
    fn append(&mut self, data: &[u8]) -> Result<u64> {
        let align = if self.format.bigtiff { 8 } else { 2 };
        let start = self
            .bytes
            .len()
            .checked_next_multiple_of(align)
            .ok_or(TiffError::Limit("TIFF output size"))?;
        let end = start
            .checked_add(data.len())
            .ok_or(TiffError::Limit("TIFF output size"))?;
        if !self.format.bigtiff {
            classic(end as u64)?;
        }
        self.bytes
            .try_reserve(end - self.bytes.len())
            .map_err(|_| TiffError::Limit("TIFF output allocation"))?;
        self.bytes.resize(start, 0);
        self.bytes.extend_from_slice(data);
        Ok(start as u64)
    }

    fn word(&self, out: &mut Vec<u8>, value: u64) -> Result<()> {
        if self.format.bigtiff {
            self.format.order.put_u64(out, value);
        } else {
            self.format.order.put_u32(out, classic(value)?);
        }
        Ok(())
    }

    fn offsets(&self, values: Vec<u64>, directories: bool) -> Result<Value> {
        Ok(if self.format.bigtiff {
            if directories {
                Value::Ifd8(values)
            } else {
                Value::Long8(values)
            }
        } else {
            let values = values.into_iter().map(classic).collect::<Result<_>>()?;
            if directories {
                Value::Ifd(values)
            } else {
                Value::Long(values)
            }
        })
    }

    fn directory(&mut self, directory: &IfdBuilder, depth: usize) -> Result<(u64, usize)> {
        if depth >= 64 {
            return Err(TiffError::Limit("TIFF directory depth"));
        }
        let mut fields: BTreeMap<_, _> = directory
            .entries
            .iter()
            .map(|(&tag, value)| (tag, Cow::Borrowed(value)))
            .collect();
        let mut insert = |tag, value| fields.insert(tag, Cow::Owned(value));
        for (&tag, child) in &directory.children {
            let child_offset = self.directory(child, depth + 1)?.0;
            insert(tag, self.offsets(vec![child_offset], true)?);
        }
        if !directory.sub_ifds.is_empty() {
            let positions = directory
                .sub_ifds
                .iter()
                .map(|child| self.directory(child, depth + 1).map(|found| found.0))
                .collect::<Result<_>>()?;
            insert(330, self.offsets(positions, true)?);
        }
        if let Some(image) = &directory.image {
            let (chunks, offset_tag, count_tag) = match image {
                ImageData::Strips {
                    rows_per_strip,
                    strips,
                } => {
                    insert(278, Value::Long(vec![*rows_per_strip]));
                    (strips, 273, 279)
                }
                ImageData::Tiles {
                    tile_width,
                    tile_height,
                    tiles,
                } => {
                    insert(322, Value::Long(vec![*tile_width]));
                    insert(323, Value::Long(vec![*tile_height]));
                    (tiles, 324, 325)
                }
            };
            let positions = chunks
                .iter()
                .map(|data| self.append(data))
                .collect::<Result<_>>()?;
            let lengths = chunks.iter().map(|data| data.len() as u64).collect();
            insert(offset_tag, self.offsets(positions, false)?);
            insert(count_tag, self.offsets(lengths, false)?);
        }
        let order = self.format.order;
        let width = self.format.width();
        let mut record = Vec::new();
        if self.format.bigtiff {
            order.put_u64(&mut record, fields.len() as u64);
        } else {
            order.put_u16(
                &mut record,
                u16::try_from(fields.len())
                    .map_err(|_| TiffError::Limit("Classic TIFF entry count"))?,
            );
        }
        for (tag, value) in fields {
            order.put_u16(&mut record, tag);
            order.put_u16(&mut record, value.field_type() as u16);
            self.word(&mut record, value.count() as u64)?;
            let payload = encode(order, &value);
            if payload.len() <= width {
                record.extend_from_slice(&payload);
                record.resize(record.len() + width - payload.len(), 0);
            } else {
                let position = self.append(&payload)?;
                self.word(&mut record, position)?;
            }
        }
        let next_slot = record.len();
        record.resize(next_slot + width, 0);
        let position = self.append(&record)?;
        Ok((position, position as usize + next_slot))
    }
}

fn classic(value: u64) -> Result<u32> {
    u32::try_from(value).map_err(|_| TiffError::Limit("Classic TIFF output exceeds 32-bit offsets"))
}

pub fn encode(order: ByteOrder, value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    match value {
        Value::Byte(v) | Value::Undefined(v) => out.extend_from_slice(v),
        Value::Ascii(v) => {
            out.extend_from_slice(v.as_bytes());
            out.push(0);
        }
        Value::SByte(v) => out.extend(v.iter().map(|&n| n as u8)),
        Value::Short(v) => v.iter().for_each(|&n| order.put_u16(&mut out, n)),
        Value::SShort(v) => v.iter().for_each(|&n| order.put_u16(&mut out, n as u16)),
        Value::Long(v) | Value::Ifd(v) => v.iter().for_each(|&n| order.put_u32(&mut out, n)),
        Value::SLong(v) => v.iter().for_each(|&n| order.put_u32(&mut out, n as u32)),
        Value::Long8(v) | Value::Ifd8(v) => v.iter().for_each(|&n| order.put_u64(&mut out, n)),
        Value::SLong8(v) => v.iter().for_each(|&n| order.put_u64(&mut out, n as u64)),
        Value::Rational(v) => v.iter().for_each(|&(n, d)| {
            order.put_u32(&mut out, n);
            order.put_u32(&mut out, d);
        }),
        Value::SRational(v) => v.iter().for_each(|&(n, d)| {
            order.put_u32(&mut out, n as u32);
            order.put_u32(&mut out, d as u32);
        }),
        Value::Float(v) => v.iter().for_each(|n| order.put_u32(&mut out, n.to_bits())),
        Value::Double(v) => v.iter().for_each(|n| order.put_u64(&mut out, n.to_bits())),
    }
    out
}

fn fraction(value: f64, min: f64, max: f64) -> (f64, u32) {
    if !value.is_finite() {
        return (0.0, 1);
    }
    let mut approximate = (value.round().clamp(min, max), 1);
    // Prefer the first decimal scale that retains the supplied value.
    // If none of them is exact, keep the finest representable approximation.
    for denominator in [1, 10, 100, 1_000, 10_000, 100_000, 1_000_000] {
        let scaled = value * f64::from(denominator);
        let integer = scaled.round();
        if !(min..=max).contains(&integer) {
            break;
        }
        approximate = (integer, denominator);
        if (scaled - integer).abs() < 1e-9 {
            break;
        }
    }
    approximate
}

pub fn rational(value: f64) -> (u32, u32) {
    if value <= 0.0 {
        return (0, 1);
    }
    let (n, d) = fraction(value, 0.0, f64::from(u32::MAX));
    (n as u32, d)
}

pub fn srational(value: f64) -> (i32, i32) {
    let (n, d) = fraction(value, f64::from(i32::MIN), f64::from(i32::MAX));
    (n as i32, d as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tiff, tags};

    #[test]
    fn chained_directories_nested_exif_and_strip_offsets_survive_each_wire_format() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            for big in [false, true] {
                let description = Value::Ascii("Survey photograph".into());
                let mut page = IfdBuilder::new().with(270, description.clone());
                page.set_child(
                    tags::EXIF_IFD,
                    IfdBuilder::new().with(33434, Value::Rational(vec![(1, 12800)])),
                );
                page.add_sub_ifd(IfdBuilder::new().with(256, Value::Long(vec![19])));
                page.set_image(ImageData::Strips {
                    rows_per_strip: 1,
                    strips: vec![vec![9, 2], vec![4, 3]],
                });

                let file = TiffWriter::new(order, big)
                    .write(&[page, IfdBuilder::new().with(256, Value::Short(vec![23]))])
                    .unwrap();
                let parsed = Tiff::parse(&file).unwrap();
                assert_eq!((parsed.order, parsed.bigtiff), (order, big));
                let [first, next] = &parsed.ifds[..] else {
                    panic!("expected two pages")
                };
                assert_eq!(first.value(270), Some(&description));
                assert_eq!(next.u32(256), Some(23));
                assert_eq!(first.sub_ifds[0].u32(256), Some(19));
                assert_eq!(
                    parsed.exif().unwrap().value(33434),
                    Some(&Value::Rational(vec![(1, 12800)]))
                );
                let positions = first.u64s(273).unwrap();
                let strips = positions
                    .into_iter()
                    .map(|offset| &file[offset as usize..offset as usize + 2])
                    .collect::<Vec<_>>();
                assert_eq!(strips, [&[9, 2], &[4, 3]]);
            }
        }
    }

    #[test]
    fn decimal_rationals_preserve_scale_sign_and_saturation() {
        assert_eq!(rational(0.1), (1, 10));
        assert_eq!(rational(1.0 / 12800.0), (78, 1_000_000));
        assert_eq!(rational(1.000000001), (1_000_000, 1_000_000));
        assert_eq!(srational(-1.25), (-125, 100));
        assert_eq!(srational(-1e10), (i32::MIN, 1));
        assert_eq!(rational(f64::NAN), (0, 1));
    }
}
