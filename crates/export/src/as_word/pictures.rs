//! Convert rotated pictures for inline RTF placement. Bound the encoded
//! document, metadata reads and decoded pixels independently.
use super::Image;
use image::{ImageEncoder, ImageReader, RgbaImage, imageops};
use std::io::{self, Cursor, Write};
const MAX_ENCODED: usize = 512 << 20;
const MAX_PROBE_INPUT: usize = 512 << 20;
const MAX_PIXELS: u64 = 16 << 20;
const MAX_RASTER_WORK: u64 = 64 << 20;

#[derive(Default)]
pub(super) struct Budget {
    encoded: usize,
    raster: u64,
    probe_input: usize,
}
fn rtf_bytes(bytes: usize) -> Option<usize> {
    // Each source byte becomes two hex digits. Reserve room for wrapping
    // and the control words that introduce each picture.
    bytes.checked_mul(2)?.checked_add(bytes.div_ceil(32) * 2)?.checked_add(256)
}
struct Limited {
    cap: usize,
    bytes: Vec<u8>,
}
impl Write for Limited {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.len() > self.cap - self.bytes.len() {
            return Err(io::Error::other("RTF image limit"));
        }
        self.bytes.try_reserve(input.len()).map_err(io::Error::other)?;
        self.bytes.extend_from_slice(input);
        Ok(input.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn pixels(w: u32, h: u32) -> Option<u64> {
    let n = u64::from(w) * u64::from(h);
    (1..=MAX_PIXELS).contains(&n).then_some(n)
}
impl Budget {
    pub(super) fn prepare(&mut self, im: &Image) -> Option<(Vec<u8>, &'static str)> {
        if im.bytes.is_empty()
            || !im.rotation.is_finite()
            || !im.size.iter().all(|&n| n > 0. && n.is_finite())
            || !im.rect.iter().all(|n| n.is_finite())
        {
            return None;
        }
        let angle = im.rotation.rem_euclid(360.);
        if angle == 0. {
            if !matches!(im.ext, "png" | "jpeg" | "jpg") {
                return None;
            }
            self.charge(im.bytes.len())?;
            return Some((im.bytes.to_vec(), im.ext));
        }
        let next = self.probe_input.checked_add(im.bytes.len())?;
        if next > MAX_PROBE_INPUT {
            return None;
        }
        self.probe_input = next;
        let reader = || ImageReader::new(Cursor::new(&*im.bytes)).with_guessed_format().ok();
        let (w, h) = reader()?.into_dimensions().ok()?;
        let (sin, cos) = angle.to_radians().sin_cos();
        let [pw, ph] = im.size;
        let density = (f64::from(w) / pw).min(f64::from(h) / ph);
        let (tw, th) = match angle {
            90. | 270. => (h, w),
            180. => (w, h),
            _ => (((pw * cos.abs() + ph * sin.abs()) * density).ceil() as u32, ((ph * cos.abs() + pw * sin.abs()) * density).ceil() as u32),
        };
        let work = pixels(w, h)? + pixels(tw, th)?;
        if work > MAX_RASTER_WORK - self.raster {
            return None;
        }
        self.raster += work;
        let mut decode = reader()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(128 << 20);
        limits.max_image_width = Some(w);
        limits.max_image_height = Some(h);
        decode.limits(limits);
        let source = decode.decode().ok()?.into_rgba8();
        let actual = match angle {
            90. => imageops::rotate270(&source),
            180. => imageops::rotate180(&source),
            270. => imageops::rotate90(&source),
            _ => RgbaImage::from_fn(tw, th, |x, y| {
                let dx = (f64::from(x) + 0.5 - f64::from(tw) * 0.5) / density;
                let dy = (f64::from(y) + 0.5 - f64::from(th) * 0.5) / density;
                let u = ((dx * cos - dy * sin) / pw + 0.5) * f64::from(w);
                let v = ((dx * sin + dy * cos) / ph + 0.5) * f64::from(h);
                if u < 0. || v < 0. {
                    return image::Rgba([0; 4]);
                }
                source.get_pixel_checked(u as u32, v as u32).copied().unwrap_or(image::Rgba([0; 4]))
            }),
        };
        let mut buffer = Limited { bytes: Vec::new(), cap: (MAX_ENCODED - self.encoded) / 2 };
        image::codecs::png::PngEncoder::new(&mut buffer).write_image(&actual, tw, th, image::ExtendedColorType::Rgba8).ok()?;
        self.charge(buffer.bytes.len())?;
        Some((buffer.bytes, "png"))
    }
    fn charge(&mut self, bytes: usize) -> Option<()> {
        let cost = rtf_bytes(bytes)?;
        if cost > MAX_ENCODED - self.encoded {
            return None;
        }
        self.encoded += cost;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(rotation: f64) -> Image {
        let pixels = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).expect("two pixels");
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes).write_image(pixels.as_raw(), 2, 1, image::ExtendedColorType::Rgba8).expect("encode tiny PNG");
        Image { ext: "png", bytes: bytes.into(), rect: [0.0, 0.0, 1.0, 2.0], size: [2.0, 1.0], rotation }
    }

    #[test]
    fn pdf_counterclockwise_rotations_are_baked_into_asymmetric_pixels() {
        for (angle, dims, first, last) in [
            (90.0, (1, 2), [0, 0, 255, 255], [255, 0, 0, 255]),
            (180.0, (2, 1), [0, 0, 255, 255], [255, 0, 0, 255]),
            (270.0, (1, 2), [255, 0, 0, 255], [0, 0, 255, 255]),
            (-90.0, (1, 2), [255, 0, 0, 255], [0, 0, 255, 255]),
        ] {
            let (bytes, ext) = Budget::default().prepare(&sample(angle)).expect("rotated picture");
            assert_eq!(ext, "png");
            let pixels = image::load_from_memory(&bytes).expect("PNG").into_rgba8();
            assert_eq!(pixels.dimensions(), dims);
            assert_eq!(pixels.get_pixel(0, 0).0, first);
            assert_eq!(pixels.get_pixel(dims.0 - 1, dims.1 - 1).0, last);
        }
    }

    #[test]
    fn quarter_turns_preserve_pixels_when_physical_size_is_stretched() {
        for (angle, dims, first, last) in [
            (90.0, (1, 2), [0, 0, 255, 255], [255, 0, 0, 255]),
            (180.0, (2, 1), [0, 0, 255, 255], [255, 0, 0, 255]),
            (270.0, (1, 2), [255, 0, 0, 255], [0, 0, 255, 255]),
        ] {
            let mut im = sample(angle);
            im.size = [1.0, 1.0];
            let (bytes, _) = Budget::default().prepare(&im).expect("stretched rotated picture");
            let pixels = image::load_from_memory(&bytes).expect("PNG").into_rgba8();
            assert_eq!(pixels.dimensions(), dims);
            assert_eq!(pixels.get_pixel(0, 0).0, first);
            assert_eq!(pixels.get_pixel(dims.0 - 1, dims.1 - 1).0, last);
        }
    }

    #[test]
    fn flow_document_embeds_rotated_pixels_not_original_bytes() {
        let page =
            crate::layout::Page { width: 10.0, height: 10.0, blocks: Vec::new(), images: vec![sample(90.0)], background: None, rules: Vec::new() };
        let (doc, _) = super::super::flow_doc(&[page], &super::super::Meta { title: "", language: None, font: "Helvetica" });
        let bytes = doc.media.values().next().expect("picture retained");
        let pixels = image::load_from_memory(bytes).expect("PNG").into_rgba8();
        assert_eq!(pixels.dimensions(), (1, 2));
        assert_eq!(pixels.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(pixels.get_pixel(0, 1).0, [255, 0, 0, 255]);
    }

    #[test]
    fn repeated_allocations_pay_each_hex_expansion_before_copying() {
        let im = sample(0.0);
        let cost = rtf_bytes(im.bytes.len()).expect("small");
        let mut budget = Budget { encoded: MAX_ENCODED - cost * 2, raster: 0, ..Default::default() };
        assert_eq!(budget.prepare(&im).expect("first").0, im.bytes.as_ref());
        assert!(budget.prepare(&im).is_some());
        assert!(budget.prepare(&im).is_none());
        assert_eq!(budget.encoded, MAX_ENCODED);
        assert!(rtf_bytes(usize::MAX).is_none());
    }

    #[test]
    fn flow_budget_counts_reused_media_at_each_placement() {
        let im = sample(0.0);
        let cost = rtf_bytes(im.bytes.len()).expect("small");
        let page = crate::layout::Page { width: 10.0, height: 10.0, blocks: Vec::new(), images: vec![im; 3], background: None, rules: Vec::new() };
        let (doc, omitted) = super::super::flow_doc_with_budget(
            &[page],
            &super::super::Meta { title: "", language: None, font: "Helvetica" },
            Budget { encoded: MAX_ENCODED - 2 * cost, raster: 0, ..Default::default() },
        );
        assert_eq!(omitted, [0]);
        let count: usize = doc
            .body
            .iter()
            .map(|block| match &**block {
                skaf_docs_reader_model::Block::Text(p) => p.objects.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(count, 2);
        let rtf = skaf_docs_rtf::doc::export_with_generator(&doc, "Skaf");
        assert_eq!(rtf.matches("\\pngblip").count(), 2);
    }

    #[test]
    fn rejected_raster_charge_leaves_room_for_a_smaller_picture() {
        let mut budget = Budget { encoded: 0, raster: MAX_RASTER_WORK - 4, ..Default::default() };
        assert!(budget.prepare(&sample(45.0)).is_none());
        assert_eq!(budget.raster, MAX_RASTER_WORK - 4);
        assert!(budget.prepare(&sample(90.0)).is_some());
        assert_eq!(budget.raster, MAX_RASTER_WORK);
    }

    #[test]
    fn rejected_probes_pay_input_budget_before_retrying() {
        let mut im = sample(90.0);
        im.ext = "jpg";
        im.bytes = vec![0xff, 0xd8, 0xff, 0xe0, 0, 2, 0xff, 0xd9].into();
        let cost = im.bytes.len();
        let mut budget = Budget { probe_input: MAX_PROBE_INPUT - 2 * cost, ..Default::default() };
        assert!(budget.prepare(&im).is_none());
        assert_eq!(budget.probe_input, MAX_PROBE_INPUT - cost);
        assert!(budget.prepare(&im).is_none());
        assert_eq!(budget.probe_input, MAX_PROBE_INPUT);
        assert!(budget.prepare(&im).is_none());
        assert_eq!(budget.probe_input, MAX_PROBE_INPUT);
        assert_eq!(budget.encoded, 0);
        assert_eq!(budget.raster, 0);
        // Exhausting rotated probes must not suppress unrotated byte-preserving pictures.
        assert!(budget.prepare(&sample(0.0)).is_some());
    }

    #[test]
    fn picture_fits_both_text_area_dimensions() {
        let mut im = sample(0.0);
        im.rect = [0.0, 0.0, 100.0, 1000.0];
        let section = skaf_docs_reader_model::SectionProps {
            page_w: 600.0,
            page_h: 400.0,
            margin_top: 50.0,
            margin_bottom: 50.0,
            margin_left: 50.0,
            margin_right: 50.0,
            ..Default::default()
        };
        let p = super::super::picture(String::new(), &im, &section);
        assert!(matches!(p.objects.first(), Some(skaf_docs_reader_model::InlineObject::Image { w, h, .. }) if *w == 30.0 && *h == 300.0));
    }

    #[test]
    fn raster_work_and_encoded_writer_are_bounded() {
        assert!(Budget { encoded: 0, raster: MAX_RASTER_WORK, ..Default::default() }.prepare(&sample(45.0)).is_none());
        assert!(Budget::default().prepare(&sample(f64::NAN)).is_none());
        let mut bad = sample(45.0);
        bad.size[0] = f64::INFINITY;
        assert!(Budget::default().prepare(&bad).is_none());
        let mut sink = Limited { bytes: Vec::new(), cap: 3 };
        assert!(sink.write_all(&[1, 2, 3]).is_ok());
        assert!(sink.write_all(&[4]).is_err());
        assert_eq!(sink.bytes, [1, 2, 3]);
    }
}
