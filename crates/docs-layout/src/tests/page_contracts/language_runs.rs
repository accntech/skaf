use super::*;
use skaf_docs_fonts::FontDb;
use skaf_docs_model::props::{LineSpacing, NumRef, VertAlign};
use skaf_docs_model::{CharProps, ListKind, Style, StyleKind};
use skaf_docs_proof::{IssueKind, ProofLang};

fn first(layout: &DocLayout) -> &crate::para::ParaLayout {
    layout.pages[0]
        .items
        .iter()
        .find_map(|entry| match entry {
            Placed::Lines { para, story: StoryRef::Body, .. } => Some(para.as_ref()),
            _ => None,
        })
        .unwrap()
}

fn check(doc: &Document) -> DocLayout {
    layout(doc, &mut LayoutCache::new(), &LayoutOptions { proofing: true, ..Default::default() })
}

fn polish_fixture() {
    let morphology = concat!("SET UTF-8\n", "PFX P Y 1\n", "PFX P 0 prze .\n");
    let lexicon = ["2", "czytanie/P", "łódź"].join("\n") + "\n";
    skaf_docs_proof::pl::install_dictionary(morphology, &lexicon).unwrap();
}

#[test]
fn spelling_and_hyphenation_resolve_the_language_of_each_run() {
    use skaf_docs_proof::hyphen::{Limits, hyphen_points_in};

    polish_fixture();
    let words = ["Przeczytanie", "typography"];
    let rejected = ["żomra", "lanterrnn"];
    let polish = format!("{} {}, ", words[0], rejected[0]);
    let text = format!("{polish}{} {}.", words[1], rejected[1]);
    let languages = [("pl-PL", "pl", ProofLang::Pl, 0), ("en-US", "en-us", ProofLang::En, polish.len())];

    let mut doc = Document::from_text(&text);
    doc.settings.auto_hyphenation = true;
    let ends = [polish.len(), text.len()];
    for (&(tag, _, _, start), end) in languages.iter().zip(ends) {
        doc.format_range(&Pos::body(0, start), &Pos::body(0, end), &|format| format.lang = Some(tag.into())).unwrap();
    }

    let laid = check(&doc);
    let shape = first(&laid);
    let positions = shape.hyph_after.iter().map(|&key| shape.clusters[key as usize].end).collect::<Vec<_>>();
    for ((_, pack, language, start), word) in languages.into_iter().zip(words) {
        let points = hyphen_points_in(word, &Limits::default(), language);
        assert_eq!(!points.is_empty(), skaf_docs_proof::packs::embedded_locales().contains(&pack), "{word}");
        let expected = points.into_iter().map(|index| start + word.char_indices().nth(index).unwrap().0).collect::<Vec<_>>();
        let found: Vec<_> = positions.iter().copied().filter(|&pos| (start + 1..start + word.len()).contains(&pos)).collect();
        assert_eq!(found, expected, "{word} in {pack}");
    }
    let p = doc.body[0].as_para().unwrap();
    let review = crate::para::paragraph_issues(p, &crate::para::proof_runs(&doc, p, None), &Default::default(), true, false);
    let proofed: Vec<_> = review.iter().map(|issue| (issue.lang, &text[issue.start..issue.end])).collect();
    assert_eq!(proofed, [(ProofLang::Pl, rejected[0]), (ProofLang::En, rejected[1])]);
    assert_eq!(review.iter().map(|x| (x.start, x.end, x.kind == IssueKind::Grammar)).collect::<Vec<_>>(), shape.issues);
}

