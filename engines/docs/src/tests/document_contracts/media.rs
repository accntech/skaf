use super::artwork::png;
use super::*;
use skaf_docs_model::InlineObject;

#[test]
fn malformed_json_run_lengths_produce_a_gapless_utf8_partition() {
    let value = "δ文語!";
    for lens in [vec![], vec![1], vec![usize::MAX; 2], vec![0, 98], vec![2, 3, 1, 1]] {
        let mut d = Document::from_text(value);
        let para = d.para_mut(StoryRef::Body, &skaf_docs_model::Path::top(0)).unwrap();
        para.runs = lens.into_iter().map(|len| skaf_docs_model::para::Run::new(len, Default::default())).collect();
        let restored = crate::io::open_bytes("runs.json", &serde_json::to_vec(&d).unwrap()).unwrap();
        let line = restored.body[0].as_para().unwrap();
        let mut previous = 0;
        for (span, _) in line.run_ranges() {
            assert_eq!(span.start, previous);
            assert!(!span.is_empty() && value.get(span.clone()).is_some());
            previous = span.end;
        }
        assert_eq!(previous, value.len());
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn metafile_insertion_preserves_bytes_and_invalid_input_is_rejected() {
    // A placeable WMF with a single rectangle in a two-by-one inch frame.
    let words: [u16; 29] =
        [0xcdd7, 0x9ac6, 0, 0, 0, 2880, 1440, 1440, 0, 0, 0, 1, 9, 0x0300, 19, 0, 0, 7, 0, 0, 7, 0, 0x041b, 1440, 2880, 0, 0, 3, 0];
    let data: Vec<_> = words.into_iter().chain([0]).flat_map(u16::to_le_bytes).collect();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("frame.wmf");
    std::fs::write(&path, &data).unwrap();
    let mut e = s();
    let input = json!({"path":path});
    let meta = run(&mut e, "insert.picture", input.clone());
    assert_eq!(meta["width"].as_f64(), Some(144.));
    assert_eq!(meta["height"].as_f64(), Some(72.));
    let name = meta["media"].as_str().unwrap();
    assert!(name.ends_with(".wmf"));
    assert_eq!(e.doc.media.get(name).unwrap().as_slice(), data);
    assert!(e.doc.body[0].as_para().unwrap().objects.iter().any(|o| matches!(o,InlineObject::Image{media,..} if media==name)));
    std::fs::write(&path, b"bad format").unwrap();
    let err = e.run("insert.picture", &input).unwrap_err();
    assert!(err.to_string().contains("WMF, EMF"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn replacement_keeps_width_resets_crop_and_saves_original_encoding() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("banner.png");
    std::fs::write(&source, png(60, 30)).unwrap();
    let portrait = image::DynamicImage::new_rgb8(32, 64);
    let jpeg = skaf_docs_geom::picture::encode_format(&portrait, image::ImageFormat::Jpeg).unwrap();
    for (name, bytes) in [("portrait.jpg", jpeg), ("portrait.png", png(32, 64))] {
        let target = root.path().join(name);
        std::fs::write(&target, &bytes).unwrap();
        let mut e = s();
        let inspect = |e: &Session| {
            let mut found = None;
            e.doc.objects_in_reading_order(&mut |obj| {
                if let InlineObject::Image { w, h, media, crop, .. } = obj {
                    found = Some((*w, *h, media.clone(), *crop))
                }
            });
            found.unwrap()
        };
        run(&mut e, "insert.picture", json!({"path":source}));
        let (w, h, ..) = inspect(&e);
        assert!((w - 2. * h).abs() < 0.001);
        run(&mut e, "picture.crop", json!({"left":0.15}));
        let (width, _, _, crop) = inspect(&e);
        assert!(crop[0] > 0.);
        run(&mut e, "picture.change", json!({"path":target}));
        let (new, height, part, crop) = inspect(&e);
        assert!((width - new).abs() < 0.001 && (height - 2. * new).abs() < 0.001);
        assert_eq!(crop, [0.; 4]);
        if name.ends_with("jpg") {
            assert!(part.ends_with(".jpeg") || part.ends_with(".jpg"));
        }
        assert_eq!(roundtrip(&e.doc).media.get(&part).unwrap().as_slice(), bytes);
    }
}
