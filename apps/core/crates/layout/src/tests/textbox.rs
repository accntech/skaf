//! Text-box layout contracts for sizing, orientation, display and linked stories.
use super::lay as render;
use crate::display::{DisplayOptions, Draw, ItemDisplay};
use crate::*;
use document::{
    PartKind, Pos, TextBody,
    para::{Anchor, Float, GroupChild, RelSize, ShapeKind, SizeFrom, Wrap},
    para_block,
    props::{LineSpacing, TextVert, VAlign},
    section::SectionProps,
};

const ARTICLE: &str = "Flowing words provide a measurable line across an article. ";

fn shape(id: u32, (w, h): (f32, f32), float: Float) -> InlineObject {
    InlineObject::Shape {
        story: Some(id),
        kind: ShapeKind::TextBox,
        float,
        w,
        h,
        freeform: None,
        extra: Default::default(),
        fill: None,
        stroke: None,
        stroke_width: 0.,
        effects: Default::default(),
    }
}

fn add(doc: &mut Document, location: usize, content: &str, size: (f32, f32), body: TextBody, float: Float) -> u32 {
    let id = doc.add_part(PartKind::TextBox, Document::from_text(content).body);
    doc.parts.get_mut(&id).unwrap().body = body;
    let end = doc.para(StoryRef::Body, &Path::top(location)).unwrap().len();
    doc.insert_object(&Pos::body(location, end), shape(id, size, float), &Default::default()).unwrap();
    id
}

fn link(doc: &mut Document, parent: u32, next: u32) {
    doc.parts.get_mut(&parent).unwrap().body.next = Some(next);
}

fn frame(items: &[Placed], story: u32) -> Rect {
    items
        .iter()
        .filter_map(|item| {
            if let Placed::Object { text_box: Some(id), rect, .. } = item
                && *id == story
            {
                Some(*rect)
            } else {
                None
            }
        })
        .min_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)))
        .unwrap()
}

struct Spanned<'a> {
    origin: (f32, f32),
    turn: TextDirection,
    range: std::ops::Range<usize>,
    layout: &'a ParaLayout,
}

fn text(pieces: &[Placed], story: u32) -> impl Iterator<Item = Spanned<'_>> {
    pieces.iter().filter_map(move |piece| {
        if let Placed::Lines { story: StoryRef(Some(id)), para, x, y, turn, l0, l1, .. } = piece
            && *id == story
        {
            Some(Spanned { origin: (*x, *y), turn: *turn, range: *l0..*l1, layout: para })
        } else {
            None
        }
    })
}

fn shown(items: &[Placed], id: u32) -> usize {
    text(items, id).map(|span| span.range.len()).sum()
}

fn measure(a: f32, b: f32, tol: f32) {
    assert!((a - b).abs() < tol, "{a} vs {b}");
}

#[test]
fn writing_axes_place_text_at_each_frames_inset() {
    crate::test_fonts();
    let cases = [
        (VAlign::Top, TextVert::Horz, TextDirection::Horizontal),
        (VAlign::Center, TextVert::Horz, TextDirection::Horizontal),
        (VAlign::Bottom, TextVert::Horz, TextDirection::Horizontal),
        (VAlign::Top, TextVert::Vert, TextDirection::Down),
        (VAlign::Bottom, TextVert::Vert270, TextDirection::Up),
        (VAlign::Top, TextVert::Stacked, TextDirection::Horizontal),
    ];
    let mut last_y = None;
    for (anchor, vert, direction) in cases {
        let mut doc = Document::from_text("Anchor");
        let id = add(&mut doc, 0, "No", (144., 144.), TextBody { anchor, vert, ..Default::default() }, Float::default());
        let view = render(&doc);
        let items = &view.pages[0].items;
        let rect = frame(items, id);
        let first = text(items, id).next().unwrap();
        assert_eq!(first.turn, direction);
        let (x, y) = first.origin;
        match (anchor, vert) {
            (VAlign::Top, TextVert::Horz) => measure(y, rect.y + BOX_INSET_Y, 1.),
            (_, TextVert::Horz) => assert!(y > last_y.unwrap() + 40. && y < rect.bottom() - BOX_INSET_Y),
            (_, TextVert::Vert | TextVert::VertLeftToRight) => {
                measure(x, rect.right() - BOX_INSET_X, 1.);
                measure(y, rect.y + BOX_INSET_Y, 1.);
            }
            (_, TextVert::Vert270) => {
                assert!(x > rect.x + 100.);
                measure(y, rect.bottom() - BOX_INSET_Y, 1.);
            }
            (_, TextVert::Stacked) => assert_eq!(first.range.len(), 2),
        }
        last_y = Some(y);
    }
}

