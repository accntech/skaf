//! Script direction, mixed-script shaping, and the caret positions exposed by layout.
use crate::{
    DocLayout, LayoutCache, LayoutOptions, ParaLayout, Placed, display,
    hit::VisualStep,
    layout,
    para::{ClKind, bidi_levels, visual_order},
};
use document::{
    Block, Document, InlineObject, ListKind, Paragraph, Path, Pos, StoryRef, Table,
    numbering::Level,
    para::PAGE_BREAK,
    para_block,
    props::{Align, Border, Borders, CharProps, NumRef, Rgb, TextColor},
    section::Columns,
};
use font_store::{FaceRef, FontDb, ShapeContext, ShapedGlyph, joins_cursively, shape_run_in};
use std::{ops::Range, sync::Arc};
use units::Rect;

const START: f32 = 72.;
const END: f32 = 540.;
const HEBREW_LATIN: &str = "הקובץ היה-index ליד הדלת";
const HEBREW_DIGIT: &str = "הקובץ היה-index7 ליד הדלת";

fn document(rows: &[(&str, bool)]) -> Document {
    let mut doc = Document::new();
    doc.body = rows
        .iter()
        .map(|&(text, rtl)| {
            let mut p = Paragraph::with_text(text, CharProps::default());
            p.props.bidi = rtl.then_some(true);
            para_block(p)
        })
        .collect();
    doc
}

fn render(doc: &Document, options: &LayoutOptions) -> DocLayout {
    crate::test_fonts();
    layout(doc, &mut LayoutCache::new(), options)
}

struct Example {
    model: Document,
    pages: DocLayout,
}

impl Example {
    fn load(model: Document) -> Self {
        let pages = render(&model, &LayoutOptions::default());
        Self { model, pages }
    }

    fn one(text: &str, rtl: bool) -> Self {
        Self::load(document(&[(text, rtl)]))
    }

    fn block(&self, index: usize) -> (&ParaLayout, f32) {
        self.pages
            .pages
            .iter()
            .flat_map(|p| p.items.iter())
            .find_map(|item| match item {
                Placed::Lines { path, story: StoryRef::Body, para, x, .. } if path.0.as_slice() == [index as u32] => Some((para.as_ref(), *x)),
                _ => None,
            })
            .unwrap()
    }

    fn draw(&self) -> Vec<display::Draw> {
        display::page_display(&self.model, &self.pages.pages[0], &Default::default())
    }

    fn caret(&self, row: usize, at: usize) -> f32 {
        self.pages.caret(&Pos::body(row, at)).unwrap().x
    }

    fn glyph_left(&self, at: usize) -> f32 {
        let (para, origin) = self.block(0);
        let line = &para.lines[0];
        let local = para.clusters[line.c0..line.c1].iter().position(|cluster| cluster.start == at).unwrap();
        origin + line.cl_left(line.c0 + local).unwrap()
    }
}

fn byte(text: &str, scalar: usize) -> usize {
    text.char_indices().nth(scalar).map_or(text.len(), |(index, _)| index)
}

fn near(actual: f32, wanted: f32, slack: f32) {
    assert!((actual - wanted).abs() < slack, "{actual} pt vs {wanted} pt (within {slack})");
}

fn rising(points: &[f32]) {
    assert!(points.windows(2).all(|q| q[0] < q[1]), "{points:?}");
}

fn standard(text: &str, rtl: bool) -> Vec<u8> {
    let direction = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    unicode_bidi::ParagraphBidiInfo::new(text, Some(direction)).levels.into_iter().map(|v| v.number()).collect()
}

#[test]
fn visual_reordering_conforms_to_the_embedding_levels() {
    for (levels, expected) in
        [(&[0, 0, 0, 1, 1, 1, 2, 2][..], &[0, 1, 2, 6, 7, 5, 4, 3][..]), (&[1, 1, 1], &[2, 1, 0]), (&[0, 0], &[0, 1]), (&[], &[])]
    {
        assert_eq!(visual_order(levels), expected);
    }
    let mut permutation = visual_order(&[125, 0, 125]);
    permutation.sort_unstable();
    assert_eq!(permutation, [0, 1, 2]);
    assert!(bidi_levels("Nothing joins here", false).is_empty());
    let rtl = "سلام Word ۱۴۰۳";
    let rtl_levels = bidi_levels(rtl, true);
    assert_eq!(rtl_levels.len(), rtl.len());
    assert_eq!([rtl_levels[0], rtl_levels[byte(rtl, 5)], rtl_levels[byte(rtl, 10)]], [1, 2, 2]);
    let ltr = "Hello سلام";
    let levels = bidi_levels(ltr, false);
    assert_eq!([levels[0], levels[byte(ltr, 6)]], [0, 1]);
}

