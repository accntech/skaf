//! TIFF metadata and image-directory compatibility for Skaf.
#![forbid(unsafe_code)]

pub mod image;
pub mod makernote;
#[cfg(feature = "plain-rgba16")]
pub mod plain;
mod reader;
pub mod tags;
pub mod writer;

pub use reader::{
    DirectoryEntries, EntrySpan, ParseOptions, decode_value, directory_entries, entry_span,
    parse_ifd_at,
};
pub use writer::{IfdBuilder, ImageData, TiffWriter};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TiffError {
    NotTiff,
    Truncated(u64),
    Invalid(String),
    Limit(&'static str),
    MissingTag(u16),
}
impl std::fmt::Display for TiffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotTiff => f.write_str("not a TIFF stream (bad header)"),
            Self::Truncated(offset) => write!(f, "data truncated at offset {offset}"),
            Self::Invalid(message) => write!(f, "invalid TIFF structure: {message}"),
            Self::Limit(name) => write!(f, "resource limit exceeded: {name}"),
            Self::MissingTag(tag) => write!(f, "missing required tag {tag}"),
        }
    }
}
impl std::error::Error for TiffError {}
pub type Result<T> = std::result::Result<T, TiffError>;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ByteOrder {
    #[default]
    Little,
    Big,
}
macro_rules! byte_order {
    ($t:ident, $n:literal, $read:ident, $write:ident) => {
        impl ByteOrder {
            pub fn $t(self, bytes: [u8; $n]) -> $t {
                match self {
                    Self::Little => <$t>::from_le_bytes(bytes),
                    Self::Big => <$t>::from_be_bytes(bytes),
                }
            }
            pub fn $read(self, data: &[u8], offset: usize) -> Option<$t> {
                let source = data.get(offset..offset.checked_add($n)?)?;
                Some(self.$t(source.try_into().ok()?))
            }
            pub fn $write(self, out: &mut Vec<u8>, value: $t) {
                let bytes = match self {
                    Self::Little => value.to_le_bytes(),
                    Self::Big => value.to_be_bytes(),
                };
                out.extend(bytes);
            }
        }
    };
}
byte_order!(u16, 2, read_u16, put_u16);
byte_order!(u32, 4, read_u32, put_u32);
byte_order!(u64, 8, read_u64, put_u64);

macro_rules! fields {
    ($($kind:ident = $code:literal, $width:literal, $storage:ty);+ $(;)?) => {
        #[repr(u16)]
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum FieldType {$($kind=$code,)+}
        impl FieldType {
            pub fn from_u16(code: u16) -> Option<Self> {
                match code {$($code=>Some(Self::$kind),)+ _=>None}
            }
            pub fn size(self) -> usize {
                match self { $(Self::$kind=>$width,)+ }
            }
        }
        #[derive(Clone, Debug, PartialEq)]
        pub enum Value {$($kind($storage),)+}
        impl Value {
            pub fn field_type(&self) -> FieldType {
                match self { $(Self::$kind(_)=>FieldType::$kind,)+ }
            }
            pub fn count(&self) -> usize {
                let size = match self { $(Self::$kind(values)=>values.len(),)+ };
                size + usize::from(matches!(self, Self::Ascii(_)))
            }
        }
    }
}
fields! {
    Byte=1,1,Vec<u8>;
    Ascii=2,1,String;
    Short=3,2,Vec<u16>;
    Long=4,4,Vec<u32>;
    Rational=5,8,Vec<(u32,u32)>;
    SByte=6,1,Vec<i8>;
    Undefined=7,1,Vec<u8>;
    SShort=8,2,Vec<i16>;
    SLong=9,4,Vec<i32>;
    SRational=10,8,Vec<(i32,i32)>;
    Float=11,4,Vec<f32>;
    Double=12,8,Vec<f64>;
    Ifd=13,4,Vec<u32>;
    Long8=16,8,Vec<u64>;
    SLong8=17,8,Vec<i64>;
    Ifd8=18,8,Vec<u64>;
}

