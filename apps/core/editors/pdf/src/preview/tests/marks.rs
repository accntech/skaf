use super::*;

#[test]
fn marker_preserves_dark_text_and_reuses_the_tinted_pixels() {
    let mut raster = pixels();
    let line = image::RgbaImage::from_raw(2, 1, vec![255, 255, 255, 255, 80, 59, 18, 255]).unwrap();
    raster.image = Arc::new(RenderImage::new([image::Frame::new(line)]));
    let style = Style {
        color: [1., 0.94, 0.],
        ..Style::default()
    };
    let factor = highlight_factor(&style);
    let tinted = raster.highlighted(factor).unwrap();
    assert_eq!(
        tinted.as_bytes(0).unwrap(),
        &[0, 240, 255, 255, 0, 55, 18, 255]
    );
    assert!(Arc::ptr_eq(&tinted, &raster.highlighted(factor).unwrap()));
    let blue = Style {
        color: [0., 0.5, 1.],
        opacity: 0.5,
        ..Style::default()
    };
    let blue = raster.highlighted(highlight_factor(&blue)).unwrap();
    assert_eq!(
        blue.as_bytes(0).unwrap(),
        &[255, 191, 128, 255, 80, 44, 9, 255]
    );
    assert_eq!(&raster.image.as_bytes(0).unwrap()[..4], &[255; 4]);
}

#[test]
fn rapid_marks_stay_with_their_own_raster_until_replaced() {
    let mut preview = Preview {
        page: Some((RenderRequest::default(), pixels())),
        thumbs: HashMap::from([(0, pixels()), (1, pixels())]),
        text: Some((0, Arc::new(PageText::default()))),
        ..Preview::default()
    };
    let original = preview.image(0, true).unwrap();
    let thumb = preview.image(0, false).unwrap();
    preview.annotated(0, Some(stroke()));
    preview.annotated(
        0,
        Some(canvas::Mark::text(
            Tool::Highlight,
            Rc::from([[4., 6., 80., 16.]]),
            &crate::markup::Markup::default(),
        )),
    );
    assert_eq!(preview.generation, 2);
    assert!(Arc::ptr_eq(&original, &preview.image(0, true).unwrap()));
    assert!(Arc::ptr_eq(&thumb, &preview.image(0, false).unwrap()));
    assert!(preview.text(0).is_some());
    assert_eq!(preview.pending(0).len(), 2);
    assert!(!preview.thumbs[&0].is_current());
    assert!(preview.thumbs[&1].is_current());
    assert!(preview.pending(1).is_empty());

    // The grid may finish its thumbnail first. Returning to the main
    // image must still show both edits, with no double application.
    preview.thumbs.insert(0, pixels());
    assert_eq!(preview.pending(0).len(), 2);
    preview.page = Some((
        RenderRequest {
            tag: 2,
            ..Default::default()
        },
        pixels(),
    ));
    assert!(preview.pending(0).is_empty());
    assert!(!Arc::ptr_eq(&original, &preview.image(0, true).unwrap()));
}

#[test]
fn early_strokes_remain_visible_while_the_first_image_loads() {
    let mut preview = Preview::default();
    preview.annotated(2, Some(stroke()));
    preview.annotated(2, Some(stroke()));
    assert_eq!(preview.pending(2).len(), 2);
    assert!(preview.pending(1).is_empty());
    preview.thumbs.insert(2, pixels());
    assert!(preview.pending(2).is_empty());
}

#[test]
fn a_fallback_thumbnail_retains_only_its_own_marks() {
    let mut preview = Preview {
        page: Some((RenderRequest::default(), pixels())),
        thumbs: HashMap::from([(1, pixels())]),
        ..Preview::default()
    };
    preview.annotated(1, Some(stroke()));
    assert_eq!(preview.pending(1).len(), 1);
    assert!(preview.pending(0).is_empty());
    preview.page = Some((
        RenderRequest {
            page: 1,
            tag: 1,
            ..Default::default()
        },
        pixels(),
    ));
    assert!(preview.pending(1).is_empty());
    preview.page = None;
    assert_eq!(preview.pending(1).len(), 1);
    preview.thumbs.insert(1, pixels());
    assert!(preview.pending(1).is_empty());
}