#[test]
fn persian_context_keeps_latin_compounds_in_typing_order() {
    // Cross the placement of digits and separators with both paragraph
    // directions. Check the visual glyphs independently of the level array.
    let mut phrases = vec!["Ed. 9".to_owned(), "rev. 4.7 in the archive".to_owned(), "ch. 7, 8 and 9".to_owned(), "v.a. 6, 8 and 12".to_owned()];
    for (name, number) in [("copper", "4"), ("Series", "36")] {
        phrases.extend([
            format!("{number}-{name}"),
            format!("{name}-{number}"),
            format!("({number}-{name})"),
            format!("3,{number}-{name}"),
            format!("{name} {number}"),
        ]);
    }
    let prefix = "در گزارش ";
    for (tail, rtl) in phrases.iter().flat_map(|s| [(s, true), (s, false)]) {
        let sentence = format!("{prefix}{tail}");
        let first = prefix.len();
        let levels = bidi_levels(&sentence, rtl);
        assert_eq!(levels[first - 1], u8::from(rtl), "{sentence}");
        let span = &levels[first..];
        assert!(span[0].is_multiple_of(2) && span.iter().all(|n| n == &span[0]), "{sentence}: {span:?}");
        let layout = Example::one(&sentence, rtl);
        let x: Vec<_> = tail.char_indices().map(|(i, _)| layout.glyph_left(i + first)).collect();
        rising(&x);
        let first_word = layout.glyph_left(0);
        assert!(x.iter().all(|&value| if rtl { value < first_word } else { value > first_word }));
    }
}

#[test]
fn punctuation_and_controls_keep_their_paragraph_or_embedding_level() {
    let sentence = "در دفتر Atlas 34. پایان";
    let end = sentence.find('.').unwrap();
    assert_eq!(bidi_levels(sentence, true)[end - 1..end + 2], [2, 1, 1]);
    let clause = "مثال:2-naphthol";
    let (prefix, _) = clause.split_once(':').unwrap();
    let levels = bidi_levels(clause, true);
    assert_eq!(levels[prefix.len()], 1);
    assert!(levels[prefix.len() + 1..].iter().all(|&n| n == 2));
    let iso = "سلام \u{2067}2-x\u{2069}";
    let payload = iso.find("2-x").unwrap();
    assert_eq!(bidi_levels(iso, true)[payload..payload + 3], [4, 4, 4]);
    let lre = "سلام \u{202A} foo\u{202C}";
    let payload = lre.find(" foo").unwrap();
    let actual = bidi_levels(lre, true);
    assert_eq!(actual[payload..payload + 4], [2, 2, 2, 2]);
    assert_eq!(actual, standard(lre, true));

    for rtl in [false, true] {
        for text in ["نامهٔ Orbit", "نامهٔOrbit"] {
            let mark = text.find('ٔ').unwrap();
            let word = text.find("Orbit").unwrap();
            let levels = bidi_levels(text, rtl);
            assert_eq!(levels[mark], levels[mark - 1]);
            assert_eq!(levels[word] % 2, 0);
            if word > mark + 'ٔ'.len_utf8() {
                assert_eq!(levels[word - 1], u8::from(rtl));
            }
        }
    }
    for text in ["سال 5-10", "سال 2 و 3", "سلام 2\tx"] {
        assert_eq!(bidi_levels(text, true), standard(text, true));
    }
}

#[test]
fn hebrew_prefixes_keep_the_boundary_before_a_latin_suffix() {
    let boundary = [
        HEBREW_LATIN,
        HEBREW_DIGIT,
        "שה(timing) לא",
        "שה high-speed לא",
        "שה\u{202a}-timing\u{202c} לא",
        "שה-v2.0 לא",
        "שה\u{05bc}-timing2 לא",
        "שה\u{2013}timing2 לא",
        "שה/timing2 לא",
    ];
    for text in boundary {
        assert_eq!(bidi_levels(text, true), standard(text, true), "{text}");
    }
    for text in [HEBREW_LATIN, HEBREW_DIGIT] {
        assert_eq!(bidi_levels(text, false), standard(text, false));
        let dash = text.find('-').unwrap();
        let latin = dash + 1;
        let past = text[latin..].find(' ').unwrap() + latin;
        let hebrew = text[..dash].char_indices().next_back().unwrap().0;
        let rtl = Example::one(text, true);
        let x = |at| rtl.glyph_left(at);
        rising(&[x(latin), x(past - 1), x(dash), x(hebrew)]);
        let ltr = Example::one(text, false);
        assert!(ltr.glyph_left(dash) < ltr.glyph_left(latin));
    }
    for suffix in ["2-naphthol", "Windows 11"] {
        let text = format!("שה-{suffix} לא");
        let dash = text.find('-').unwrap();
        let start = dash + 1;
        let end = start + suffix.len();
        let levels = bidi_levels(&text, true);
        assert_eq!(levels[dash], 1);
        assert!(levels[start..end].iter().all(|&n| n == 2), "{text}");
        let shown = Example::one(&text, true);
        rising(&[shown.glyph_left(start), shown.glyph_left(end - 1), shown.glyph_left(dash), shown.glyph_left('ש'.len_utf8())]);
    }

    let text = "האגם קר -8F מאד";
    let minus = text.find('-').unwrap();
    assert_eq!(bidi_levels(text, true)[minus..minus + 3], [2, 2, 2]);
    let text = "Hello \u{202B}שה-2-naphthol\u{202C} end";
    let dash = text.find('-').unwrap();
    let levels = bidi_levels(text, false);
    assert_eq!(levels[dash], 1);
    assert!(levels[dash + 1..dash + 11].iter().all(|&level| level == 2));

    for (text, mark_level) in [("שה-\u{05bc}2-naphthol לא", 0), ("שה\u{05bc}-2-naphthol לא", 1)] {
        let dash = text.find('-').unwrap();
        let mark = text.find('\u{05bc}').unwrap();
        let latin = text.find('2').unwrap();
        let page = Example::one(text, false);
        let levels = bidi_levels(text, false);
        assert_eq!(levels[mark], mark_level);
        assert_eq!(levels[dash], 0);
        assert!(levels[latin..latin + "2-naphthol".len()].iter().all(|&level| level == 0));
        rising(&[page.glyph_left('ש'.len_utf8()), page.glyph_left(dash), page.glyph_left(latin)]);
    }
}