impl Value {
    pub fn get_u64(&self, index: usize) -> Option<u64> {
        let value = match self {
            Self::Byte(v) | Self::Undefined(v) => u64::from(*v.get(index)?),
            Self::Short(v) => u64::from(*v.get(index)?),
            Self::Long(v) | Self::Ifd(v) => u64::from(*v.get(index)?),
            Self::Long8(v) | Self::Ifd8(v) => *v.get(index)?,
            _ => u64::try_from(self.signed(index)?).ok()?,
        };
        Some(value)
    }
    fn signed(&self, index: usize) -> Option<i64> {
        Some(match self {
            Self::SByte(v) => i64::from(*v.get(index)?),
            Self::SShort(v) => i64::from(*v.get(index)?),
            Self::SLong(v) => i64::from(*v.get(index)?),
            Self::SLong8(v) => *v.get(index)?,
            _ => return None,
        })
    }
    pub fn get_i64(&self, index: usize) -> Option<i64> {
        self.signed(index)
            .or_else(|| i64::try_from(self.get_u64(index)?).ok())
    }
    pub fn get_f64(&self, index: usize) -> Option<f64> {
        fn ratio(num: f64, den: f64) -> Option<f64> {
            (den != 0.0).then(|| num / den)
        }
        match self {
            Self::Rational(v) => {
                let &(num, den) = v.get(index)?;
                ratio(f64::from(num), f64::from(den))
            }
            Self::SRational(v) => {
                let &(num, den) = v.get(index)?;
                ratio(f64::from(num), f64::from(den))
            }
            Self::Float(v) => v.get(index).map(|&f| f64::from(f)),
            Self::Double(v) => v.get(index).copied(),
            _ => self
                .signed(index)
                .map(|x| x as f64)
                .or_else(|| self.get_u64(index).map(|x| x as f64)),
        }
    }
    pub fn to_u64_vec(&self) -> Vec<u64> {
        (0..self.count()).map_while(|i| self.get_u64(i)).collect()
    }
    pub fn to_f64_vec(&self) -> Vec<f64> {
        if matches!(self, Self::Ascii(_)) {
            return Vec::new();
        }
        (0..self.count())
            .map(|i| self.get_f64(i).unwrap_or_default())
            .collect()
    }
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Byte(bytes) | Self::Undefined(bytes) => Some(bytes),
            Self::Ascii(text) => text.as_bytes().split(|&byte| byte == 0).next(),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<String> {
        let first = self.as_bytes()?.split(|&byte| byte == 0).next()?;
        Some(String::from_utf8_lossy(first).trim_end().to_owned())
    }
    pub fn as_strings(&self) -> Vec<String> {
        match self {
            Self::Ascii(text) => text
                .split('\0')
                .map(str::trim_end)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            _ => self
                .as_str()
                .filter(|s| !s.is_empty())
                .into_iter()
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub tag: u16,
    pub value: Value,
    pub offset: u64,
}
impl Entry {
    pub fn field_type(&self) -> FieldType {
        self.value.field_type()
    }
    pub fn count(&self) -> usize {
        self.value.count()
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ifd {
    pub offset: u64,
    pub entries: Vec<Entry>,
    pub sub_ifds: Vec<Ifd>,
    pub exif: Option<Box<Ifd>>,
    pub gps: Option<Box<Ifd>>,
    pub interop: Option<Box<Ifd>>,
}
impl Ifd {
    pub fn get(&self, tag: u16) -> Option<&Entry> {
        let index = self
            .entries
            .binary_search_by_key(&tag, |entry| entry.tag)
            .ok()?;
        self.entries.get(index)
    }
    pub fn contains(&self, tag: u16) -> bool {
        self.get(tag).is_some()
    }
    pub fn value(&self, tag: u16) -> Option<&Value> {
        Some(&self.get(tag)?.value)
    }
    pub fn u16(&self, tag: u16) -> Option<u16> {
        Some(u16::try_from(self.u64(tag)?).unwrap_or(u16::MAX))
    }
    pub fn u32(&self, tag: u16) -> Option<u32> {
        Some(u32::try_from(self.u64(tag)?).unwrap_or(u32::MAX))
    }
    pub fn u64(&self, tag: u16) -> Option<u64> {
        self.value(tag)?.get_u64(0)
    }
    pub fn i64(&self, tag: u16) -> Option<i64> {
        self.value(tag)?.get_i64(0)
    }
    pub fn f64(&self, tag: u16) -> Option<f64> {
        self.value(tag)?.get_f64(0)
    }
    pub fn f64s(&self, tag: u16) -> Option<Vec<f64>> {
        Some(self.value(tag)?.to_f64_vec())
    }
    pub fn u64s(&self, tag: u16) -> Option<Vec<u64>> {
        Some(self.value(tag)?.to_u64_vec())
    }
    pub fn string(&self, tag: u16) -> Option<String> {
        self.value(tag)?.as_str().filter(|text| !text.is_empty())
    }
    pub fn bytes(&self, tag: u16) -> Option<&[u8]> {
        self.value(tag)?.as_bytes()
    }
    pub fn image(&self) -> Result<image::ImageInfo> {
        image::ImageInfo::from_ifd(self)
    }
    pub fn walk(&self) -> Vec<&Ifd> {
        let mut dirs = Vec::new();
        let mut todo = vec![self];
        while let Some(current) = todo.pop() {
            dirs.push(current);
            todo.extend(current.interop.as_deref());
            todo.extend(current.gps.as_deref());
            todo.extend(current.exif.as_deref());
            todo.extend(current.sub_ifds.iter().rev());
        }
        dirs
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tiff {
    pub order: ByteOrder,
    pub bigtiff: bool,
    pub ifds: Vec<Ifd>,
}
impl Tiff {
    pub fn parse(data: &[u8]) -> Result<Self> {
        Self::parse_with(data, &ParseOptions::default())
    }
    pub fn parse_with(data: &[u8], options: &ParseOptions) -> Result<Self> {
        Ok(Self::parse_with_status(data, options)?.0)
    }
    pub fn parse_with_status(data: &[u8], options: &ParseOptions) -> Result<(Self, bool)> {
        reader::read(data, options)
    }
    pub fn sniff(data: &[u8]) -> Option<(ByteOrder, bool)> {
        reader::header(data, true)
            .ok()
            .map(|(order, big, _)| (order, big))
    }
    pub fn all_ifds(&self) -> Vec<&Ifd> {
        self.ifds.iter().flat_map(Ifd::walk).collect()
    }
    pub fn exif(&self) -> Option<&Ifd> {
        self.all_ifds().into_iter().find_map(|d| d.exif.as_deref())
    }
    pub fn gps(&self) -> Option<&Ifd> {
        self.all_ifds().into_iter().find_map(|d| d.gps.as_deref())
    }
    pub fn find(&self, tag: u16) -> Option<&Entry> {
        self.ifds
            .first()
            .and_then(|d| d.get(tag))
            .or_else(|| self.exif().and_then(|d| d.get(tag)))
            .or_else(|| self.all_ifds().into_iter().find_map(|d| d.get(tag)))
    }
}
