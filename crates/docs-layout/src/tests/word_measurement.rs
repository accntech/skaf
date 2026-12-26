use super::*;
use skaf_docs_model::{
    CharProps, Paragraph, Run,
    para::{Anchor, Float, OBJ, Wrap},
    para_block,
};

pub(crate) const SCALE: usize = 8;

fn thread_cpu_nanos() -> Option<u64> {
    std::fs::read_to_string("/proc/thread-self/schedstat").ok()?.split_ascii_whitespace().next()?.parse().ok()
}

fn elapsed(mut run: impl FnMut()) -> f64 {
    let cpu_start = thread_cpu_nanos();
    let start = std::time::Instant::now();
    run();
    let cpu_elapsed = cpu_start.zip(thread_cpu_nanos()).and_then(|(begin, end)| end.checked_sub(begin)).filter(|&interval| interval > 0);
    cpu_elapsed.map_or_else(|| start.elapsed().as_secs_f64(), |ns| std::time::Duration::from_nanos(ns).as_secs_f64())
}

pub(crate) fn cost_ratio(scale: usize, mut base: impl FnMut(), mut growing: impl FnMut()) -> (f64, f64, f64) {
    base();
    growing();
    let mut short = f64::INFINITY;
    let mut long = f64::INFINITY;
    for _ in 0..5 {
        let sample = elapsed(|| {
            for _ in 0..scale {
                base();
            }
        });
        short = short.min(sample / scale as f64);
        long = long.min(elapsed(&mut growing));
    }
    (short, long, long / short.max(1e-9))
}

pub(crate) fn layout_time_ratio(build: impl Fn(usize) -> Document, count: usize, options: &LayoutOptions) -> (f64, f64, f64) {
    let input = [build(count), build(count * SCALE)];
    let measure = |slot: usize| drop(layout(&input[slot], &mut LayoutCache::new(), options));
    cost_ratio(SCALE, || measure(0), || measure(1))
}

fn adjacent_float(width: f32, height: f32, distance: f32) -> InlineObject {
    let options = Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, dist: distance, ..Default::default() };
    rect_shape(width, height, options)
}

fn without_breaks(length: usize, mixed: bool) -> Document {
    let mut doc = Document::from_text(&"a".repeat(length));
    if mixed {
        let p = doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
        let alternating = (0..).map(|n| if n % 2 == 0 { 50.0 } else { -50.0 });
        p.runs = p
            .text
            .as_bytes()
            .chunks(64)
            .zip(alternating)
            .map(|(slice, spacing)| Run::new(slice.len(), CharProps { spacing: Some(spacing), ..Default::default() }))
            .collect();
    }
    doc.insert_object(&Pos::body(0, 0), adjacent_float(144., 100., 9.), &CharProps::default()).unwrap();
    doc
}