#[test]
fn pure_and_embedded_rtl_runs_use_the_correct_edges() {
    let rtl = "سلام دنیا";
    let placed = Example::one(rtl, true);
    near(placed.caret(0, 0), END, 0.5);
    let mut previous = f32::INFINITY;
    for (at, _) in rtl.char_indices() {
        let current = placed.caret(0, at);
        assert!(current < previous + 0.01);
        previous = current;
    }
    assert!(placed.caret(0, rtl.len()) < previous);
    assert!(placed.glyph_left(0) > placed.glyph_left(byte(rtl, 5)));
    let mixed = "Hello سلام world";
    let placed = Example::one(mixed, false);
    near(placed.glyph_left(0), START, 0.5);
    let indices = [0, 9, 6, 11];
    rising(&indices.map(|at| placed.glyph_left(byte(mixed, at))));
}

#[test]
fn arabic_script_does_not_reverse_latin_names_or_either_digit_set() {
    let runs = ["کرایه", "631", "سکه", "Pilot", "۱۴۸۲"];
    let body = runs.join(" ");
    let text = format!("{body}.");
    let page = Example::one(&text, true);
    let measured = runs.map(|run| {
        let start = text.find(run).unwrap();
        let x: Vec<_> = run.char_indices().map(|(byte, _)| page.glyph_left(start + byte)).collect();
        if run.is_ascii() || run.starts_with('۱') {
            rising(&x);
        }
        x.into_iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(left, right), edge| (left.min(edge), right.max(edge)))
    });
    let [first, _, middle, name, _] = measured;
    assert!(name.1 < middle.0 && middle.1 < first.0);
    let stop = page.glyph_left(body.len());
    assert!(body.char_indices().all(|(at, _)| page.glyph_left(at) + 0.01 >= stop));
}

#[test]
fn mixed_script_positions_round_trip_through_pointer_hit_testing() {
    for (text, rtl) in [
        ("سلام world ۱۲۳", true),
        ("Hello سلام دنیا end", false),
        ("کتاب «Skaf Docs» (نسخه ۲)", true),
        (HEBREW_LATIN, true),
        (HEBREW_LATIN, false),
        (HEBREW_DIGIT, true),
        (HEBREW_DIGIT, false),
    ] {
        let page = Example::one(text, rtl);
        let positions = page.block(0).0.line_offsets(0);
        assert!(positions.len() > 5);
        for at in positions {
            let caret = page.pages.caret(&Pos::body(0, at)).unwrap();
            let found = page.pages.hit(caret.page, caret.x, caret.top + caret.height / 2., StoryRef::Body).unwrap();
            near(page.pages.caret(&found).unwrap().x, caret.x, 0.01);
        }
    }
}

#[test]
fn visual_navigation_visits_every_distinct_caret_once() {
    let page = Example::one("سلام world", true);
    let (layout, x) = page.block(0);
    let mut expected: Vec<_> = layout.line_carets(0).into_iter().filter_map(|(_, value)| value.map(|z| z + x)).collect();
    expected.sort_by(|a, b| b.total_cmp(a));
    expected.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    let mut where_now = Pos::body(0, 0);
    for value in expected {
        near(page.caret(0, where_now.off), value, 0.01);
        match page.pages.visual_step(&where_now, true, 0).unwrap() {
            VisualStep::Position(next) => {
                assert!(page.caret(0, next.off) < page.caret(0, where_now.off));
                where_now = next;
            }
            VisualStep::Boundary(limit) => assert!(limit.right_to_left),
        }
    }
    assert!(matches!(
        page.pages.visual_step(&where_now, true, 0),
        Some(VisualStep::Boundary(crate::hit::VisualBoundary { right_to_left: true, .. }))
    ));
}

#[test]
fn selecting_across_a_direction_change_can_produce_separate_painted_bands() {
    let text = "Hello سلام world";
    let page = Example::one(text, false);
    for (a, b, spans) in [(3, 8, 2), (6, 10, 1)] {
        let start = Pos::body(0, byte(text, a));
        let stop = Pos::body(0, byte(text, b));
        let painted = page.pages.selection_rects(&page.model, &start, &stop, 0);
        assert_eq!(painted.len(), spans, "{a}..{b}: {painted:?}");
        assert!(painted.iter().all(|(page, bounds)| *page == 0 && bounds.w > 0.));
    }
}