#[test]
fn linked_frames_split_the_story_and_invalid_cycles_stay_local() {
    crate::test_fonts();
    let mut doc = Document::from_text("Left\nRight");
    let first = add(&mut doc, 0, &ARTICLE.repeat(6), (144., 48.), TextBody::default(), Float::default());
    let second = add(&mut doc, 1, "", (144., 430.), TextBody::default(), Float::default());
    let baseline = render(&doc);
    let before = shown(&baseline.pages[0].items, first);
    link(&mut doc, first, second);
    let report = render(&doc);
    let items = &report.pages[0].items;
    let mut frames = items.iter().filter_map(|piece| match piece {
        Placed::Object { rect, text_box: Some(key), .. } if *key == first => Some(*rect),
        _ => None,
    });
    assert!(frames.next().is_some());
    let remaining = frames.next().unwrap();
    assert!(frames.next().is_none());
    let spans: Vec<_> = text(items, first).collect();
    let tail = spans.iter().find(|span| span.origin.1 >= remaining.y).unwrap();
    assert_eq!(tail.range.start, before);
    measure(tail.origin.1, remaining.y + BOX_INSET_Y, 1.);
    assert!(spans.iter().flat_map(|span| span.range.clone()).eq(0..spans[0].layout.lines.len()));

    let mut doc = Document::from_text("One\nTwo\nThree");
    let keys = (0..3).map(|index| add(&mut doc, index, "Single", (72., 36.), TextBody::default(), Float::default())).collect::<Vec<_>>();
    link(&mut doc, keys[0], keys[1]);
    link(&mut doc, keys[1], keys[0]);
    link(&mut doc, keys[2], keys[2]);
    assert!(doc.text_box_chains().is_empty());
    let view = render(&doc);
    for key in keys {
        assert_eq!(shown(&view.pages[0].items, key), 1);
    }
}

#[test]
fn insets_and_fit_change_the_amount_of_visible_text() {
    crate::test_fonts();
    let recipe = |height, body| {
        let mut doc = Document::from_text("Page");
        let id = add(&mut doc, 0, "North\nSouth", (144., height), body, Float::default());
        (render(&doc), id)
    };
    let zero = TextBody { inset: Some([0; 4]), ..Default::default() };
    let (roomy, id) = recipe(400., zero);
    let default = frame(&roomy.pages[0].items, id);
    let required = text(&roomy.pages[0].items, id)
        .map(|span| {
            let present = &span.layout.lines[span.range.clone()];
            span.origin.1 + present.last().unwrap().top + present.last().unwrap().height - present[0].top - default.y
        })
        .fold(0., f32::max);
    assert!(required > 10.);
    for (height, body, count) in [
        (required + 1., zero, Some(2)),
        (required + 1., TextBody::default(), Some(1)),
        (required / 2., TextBody { auto_fit: true, ..Default::default() }, Some(2)),
        (20., TextBody { inset: Some([u32::MAX; 4]), ..Default::default() }, None),
    ] {
        let (report, id) = recipe(height, body);
        let items = &report.pages[0].items;
        let actual = shown(items, id);
        if let Some(n) = count {
            assert_eq!(actual, n);
        } else {
            assert!(actual >= 1);
        }
        if body.inset == zero.inset {
            let rect = frame(items, id);
            let first = text(items, id).next().unwrap();
            measure(first.origin.0, rect.x, 0.5);
            measure(first.origin.1, rect.y, 0.5);
        }
    }
}

fn body_page(doc: &DocLayout, where_: usize) -> (usize, f32) {
    doc.pages
        .iter()
        .enumerate()
        .find_map(|(page, sheet)| {
            sheet.items.iter().find_map(|piece| match piece {
                Placed::Lines { story: StoryRef::Body, path, y, .. } if path.0 == [where_ as u32] => Some((page, *y)),
                _ => None,
            })
        })
        .unwrap()
}

