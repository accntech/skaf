//! Image layout derived from TIFF directory tags.
use crate::{Ifd, Result, TiffError, tags};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Strips { rows_per_strip: u32 },
    Tiles { tile_width: u32, tile_height: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub bits_per_sample: Vec<u16>,
    pub samples_per_pixel: u16,
    pub compression: u16,
    pub photometric: u16,
    pub planar: u16,
    pub predictor: u16,
    pub sample_format: u16,
    pub new_subfile_type: u32,
    pub layout: Layout,
    pub offsets: Vec<u64>,
    pub byte_counts: Vec<u64>,
}

impl ImageInfo {
    pub fn from_ifd(dir: &Ifd) -> Result<Self> {
        let require = |tag| dir.u32(tag).ok_or(TiffError::MissingTag(tag));
        let width = require(tags::IMAGE_WIDTH)?;
        let height = require(tags::IMAGE_LENGTH)?;
        if width == 0 || height == 0 {
            return Err(TiffError::Invalid("zero image dimension".into()));
        }

        let mut bits_per_sample = dir
            .u64s(tags::BITS_PER_SAMPLE)
            .unwrap_or_default()
            .into_iter()
            .map(|value| u16::try_from(value).unwrap_or(u16::MAX))
            .collect::<Vec<_>>();
        if bits_per_sample.is_empty() {
            bits_per_sample.push(1);
        }
        let lists = |tile, strip| {
            dir.u64s(tile)
                .or_else(|| dir.u64s(strip))
                .ok_or(TiffError::MissingTag(tile))
        };
        let (layout, offsets, byte_counts) = match dir.u32(tags::TILE_WIDTH) {
            Some(tile_width) => {
                let tile_height = require(tags::TILE_LENGTH)?;
                if tile_width == 0 || tile_height == 0 {
                    return Err(TiffError::Invalid("zero tile size".into()));
                }
                (
                    Layout::Tiles {
                        tile_width,
                        tile_height,
                    },
                    lists(tags::TILE_OFFSETS, tags::STRIP_OFFSETS)?,
                    lists(tags::TILE_BYTE_COUNTS, tags::STRIP_BYTE_COUNTS)?,
                )
            }
            None => (
                Layout::Strips {
                    rows_per_strip: dir
                        .u32(tags::ROWS_PER_STRIP)
                        .unwrap_or(height)
                        .clamp(1, height),
                },
                dir.u64s(tags::STRIP_OFFSETS)
                    .ok_or(TiffError::MissingTag(tags::STRIP_OFFSETS))?,
                dir.u64s(tags::STRIP_BYTE_COUNTS).unwrap_or_default(),
            ),
        };

        Ok(Self {
            width,
            height,
            bits_per_sample,
            layout,
            offsets,
            byte_counts,
            samples_per_pixel: dir.u16(tags::SAMPLES_PER_PIXEL).unwrap_or(1).max(1),
            compression: dir.u16(tags::COMPRESSION).unwrap_or(1),
            photometric: dir.u16(tags::PHOTOMETRIC).unwrap_or(1),
            planar: dir.u16(tags::PLANAR_CONFIGURATION).unwrap_or(1),
            predictor: dir.u16(tags::PREDICTOR).unwrap_or(1),
            sample_format: dir.u16(tags::SAMPLE_FORMAT).unwrap_or(1),
            new_subfile_type: dir.u32(tags::NEW_SUBFILE_TYPE).unwrap_or_default(),
        })
    }
}