#[test]
fn alignment_keeps_empty_lines_and_indents_at_the_rtl_paragraph_start() {
    let text = "متن فارسی";
    let mut doc = document(&[(text, true), (text, true), (text, true), ("", true), ("سطر\n", true)]);
    paragraph(&mut doc, 0).props.indent_left = Some(36.);
    paragraph(&mut doc, 1).props.align = Some(Align::Right);
    paragraph(&mut doc, 2).props.align = Some(Align::Center);
    let page = Example::load(doc);
    near(page.caret(0, 0), END - 36., 0.5);
    near(page.caret(1, text.len()), START, 0.5);
    near((page.caret(2, 0) + page.caret(2, text.len())) / 2., (START + END) / 2., 1.);
    near(page.caret(3, 0), END, 0.5);
    near(page.caret(4, "سطر\n".len()), END, 0.5);
}

#[test]
fn painted_glyphs_of_wrapped_rtl_text_stay_in_the_body() {
    let text = "در نقشه مسیر شمالی با Atlas و عدد ۳۲۱ نمایش داده شد. ".repeat(12);
    let page = Example::one(&text, true);
    let mut visible = 0;
    for item in page.draw() {
        if let display::Draw::Glyphs { glyphs, text, ranges, .. } = item {
            for (index, (_, x, _)) in glyphs.into_iter().enumerate() {
                if ranges.get(index).and_then(|r| text.get(r.clone())).is_none_or(|fragment| !fragment.trim().is_empty()) {
                    assert!((START - 1. ..=END + 1.).contains(&x));
                    visible += 1;
                }
            }
        }
    }
    assert!(visible > 100);
    let (para, x) = page.block(0);
    assert!(para.lines.len() > 3);
    let right_edge = para.lines[0].vis.iter().map(|glyph| glyph.x + glyph.w).fold(0., f32::max);
    near(x + right_edge, END, 1.);
}

#[test]
fn malformed_explicit_bidi_controls_leave_layout_navigation_and_paint_usable() {
    let rle = '\u{202b}';
    let pop = '\u{202c}';
    let isolate = '\u{2067}';
    let end_isolate = '\u{2069}';
    let cases = [
        format!("{rle}{rle}{pop}{pop}{pop}note{isolate}دریا{end_isolate}{end_isolate}"),
        ['\u{064f}', '\u{0650}', '\u{200c}', '\u{200d}'].into_iter().collect(),
        format!("{pop}\u{200f}\t\u{200e}\n{end_isolate}"),
        format!("{}کتاب{}", "[".repeat(10), ")".repeat(8)),
        "\u{202e}".repeat(211),
    ];
    for text in cases {
        let text = text.as_str();
        for rtl in [false, true] {
            let page = Example::one(text, rtl);
            let _ = page.draw();
            for (offset, _) in text.char_indices().chain([(text.len(), '\0')]) {
                let position = Pos::body(0, offset);
                let _ = page.pages.caret(&position);
                for left in [true, false] {
                    let _ = page.pages.visual_step(&position, left, 0);
                }
            }
            let _ = page.pages.selection_rects(&page.model, &Pos::body(0, 0), &Pos::body(0, text.len()), 0);
        }
    }
}

fn paragraph(doc: &mut Document, n: usize) -> &mut Paragraph {
    doc.para_mut(StoryRef::Body, &Path::top(n)).unwrap()
}

fn number(doc: &mut Document, span: Range<usize>, id: u32) {
    for i in span {
        paragraph(doc, i).props.numbering = Some(NumRef::new(id, 0));
    }
}

#[test]
fn rtl_number_labels_sit_at_the_start_in_mirrored_punctuation_order() {
    for (formatted, expected, visual) in [("%1.", "1.", ".1"), ("(%1)", "(1)", "(1)")] {
        let mut doc = document(&[("مورد اول", true), ("مورد دوم", true)]);
        let id = Arc::make_mut(&mut doc.numbering).try_add_levels(None, vec![Level { text: formatted.into(), ..Default::default() }]).unwrap();
        number(&mut doc, 0..2, id);
        let page = Example::load(doc);
        let (layout, x) = page.block(0);
        let label = layout.label.as_ref().unwrap();
        let left = x + label.x;
        assert!(left + 0.5 >= page.caret(0, 0));
        assert!(left + label.width <= END + 0.5);
        assert_eq!(label.text, expected);
        let face = &layout.styles[label.style as usize].face;
        let glyphs: Vec<_> = visual.chars().map(|ch| face.glyph_for(ch)).collect();
        let mut drawing = label.glyphs.clone();
        drawing.sort_by(|a, b| a.offset[0].total_cmp(&b.offset[0]));
        assert_eq!(drawing.iter().map(|p| p.gid).collect::<Vec<_>>(), glyphs);
    }
}

