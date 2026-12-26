//! Wrap and line geometry with pairs that straddle the break.

use super::*;
use crate::para::ClKind;

const ALTERNATING: &str = "AVAVAVAVAVAVAVAVAVAV";
const SERIF: &str = "Source Serif 4";
const BODY_WIDTH: f32 = 468.0;
const FIT_SLACK: f32 = 0.004;
const EPSILON: f32 = 0.01;

#[derive(Clone, Copy)]
struct Sample<'a> {
    text: &'a str,
    family: Option<&'a str>,
    size: Option<f32>,
    wrap_letters: bool,
    hyphenate: bool,
}

impl Sample<'_> {
    fn new(text: &str) -> Sample<'_> {
        Sample { text, family: None, size: None, wrap_letters: false, hyphenate: false }
    }

    fn document(&self, width: f32, align: Align) -> Document {
        let mut document = Document::from_text(self.text);
        let style = &mut Arc::make_mut(&mut document.styles).default_chr;
        style.kern = Some(1.0);
        style.font = self.family.map(str::to_owned);
        style.size = self.size;
        document.settings.auto_hyphenation = self.hyphenate;
        if self.hyphenate {
            document.settings.hyphenation_zone = 0.0;
        }
        if self.wrap_letters {
            document.settings.compat_mode = Some(skaf_docs_model::COMPAT_MODE_CURRENT);
        }
        let props = &mut document.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
        props.indent_right = Some(BODY_WIDTH - width);
        props.align = Some(align);
        if self.wrap_letters {
            props.word_wrap = Some(false);
        }
        document
    }

    fn measure(&self, width: f32, align: Align) -> Arc<ParaLayout> {
        first_body_para(&self.document(width, align))
    }

    fn natural(&self) -> Arc<ParaLayout> {
        self.measure(BODY_WIDTH, Align::Left)
    }

    fn first_line_text(&self, width: f32) -> String {
        body_lines(&lay(&self.document(width, Align::Left)), self.text).into_iter().next().unwrap()
    }
}

fn first_body_para(document: &Document) -> Arc<ParaLayout> {
    lay(document)
        .pages
        .into_iter()
        .flat_map(|page| page.items)
        .find_map(|item| match item {
            Placed::Lines { story: StoryRef::Body, para, .. } => Some(para),
            _ => None,
        })
        .unwrap()
}

/// Replace the fixture font's GPOS entry with a single classic kern pair. SFNT requires
/// directory records in tag order. Reuse the GPOS allocation and retain all other offsets.
fn register_pair(family: &'static str, characters: (char, char), adjustment: i16) -> &'static str {
    crate::test_fonts();
    assert_eq!(family.len(), "Inter".len());
    let base = skaf_docs_fonts::word::resolve("Inter", false, false).face;
    let lookup = |character| u16::try_from(base.glyph_for(character)).unwrap();
    let mut font = base.data().to_vec();
    let count = u16::from_be_bytes(font[4..6].try_into().unwrap());
    let directory_end = 12 + 16 * usize::from(count);
    let mut directory = font[12..directory_end].as_chunks::<16>().0.to_vec();
    let number = |entry: &[u8], field| u32::from_be_bytes(entry[field..field + 4].try_into().unwrap()) as usize;
    let gpos = directory.iter_mut().find(|entry| &entry[..4] == b"GPOS").unwrap();
    let start = number(gpos, 8);
    let pair = [0, 1, 0, 20, 1, 1, 6, 0, 0, lookup(characters.0), lookup(characters.1), adjustment as u16];
    let pair_bytes: Vec<_> = pair.into_iter().flat_map(u16::to_be_bytes).collect();
    assert!(number(gpos, 12) >= pair_bytes.len());
    font[start..start + pair_bytes.len()].copy_from_slice(&pair_bytes);
    gpos[..4].copy_from_slice(b"kern");
    gpos[4..8].fill(0);
    gpos[12..16].copy_from_slice(&(pair_bytes.len() as u32).to_be_bytes());

    let name = directory.iter().find(|entry| &entry[..4] == b"name").unwrap();
    let start = number(name, 8);
    let names = &mut font[start..start + number(name, 12)];
    let wide = |value: &str| value.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    for (old, new) in [(b"Inter".to_vec(), family.as_bytes().to_vec()), (wide("Inter"), wide(family))] {
        let spots: Vec<_> = names.windows(old.len()).enumerate().filter_map(|(index, value)| (value == old).then_some(index)).collect();
        for offset in spots {
            names[offset..offset + new.len()].copy_from_slice(&new);
        }
    }
    directory.sort_unstable_by_key(|entry| <[u8; 4]>::try_from(&entry[..4]).unwrap());
    font[12..directory_end].as_chunks_mut::<16>().0.copy_from_slice(&directory);
    skaf_docs_fonts::FontDb::global().add_font(font);
    family
}

struct BreakWidths {
    contextual: f32,
    isolated: f32,
    last_advance: f32,
    kern: f32,
}

impl BreakWidths {
    fn at(para: &ParaLayout, stop: usize) -> Self {
        let prefix = &para.clusters[..stop];
        let last = &prefix[stop - 1];
        let contextual = prefix.iter().map(|cluster| cluster.adv).sum::<f32>();
        Self { contextual, isolated: contextual - last.kern, last_advance: last.adv - last.kern, kern: last.kern }
    }

    fn between(&self) -> f32 {
        (self.isolated + self.contextual) / 2.0
    }
}

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < EPSILON, "expected {expected:.4}, got {actual:.4}");
}