#[test]
fn inline_fit_preserves_room_for_the_hard_page_break() {
    let anchor = 20usize;
    let prefix = (0..anchor).map(|i| format!("Before {i}")).collect::<Vec<_>>().join("\n");
    let break_character = document::para::PAGE_BREAK;
    let raw = format!("{prefix}\n\n\n{break_character}\nAfter");
    for auto_fit in [false, true] {
        let mut doc = super::pagination_fixture_document(&raw);
        doc.para_mut(StoryRef::Body, &Path::top(anchor)).unwrap().props.line_spacing = Some(LineSpacing::Multiple(1.15));
        let before = render(&doc);
        super::assert_pagination_fixture_font(&before);
        let (page, y) = body_page(&before, anchor);
        assert_eq!(page, 0);
        let available = before.pages[0].body.bottom() - y;
        let id = add(&mut doc, anchor, "", (453.5, 283.46), TextBody { auto_fit, anchor: VAlign::Center, ..Default::default() }, Float::default());
        doc.parts.get_mut(&id).unwrap().blocks = (1..=3)
            .map(|n| {
                let mut p = Paragraph::with_text(&format!("Inset {n}"), Default::default());
                p.props.line_spacing = Some(LineSpacing::fixed(14.));
                p.props.space_before = Some(0.);
                p.props.space_after = Some(8.);
                para_block(p)
            })
            .collect();
        let report = render(&doc);
        super::assert_pagination_fixture_font(&report);
        let kept = usize::from(!auto_fit);
        let placed = &report.pages[kept].items;
        let rect = frame(placed, id);
        assert_eq!(report.pages.len(), kept + 2);
        assert_eq!(body_page(&report, anchor + 2).0, kept);
        assert_eq!(body_page(&report, anchor + 3).0, kept + 1);
        assert_eq!(shown(placed, id), 3);
        if auto_fit {
            assert!((36. ..80.).contains(&rect.h) && rect.h < available);
        } else {
            measure(rect.h, 283.46, 1.);
            assert!(rect.h > available);
        }
    }
}

#[test]
fn floating_fit_grows_shrinks_and_uses_the_page_where_the_anchor_lands() {
    let layout_case = |auto_fit, height, words: &str| {
        let mut doc = Document::from_text(words);
        let id = add(
            &mut doc,
            0,
            "Frame",
            (144., height),
            TextBody { auto_fit, ..Default::default() },
            Float { wrap: Wrap::Square, ..Default::default() },
        );
        let page = render(&doc);
        let hit = page.find_object(0, |object| object.text_box == Some(id)).unwrap();
        (hit.page, hit.rect.h, page.pages.len())
    };
    let short = "Body text wraps around its frame.";
    let grown = layout_case(true, 1., short).1;
    assert!((15. ..30.).contains(&grown));
    assert!(layout_case(false, 1., short).1 < 2.);
    measure(layout_case(true, 300., short).1, grown, 0.5);
    let (anchor, height, pages) = layout_case(true, 1., &ARTICLE.repeat(400));
    assert!(anchor > 0 && pages >= 3);
    measure(height, grown, 0.5);
}

fn draws(doc: &Document, page: &Page, itemwise: bool) -> Vec<Draw> {
    let options = DisplayOptions::default();
    if !itemwise {
        return display::page_display(doc, page, &options);
    }
    let display = ItemDisplay::new(doc, page);
    page.header.iter().chain(&page.footer).chain(&page.items).flat_map(|piece| display.draws(piece, &options)).collect()
}

