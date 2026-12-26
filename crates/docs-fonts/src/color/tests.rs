use super::*;
use std::cell::Cell;

const INK: Brush<'static> = Brush::Solid { alpha: 1., palette_index: u16::MAX };
fn outline(id: GlyphId, available: usize) -> Option<BezPath> {
    let glyph_box = Rect::new(0., -4., f64::from(id.to_u32()), 15.);
    let path = glyph_box.to_path(0.);
    (available >= path.elements().len()).then_some(path)
}

fn gradient(stops: &[ColorStop]) -> Brush<'_> {
    Brush::LinearGradient { extend: Extend::Repeat, p0: Default::default(), p1: Default::default(), color_stops: stops }
}

fn entry(offset: f32, palette_index: u16, alpha: f32) -> ColorStop {
    ColorStop { offset, palette_index, alpha }
}

#[test]
fn records_a_clipped_solid_fill_with_palette_colours() {
    let id = GlyphId::new(37);
    let mut sink = Recorder::new(&[[9, 21, 34, 157]], outline);
    for paint in [Brush::Solid { palette_index: 0, alpha: 0.5 }, INK] {
        sink.fill_glyph(id, None, paint)
    }
    let commands = sink.finish().unwrap();
    let clip = ColorOp::PushClip(outline(id, 5).unwrap());
    assert_eq!(
        commands,
        [
            clip.clone(),
            ColorOp::Fill(ColorPaint::Solid(GlyphColor::literal([9, 21, 34, 79]))),
            ColorOp::End(Scope::Mask),
            clip,
            ColorOp::Fill(ColorPaint::Solid(GlyphColor::text(1.))),
            ColorOp::End(Scope::Mask)
        ]
    );
    assert!(ops_bytes(&commands) > size_of_val(commands.as_slice()));
}

#[test]
fn hostile_palette_indices_and_stops_never_panic() {
    let rgba = [4, 5, 6, 128];
    let colors = [rgba];
    let mut sink = Recorder::new(&colors, outline);
    sink.fill(gradient(&[
        entry(2., 231, f32::NAN),
        entry(0., 0, 3.),
        entry(-0., u16::MAX, f32::INFINITY),
        entry(f32::NAN, 0, 1.),
        entry(-1., 0, -2.),
    ]));
    let commands = sink.finish().unwrap();
    let [ColorOp::Fill(ColorPaint::Linear { stops, .. })] = commands.as_slice() else { panic!() };
    assert_eq!(
        stops.iter().map(|s| (s.position(), s.1)).collect::<Vec<_>>(),
        [(-1., GlyphColor::literal([4, 5, 6, 0])), (0., GlyphColor::literal(rgba)), (0., GlyphColor::text(1.)), (2., GlyphColor::literal([0; 4]))]
    );
}

#[test]
fn unbalanced_or_oversized_paint_is_rejected() {
    for extra in [false, true] {
        let mut sink = Recorder::new(&[], outline);
        for _ in 0..MAX_OPS {
            sink.fill(INK)
        }
        if extra {
            sink.fill(INK)
        }
        assert_eq!(sink.finish().is_none(), extra);
    }
    let mut unclosed = Recorder::new(&[], outline);
    unclosed.push_clip_glyph(GlyphId::new(7));
    assert!(unclosed.finish().is_none());
    let mut invalid = Recorder::new(&[], |_, _| panic!("unexpected outline after rejection"));
    invalid.pop_clip();
    invalid.push_clip_glyph(GlyphId::new(7));
    assert!(invalid.finish().is_none());
}

#[test]
fn crossing_scopes_and_nonfinite_geometry_are_rejected() {
    let mut sink = Recorder::new(&[], outline);
    sink.push_clip_glyph(GlyphId::new(2));
    sink.push_layer(CompositeMode::SrcOver);
    sink.pop_clip();
    sink.pop_layer();
    assert!(sink.finish().is_none());
    let mut bad = Recorder::new(&[], outline);
    bad.push_clip_box(BoundingBox { x_min: 0., x_max: f32::NAN, y_min: 0., y_max: 1. });
    bad.pop_clip();
    assert!(bad.finish().is_none());
}