#[test]
fn list_markers_follow_alignment_in_both_paragraph_directions() {
    for (text, rtl) in [("alpha beta", false), ("مورد اول", true)] {
        let mut doc = document(&[(text, rtl); 4]);
        let id = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Bullet);
        number(&mut doc, 0..4, id);
        for (index, align) in [(1, Align::Center), (2, Align::Right), (3, Align::Justify)] {
            paragraph(&mut doc, index).props.align = Some(align);
        }
        let page = Example::load(doc);
        let mut offsets = Vec::new();
        let mut spacing = Vec::new();
        for index in 0..4 {
            let (layout, origin) = page.block(index);
            let label = layout.label.as_ref().unwrap();
            let lo = origin + label.x;
            let hi = lo + label.width;
            assert!(lo >= START - 0.5 && hi <= END + 0.5);
            let caret = page.caret(index, 0);
            let (offset, gap) = if rtl { (END - caret, lo - caret) } else { (caret - START, caret - hi) };
            offsets.push(offset);
            spacing.push(gap);
        }
        assert!((0. ..40.).contains(&spacing[0]));
        for &value in &spacing[1..] {
            near(value, spacing[0], 0.5)
        }
        assert!(offsets[0] + 5. < offsets[1] && offsets[1] + 5. < offsets[2]);
        near(offsets[3], offsets[0], 0.5);
    }
}

#[test]
fn list_marker_highlights_fit_between_wrapped_text_and_adjacent_lines() {
    use document::numbering::LevelSuffix;

    for (text, rtl) in [("A long item wraps onto a second line. ", false), ("عنوان القائمة يمتد إلى السطر التالي. ", true)]
    {
        for (kind, suffix) in [
            (ListKind::Numbered, LevelSuffix::Nothing),
            (ListKind::Numbered, LevelSuffix::Tab),
            (ListKind::Bullet, LevelSuffix::Nothing),
            (ListKind::Bullet, LevelSuffix::Tab),
        ] {
            let text = text.repeat(10);
            let mut doc = document(&[(&text, rtl), (&text, rtl)]);
            let mut levels = document::numbering::levels_for(kind);
            levels[0].suffix = suffix;
            let id = Arc::make_mut(&mut doc.numbering).try_add_levels(None, levels).unwrap();
            number(&mut doc, 0..2, id);
            let page = Example::load(doc);
            let bounds: Vec<_> = page.pages.list_marker_highlights(0, StoryRef::Body).collect();
            assert_eq!(bounds.len(), 2);
            for ((pos, [highlight, gap], _), (_, ink, _)) in bounds.iter().zip(page.pages.list_markers(0, StoryRef::Body)) {
                let row = pos.path.0[0] as usize;
                let (layout, origin) = page.block(row);
                let first = &layout.lines[0];
                assert!(layout.lines.len() > 1);
                near(highlight.w, ink.w + if suffix == LevelSuffix::Tab { 6. } else { 3. }, 0.01);
                assert!(highlight.h >= ink.h);
                assert!(highlight.h <= first.height + 0.01);
                near(highlight.y, gap.y, 0.01);
                near(highlight.h, gap.h, 0.01);
                let text_edges = (first.c0..first.c1).filter_map(|i| if rtl { first.cl_right(i) } else { first.cl_left(i) });
                if rtl {
                    let edge = origin + text_edges.reduce(f32::max).unwrap();
                    near(highlight.right(), ink.right() + 3., 0.01);
                    near(gap.x, edge + if suffix == LevelSuffix::Tab { 2. } else { 0. }, 0.01);
                    near(gap.right(), highlight.x, 0.01);
                } else {
                    let edge = origin + text_edges.reduce(f32::min).unwrap();
                    near(highlight.x, ink.x - 3., 0.01);
                    near(gap.x, highlight.right(), 0.01);
                    near(gap.right(), edge - if suffix == LevelSuffix::Tab { 2. } else { 0. }, 0.01);
                }
                assert_eq!(gap.w > 0.01, suffix == LevelSuffix::Tab);
            }
            let band = |i: usize| bounds[i].1[0].union(&bounds[i].1[1]);
            assert!(!band(0).intersects(&band(1)));
        }
    }
}

#[test]
fn a_list_after_an_opening_page_break_keeps_the_alignment_of_its_text() {
    for (heading, rtl) in [("SUMMER FIELD NOTES ARCHIVE", false), ("عنوان القسم", true)] {
        for kind in [ListKind::Numbered, ListKind::Bullet] {
            for align in [Align::Left, Align::Center, Align::Right, Align::Justify] {
                for tail in ["", "\tTail"] {
                    let make = |break_before: bool| {
                        let text = if break_before { format!("{PAGE_BREAK}{heading}{tail}") } else { format!("{heading}{tail}") };
                        let mut doc = document(&[("Preface", false), (&text, rtl)]);
                        let numbering = Arc::make_mut(&mut doc.numbering);
                        let id = numbering.add_list(kind);
                        for level in numbering.abstracts.iter_mut().filter_map(|a| a.levels.first_mut()) {
                            (level.start, level.indent, level.hanging) = (2, 14.2, 14.2);
                        }
                        number(&mut doc, 1..2, id);
                        paragraph(&mut doc, 1).props.align = Some(align);
                        Example::load(doc)
                    };
                    let plain = make(false);
                    let split = make(true);
                    let marker_x = |page: &Example| {
                        let (para, origin) = page.block(1);
                        origin + para.label.as_ref().unwrap().x
                    };
                    near(marker_x(&split), marker_x(&plain), 0.01);
                    near(split.caret(1, PAGE_BREAK.len_utf8()), plain.caret(1, 0), 0.01);
                    assert_eq!(split.block(1).0.label_line(), 1);
                    assert_eq!(split.pages.pages.len(), 2);
                    assert!(split.pages.pages[1].items.iter().any(|piece| match piece {
                        Placed::Lines { path, l0, l1, .. } => path.0.as_slice() == [1] && (*l0..*l1).contains(&1),
                        _ => false,
                    }));
                }
            }
        }
    }
}

