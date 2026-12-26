use image::ImageFormat;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Copy)]
pub(super) struct Header {
    pub width: u32,
    pub height: u32,
    pub bytes_per_pixel: u64,
    pub alpha: bool,
    pub scratch: u64,
    pub inks: bool,
    pub adobe: bool,
}

impl Header {
    pub fn new(width: u32, height: u32, bytes_per_pixel: u64, alpha: bool) -> Self {
        Self { width, height, bytes_per_pixel, alpha, scratch: 0, inks: false, adobe: false }
    }
}

pub(super) fn detect(data: &[u8]) -> Option<ImageFormat> {
    Some(match data {
        [0xff, 0xd8, ..] => ImageFormat::Jpeg,
        [b'B', b'M', ..] => ImageFormat::Bmp,
        _ if data.starts_with(PNG) => ImageFormat::Png,
        _ if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") => ImageFormat::Gif,
        _ if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") => ImageFormat::WebP,
        _ if matches!(data.get(..4)?, b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+") => ImageFormat::Tiff,
        _ => return None,
    })
}

pub(super) fn read(data: &[u8], format: ImageFormat) -> Option<Header> {
    match format {
        ImageFormat::Png => png(data),
        ImageFormat::Jpeg => jpeg(data),
        ImageFormat::Gif => gif(data),
        ImageFormat::WebP => webp(data),
        ImageFormat::Bmp => super::dib::bmp_header(data),
        ImageFormat::Tiff => tiff(data)?.header(),
        _ => None,
    }
}

fn png(data: &[u8]) -> Option<Header> {
    if !data.starts_with(PNG) || data.get(8..16)? != b"\0\0\0\rIHDR" {
        return None;
    }
    let w = u32::from_be_bytes(*data.get(16..)?.first_chunk()?);
    let h = u32::from_be_bytes(*data.get(20..)?.first_chunk()?);
    if !(1..=i32::MAX as u32).contains(&w) || !(1..=i32::MAX as u32).contains(&h) {
        return None;
    }
    let [depth, color, compression, filter, interlace] = *data.get(24..)?.first_chunk()?;
    if compression != 0 || filter != 0 || interlace > 1 {
        return None;
    }
    let channels = match (color, depth) {
        (0, 1 | 2 | 4 | 8 | 16) => 1,
        (2, 8 | 16) | (3, 1 | 2 | 4 | 8) => 3,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return None,
    };
    let mut transparent = false;
    let mut chunks = data.get(33..)?;
    for _ in 0..65_536 {
        let length = u32::from_be_bytes(*chunks.first_chunk()?) as usize;
        match chunks.get(4..8)? {
            b"IDAT" => {
                let alpha = transparent || matches!(color, 4 | 6);
                let channels = channels + u64::from(transparent && matches!(color, 0 | 2 | 3));
                return Some(Header::new(w, h, channels * if depth == 16 { 2 } else { 1 }, alpha));
            }
            b"tRNS" => transparent = true,
            b"IEND" => return None,
            _ => {}
        }
        chunks = chunks.get(12usize.checked_add(length)?..)?;
    }
    None
}

pub(super) fn webp_alpha(data: &[u8]) -> Option<bool> {
    if detect(data)? != ImageFormat::WebP {
        return None;
    }
    match data.get(12..16)? {
        b"VP8X" => Some(*data.get(20)? & 0x10 != 0),
        b"VP8L" if data.get(20) == Some(&0x2f) => Some(*data.get(24)? & 0x10 != 0),
        b"VP8 " => Some(false),
        _ => None,
    }
}

fn webp(data: &[u8]) -> Option<Header> {
    let (w, h) = match data.get(12..16)? {
        b"VP8X" => {
            let [a, b, c, d, e, f] = *data.get(24..)?.first_chunk()?;
            (u32::from_le_bytes([a, b, c, 0]) + 1, u32::from_le_bytes([d, e, f, 0]) + 1)
        }
        b"VP8L" if data.get(20) == Some(&0x2f) => {
            let flags = u32::from_le_bytes(*data.get(21..)?.first_chunk()?);
            ((flags & 0x3fff) + 1, ((flags >> 14) & 0x3fff) + 1)
        }
        b"VP8 " if data.get(23..26)? == [0x9d, 1, 0x2a] => {
            let w = u16::from_le_bytes(*data.get(26..)?.first_chunk()?);
            let h = u16::from_le_bytes(*data.get(28..)?.first_chunk()?);
            (u32::from(w & 0x3fff), u32::from(h & 0x3fff))
        }
        _ => return None,
    };
    Some(Header::new(w, h, 4, webp_alpha(data)?))
}

fn gif(data: &[u8]) -> Option<Header> {
    let w = u16::from_le_bytes(*data.get(6..)?.first_chunk()?).into();
    let h = u16::from_le_bytes(*data.get(8..)?.first_chunk()?).into();
    let packed = *data.get(10)?;
    let palette = if packed & 128 == 0 { 0 } else { 3 * (2usize << (packed & 7)) };
    let mut scan = data.get(13 + palette..)?;
    let mut alpha = false;
    while let [0x21, kind, rest @ ..] = scan {
        if *kind == 0xf9 && rest.first() == Some(&4) {
            alpha = rest.get(1)? & 1 != 0;
        }
        scan = rest;
        loop {
            let (&size, payload) = scan.split_first()?;
            scan = payload.get(usize::from(size)..)?;
            if size == 0 {
                break;
            }
        }
    }
    Some(Header::new(w, h, 4, alpha))
}

struct Frame<'a> {
    width: u32,
    height: u32,
    components: &'a [[u8; 3]],
    progressive: bool,
}