#[test]
fn grouped_warp_produces_the_same_outline_in_both_drawing_paths() {
    use document::wordart::TextWarp;
    use kurbo::Shape as _;
    for warp in [None, TextWarp::new("textChevron")] {
        let mut doc = Document::from_text("Group anchor");
        let id = doc.add_part(PartKind::TextBox, Document::from_text("Wing").body);
        let mut obj = shape(id, (200., 60.), Float::default());
        if let InlineObject::Shape { extra, .. } = &mut obj {
            extra.warp = warp.clone();
        }
        let group = InlineObject::Group {
            float: Float { wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 20., y: 20., ..Default::default() },
            w: 240.,
            h: 100.,
            ch_w: 240.,
            ch_h: 100.,
            canvas: None,
            children: vec![GroupChild { link: None, x: 20., y: 20., obj }],
        };
        doc.insert_object(&Pos::body(0, 0), group, &Default::default()).unwrap();
        let report = render(&doc);
        let outlines = |itemwise| {
            draws(&doc, &report.pages[0], itemwise)
                .into_iter()
                .filter_map(|draw| if let Draw::Art { path, .. } = draw { Some(path.bounding_box()) } else { None })
                .collect::<Vec<_>>()
        };
        let screen = outlines(false);
        assert_eq!(screen, outlines(true));
        assert_eq!(screen.len(), usize::from(warp.is_some()));
        if let Some(bounds) = screen.first() {
            measure(bounds.width() as f32, 185.6, 2.);
        }
    }
}

#[test]
fn rotation_belongs_to_its_own_frame_and_clips_only_once() {
    let mut doc = Document::from_text("Head\nTail");
    let one = add(&mut doc, 0, &ARTICLE.repeat(6), (144., 48.), TextBody::default(), Float::default());
    let turn = Float { wrap: Wrap::Square, x: 20., y: 300., rot: 30., ..Default::default() };
    let two = add(&mut doc, 1, "", (144., 400.), TextBody::default(), turn.clone());
    link(&mut doc, one, two);
    let view = render(&doc);
    for itemwise in [false, true] {
        let mut regions = [String::new(), String::new()];
        for draw in draws(&doc, &view.pages[0], itemwise) {
            match draw {
                Draw::Glyphs { text, .. } => regions[0].push_str(&text),
                Draw::Rotated { items, .. } => {
                    for group in items {
                        if let Draw::Glyphs { text, .. } = group {
                            regions[1].push_str(&text);
                        }
                    }
                }
                _ => {}
            }
        }
        assert!(regions.iter().all(|text| text.contains("Flowing")));
    }

    let mut doc = Document::from_text("Clipping");
    let id = add(&mut doc, 0, "Inside", (144., 200.), TextBody::default(), turn);
    let mut page = render(&doc).pages.remove(0);
    if let Some(Placed::Lines { path, .. }) = page.items.iter_mut().find(|it| matches!(it,Placed::Lines {story:StoryRef(Some(k)),..} if *k==id)) {
        *path = Path(vec![7, 0, 0, 0]);
    } else {
        panic!("box has no text");
    }
    page.items.push(Placed::Cell {
        table: Path::top(7),
        row: 0,
        cell: 0,
        story: StoryRef::part(id),
        rect: Rect::new(0., 0., 1000., 1000.),
        covered: false,
        clip: true,
    });
    let mut clipping = [0, 0];
    for draw in draws(&doc, &page, false) {
        match draw {
            Draw::Clip { .. } => clipping[0] += 1,
            Draw::Rotated { items, .. } => clipping[1] += items.iter().filter(|draw| matches!(draw, Draw::Clip { .. })).count(),
            _ => {}
        }
    }
    assert_eq!(clipping, [0, 1]);
}

fn share(source: SizeFrom, fraction: u32) -> RelSize {
    RelSize::new(source, fraction)
}

#[derive(Clone, Copy)]
enum Actor {
    Page,
    Inline,
    EvenPage,
    Header,
}