#[test]
fn prefix_fits_without_its_pair_to_the_next_line() {
    let sample = Sample::new(ALTERNATING);
    let target = BreakWidths::at(&sample.natural(), 5);
    assert!(target.kern < -0.1);
    assert_eq!(sample.first_line_text(target.between()), "AVAV");
    assert_eq!(sample.first_line_text(target.isolated + FIT_SLACK), "AVAVA");
}

#[test]
fn wrap_preserves_the_completed_pair_before_the_last_letter() {
    let sample = Sample { family: Some(register_pair("Kernx", ('A', 'V'), -300)), ..Sample::new(ALTERNATING) };
    let para = sample.natural();
    assert!(para.clusters[0].kern < -0.5);
    let target = BreakWidths::at(&para, 6);
    assert_eq!(sample.first_line_text(target.contextual + FIT_SLACK), "AVAVAV");
}

#[test]
fn only_the_last_letter_of_a_ligature_carries_the_following_pair() {
    for (text, len, threshold) in [("flYflYflYflY", 2, -0.3), ("ffiV", 3, -0.2)] {
        let sample = Sample { family: Some(SERIF), size: Some(14.0), ..Sample::new(text) };
        let para = sample.natural();
        let clusters = &para.clusters[..len];
        assert!(clusters[0].g1 > clusters[0].g0, "{text}");
        for cluster in &clusters[1..] {
            assert_eq!(cluster.g1, cluster.g0, "{text}");
        }
        for cluster in &clusters[..len - 1] {
            assert_eq!(cluster.kern, 0.0, "{text}");
        }
        assert!(clusters[len - 1].kern < threshold, "{text}");
        if len == 2 {
            assert_eq!(para.clusters[3].kern, 0.0);
            let target = BreakWidths::at(&para, 5);
            assert!(target.kern < threshold);
            assert_eq!(sample.first_line_text(target.between()), "flY");
            assert_eq!(sample.first_line_text(target.isolated + FIT_SLACK), "flYfl");
        }
    }
}

#[test]
fn wrapped_line_alignment_and_carets_use_the_isolated_last_advance() {
    let positive = register_pair("Kernp", ('A', 'V'), 300);
    for family in [None, Some(positive)] {
        let sample = Sample { family, ..Sample::new(ALTERNATING) };
        let target = BreakWidths::at(&sample.natural(), 5);
        let width = if family.is_some() {
            assert!(target.kern > 0.5);
            target.between()
        } else {
            assert!(target.kern < -0.1);
            target.isolated + 6.0
        };
        for alignment in [Align::Left, Align::Right, Align::Center] {
            let para = sample.measure(width, alignment);
            let line = &para.lines[0];
            assert_eq!(line.c1, 5, "{family:?} {alignment:?}");
            let start = line.cl_left(0).unwrap();
            let end = line.cl_left(4).unwrap() + target.last_advance;
            match alignment {
                Align::Left => {
                    close(line.end_x(), target.isolated);
                    assert!(line.end_x() <= line.right + EPSILON);
                    close(para.x_of(0, line.stop).unwrap(), target.isolated);
                }
                Align::Right => {
                    assert!(start > EPSILON);
                    close(end, line.right);
                }
                Align::Center => {
                    assert!(start - line.left > EPSILON);
                    close(start - line.left, line.right - end);
                }
                _ => {}
            }
        }
    }
}