#[test]
fn proofing_respects_list_styles_direct_overrides_and_nonlinguistic_runs() {
    let mut doc = Document::from_text("item two");
    let list = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Bullet);
    Arc::make_mut(&mut doc.styles).upsert(Style {
        id: "EntryList".into(),
        name: "Entry list".into(),
        kind: StyleKind::Paragraph,
        para: ParaProps { numbering: Some(NumRef::new(list, 0)), ..Default::default() },
        ..Default::default()
    });
    for (direct, named, expected) in [(None, false, 1), (Some(list), false, 0), (None, true, 0), (Some(0), true, 1)] {
        let props = &mut doc.para_mut(StoryRef::Body, &Path::top(0)).unwrap().props;
        props.style = named.then(|| String::from("EntryList"));
        props.numbering = direct.map(|num| NumRef::new(num, 0));
        assert_eq!(first(&check(&doc)).issues.iter().filter(|issue| issue.2).count(), expected);
    }
    doc = Document::from_text("Écrivons aux médecins demain.");
    assert!(!first(&check(&doc)).issues.is_empty());
    Arc::make_mut(&mut doc.styles).default_chr.lang = Some("zxx".into());
    assert!(first(&check(&doc)).issues.is_empty());
    polish_fixture();
    let text = "Łódź żomra.";
    let mut doc = Document::from_text(text);
    Arc::make_mut(&mut doc.styles).default_chr.lang = Some("pl-PL".into());
    assert_eq!(first(&check(&doc)).issues.len(), 1);
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, text.len()), &|c| c.no_proof = Some(true)).unwrap();
    assert!(first(&check(&doc)).issues.is_empty());
}

#[test]
fn bulgarian_wraps_only_at_bulgarian_syllable_boundaries() {
    let sample = "Професионалното редактиране на документацията подобрява значително разбирането на предложенията. ".repeat(11);
    let mut doc = Document::from_text(&sample);
    doc.settings.auto_hyphenation = true;
    let breaks = |doc: &Document| first(&lay(doc)).lines.iter().filter(|line| line.hyphen.is_some()).map(|line| line.stop).collect::<Vec<_>>();
    assert!(breaks(&doc).is_empty());
    doc.format_range(&Pos::body(0, 0), &Pos::body(0, sample.len()), &|c| c.lang = Some("bg-BG".into())).unwrap();
    let splits = breaks(&doc);
    assert!(!splits.is_empty());
    let limits = skaf_docs_proof::hyphen::Limits::default();
    for offset in splits {
        let from = sample[..offset].char_indices().rev().find(|(_, ch)| !ch.is_alphabetic()).map_or(0, |(i, ch)| i + ch.len_utf8());
        let to = sample[offset..].find(|ch: char| !ch.is_alphabetic()).map_or(sample.len(), |i| i + offset);
        let points = skaf_docs_proof::hyphen::hyphen_points_in(&sample[from..to], &limits, ProofLang::Bg);
        assert!(points.contains(&sample[from..offset].chars().count()), "{:?} {:?}", &sample[from..offset], &sample[offset..to]);
    }
}

#[test]
fn cjk_text_resolves_the_requested_asian_face_and_reports_a_missing_font_with_an_alternate() {
    crate::test_fonts();
    let db = FontDb::global();
    let fallback = db.fallback_for('你', 0).map(|face| face.family.clone());
    let selected = db
        .east_asian_families()
        .into_iter()
        .filter(|name| {
            let face = skaf_docs_fonts::word::resolve(name, false, false);
            !face.substituted && face.face.covers('你') && face.face.covers('好')
        })
        .min_by_key(|name| Some(name) == fallback.as_ref());
    let Some(asian) = selected else { return };
    let latin = skaf_docs_model::styles::BODY_FONT;
    let missing = "Skaf Test Absent Asian Face";
    let text = "Text 你好 there";
    let ascii = skaf_docs_fonts::word::resolve(latin, false, false).face.id();
    let han = skaf_docs_fonts::word::resolve(&asian, false, false).face.id();
    for alt in [None, Some(true), Some(false)] {
        if alt.is_some() && fallback.as_ref() == Some(&asian) {
            continue;
        }
        let mut doc = Document::from_text(text);
        if alt == Some(true) {
            doc.settings.font_alt_names = vec![(missing.into(), asian.clone())];
        }
        let run_asian = if alt.is_none() { asian.as_str() } else { missing };
        doc.format_range(&Pos::body(0, 0), &Pos::body(0, text.len()), &|p| {
            p.font = Some(latin.into());
            p.font_ea = Some(run_asian.into());
        })
        .unwrap();
        let layout = lay(&doc);
        let paragraph = first(&layout);
        for segment in &paragraph.clusters {
            let ch = text[segment.start..segment.end].chars().next().unwrap();
            if ch.is_whitespace() {
                continue;
            }
            let font = paragraph.styles[segment.style as usize].face.id();
            if ch.is_ascii() {
                assert_eq!(font, ascii);
            } else if alt == Some(false) {
                assert_ne!(font, han);
            } else {
                assert_eq!(font, han);
            }
        }
        if alt == Some(true) {
            assert!(layout.substituted_fonts().iter().any(|(name, _)| name == missing));
        }
    }
}