#[test]
fn inline_images_and_drag_frames_follow_the_visual_cluster_in_rtl_text() {
    let text = "متن  بیشتر";
    let mut doc = document(&[(text, true)]);
    let offset = byte(text, 4);
    doc.insert_object(
        &Pos::body(0, offset),
        InlineObject::Image {
            media: "picture".into(),
            w: 30.,
            h: 20.,
            alt: "An inline picture".into(),
            float: Default::default(),
            crop: Default::default(),
            fx: Default::default(),
            ole: None,
        },
        &CharProps::default(),
    )
    .unwrap();
    let page = Example::load(doc);
    let (body, _) = page.block(0);
    let line = &body.lines[0];
    let index = (line.c0..line.c1).find(|&i| matches!(body.clusters[i].kind, ClKind::Object(_))).unwrap();
    let left = page.glyph_left(offset);
    let width = line.cl_right(index).unwrap() - line.cl_left(index).unwrap();
    let pictures: Vec<_> = page
        .draw()
        .into_iter()
        .filter_map(|item| match item {
            display::Draw::Image { rect, .. } => Some(rect),
            _ => None,
        })
        .collect();
    let [picture] = pictures.as_slice() else { panic!("expected one picture, {pictures:?}") };
    near(picture.x, left, 0.5);
    near(picture.right(), left + width, 0.5);
    assert!(left < END - 20.);
    near(page.pages.object(&Pos::body(0, offset), 0).unwrap().rect.x, left, 0.5);
}

#[test]
fn character_border_uses_the_whole_visual_word_extent() {
    let text = "کتاب خوب";
    let mut doc = document(&[(text, true)]);
    let end = text.find(' ').unwrap();
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, end), &|c| c.border = Some(Border::single(0.5))).unwrap();
    let page = Example::load(doc);
    let (para, origin) = page.block(0);
    let line = &para.lines[0];
    let visual: Vec<_> = (line.c0..line.c1)
        .filter(|&i| para.clusters[i].end <= end)
        .map(|i| (origin + line.cl_left(i).unwrap(), origin + line.cl_right(i).unwrap()))
        .collect();
    let left = visual.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let right = visual.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
    let border = page
        .draw()
        .into_iter()
        .find_map(|item| match item {
            display::Draw::Line { x0, x1, y0, y1, .. } if (y0 - y1).abs() < 0.01 && (x1 - x0).abs() > 1. => Some((x0.min(x1), x0.max(x1))),
            _ => None,
        })
        .unwrap();
    near(border.0, left, 0.5);
    near(border.1, right, 0.5);
}

#[test]
fn rtl_table_columns_are_mirrored_with_physical_cell_padding() {
    let mut table = Table::new(1, 3, 300.);
    table.props.bidi_visual = true;
    table.props.cell_margins = Some([0., 10., 0., 2.]);
    for (index, cell) in table.rows[0].cells.iter_mut().enumerate() {
        cell.blocks = vec![para_block(Paragraph::with_text(&format!("cell {index}"), Default::default()))];
    }
    table.rows[0].cells[0].props.borders = Some(Borders { outer: [None, None, None, Some(Border::single(3.))], ..Default::default() });
    let mut doc = Document::from_text("Before\nAfter");
    doc.body.insert(1, Arc::new(Block::Grid(table)));
    let pages = render(&doc, &LayoutOptions::default());
    let items = &pages.pages[0].items;
    let mut cells = [Rect::default(); 3];
    for item in items {
        if let Placed::Cell { cell, rect, .. } = item {
            cells[*cell] = *rect;
        }
    }
    let [first, middle, last] = cells;
    rising(&[last.x, middle.x, first.x]);
    near(first.right(), END, 2.);
    near(last.x, END - 300., 2.);
    near(last.right(), middle.x, 0.01);
    near(middle.right(), first.x, 0.01);
    let first_text = items
        .iter()
        .find_map(|item| match item {
            Placed::Lines { path, x, .. } if path.0.as_slice() == [1, 0, 0, 0] => Some(*x),
            _ => None,
        })
        .unwrap();
    near(first_text, first.x + 10., 0.5);
    let vertical: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            Placed::Rule { x0, x1, border, .. } if (x0 - x1).abs() < 0.01 && (border.metrics.width - 3.).abs() < 0.01 => Some(*x0),
            _ => None,
        })
        .collect();
    assert_eq!(vertical.len(), 1);
    near(vertical[0], first.right(), 0.01);
    let (_, path, row, column) = pages.cell_at(0, first.x + first.w / 2., first.y + 2.).unwrap();
    assert_eq!((path, row, column), (Path::top(1), 0, 0));
}

