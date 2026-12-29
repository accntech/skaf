//! Non-shipping compatibility check. Only numeric results and cursor positions
//! from synthetic bit streams cross the reader boundary.
use bitstream_io::{BigEndian, BitReader};
use prc::builtin::Double;
use std::io::Cursor;

#[path = "../../../third_party/pdfcer-3d/src/prc/acof.rs"]
mod codec;

fn read(word: u32) -> (u32, u64) {
    let mut input = [0u8; 32];
    input[..4].copy_from_slice(&word.to_be_bytes());
    let mut bits = BitReader::endian(Cursor::new(input), BigEndian);
    let number = Double::from_reader(&mut bits).unwrap().value;
    (bits.position_in_bits().unwrap() as u32, number.to_bits())
}

fn verify() {
    let mut next = 0u64;
    let mut fixed = 0;
    let mut seen = [false; 2048];
    while next < 1 << 32 {
        let word = next as u32;
        let (used, magnitude) = read(word);
        let is_sign =
            |position| read(word | (1u32 << (32u32 - position))) == (used, magnitude ^ (1 << 63));
        let (width, value) = if is_sign(used) {
            fixed += 1;
            (used - 1, codec::Entry::Double(f64::from_bits(magnitude)))
        } else if is_sign(used - 1) {
            let e = (magnitude >> 52) as u32;
            assert_eq!(magnitude & 0xffff_ffff, 0);
            assert!(!std::mem::replace(&mut seen[e as usize], true));
            assert_eq!(
                codec::exponent_code(e),
                Some((used - 2, word >> (34 - used)))
            );
            (used - 2, codec::Entry::Exponent((magnitude >> 32) as u32))
        } else {
            assert_eq!((used, magnitude), (2, 0));
            fixed += 1;
            (used, codec::Entry::Double(0.0))
        };
        assert!((1..=codec::MAX_CODE_BITS).contains(&width));
        for n in 1..width {
            assert_eq!(codec::lookup(n, word >> (32 - n)), None);
        }
        assert_eq!(codec::lookup(width, word >> (32 - width)), Some(value));
        next += 1u64 << (32 - width);
    }
    assert_eq!(next, 1 << 32);
    assert!(seen.into_iter().all(|present| present));
    assert_eq!(codec::exponent_code(2048), None);
    assert_eq!(fixed, 29);
}

fn main() {
    verify();
    println!(
        "2048 exponent encodings and inverses, 29 fixed values, and all proper prefixes passed"
    );
}

#[test]
fn local_tables_match_the_independent_prc_reader() {
    verify();
}