#[test]
fn linked_frames_use_the_width_drawn_at_their_anchor() {
    crate::test_fonts();
    for actor in [Actor::Page, Actor::Inline, Actor::EvenPage, Actor::Header] {
        let trial = |relative: bool| {
            let mut doc = Document::from_text("First\nSecond\nThird");
            let (start, page, natural, source, paragraph, receiver) = match actor {
                Actor::Page | Actor::Header => {
                    (0, 0, doc.last_section.text_width(), SizeFrom::Margin, super::page_float(72., 72.), super::page_float(72., 300.))
                }
                Actor::Inline => (0, 0, 72., SizeFrom::Margin, Float::default(), super::page_float(70., 300.)),
                Actor::EvenPage => {
                    doc.last_section.margin_left = 90.;
                    doc.last_section.margin_right = 54.;
                    doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.page_break_before = Some(true);
                    (1, 1, 90., SizeFrom::InsideMargin, super::page_float(0., 72.), super::page_float(200., 300.))
                }
            };
            let width = if relative { 72. } else { natural };
            let float = Float { rel_w: relative.then(|| share(source, 100_000)), ..paragraph };
            let id = add(&mut doc, start, &ARTICLE.repeat(12), (width, if page == 0 { 60. } else { 200. }), TextBody::default(), float);
            let target = add(&mut doc, start + 1, "", (144., 400.), TextBody::default(), receiver);
            link(&mut doc, id, target);
            let header = matches!(actor, Actor::Header);
            if header {
                let blocks = std::mem::replace(&mut doc.body, Document::from_text("Body").body);
                let section = doc.add_part(PartKind::Header, blocks);
                doc.last_section.headers.default = Some(section);
            }
            let view = render(&doc);
            let items = if header { &view.pages[page].header } else { &view.pages[page].items };
            (frame(items, id).w, shown(items, id))
        };
        let fixed = trial(false);
        let relative = trial(true);
        measure(fixed.0, relative.0, 0.01);
        assert!(fixed.1 > 0);
        assert_eq!(fixed.1, relative.1);
    }
}

#[test]
fn relative_width_influences_autofit_but_relative_height_does_not() {
    crate::test_fonts();
    for width_fraction in [false, true] {
        let probe = |relative: bool| {
            let mut doc = Document::from_text("Body");
            let anchor = super::page_float(72., 72.);
            let placement = if width_fraction {
                Float { rel_w: relative.then(|| share(SizeFrom::Margin, 100_000)), ..anchor }
            } else {
                Float { rel_h: relative.then(|| share(SizeFrom::Margin, 50_000)), ..anchor }
            };
            let width = if width_fraction { if relative { 72. } else { doc.last_section.text_width() } } else { 144. };
            let id = add(
                &mut doc,
                0,
                &ARTICLE.repeat(if width_fraction { 6 } else { 3 }),
                (width, 20.),
                TextBody { auto_fit: true, ..Default::default() },
                placement,
            );
            frame(&render(&doc).pages[0].items, id)
        };
        let (actual, base) = (probe(true), probe(false));
        measure(actual.w, base.w, 0.01);
        measure(actual.h, base.h, 0.01);
        if !width_fraction {
            assert!(base.h < 200.);
        }
    }
}

fn section_after(doc: &mut Document, body_index: usize, section: SectionProps) {
    doc.para_mut(StoryRef::Body, &Path::top(body_index)).unwrap().section = Some(Box::new(section));
}

fn linked_part(doc: &mut Document, width: f32, relative: bool, kind: PartKind, body: &str) -> (u32, u32) {
    let id = add(
        doc,
        0,
        &ARTICLE.repeat(12),
        (if relative { 72. } else { width }, 60.),
        TextBody::default(),
        Float { rel_w: relative.then(|| share(SizeFrom::InsideMargin, 100_000)), ..super::page_float(0., 72.) },
    );
    let next = add(doc, 1, "", (144., 400.), TextBody::default(), super::page_float(200., 300.));
    link(doc, id, next);
    let content = std::mem::replace(&mut doc.body, Document::from_text(body).body);
    (id, doc.add_part(kind, content))
}

#[derive(Clone, Copy)]
enum FirstScenario {
    RestartEven,
    NextOdd,
    NextEven,
    Inherited,
    ContinuousHidden,
}

