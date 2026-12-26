use std::sync::Arc;

use kurbo::{Affine, Point, Rect};

use crate::{ClipPath, Item, Picture, PlacedItem, Seg, parse, size};

fn record(tag: u32, fields: &[i32]) -> Vec<u8> {
    let mut output = tag.to_le_bytes().to_vec();
    output.extend(((fields.len() as u32 + 2) * 4).to_le_bytes());
    output.extend(fields.iter().flat_map(|field| field.to_le_bytes()));
    output
}

fn picture(records: &[Vec<u8>]) -> Vec<u8> {
    let mut header = record(1, &[0, 0, 100, 100, 0, 0, 2540, 2540, 0x464d_4520, 0, 0, 0, 0, 0, 0, 0, 1000, 1000, 254, 254]);
    header.extend(records.iter().flatten());
    header.extend(record(14, &[0, 0, 20]));
    header
}

#[test]
fn unmatched_close_is_safe_and_does_not_hide_the_next_rectangle() -> Result<(), crate::Error> {
    let input = picture(&[record(59, &[]), record(61, &[]), record(68, &[]), record(43, &[0, 0, 10, 10])]);
    assert_eq!(size(&input)?, (72., 72.));
    let parsed = parse(&input)?;
    assert!(matches!(parsed.items.as_slice(), [Item::Path { segs, fill: Some([255, 255, 255, 255]), .. }] if segs.len() == 5));
    for length in 0..input.len() {
        let _ = parse(&input[..length]);
    }
    Ok(())
}

#[test]
fn malformed_record_sizes_do_not_hide_a_valid_prefix() -> Result<(), crate::Error> {
    let mut data = picture(&[record(43, &[0, 0, 10, 10])]);
    let pos = data.len() - 16;
    data[pos..pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let pic = parse(&data)?;
    assert_eq!(pic.items.len(), 1);
    assert_eq!(pic.outcome.stop_reason, Some(crate::TruncationReason::PrematureEof));
    Ok(())
}

#[test]
fn clip_placement_shares_arcs_and_preserves_rotated_bitmap_coordinates() {
    let path = Arc::new(ClipPath::new(vec![Seg::Begin([2., 3.]), Seg::Extend([10., 3.]), Seg::Extend([10., 9.]), Seg::Seal], true));
    let tile = Item::Bitmap {
        transform: [0., 10., -8., 0., 20., 10.],
        rect: [12., 10., 8., 10.],
        width: 1,
        height: 1,
        rgba: vec![3, 6, 9, 255],
        region: None,
        clips: vec![path],
    };
    let pic = Picture { extent: [50., 100.], items: vec![tile.clone(), tile], ..Default::default() };
    let bounds = Rect::new(0., 0., 100., 100.);
    let mut streamed = pic.placements(bounds, [0.; 4]);
    let first = streamed.next().unwrap();
    let second = streamed.next().unwrap();
    assert!(matches!((&first, &second),
        (PlacedItem::Bitmap { clips: a, index: 0, .. }, PlacedItem::Bitmap { clips: b, index: 1, .. })
            if Arc::ptr_eq(&a[0], &b[0])));
    assert!(streamed.next().is_none());
    let placed = pic.place(bounds, [0.; 4]);
    if let [PlacedItem::Bitmap { clips: first, transform, .. }, PlacedItem::Bitmap { clips: next, .. }] = placed.as_slice() {
        assert!(Arc::ptr_eq(&first[0], &next[0]));
        assert_eq!(*transform * Point::ORIGIN, Point::new(40., 10.));
        assert_eq!(*transform * Point::new(1., 1.), Point::new(24., 20.));
    } else {
        assert_eq!(placed.len(), usize::MAX, "two bitmap placements are required");
    }
    assert_eq!(pic.fit(Rect::new(0., 0., 50., 100.), [0.; 4]), Some(Affine::IDENTITY));
}