#[test]
fn distribution_and_justification_resize_gaps_against_the_visual_line_end() {
    for (family, adjustment, justify) in [("Kerdn", -300, false), ("Kerdp", 300, false), ("Kerjn", -300, true), ("Kerjp", 300, true)] {
        let (text, stop, alignment) = if justify { ("a b AVAVAVAVAVAVAVAVAVAV", 9, Align::Justify) } else { (ALTERNATING, 5, Align::Distribute) };
        let sample = Sample { family: Some(register_pair(family, ('A', 'V'), adjustment)), wrap_letters: justify, ..Sample::new(text) };
        let natural = sample.measure(BODY_WIDTH, alignment);
        let target = BreakWidths::at(&natural, stop);
        assert_eq!(target.kern.signum(), f32::from(adjustment).signum());
        let width = if adjustment < 0 { target.isolated + 4.0 } else { target.between() };
        let para = sample.measure(width, alignment);
        let line = &para.lines[0];
        assert_eq!(line.c1, stop, "{family}");
        let coordinate = |index| line.cl_left(index).unwrap();
        if justify {
            assert!(coordinate(2) - coordinate(1) > natural.clusters[1].adv + EPSILON, "{family}");
        } else {
            let original: f32 = natural.clusters[..stop - 1].iter().map(|cluster| cluster.adv).sum();
            assert!(coordinate(stop - 1) > original + EPSILON, "{family}");
        }
        close(coordinate(stop - 1) + target.last_advance, line.right);
        close(line.end_x(), line.right);

        if justify && adjustment < 0 {
            let narrower = sample.measure(target.isolated - 0.5, alignment);
            let squeezed = &narrower.lines[0];
            assert_eq!(squeezed.c1, stop);
            let gap = squeezed.cl_left(2).unwrap() - squeezed.cl_left(1).unwrap();
            assert!(gap < natural.clusters[1].adv - EPSILON);
            close(squeezed.cl_left(stop - 1).unwrap() + target.last_advance, squeezed.right);
        }
    }
}

#[test]
fn automatic_hyphenation_accounts_for_the_width_of_the_separated_pair() {
    let family = register_pair("Kerhy", ('n', 's'), -300);
    let sample = Sample { family: Some(family), hyphenate: true, ..Sample::new("word consideration") };
    let para = sample.natural();
    if !skaf_docs_proof::packs::embedded_locales().contains(&"en-us") {
        assert!(para.hyph_after.is_empty(), "no automatic breaks without English patterns");
        return;
    }
    let stop = para.clusters.iter().position(|cluster| cluster.end == "word con".len()).unwrap() + 1;
    assert!(para.hyph_after.contains(&((stop - 1) as u32)));
    let target = BreakWidths::at(&para, stop);
    assert!(target.kern < -0.5);
    let probe = sample.measure(target.contextual + 12.0, Align::Left);
    assert_eq!(probe.lines[0].c1, stop);
    let hyphen_width = probe.lines[0].hyphen.expect("line ending in con-").2;

    let narrow = sample.measure(target.between() + hyphen_width, Align::Left);
    assert_eq!(narrow.lines[0].stop, "word ".len());
    assert!(narrow.lines[0].hyphen.is_none());

    let unkerned_with_hyphen = target.isolated + hyphen_width;
    let room = sample.measure(unkerned_with_hyphen + FIT_SLACK, Align::Left);
    let line = &room.lines[0];
    assert_eq!(line.c1, stop);
    assert!(line.hyphen.is_some());
    assert!(line.end_x() <= line.right + EPSILON);
    close(line.end_x(), unkerned_with_hyphen);
}

#[test]
fn only_single_glyph_letters_carry_pairs_across_styled_segments() {
    let sample = Sample::new("hi x\u{0301}V AVAV");
    let mut doc = sample.document(BODY_WIDTH, Align::Left);
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, 2), &|props| props.bold = Some(true)).unwrap();
    let para = first_body_para(&doc);
    let space = para.clusters.iter().find(|cluster| cluster.kind == ClKind::Space).unwrap();
    let combining = para.clusters.iter().find(|cluster| cluster.g1 > cluster.g0 + 1).unwrap();
    for cluster in [space, combining] {
        assert_eq!(cluster.kern, 0.0);
    }
    let offset = sample.text.find("AVAV").unwrap();
    let pair = para.clusters.iter().find(|cluster| cluster.start == offset).unwrap();
    assert!(pair.g0 > 0);
    assert!(pair.kern < -0.1);
}