fn ratio(build: impl Fn(usize) -> Document, length: usize, label: &str) {
    let (small, large, ratio) = layout_time_ratio(build, length, &LayoutOptions::default());
    eprintln!("{label}: {small:.4}s to {large:.4}s ({ratio:.1}x)");
    assert!(ratio < 24.0, "{label}: 8x input took {ratio:.1}x the time");
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation affects time scaling")]
fn word_measurement_beside_a_float_scales_linearly_with_both_advance_patterns() {
    crate::test_fonts();
    for (name, alternating) in [("uniform", false), ("alternating", true)] {
        ratio(|size| without_breaks(size, alternating), 50_000, name);
    }
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation affects elapsed time")]
fn rendering_a_megabyte_word_beside_a_float_meets_the_elapsed_time_budget() {
    crate::test_fonts();
    let doc = without_breaks(1_000_000, false);
    let start = std::time::Instant::now();
    drop(lay(&doc));
    assert!(start.elapsed().as_secs() < 15, "{:?}", start.elapsed());
}

fn cluster(advance: f32, break_after: bool, kind: para::ClKind) -> para::Cluster {
    para::Cluster {
        start: 0,
        end: 1,
        adv: advance,
        kind,
        style: 0,
        g0: 0,
        g1: 1,
        break_after,
        obj_h: 0.,
        obj_d: 0.,
        run_h: 0.,
        dot: false,
        kern: 0.,
        font_notice: 0,
    }
}

#[test]
fn measured_widths_preserve_exact_signed_advances_until_the_next_break() {
    let u = |width, end| cluster(width, end, para::ClKind::Text);
    let narrowed = para::word_widths(&[u(100., false), u(-60., true)], &[])[0];
    assert_eq!(narrowed, 40.);
    assert!(narrowed <= 60. && narrowed > 30.);

    let separate = [u(10., false), u(10., true), u(-100., true)];
    assert_eq!(&para::word_widths(&separate, &[])[..3], &[20., 10., -100.]);

    let alternates = (0..500).flat_map(|_| [u(1000., false), u(-999., false)]).chain([u(0., true)]).collect::<Vec<_>>();
    assert_eq!(para::word_widths(&alternates, &[])[0], 500.);
}

// Deterministic SplitMix64 fixture generator. Its odd increment also
// exercises nonzero cases when a regression fixture starts with seed zero.
fn sample(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let z = (*seed ^ (*seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[test]
fn width_index_matches_a_direct_scan_for_spaces_hyphens_and_signed_advances() {
    let mut seed = 0x8264_fbc2_74d3_7ae3;
    for _ in 0..2000 {
        let count = 1 + (sample(&mut seed) % 40) as usize;
        let input = (0..count)
            .map(|_| {
                let width = (sample(&mut seed) % 6000) as f32 / 100. - 40.;
                let break_after = sample(&mut seed).is_multiple_of(3);
                let kind = if sample(&mut seed).is_multiple_of(7) { para::ClKind::Space } else { para::ClKind::Text };
                cluster(width, break_after, kind)
            })
            .collect::<Vec<_>>();
        let mut hyphens = Vec::new();
        if sample(&mut seed).is_multiple_of(2) {
            for _ in 0..sample(&mut seed) % 4 {
                hyphens.push((sample(&mut seed) % count as u64) as u32);
            }
            hyphens.sort_unstable();
            hyphens.dedup();
        }
        let indexed = para::word_widths(&input, &hyphens);
        for start in 0..count {
            let stop = (start..count).find(|&pos| input[pos].break_after && !hyphens.contains(&(pos as u32))).map_or(count, |end| end + 1);
            let sum = input[start..stop].iter().filter(|segment| segment.kind != para::ClKind::Space).map(|segment| segment.adv).sum::<f32>();
            assert!((indexed[start] - sum).abs() < 0.001, "{start}..{stop}: {} / {sum}", indexed[start]);
        }
    }
}

fn body_text(view: &DocLayout) -> &ParaLayout {
    view.pages
        .iter()
        .flat_map(|p| &p.items)
        .find_map(|item| match item {
            Placed::Lines { para, story: StoryRef::Body, .. } => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_word_narrowed_by_one_glyph_fits_in_a_span_where_normal_spacing_does_not() {
    crate::test_fonts();
    let form = |spacing| {
        let mut doc = Document::from_text("aaaaaaaaaaaa");
        if spacing != 0.0 {
            doc.format_range(&Pos::body(0, 5), &Pos::body(0, 6), &|props| props.spacing = Some(spacing)).unwrap();
        }
        doc
    };
    let advance = |value| {
        let view = lay(&form(value));
        let text = body_text(&view);
        let line = &text.lines[0];
        let end = line.c1 - 1;
        line.xs[end - line.c0] + text.clusters[end].adv
    };
    let wide = advance(0.);
    let narrow = advance(-30.);
    assert!(narrow < wide);
    let obstacle = 468. - (narrow + wide) * 0.5;
    for (fits, spacing) in [(true, -30.), (false, 0.)] {
        let mut doc = form(spacing);
        doc.insert_object(&Pos::body(0, 0), adjacent_float(obstacle, 150., 0.), &CharProps::default()).unwrap();
        let view = lay(&doc);
        let text = body_text(&view);
        assert!(text.lines.iter().all(|line| line.c1 <= line.c0 || line.end != para::LineEnd::Wrap || text.clusters[line.c1 - 1].break_after));
        if fits {
            let [row] = text.lines.as_slice() else { panic!("narrow word should occupy one line") };
            assert!(row.left >= obstacle - 0.01);
            assert!(ink_end(text, row) <= 468. + 0.01);
        } else {
            assert!(text.lines.iter().any(|row| row.top >= 149.99 && row.left < 1.));
        }
    }
}

fn without_visible_spaces(count: usize) -> Document {
    let word = "hyphenation";
    let mut doc = Document::from_text(&format!("{word} ").repeat(count));
    doc.settings.auto_hyphenation = true;
    for index in 0..count {
        let space = (word.len() + 1) * index + word.len();
        doc.format_range(&Pos::body(0, space), &Pos::body(0, space + 1), &|format| format.hidden = Some(true)).unwrap();
    }
    doc
}

fn pages_of_rows(count: usize) -> Document {
    let mut doc = Document::from_text(&"cargo\n".repeat(count));
    for row in 0..count {
        para_props(&mut doc, row).page_break_before = Some(true);
    }
    doc
}

fn shape_anchors(count: usize) -> Document {
    let value =
        Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, dist: 9., dist_top: 9., dist_bottom: 9., ..Default::default() };
    let square = rect_shape(20., 20., value);
    let lead = "Hold ";
    let mut paragraph = Paragraph::with_text(lead, CharProps::default());
    paragraph.text.extend(std::iter::repeat_n(OBJ, count));
    paragraph.objects = vec![square; count];
    let first = Run::new(lead.len(), CharProps::default());
    let extras = (0..count).map(|index| Run::new(OBJ.len_utf8(), CharProps { hidden: Some(true), bold: Some(index % 2 == 0), ..Default::default() }));
    paragraph.runs = std::iter::once(first).chain(extras).collect();
    let mut doc = Document::new();
    doc.body = vec![para_block(paragraph)];
    doc
}

#[test]
#[cfg_attr(coverage, ignore = "coverage instrumentation affects time scaling")]
fn layout_work_scales_for_many_pages_hidden_runs_and_merged_word_fragments() {
    crate::test_fonts();
    for (show_hidden, expected) in [(true, 50), (false, 0)] {
        let options = LayoutOptions { show_hidden, ..Default::default() };
        let result = layout(&shape_anchors(50), &mut LayoutCache::new(), &options);
        let shapes = result.pages.iter().flat_map(|page| &page.items).filter(|item| matches!(item, Placed::Shape { .. })).count();
        assert_eq!(shapes, expected);
    }
    let inputs: [(&str, usize, fn(usize) -> Document); 3] =
        [("hidden anchors", 10_000, shape_anchors), ("page starts", 2_500, pages_of_rows), ("hidden separators", 800, without_visible_spaces)];
    for (name, n, fixture) in inputs {
        ratio(fixture, n, name);
    }
}

fn hyphenated(source: &str) -> Document {
    let mut doc = Document::from_text(source);
    doc.settings.auto_hyphenation = true;
    doc
}

fn boundaries(doc: &Document, options: LayoutOptions) -> (Vec<usize>, Vec<usize>) {
    let result = layout(doc, &mut LayoutCache::new(), &options);
    let flow = body_text(&result);
    let starts = flow.lines.iter().map(|row| flow.clusters.get(row.c0).map_or(usize::MAX, |cluster| cluster.start)).collect();
    let allowed = flow.hyph_after.iter().map(|&index| flow.clusters[index as usize].end).collect();
    (starts, allowed)
}

#[test]
fn hidden_multibyte_characters_preserve_the_fragmented_paragraphs_visible_wrap() {
    crate::test_fonts();
    let prose = "Hyphenation of ordinary words changes where they wrap in a narrow column ".repeat(6);
    let mut regular = hyphenated("");
    let mut fragmented = hyphenated("");
    let mut offsets = Vec::new();
    let mut physical = String::new();
    let nonprinting = "é";
    for (index, letter) in prose.chars().enumerate() {
        let next = letter.to_string();
        let style = CharProps { bold: Some(index % 2 == 0), ..Default::default() };
        let hidden = CharProps { hidden: Some(true), bold: Some(index % 2 == 1), ..Default::default() };
        let at = physical.len();
        offsets.push(at);
        fragmented.insert_text(&Pos::body(0, at), &next, &style).unwrap();
        fragmented.insert_text(&Pos::body(0, at + next.len()), nonprinting, &hidden).unwrap();
        regular.insert_text(&Pos::body(0, index), &next, &style).unwrap();
        physical.push_str(&next);
        physical.push_str(nonprinting);
    }
    assert_eq!(regular.para(StoryRef::Body, &Path::top(0)).unwrap().text, prose);
    assert_eq!(fragmented.para(StoryRef::Body, &Path::top(0)).unwrap().text, physical);
    for doc in [&mut regular, &mut fragmented] {
        para_props(doc, 0).indent_right = Some(378.);
    }
    let (small, hyphens) = boundaries(&regular, LayoutOptions::default());
    assert!(small.len() > 5);
    assert_eq!(!hyphens.is_empty(), skaf_docs_proof::packs::embedded_locales().contains(&"en-us"));
    let translate = |offset| if offset == 0 { 0 } else { offsets[offset - 1] + 1 };
    let computed = (small.into_iter().map(translate).collect(), hyphens.into_iter().map(translate).collect());
    assert_eq!(boundaries(&fragmented, LayoutOptions::default()), computed);
}

#[test]
fn automatic_hyphenation_considers_the_visible_text_at_the_current_markup_setting() {
    crate::test_fonts();
    for (logical, hidden, removed, visible) in
        [("acceptable", 0..5, 0..0, "table"), ("foot ball", 4..5, 0..0, "football"), ("accXeptYable", 7..8, 3..4, "acceptable")]
    {
        let mut original = hyphenated(logical);
        original.format_range(&Pos::body(0, hidden.start), &Pos::body(0, hidden.end), &|format| format.hidden = Some(true)).unwrap();
        if !removed.is_empty() {
            original.format_range(&Pos::body(0, removed.start), &Pos::body(0, removed.end), &|format| format.del = Some(0)).unwrap();
        }
        let map = (0..logical.len()).filter(|at| !hidden.contains(at) && !removed.contains(at)).collect::<Vec<_>>();
        let options = LayoutOptions { hide_deleted: true, ..Default::default() };
        let adjusted: Vec<_> = boundaries(&hyphenated(visible), options.clone()).1.into_iter().map(|end| map[end - 1] + 1).collect();
        assert_eq!(boundaries(&original, options).1, adjusted, "{logical}");
        let show_all = LayoutOptions { show_hidden: true, ..Default::default() };
        assert_eq!(boundaries(&original, show_all.clone()).1, boundaries(&hyphenated(logical), show_all).1);
    }
}

#[test]
fn a_terminal_form_feed_starts_a_new_page_without_following_text() {
    crate::test_fonts();
    let source = "Dispatch";
    let mut doc = Document::from_text(source);
    doc.insert_text(&Pos::body(0, source.len()), "\u{c}", &CharProps::default()).unwrap();
    assert_eq!(lay(&doc).pages.len(), 2);
}
