//! DDS containers and BC1 through BC5 textures for Skaf image codecs.
//! Format reference: https://learn.microsoft.com/windows/win32/direct3ddds/dx-graphics-dds-pguide
mod block;
mod decode;
mod encode;

pub use decode::{DEFAULT_MAX_DECODE_BYTES, Texture, has_additional_images};
pub use encode::{encode, encode16};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Gray,
    GrayA,
    Rgb,
    Rgba,
}

impl Layout {
    pub const fn channels(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::GrayA => 2,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DdsError {
    Malformed(String),
    Unsupported(String),
    Encode(String),
    Alloc(usize),
    LimitExceeded { required: usize, limit: u64 },
    Truncated(String),
}

impl fmt::Display for DdsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "invalid DDS header ({reason})"),
            Self::Unsupported(reason) => write!(f, "unsupported DDS format ({reason})"),
            Self::Truncated(reason) => write!(f, "incomplete DDS payload ({reason})"),
            Self::Encode(reason) => write!(f, "could not encode DDS ({reason})"),
            Self::Alloc(bytes) => write!(f, "could not reserve {bytes} bytes for DDS"),
            Self::LimitExceeded { required, limit } => write!(
                f,
                "DDS output needs {required} bytes. The limit is {limit}."
            ),
        }
    }
}

impl std::error::Error for DdsError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum DdsCompression {
    #[default]
    None,
    Bc1,
    Bc2,
    Bc3,
    Bc4,
    Bc5,
}

impl DdsCompression {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Bc1,
        Self::Bc2,
        Self::Bc3,
        Self::Bc4,
        Self::Bc5,
    ];

    const fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::None => ("none", "none"),
            Self::Bc1 => ("bc1", "dxt1"),
            Self::Bc2 => ("bc2", "dxt3"),
            Self::Bc3 => ("bc3", "dxt5"),
            Self::Bc4 => ("bc4", "ati1"),
            Self::Bc5 => ("bc5", "ati2"),
        }
    }

    pub const fn name(self) -> &'static str {
        self.names().0
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| {
            let (canonical, legacy) = kind.names();
            name.eq_ignore_ascii_case(canonical) || name.eq_ignore_ascii_case(legacy)
        })
    }

    pub const fn layout(self) -> Option<Layout> {
        match self {
            Self::None => None,
            Self::Bc4 => Some(Layout::Gray),
            Self::Bc5 => Some(Layout::Rgb),
            _ => Some(Layout::Rgba),
        }
    }

    pub const fn block_bytes(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Bc1 | Self::Bc4 => Some(8),
            Self::Bc2 | Self::Bc3 | Self::Bc5 => Some(16),
        }
    }

    pub const fn is_block(self) -> bool {
        self.block_bytes().is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DdsOptions {
    pub compression: DdsCompression,
    pub mipmaps: bool,
}