#[test]
fn rtl_sections_flow_from_the_right_column_past_a_centered_separator() {
    let mut doc = Document::from_text(&"Newspaper columns start near the binding. ".repeat(220));
    doc.last_section.rtl = true;
    doc.last_section.columns = Columns { count: 2, space: 36., separator: true, widths: vec![] };
    let page = Example::load(doc);
    let items = &page.pages.pages[0].items;
    let line_origins: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            Placed::Lines { x, .. } => Some(*x),
            _ => None,
        })
        .collect();
    near(line_origins[0], START + 252., 1.);
    assert!(line_origins.iter().any(|x| (x - START).abs() < 1.));
    assert!(page.caret(0, 0) > START + 251.);
    let rules: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            Placed::Rule { x0, x1, .. } if (x0 - x1).abs() < 0.01 => Some(*x0),
            _ => None,
        })
        .collect();
    assert_eq!(rules, [(START + END) / 2.]);
}

fn persian_face() -> Option<FaceRef> {
    crate::test_fonts();
    FontDb::global().fallback_for('ب', 0).map(|face| FaceRef::of(&face)).filter(|face| face.covers('پ'))
}

fn shaped_letters(glyphs: &[ShapedGlyph]) -> Vec<Vec<u32>> {
    glyphs.chunk_by(|a, b| a.cluster == b.cluster).map(|chunk| chunk.iter().map(|glyph| glyph.gid).collect()).collect()
}

fn codes(text: &str, font: &FaceRef, rtl: bool, joined: ShapeContext<'_>) -> Vec<ShapedGlyph> {
    shape_run_in(font, text, &[], |c| c, rtl, joined)
}

#[test]
fn persian_shaping_respects_join_context_yeh_and_bracket_mirroring() {
    let Some(font) = persian_face() else { return };
    let shape = |text, rtl| codes(text, &font, rtl, ShapeContext::default());
    let isolated = shaped_letters(&shape("ب", true));
    let connected = shape("ببب", true);
    let groups = shaped_letters(&connected);
    assert_eq!((isolated.len(), groups.len()), (1, 3));
    assert!(groups.iter().any(|g| g != &isolated[0]));
    assert!(connected.iter().all(|g| g.gid != 0));
    assert!(connected.is_sorted_by_key(|g| g.cluster));
    assert_eq!(shaped_letters(&shape("ب\u{200C}ب", true)).first(), isolated.first());

    let yeh_word = shape("می", true);
    let yeh = shaped_letters(&yeh_word);
    assert_eq!(yeh.len(), 2);
    assert!(yeh_word.iter().all(|g| g.gid != 0));
    assert_ne!(yeh.first(), shaped_letters(&shape("م", true)).first());
    let open = shape("(", true);
    let close = shape(")", false);
    if let (Some(a), Some(b)) = (open.first(), close.first())
        && b.gid != 0
    {
        assert_eq!(a.gid, b.gid);
    }
}

#[test]
fn shaping_one_letter_draws_only_that_letter_even_with_joining_context() {
    let Some(font) = persian_face() else { return };
    let word = shaped_letters(&codes("ببب", &font, true, ShapeContext::default()));
    let isolated = shaped_letters(&codes("ب", &font, true, ShapeContext::default()));
    for (before, after, position) in [("", "ب", 0), ("ب", "ب", 1), ("ب", "", 2), ("بَ", "", 2)] {
        let joined = shaped_letters(&codes("ب", &font, true, ShapeContext::new(before, after)));
        assert_eq!(joined.first(), word.get(position));
        assert_eq!(joined.len(), 1);
    }
    for (before, after) in [("ب\u{200C}", ""), ("a", "b")] {
        assert_eq!(shaped_letters(&codes("ب", &font, true, ShapeContext::new(before, after))), isolated);
    }
    assert_eq!(shaped_letters(&codes("ب", &font, true, ShapeContext::new("ببب", "ببب"))).len(), 1);
}

fn visible_letters(layout: &DocLayout) -> Vec<Vec<u32>> {
    let para = layout
        .pages
        .iter()
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, path, para, .. } if path.0.as_slice() == [0] => Some(para),
            _ => None,
        })
        .unwrap();
    para.clusters.iter().filter(|c| c.g0 < c.g1).map(|c| para.glyphs[c.g0 as usize..c.g1 as usize].iter().map(|g| g.gid).collect()).collect()
}

fn styled(text: &str, regions: &[(usize, usize)], mutate: &dyn Fn(&mut CharProps)) -> Document {
    let mut doc = document(&[(text, true)]);
    for &(left, right) in regions {
        let (a, b) = (byte(text, left), byte(text, right));
        doc.format_range(&Pos::body(0, a), &Pos::body(0, b), mutate).unwrap();
    }
    doc
}

fn painted_char(p: &mut CharProps) {
    p.color = Some(TextColor::explicit(Rgb(192, 0, 0)));
}