#[test]
fn a_first_page_header_takes_width_from_its_first_visible_page() {
    crate::test_fonts();
    for (scenario, expected, page) in [
        (FirstScenario::RestartEven, 36., 0),
        (FirstScenario::NextOdd, 108., 1),
        (FirstScenario::NextEven, 36., 1),
        (FirstScenario::Inherited, 108., 1),
        (FirstScenario::ContinuousHidden, 108., 1),
    ] {
        let probe = |relative: bool| {
            let mut doc = Document::from_text("Anchor A\nAnchor B");
            doc.last_section.margin_left = 36.;
            doc.last_section.margin_right = 108.;
            let body = if matches!(scenario, FirstScenario::ContinuousHidden) { "Initial\nGap\nEnd" } else { "Initial\nEnd" };
            let (id, part) = linked_part(&mut doc, expected, relative, PartKind::Header, body);
            let mut first = doc.last_section.clone();
            doc.last_section.title_page = true;
            match scenario {
                FirstScenario::RestartEven => {
                    doc.last_section.page_num_start = Some(2);
                    doc.last_section.headers.first = Some(part);
                }
                FirstScenario::NextOdd | FirstScenario::NextEven => {
                    section_after(&mut doc, 0, first);
                    doc.last_section.headers.first = Some(part);
                    if matches!(scenario, FirstScenario::NextOdd) {
                        doc.last_section.page_num_start = Some(2);
                        doc.last_section.start = SectionStart::OddPage;
                    } else {
                        doc.last_section.start = SectionStart::EvenPage;
                    }
                }
                FirstScenario::Inherited | FirstScenario::ContinuousHidden => {
                    first.headers.first = Some(part);
                    if matches!(scenario, FirstScenario::Inherited) {
                        first.page_num_start = Some(2);
                    }
                    section_after(&mut doc, 0, first);
                    if matches!(scenario, FirstScenario::ContinuousHidden) {
                        let mut bridge = doc.last_section.clone();
                        bridge.start = SectionStart::Continuous;
                        bridge.page_num_start = Some(2);
                        section_after(&mut doc, 1, bridge);
                    }
                    doc.last_section.start = SectionStart::NextPage;
                    doc.last_section.page_num_start = Some(1);
                }
            }
            let view = render(&doc);
            let sheet = &view.pages[page];
            assert_eq!(sheet.header_story, Some(part));
            assert_eq!(sheet.number.is_multiple_of(2), expected == 36.);
            (frame(&sheet.header, id).w, shown(&sheet.header, id))
        };
        let (with, fixed) = (probe(true), probe(false));
        measure(with.0, expected, 0.01);
        assert!(with.1 > 0);
        assert_eq!(with.1, fixed.1);
    }
}

#[test]
fn shared_first_page_header_and_footer_use_the_initial_rendered_dimensions() {
    crate::test_fonts();
    for start in [SectionStart::Continuous, SectionStart::NextColumn] {
        for kind in [PartKind::Header, PartKind::Footer] {
            let measure_chain = |relative, width| {
                let mut doc = Document::from_text("Anchor A\nAnchor B");
                let (id, part) = linked_part(&mut doc, width, relative, kind, "Before\nAfter the first section\nLater");
                let footer = kind == PartKind::Footer;
                let mut first = doc.last_section.clone();
                if footer {
                    first.footers.first = Some(part);
                } else {
                    first.headers.first = Some(part);
                }
                section_after(&mut doc, 0, first);
                let mut middle = doc.last_section.clone();
                middle.start = start;
                middle.title_page = true;
                (middle.margin_left, middle.margin_right) = (48., 120.);
                section_after(&mut doc, 1, middle);
                if start == SectionStart::Continuous {
                    doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().props.page_break_before = Some(true);
                }
                doc.last_section.start = SectionStart::NextPage;
                doc.last_section.title_page = true;
                (doc.last_section.margin_left, doc.last_section.margin_right) = (72., 180.);
                let view = render(&doc);
                let sheet = |section| view.pages.iter().find(|p| p.section == section && p.hf_slot == HfSlot::First).unwrap();
                let (early, late) = (sheet(1), sheet(2));
                for (sheet, even) in [(early, true), (late, false)] {
                    assert_eq!(sheet.number.is_multiple_of(2), even);
                    assert_eq!(if footer { sheet.footer_story } else { sheet.header_story }, Some(part));
                }
                let items = if footer { &early.footer } else { &early.header };
                let boundary = text(items, id).filter_map(|span| span.range.last().map(|index| span.layout.lines[index].stop)).max().unwrap();
                (frame(items, id).w, boundary)
            };
            let (relative, fixed, later) = (measure_chain(true, 0.), measure_chain(false, 48.), measure_chain(false, 180.));
            measure(relative.0, 48., 0.01);
            assert_eq!(relative.1, fixed.1);
            assert_ne!(relative.1, later.1);
        }
    }
}
