//! A generated sRGB output-intent profile for PDF/A.

use std::ops::Range;
use std::sync::LazyLock;

const TAG_BASE: usize = 132;
const TAG_COUNT: usize = 9;

pub fn srgb() -> &'static [u8] {
    static PROFILE: LazyLock<Vec<u8>> = LazyLock::new(srgb_profile);
    PROFILE.as_slice()
}

fn fixed(number: f64) -> [u8; 4] {
    ((number * 65536.0).round() as i32).to_be_bytes()
}

struct Icc(Vec<u8>, usize);

impl Icc {
    fn new() -> Self {
        let mut bytes = vec![0; TAG_BASE + 12 * TAG_COUNT];
        bytes[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
        bytes[12..24].copy_from_slice(b"mntrRGB XYZ ");
        bytes[36..40].copy_from_slice(b"acsp");
        for (axis, number) in bytes[68..80].as_chunks_mut::<4>().0.iter_mut().zip([0.9642, 1.0, 0.8249]) {
            *axis = fixed(number);
        }
        bytes[128..132].copy_from_slice(&(TAG_COUNT as u32).to_be_bytes());
        Self(bytes, TAG_BASE)
    }

    fn append(&mut self, tag: &[u8; 4], kind: &[u8; 4], write: impl FnOnce(&mut Vec<u8>)) -> Range<usize> {
        self.0.resize(self.0.len().next_multiple_of(4), 0);
        let start = self.0.len();
        self.0.extend_from_slice(kind);
        self.0.extend([0u8; 4]);
        write(&mut self.0);
        let span = start..self.0.len();
        self.register(tag, span.clone());
        span
    }

    fn register(&mut self, tag: &[u8; 4], payload: Range<usize>) {
        let header = &mut self.0[self.1..self.1 + 12];
        header[..4].copy_from_slice(tag);
        header[4..8].copy_from_slice(&(payload.start as u32).to_be_bytes());
        header[8..].copy_from_slice(&(payload.len() as u32).to_be_bytes());
        self.1 += 12;
    }

    fn finish(mut self) -> Vec<u8> {
        let len = self.0.len().next_multiple_of(4);
        self.0.resize(len, 0);
        self.0[..4].copy_from_slice(&(len as u32).to_be_bytes());
        self.0
    }
}

fn srgb_profile() -> Vec<u8> {
    let mut profile = Icc::new();
    profile.append(b"desc", b"desc", |bytes| {
        let description = b"sRGB (Baya PDF)\0";
        bytes.extend((description.len() as u32).to_be_bytes());
        bytes.extend(description);
        bytes.extend([0; 78]); // Empty Unicode and ScriptCode descriptions.
    });
    profile.append(b"cprt", b"text", |bytes| bytes.extend(b"No copyright, use freely\0"));
    for (tag, values) in [
        (b"wtpt", [0.9642, 1.0, 0.8249]),
        (b"rXYZ", [0.4361, 0.2225, 0.0139]),
        (b"gXYZ", [0.3851, 0.7169, 0.0971]),
        (b"bXYZ", [0.1431, 0.0606, 0.7141]),
    ] {
        profile.append(tag, b"XYZ ", |bytes| bytes.extend(values.into_iter().flat_map(fixed)));
    }
    let curve = profile.append(b"rTRC", b"curv", |bytes| {
        const SAMPLES: u32 = 1024;
        bytes.extend(SAMPLES.to_be_bytes());
        bytes.extend((0..SAMPLES).flat_map(|index| {
            let voltage = f64::from(index) / f64::from(SAMPLES - 1);
            let linear = if voltage <= 0.04045 { voltage / 12.92 } else { ((voltage + 0.055) / 1.055).powf(2.4) };
            ((linear * 65535.0).round() as u16).to_be_bytes()
        }));
    });
    profile.register(b"gTRC", curve.clone());
    profile.register(b"bTRC", curve);
    profile.finish()
}

#[cfg(test)]
mod tests {
    #[test]
    fn profile_is_well_formed() {
        let p = super::srgb();
        assert!(p.windows(b"sRGB (Baya PDF)".len()).any(|text| text == b"sRGB (Baya PDF)"));
        assert_eq!(u32::from_be_bytes(p[0..4].try_into().unwrap()) as usize, p.len());
        assert_eq!(&p[36..40], b"acsp");
        assert_eq!(&p[12..20], b"mntrRGB ");
        let n = u32::from_be_bytes(p[128..132].try_into().unwrap()) as usize;
        assert_eq!(n, 9);
        for i in 0..n {
            let e = 132 + i * 12;
            let off = u32::from_be_bytes(p[e + 4..e + 8].try_into().unwrap()) as usize;
            let len = u32::from_be_bytes(p[e + 8..e + 12].try_into().unwrap()) as usize;
            assert!(off.is_multiple_of(4) && off + len <= p.len(), "tag {i}");
        }
    }
}