#[test]
fn gradient_stops_and_clip_paths_share_a_payload_budget() {
    let stops = vec![entry(0., 0, 1.); MAX_PAYLOAD / 8];
    let mut sink = Recorder::new(&[], outline);
    for _ in 0..8 {
        sink.fill(gradient(&stops))
    }
    let ops = sink.finish().unwrap();
    assert_eq!(ops.len(), 8);
    assert_eq!(ops_bytes(&ops), size_of_val(ops.as_slice()) + 8 * size_of_val(stops.as_slice()));
    let mut large = Recorder::new(&[], |_, _| panic!("over budget"));
    for _ in 0..9 {
        large.fill(gradient(&stops))
    }
    large.push_clip_glyph(GlyphId::new(5));
    assert!(large.finish().is_none());
    let mut clipped = Recorder::new(&[], outline);
    clipped.push_clip_box(BoundingBox { x_min: 2., x_max: 3., y_min: 0., y_max: 3. });
    clipped.pop_clip();
    for _ in 0..8 {
        clipped.fill(gradient(&stops))
    }
    assert!(clipped.finish().is_none());
}

#[test]
fn a_clip_outline_is_drawn_within_the_payload_left() {
    let observed = Cell::new(None);
    let mut sink = Recorder::new(&[], |id, n| {
        observed.set(Some(n));
        outline(id, n)
    });
    sink.fill(gradient(&vec![entry(1., 0, 1.); MAX_PAYLOAD - 4]));
    sink.fill_glyph(GlyphId::new(8), None, INK);
    assert_eq!(observed.get(), Some(4));
    assert!(sink.finish().is_none());
}

#[test]
fn bitmap_glyphs_are_placed_in_font_units() {
    let mut strike = BitmapGlyph {
        ppem_x: 32.,
        ppem_y: 16.,
        width: 2,
        height: 3,
        placement_origin: Origin::TopLeft,
        advance: None,
        bearing_x: -8.,
        bearing_y: 9.,
        inner_bearing_x: 1.,
        inner_bearing_y: 2.,
        data: BitmapData::Png(b"test"),
    };
    let place = |s: &BitmapGlyph<'_>| bitmap_placement(s, 512.);
    assert_eq!(place(&strike).unwrap().rect, Rect::new(8., -73., 40., 23.));
    strike.placement_origin = Origin::BottomLeft;
    let source = [17; 27];
    strike.data = BitmapData::Bgra(&source);
    let borrowed = bitmap_ref(&strike, 512.).unwrap();
    assert_eq!(borrowed.data.encoding, Encoding::PremultipliedBgra);
    let bytes = borrowed.data.payload;
    assert!(std::ptr::eq(bytes, &source[..24]));
    let frame = place(&strike).unwrap();
    assert_eq!(frame.rect, Rect::new(8., -169., 40., -73.));
    assert_eq!(frame.data, BitmapBytes { encoding: Encoding::PremultipliedBgra, payload: vec![17; 24] });
    strike.data = BitmapData::Bgra(&[1; 23]);
    assert!(place(&strike).is_none());
    strike.data = BitmapData::Png(&[1; 4]);
    for bad in [0., f32::NAN, f32::INFINITY, -1.] {
        strike.ppem_y = bad;
        assert!(place(&strike).is_none());
    }
    strike.ppem_y = 32.;
    strike.width = MAX_BITMAP_SIDE + 1;
    assert!(place(&strike).is_none());
}

#[test]
fn faces_without_colour_tables_have_no_colour_glyphs() {
    let mono = crate::word::resolve("Source Sans 3", false, false).face;
    assert!(!mono.has_color_glyphs());
    for ch in ['A', 'x'] {
        assert!(mono.color_glyph(mono.glyph_for(ch), 16.).is_none())
    }
}

#[test]
fn reserved_gradient_storage_counts_toward_the_cache_budget() {
    let stops = Vec::with_capacity(97);
    let heap = stops.capacity() * std::mem::size_of::<Stop>();
    let brush = ColorPaint::Linear { p0: Point::ORIGIN, p1: Point::new(2., 1.), extend: Extend::Pad, stops };
    let ops = [ColorOp::Fill(brush)];
    assert_eq!(ops_bytes(&ops), size_of_val(&ops) + heap);
}