#[test]
fn typing_at_a_caret_uses_run_shift_and_requested_face() {
    let mut doc = Document::from_text("r7");
    doc.format_range(&Pos::body(0, 1), &Pos::body(0, 2), &|chars| chars.vert_align = Some(VertAlign::Superscript)).unwrap();
    let layout = lay(&doc);
    let (plain, plain_y) = layout.typing_style(&Pos::body(0, 1), 0).unwrap();
    let (raised, raised_y) = layout.typing_style(&Pos::body(0, 2), 0).unwrap();
    assert_eq!(plain.shift, 0.0);
    assert!(raised.shift > 0.0);
    assert!((plain_y - raised.shift - raised_y).abs() < 0.01);

    let text = "T你";
    let layout = lay(&Document::from_text(text));
    let p = first(&layout);
    let ids = [0, 1].map(|off| p.clusters.iter().find(|cluster| cluster.start == off).map(|c| p.styles[c.style as usize].face.id()).unwrap());
    if ids[0] != ids[1] {
        let (style, _) = layout.typing_style(&Pos::body(0, text.len()), 0).unwrap();
        assert_eq!(style.face.id(), ids[1]);
        assert_eq!(style.requested_face.id(), ids[0]);
    }
}

#[test]
fn whitespace_uses_default_spacing_and_a_tall_list_label_only_adds_ascent() {
    let small = CharProps { size: Some(9.0), ..Default::default() };
    let big = CharProps { size: Some(21.0), ..Default::default() };
    let measure = |text, attrs| {
        let mut p = Paragraph::with_text("Prefix", small.clone());
        p.push_text(text, attrs);
        p.push_text("Suffix", &small);
        p.mark = small.clone();
        let mut doc = Document::new();
        doc.body = vec![skaf_docs_model::para_block(p)];
        first(&lay(&doc)).lines[0].height
    };
    let base = measure(" ", &small);
    for text in ["\t", " ", "  ", "\u{3000}"] {
        assert!((measure(text, &big) - base).abs() < 0.01);
    }
    for text in ["M", "\u{00A0}"] {
        assert!(measure(text, &big) > base + 5.0);
    }
    let metrics = [None, Some(32.0)].map(|size| {
        let mut doc = Document::new();
        let nums = Arc::make_mut(&mut doc.numbering);
        let num = nums.add_list(ListKind::Numbered);
        nums.abstracts[0].levels[0].chr.size = size;
        let mut p = Paragraph::with_text("Content", small.clone());
        p.mark = small.clone();
        p.props.numbering = Some(NumRef::new(num, 0));
        p.props.line_spacing = Some(LineSpacing::Multiple(1.0));
        doc.body = vec![skaf_docs_model::para_block(p)];
        let laid = lay(&doc);
        let line = &first(&laid).lines[0];
        (line.baseline - line.top, line.top + line.height - line.baseline)
    });
    assert!(metrics[1].0 > metrics[0].0 + 5.0);
    assert!((metrics[1].1 - metrics[0].1).abs() < 0.01);
}