impl Frame<'_> {
    fn coefficient_bytes(&self) -> u64 {
        // For invalid sampling factors, bound both the raw and the normalized tables.
        self.coefficient_bytes_at(4).max(self.coefficient_bytes_at(15))
    }

    fn coefficient_bytes_at(&self, largest: u8) -> u64 {
        let blocks = |sample: u8| (u64::from((sample >> 4).clamp(1, largest)), u64::from((sample & 15).clamp(1, largest)));
        let (mut widest, mut tallest, mut total) = (1, 1, 0);
        for &[_, sample, _] in self.components {
            let (wide, tall) = blocks(sample);
            widest = widest.max(wide);
            tallest = tallest.max(tall);
            total += wide * tall;
        }
        u64::from(self.width).div_ceil(8 * widest) * u64::from(self.height).div_ceil(8 * tallest) * total * 128
    }
}

pub(super) fn jpeg(data: &[u8]) -> Option<Header> {
    let (result, held) = jpeg_markers(data);
    result.map(|mut header| {
        header.scratch = held;
        header
    })
}

pub(super) fn jpeg_markers(data: &[u8]) -> (Option<Header>, u64) {
    let Some(mut stream) = data.get(2..) else {
        return (None, 0);
    };
    let mut main = None;
    let mut last = None;
    let mut held = 0;
    let mut adobe = false;
    let mut complete = false;
    let mut damaged = false;
    while let Some(marker) = stream.iter().position(|&b| b == 0xff) {
        damaged |= marker != 0;
        stream = &stream[marker + 1..];
        let Some((&code, tail)) = stream.iter().position(|&b| b != 0xff).and_then(|at| stream[at..].split_first()) else {
            break;
        };
        stream = tail;
        match code {
            0xd9 => {
                complete = true;
                break;
            }
            0x00 | 0x01 | 0xd0..=0xd8 => continue,
            _ => {}
        }
        let Some(length) = stream.first_chunk().map(|n| usize::from(u16::from_be_bytes(*n))) else {
            break;
        };
        let Some(body) = stream.get(2..length) else {
            break;
        };
        stream = &stream[length..];
        adobe |= code == 0xee && body.starts_with(b"Adobe") && body.len() >= 12;
        if code == 0xda {
            complete = true;
            if let (Some(frame), Some(&scanned)) = (&last, body.first()) {
                let frame: &Frame<'_> = frame;
                if usize::from(scanned) < frame.components.len() {
                    held = held.max(frame.coefficient_bytes());
                }
            }
            break;
        }
        if !matches!(code, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            continue;
        }
        let Some(&[_, h0, h1, w0, w1, count]) = body.first_chunk() else {
            damaged = true;
            continue;
        };
        let Some(components) = body.get(6..6 + 3 * usize::from(count)) else {
            damaged = true;
            continue;
        };
        let frame = Frame {
            width: u16::from_be_bytes([w0, w1]).into(),
            height: u16::from_be_bytes([h0, h1]).into(),
            components: components.as_chunks().0,
            progressive: matches!(code, 0xc2 | 0xc6 | 0xca | 0xce),
        };
        if frame.progressive {
            held = held.max(frame.coefficient_bytes());
        }
        if main.is_none() && frame.width > 0 && frame.height > 0 && matches!(count, 1 | 3 | 4) {
            let mut header = Header::new(frame.width, frame.height, u64::from(count), false);
            header.inks = count == 4;
            main = Some(header);
        }
        last = Some(frame);
    }
    // Broken marker walks can conceal the frame type. Keep the charge for
    // four full-resolution components rounded up to 32-pixel MCU boundaries.
    if let Some(header) = main
        && (damaged || !complete)
    {
        let w = u64::from(header.width).div_ceil(32);
        let h = u64::from(header.height).div_ceil(32);
        held = held.max(w * h * 32 * 32 * 4 * 2);
    }
    (
        main.map(|mut header| {
            header.adobe = adobe;
            header
        }),
        held,
    )
}

#[derive(Clone, Copy)]
struct Endian(bool);