#[test]
fn changing_a_run_style_does_not_break_cursive_connections() {
    if persian_face().is_none() {
        return;
    }
    let text = "بببب";
    let calibration = visible_letters(&Example::one(text, true).pages);
    assert_eq!(calibration.len(), 4);
    assert_ne!(calibration[0], calibration[1]);
    assert_ne!(calibration[1], calibration[3]);
    let mut transitions: Vec<_> = (0..4).map(|i| vec![(i, i + 1)]).collect();
    transitions.extend([vec![(1, 3)], vec![(0, 1), (2, 3)]]);
    for edits in transitions {
        let proposed = styled(text, &edits, &painted_char);
        assert!(proposed.para_at(&Pos::body(0, 0)).unwrap().runs.len() > 1);
        assert_eq!(visible_letters(&Example::load(proposed).pages), calibration, "{edits:?}");
    }
    let text = "بَب";
    let plain = visible_letters(&Example::one(text, true).pages);
    let other = visible_letters(&Example::load(styled(text, &[(1, 2)], &painted_char)).pages);
    assert_eq!(plain.last(), other.last());
    assert!(other.first().unwrap().iter().all(|id| plain[0].contains(id)));
}

#[test]
fn cursive_connections_follow_the_text_visible_in_each_review_mode() {
    if persian_face().is_none() {
        return;
    }
    let full = visible_letters(&Example::one("ببب", true).pages);
    let short = visible_letters(&Example::one("بب", true).pages);
    assert_eq!((full.len(), short.len()), (3, 2));
    let deletion = styled("ببب", &[(1, 2)], &|c| c.del = Some(0));
    let hidden = styled("ببب", &[(1, 2)], &|c| c.hidden = Some(true));
    for (doc, options, expected) in [
        (&deletion, LayoutOptions::default(), &full),
        (&deletion, LayoutOptions { hide_deleted: true, ..Default::default() }, &short),
        (&hidden, LayoutOptions::default(), &short),
        (&hidden, LayoutOptions { show_hidden: true, ..Default::default() }, &full),
    ] {
        assert_eq!(&visible_letters(&render(doc, &options)), expected);
    }
}

#[test]
fn tabs_latin_runs_and_drop_cap_boundaries_prevent_false_joins() {
    if persian_face().is_none() {
        return;
    }
    let isolated = visible_letters(&Example::one("ب", true).pages);
    assert_eq!(isolated.len(), 1);
    for formats in [&[][..], &[(0, 1)], &[(2, 3)]] {
        let letters = visible_letters(&Example::load(styled("ب\tب", formats, &painted_char)).pages);
        assert_eq!(letters.first(), isolated.first());
        assert_eq!(letters.last(), isolated.first());
    }
    let latin = styled("xب", &[(0, 1)], &painted_char);
    assert_eq!(visible_letters(&Example::load(latin).pages).last(), isolated.first());
    let connected = visible_letters(&Example::one("بب", true).pages);
    for region in [&[][..], &[(0, 1)]] {
        let mut doc = styled("ببب", region, &painted_char);
        paragraph(&mut doc, 0).props.drop_cap = Some(2);
        let letters = visible_letters(&Example::load(doc).pages);
        assert_eq!(letters.get(letters.len().saturating_sub(2)..), Some(connected.as_slice()));
    }
}

#[test]
fn persian_word_with_a_mark_prefers_one_fallback_face_for_the_word() {
    if persian_face().is_none() {
        return;
    }
    let text = "پژوهشگرِ گرامی";
    let page = Example::one(text, true);
    let (body, _) = page.block(0);
    let end = text.find(' ').unwrap();
    let faces: Vec<_> = body.clusters.iter().take_while(|c| c.end <= end).map(|cluster| body.styles[cluster.style as usize].face.id()).collect();
    assert!(!faces.is_empty());
    assert!(faces.iter().all(|id| *id == faces[0]));
    assert!(body.glyphs.iter().all(|glyph| glyph.gid != 0));
}

#[test]
fn glyph_sources_preserve_logical_text_and_cover_a_whole_ligature() {
    let text = "سلام Skaf Docs می‌خواهم";
    let page = Example::one(text, true);
    let liga = persian_face().is_some_and(|f| {
        let found = codes("لا", &f, true, ShapeContext::default());
        !found.is_empty() && found.iter().all(|entry| entry.cluster == 0)
    });
    let mut recovered = String::new();
    for draw in page.draw() {
        if let display::Draw::Glyphs { glyphs, text, ranges, .. } = draw {
            assert_eq!(ranges.len(), glyphs.len());
            for bounds in ranges {
                let source = text.get(bounds).unwrap();
                assert!(!source.is_empty());
                if liga {
                    assert_ne!(source, "ل")
                }
            }
            recovered.push_str(&text);
        }
    }
    assert_eq!(recovered.replace(' ', ""), text.replace(' ', ""));
}

#[test]
fn cursive_script_recognition_excludes_isolated_marks_and_ordinary_letters() {
    for ch in ['ب', 'پ', 'ܐ', 'ᠠ', 'ߊ', '𞤀'] {
        assert!(joins_cursively(ch), "{ch}")
    }
    for ch in ['a', 'é', '’', 'я', 'א', '中', ' ', '\t', '\u{FFFC}', '\u{200C}', 'َ'] {
        assert!(!joins_cursively(ch), "{ch:?}");
    }
}
