//! Time the public Baya PDF OCR preprocessing API on a deterministic synthetic page.
//! Build with Cargo's release profile and a path dependency on baya-pdf-ocr.
//! Run without arguments to print the elapsed nanoseconds and raster digest.
//! Pass "dump" and an output path to save the checked RGBA raster for comparison.
#![forbid(unsafe_code)]

use baya_pdf_ocr::OcrImage;
use baya_pdf_ocr::preprocess::{InverseTransform, PreprocessOptions, preprocess};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::hint::black_box;
use std::time::Instant;

const WIDTH: u32 = 2480;
const HEIGHT: u32 = 3508;
const DPI: f32 = 300.0;

fn input() -> OcrImage {
    let mut rgba = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let noise = (((x * 37 + y * 23) ^ (y * 13 + x * 17)) % 21) as u8;
            let background = 180 + (y * 43 / HEIGHT) as u8 + noise;
            let row = ((y + 5) % 54).saturating_sub(2);
            let cell = (x - 110.min(x)) / 19;
            let col = (x - 110.min(x)) % 19;
            let strokes = (110..WIDTH - 110).contains(&x)
                && (120..HEIGHT - 120).contains(&y)
                && (7..27).contains(&row)
                && (2..15).contains(&col)
                && (cell + y / 54 * 7) % 11 != 0;
            let value = if strokes {
                if row == 7 || row == 26 || col == 2 || col == 14 {
                    background.saturating_sub(70 + noise % 8)
                } else {
                    25 + noise
                }
            } else {
                background
            };
            let pixel = match (x / 350 + y / 500) % 3 {
                0 => [value, value, value, 255],
                1 => [
                    value,
                    value.saturating_add(17),
                    value.saturating_sub(23),
                    255,
                ],
                _ => [
                    value.saturating_sub(31),
                    value,
                    value.saturating_add(19),
                    255,
                ],
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    OcrImage::new(WIDTH, HEIGHT, rgba).expect("valid input raster")
}

fn main() {
    let image = input();
    let options = PreprocessOptions {
        binarize: true,
        ..PreprocessOptions::default()
    };
    let started = Instant::now();
    let result =
        black_box(preprocess(black_box(image), DPI, black_box(&options))).expect("binarize");
    let elapsed = started.elapsed().as_nanos();
    assert_eq!(
        (result.image.width(), result.image.height(), result.dpi),
        (WIDTH, HEIGHT, DPI)
    );
    assert_eq!(result.inverse_transform, InverseTransform::identity());
    let mut ink = 0;
    for pixel in result.image.rgba().as_chunks::<4>().0 {
        assert!(matches!(pixel, [0, 0, 0, 255] | [255, 255, 255, 255]));
        ink += usize::from(pixel[0] == 0);
    }
    assert!(ink > 0 && ink < (WIDTH * HEIGHT) as usize);
    let mut hasher = DefaultHasher::new();
    result.image.rgba().hash(&mut hasher);
    println!("{elapsed} {:016x}", hasher.finish());

    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some("dump".as_ref()) {
        std::fs::write(
            args.next().expect("output raster path"),
            result.image.rgba(),
        )
        .expect("save verified raster");
    }
}