impl Endian {
    fn short(self, bytes: &[u8]) -> Option<u16> {
        let arr = *bytes.first_chunk()?;
        Some(if self.0 { u16::from_le_bytes(arr) } else { u16::from_be_bytes(arr) })
    }

    fn long(self, bytes: &[u8]) -> Option<u32> {
        let arr = *bytes.first_chunk()?;
        Some(if self.0 { u32::from_le_bytes(arr) } else { u32::from_be_bytes(arr) })
    }

    fn large(self, bytes: &[u8]) -> Option<u64> {
        let arr = *bytes.first_chunk()?;
        Some(if self.0 { u64::from_le_bytes(arr) } else { u64::from_be_bytes(arr) })
    }
}

pub(super) struct Tiff {
    width: u32,
    height: u32,
    bits: u64,
    pub photo: u16,
    pub photometric_field: Option<(usize, bool)>,
    pub samples: u64,
    alpha: bool,
    pub compression: u16,
}

impl Tiff {
    pub fn palette_bytes(&self) -> u64 {
        // Room for the TIFF library's typed tag values as well as the retained u16 color map.
        if self.photo == 3 { 128 * (1u64 << self.bits.min(16)) } else { 0 }
    }

    pub(super) fn header(self) -> Option<Header> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let channels = match self.photo {
            3 => 3, // palette expansion
            _ => self.samples,
        };
        let mut header = Header::new(self.width, self.height, channels * self.bits.div_ceil(8).max(1), self.alpha);
        header.scratch = self.palette_bytes();
        Some(header)
    }
}

pub(super) fn tiff(data: &[u8]) -> Option<Tiff> {
    let endian = Endian(match data.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    });
    let big = match endian.short(data.get(2..)?)? {
        42 => false,
        43 if endian.short(data.get(4..)?)? == 8 && endian.short(data.get(6..)?)? == 0 => true,
        _ => return None,
    };
    let pointer = |buf: &[u8]| if big { endian.large(buf) } else { endian.long(buf).map(u64::from) };
    let at = usize::try_from(pointer(data.get(if big { 8.. } else { 4.. })?)?).ok()?;
    let ifd = data.get(at..)?;
    let count = if big { endian.large(ifd)? } else { u64::from(endian.short(ifd)?) };
    let count = usize::try_from(count).ok()?.min(65_537);
    if count > 65_536 {
        return None;
    }
    let width = if big { 8 } else { 4 };
    let size = 4 + 2 * width;
    let entries = ifd.get(if big { 8.. } else { 2.. })?.get(..count * size)?;
    let mut tiff = Tiff { width: 0, height: 0, bits: 1, samples: 1, photo: 0, photometric_field: None, alpha: false, compression: 1 };
    let mut seen_compression = false;
    for (index, entry) in entries.chunks_exact(size).enumerate() {
        let target = endian.short(entry)?;
        if !matches!(target, 256 | 257 | 258 | 259 | 262 | 277 | 338) {
            continue;
        }
        let field_type = endian.short(&entry[2..])?;
        let field_width: usize = match field_type {
            1 => 1,
            3 => 2,
            4 => 4,
            16 => 8,
            _ => return None,
        };
        let fields = usize::try_from(pointer(&entry[4..])?).ok()?;
        if fields == 0 || fields > 64 || (target == 259 && (seen_compression || field_type != 3 || fields != 1)) {
            return None;
        }
        let inline = &entry[4 + width..];
        let bytes = fields * field_width;
        let values = if bytes <= width { &inline[..bytes] } else { data.get(usize::try_from(pointer(inline)?).ok()?..)?.get(..bytes)? };
        let read = |v: &[u8]| match field_width {
            1 => v.first().copied().map(u64::from),
            2 => endian.short(v).map(u64::from),
            4 => endian.long(v).map(u64::from),
            _ => endian.large(v),
        };
        let first = read(values)?;
        match target {
            256 => tiff.width = u32::try_from(first).ok()?,
            257 => tiff.height = u32::try_from(first).ok()?,
            258 => tiff.bits = values.chunks_exact(field_width).filter_map(read).max()?.clamp(1, 64),
            259 => {
                tiff.compression = u16::try_from(first).ok()?;
                seen_compression = true;
            }
            262 => {
                tiff.photo = u16::try_from(first).ok()?;
                if field_type == 3 && fields == 1 {
                    let field_offset = at + (if big { 8 } else { 2 }) + index * size + 4 + width;
                    tiff.photometric_field = Some((field_offset, endian.0));
                }
            }
            277 => tiff.samples = first.clamp(1, 64),
            338 => tiff.alpha = values.chunks_exact(field_width).filter_map(read).any(|n| n == 1 || n == 2),
            _ => {}
        }
    }
    // Four- and two-channel TIFFs often omit ExtraSamples.
    tiff.alpha |= matches!((tiff.photo, tiff.samples), (0 | 1, 2) | (2 | 8 | 9, 4) | (5, 5));
    Some(tiff)
}
