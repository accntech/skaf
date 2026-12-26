//! Specifications for editable DOCX model and package round trips.

use std::sync::Arc;

use skaf_docs_model::{
    Block, Blocks, Comment, Document, InlineObject, Paragraph, PartKind, Revision, RevisionKind, Source, Watermark,
    fill::Fill,
    numbering::ListKind,
    para::{Anchor, Float, FloatAlign, NoteKind, ShapeKind, Wrap},
    para_block,
    props::{
        Align, Border, BorderStyle, Borders, CharProps, HeightRule, Highlight, LineSpacing, NumRef, ParaProps, ParagraphTextDirection, PropChange,
        Rgb, RowProps, TabAlign, TabLeader, TabStop, TableLook, TextAlignment, TextColor, TextDirection, Underline, VAlign, VMerge, VertAlign,
    },
    section::{Columns, DocGrid, DocGridType, LineNumberRestart, LineNumbering, NumFormat, PageVAlign, SectionProps, SectionStart},
    styles::{Style, StyleKind, TablePart, TableStyleParts},
    table::{Cell, Table},
};

const MAIN_PART: &str = "word/document.xml";
const SETTINGS_PART: &str = "word/settings.xml";
const STYLES_PART: &str = "word/styles.xml";
const FOOTNOTES_PART: &str = "word/footnotes.xml";
const ENDNOTES_PART: &str = "word/endnotes.xml";

struct Saved(Vec<u8>);

impl Saved {
    fn of(doc: &Document) -> Self {
        Self(skaf_docs_docx::write(doc).unwrap())
    }

    fn restore(&self) -> Document {
        skaf_docs_docx::read(&self.0).unwrap()
    }

    #[track_caller]
    fn text(&self, path: &str) -> String {
        let mut file = skaf_docs_archive::Archive::open(&self.0, skaf_docs_archive::Limits::new(1024, 64 << 20)).unwrap();
        String::from_utf8(file.read(path, 16 << 20).unwrap().unwrap()).unwrap()
    }

    #[track_caller]
    fn has(&self, part: &str, fragments: &[&str]) {
        let xml = self.text(part);
        for fragment in fragments {
            assert!(xml.contains(fragment), "{part} lacks {fragment}: {xml}");
        }
    }

    #[track_caller]
    fn order(&self, part: &str, signatures: &[&str]) {
        let xml = self.text(part);
        let mut remainder = xml.as_str();
        for signature in signatures {
            let Some((_, following)) = remainder.split_once(signature) else { panic!("{part} lacks ordered {signature}: {xml}") };
            remainder = following;
        }
    }

    fn with_xml(&self, name: &str, transform: impl FnOnce(String) -> String) -> Self {
        let mut zip = skaf_docs_archive::Archive::open(&self.0, skaf_docs_archive::Limits::new(1024, 64 << 20)).unwrap();
        let names: Vec<_> = zip.names().map(|value| value.into_owned()).collect();
        let updated = transform(self.text(name)).into_bytes();
        let records = names
            .into_iter()
            .map(|entry| {
                let bytes = if entry == name { updated.clone() } else { zip.read(&entry, 16 << 20).unwrap().unwrap() };
                (entry, bytes)
            })
            .collect::<Vec<_>>();
        Self(skaf_docs_opc::zip_entries(&records).unwrap())
    }
}

fn round_trip(doc: &Document) -> Document {
    Saved::of(doc).restore()
}

fn text(value: &str) -> Paragraph {
    Paragraph::with_text(value, CharProps::default())
}

fn styled_paragraph(value: &str, props: ParaProps) -> Paragraph {
    let mut paragraph = text(value);
    paragraph.props = props;
    paragraph
}

fn model(paragraphs: impl IntoIterator<Item = Paragraph>) -> Document {
    let mut doc = Document::new();
    doc.body = paragraphs.into_iter().map(para_block).collect();
    doc
}

fn content(value: &str) -> Blocks {
    vec![para_block(text(value))]
}

fn top_text(doc: &Document) -> Vec<&Paragraph> {
    doc.body.iter().filter_map(|block| block.as_para()).collect()
}

#[track_caller]
fn paragraph(doc: &Document, index: usize) -> &Paragraph {
    doc.body[index].as_para().unwrap()
}

fn labels(doc: &Document, id: Option<u32>) -> String {
    id.and_then(|id| doc.parts.get(&id))
        .into_iter()
        .flat_map(|part| &part.blocks)
        .filter_map(|block| block.as_para())
        .map(Paragraph::plain_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn append(paragraph: &mut Paragraph, object: InlineObject, formatting: &CharProps) {
    paragraph.insert_object(paragraph.len(), object, formatting).unwrap();
}

fn inline(objects: impl IntoIterator<Item = InlineObject>) -> Paragraph {
    let mut paragraph = Paragraph::new();
    for object in objects {
        append(&mut paragraph, object, &CharProps::default());
    }
    paragraph
}

fn field(instruction: &str, result: &str) -> InlineObject {
    InlineObject::Field { instr: instruction.to_owned(), result: result.to_owned(), locked: false, dirty: false, code: false, form: String::new() }
}

fn write_style(doc: &mut Document, style: &Style) {
    Arc::make_mut(&mut doc.styles).upsert(style.clone());
}

fn revision(doc: &mut Document, kind: RevisionKind, author: &str) -> u32 {
    let id = doc.revisions.len() as u32;
    doc.revisions.push(Revision::new(kind, author, "2026-04-07T11:20:00Z"));
    id
}

fn sample_png() -> Vec<u8> {
    let pixels = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([(x * 45) as u8, (y * 150) as u8, 32, 255]));
    skaf_docs_geom::picture::encode_format(&image::DynamicImage::ImageRgba8(pixels), image::ImageFormat::Png).unwrap()
}

fn normalize_stack(obj: &mut InlineObject) {
    if let Some(frame) = obj.float_mut() {
        frame.z = 0;
    }
}

fn expect_paragraph(actual: &Paragraph, expected: &Paragraph) {
    assert_eq!(actual.text, expected.text);
    assert_eq!(actual.runs, expected.runs);
    assert_eq!(actual.objects, expected.objects);
    assert_eq!(actual.props, expected.props);
    assert_eq!(actual.mark, expected.mark);
}

fn character_defaults() -> CharProps {
    CharProps {
        style: Some("Strong".into()),
        font: Some("Source Serif".into()),
        sym_font: Some("Symbol".into()),
        size: Some(12.5),
        bold: Some(true),
        italic: Some(false),
        underline: Some(Underline::DotDash),
        underline_color: Some(Rgb(32, 50, 110)),
        vert_align: Some(VertAlign::Superscript),
        strike: Some(true),
        double_strike: Some(false),
        color: Some(TextColor::explicit(Rgb(0xAA, 0x10, 0x20))),
        highlight: Some(Highlight::Turquoise),
        shading: Some(Rgb(0xEE, 0xEE, 0x00)),
        border: Some(Border { style: BorderStyle::Double, color: Some(Rgb(0xC0, 0, 0)), metrics: From::from((1.5, 2.0)) }),

        caps: Some(true),
        small_caps: Some(false),
        hidden: Some(true),
        web_hidden: Some(true),
        spec_vanish: Some(false),
        snap_to_grid: Some(false),
        spacing: Some(1.5),
        scale: Some(150.0),
        position: Some(3.0),
        kern: Some(8.0),
        emphasis: Some(skaf_docs_model::props::EmphasisMark::Comma),
        ligatures: Some(skaf_docs_model::props::Ligatures { standard: true, historical: true, ..Default::default() }),
        numeral_form: Some(skaf_docs_model::props::NumeralForm::OldStyle),
        numeral_spacing: Some(skaf_docs_model::props::NumeralSpacing::Proportional),
        contextual_alternates: Some(true),
        outline: Some(true),
        shadow: Some(true),
        emboss: Some(false),
        engrave: Some(true),
        text_effects: Some(Box::new(skaf_docs_model::wordart::TextEffects {
            fill: Some(skaf_docs_model::wordart::TextFill::Gradient {
                stops: vec![
                    skaf_docs_model::wordart::GradStop::new(0.0, Rgb(0x15, 0x60, 0x82), 0.0),
                    skaf_docs_model::wordart::GradStop::new(100.0, Rgb(0xE9, 0x71, 0x32), 25.0),
                ],
                angle: 90.0,
            }),
            outline: Some(skaf_docs_model::wordart::TextOutline { width: 1.5, ink: From::from((Some(Rgb(0x0E, 0x28, 0x41)), 0.0)) }),
            shadow: Some(skaf_docs_model::effects::Shadow {
                color: Rgb::BLACK,
                transparency: 60.0,
                blur: 4.0,
                distance: 3.0,
                angle: 45.0,
                rot_with_shape: false,
            }),
            glow: Some(skaf_docs_model::effects::Glow::new(Rgb(0x0F, 0x9E, 0xD5), 5.0, 40.0)),
            reflection: Some(skaf_docs_model::wordart::Reflection::default()),
            relief: Some(Arc::new(skaf_docs_model::wordart::GlyphRelief {
                material: Some("warmMatte".into()),
                extrusion: Some(25400),
                ..Default::default()
            })),
        })),
        lang: Some("fr-FR".into()),
        no_proof: Some(true),
        rtl: Some(false),
        cs: Some(true),
        font_cs: Some("B Nazanin".into()),
        font_ea: Some("宋体".into()),
        font_ea_theme: Some(skaf_docs_model::props::ThemeFont::MinorEastAsia),
        size_cs: Some(13.0),
        bold_cs: Some(false),
        italic_cs: Some(true),
        lang_bidi: Some("fa-IR".into()),
        lang_ea: Some("ja-JP".into()),
        east_asian_layout: Some(skaf_docs_model::props::EastAsianLayout {
            id: Some(3),
            combine_form: From::from((Some(true), Some(skaf_docs_model::props::CombineBrackets::Square))),
            vertical_form: From::from((Some(false), Some(true))),
        }),
        ..Default::default()
    }
}

fn paragraph_defaults() -> ParaProps {
    let rule = {
        let (value_style, value_color, value_space, mut stroke) = (BorderStyle::Double, Some(Rgb(58, 66, 80)), 3.0, Border::single(1.25));
        stroke.style = value_style;
        stroke.color = value_color;
        stroke.metrics.space = value_space;
        stroke
    };
    let tabs = [
        (64., TabAlign::Center, TabLeader::Dot),
        (128., TabAlign::Right, TabLeader::None),
        (192., TabAlign::Decimal, TabLeader::Underscore),
        (216., TabAlign::Clear, TabLeader::None),
        (256., TabAlign::Bar, TabLeader::MiddleDot),
    ]
    .map(|(pos, align, leader)| TabStop { pos, appearance: From::from((align, leader)) })
    .into();
    let borders = Borders { outer: [Some(rule), None, Some(rule), Some(Border::single(0.75))], seams: [Some(rule), None] };
    ParaProps {
        html_division: Some(37),
        table_regions: Some(1 << 11),
        style: Some("Heading1".into()),
        align: Some(Align::Justify),
        indent_left: Some(48.0),
        indent_right: Some(18.0),
        indent_first: Some(-12.0),
        indent_left_chars: Some(1.25),
        indent_right_chars: Some(0.0),
        indent_first_chars: Some(-1.0),
        space_before: Some(8.0),
        space_after: Some(12.0),
        space_before_auto: Some(true),
        space_after_auto: Some(false),
        line_spacing: Some(LineSpacing::Multiple(1.25)),
        contextual_spacing: Some(true),
        mirror_indents: Some(true),
        adjust_right_indent: Some(false),
        keep_next: Some(true),
        keep_lines: Some(false),
        page_break_before: Some(true),
        widow_control: Some(false),
        outline_level: Some(3),
        numbering: Some(NumRef::new(0, 0)),
        tabs: Some(tabs),
        borders: Some(borders),
        shading: Some(Rgb(0xDD, 0xEE, 0xFF)),
        suppress_hyphens: Some(true),
        suppress_line_numbers: Some(true),
        bidi: Some(false),
        text_direction: Some(ParagraphTextDirection::TbRl),
        frame: Some(skaf_docs_model::props::TextFrame {
            extent: From::from((Some(132.0), Some(36.0), true)),
            horizontal: From::from((0.0, Some("center".into()), "margin".into(), 11.0)),
            vertical: From::from((12.0, None, "text".into(), 0.0)),
            wrap: "around".into(),
            anchor_lock: Some(true),
        }),
        kinsoku: Some(false),
        word_wrap: Some(false),
        overflow_punct: Some(false),
        top_line_punct: Some(true),
        auto_space_de: Some(false),
        auto_space_dn: Some(true),
        snap_to_grid: Some(false),
        text_alignment: Some(TextAlignment::Top),
        ..Default::default()
    }
}

#[test]
fn every_char_prop_round_trips() {
    let fonts = character_defaults();
    let automatic =
        CharProps { color: Some(TextColor::Auto), highlight: Some(Highlight::None), vert_align: Some(VertAlign::Subscript), ..Default::default() };
    let mut authored = text("Plain:");
    authored.push_text("alternate", &fonts);
    authored.push_text(" automatic", &automatic);
    let doc = round_trip(&model([authored.clone()]));
    expect_paragraph(paragraph(&doc, 0), &authored);
}

#[test]
fn every_para_prop_round_trips() {
    let base = paragraph_defaults();
    let variants = [
        base,
        ParaProps { align: Some(Align::Right), line_spacing: Some(LineSpacing::fixed(22.)), ..Default::default() },
        ParaProps { align: Some(Align::Center), line_spacing: Some(LineSpacing::minimum(15.)), indent_first: Some(18.), ..Default::default() },
        ParaProps { align: Some(Align::Distribute), ..Default::default() },
        ParaProps { word_wrap: Some(true), kinsoku: Some(true), auto_space_dn: Some(false), ..Default::default() },
        ParaProps::default(),
    ];
    let originals = variants
        .into_iter()
        .enumerate()
        .map(|(index, props)| {
            let mut p = styled_paragraph(&index.to_string(), props);
            if index == 0 {
                p.mark = CharProps { size: Some(12.), bold: Some(true), ..Default::default() };
            }
            p
        })
        .collect::<Vec<_>>();
    let got = round_trip(&model(originals.clone()));
    assert_eq!(got.body.len(), originals.len());
    for (index, original) in originals.iter().enumerate() {
        expect_paragraph(paragraph(&got, index), original);
    }
}

#[test]
fn styles_and_lists_round_trip() {
    let mut doc = Document::new();
    let parent = Style {
        id: "Agenda".into(),
        name: "Agenda".into(),
        aliases: Some("Meeting,Plan".into()),
        kind: StyleKind::Paragraph,
        based_on: Some("Normal".into()),
        next: Some("Normal".into()),
        linked: Some("AgendaRun".into()),
        para: ParaProps { align: Some(Align::Center), space_after: Some(4.), ..Default::default() },
        chr: CharProps { italic: Some(true), color: Some(TextColor::explicit(Rgb(23, 4, 5))), ..Default::default() },
        priority: Some(4),
        quick: true,
        locked: true,
        ..Default::default()
    };
    let linked = Style {
        id: "AgendaRun".into(),
        name: "Agenda Run".into(),
        kind: StyleKind::Character,
        linked: Some(parent.id.clone()),
        chr: CharProps { italic: Some(true), ..Default::default() },
        hidden: true,
        ..Default::default()
    };
    for style in [&parent, &linked] {
        write_style(&mut doc, style);
    }
    let lists = Arc::make_mut(&mut doc.numbering);
    let [bullet, legal, outline] = [ListKind::Bullet, ListKind::Legal, ListKind::Outline].map(|kind| lists.add_list(kind));
    lists.nums.iter_mut().find(|num| num.id == outline).unwrap().start_overrides.push((0, 4));
    let expected = [(bullet, 0), (legal, 1), (legal, 0), (outline, 1)].map(|(num, level)| ParaProps {
        style: Some(parent.id.clone()),
        numbering: Some(NumRef::new(num, level)),
        ..Default::default()
    });
    doc.body = expected.iter().map(|props| para_block(styled_paragraph("Agenda item", props.clone()))).collect();
    let back = round_trip(&doc);
    assert_eq!(back.numbering, doc.numbering);
    assert_eq!(back.styles, doc.styles);
    assert_eq!(top_text(&back).into_iter().map(|p| &p.props).collect::<Vec<_>>(), expected.iter().collect::<Vec<_>>());
}

fn tracked_style() -> (Document, Style) {
    let mut doc = Document::new();
    let id = revision(&mut doc, RevisionKind::Format, "Nora");
    let previous = ParaProps { align: Some(Align::Right), space_after: Some(6.), ..Default::default() };
    let chars = CharProps { italic: Some(true), bold: Some(false), size: Some(14.), ..Default::default() };
    let custom = Style {
        id: "Proposal".into(),
        name: "Proposal".into(),
        kind: StyleKind::Paragraph,
        para: ParaProps { align: Some(Align::Center), space_after: Some(18.), ..Default::default() },
        chr: CharProps { bold: Some(true), size: Some(18.), ..Default::default() },
        para_change: PropChange::boxed(id, previous),
        chr_change: PropChange::boxed(id, chars),
        ..Default::default()
    };
    write_style(&mut doc, &custom);
    (doc, custom)
}

#[test]
fn tracked_style_definition_change_round_trips() {
    let (doc, expected) = tracked_style();
    let export = Saved::of(&doc);
    export.has(STYLES_PART, &["<w:pPrChange", "<w:rPrChange"]);
    assert!(!export.text(STYLES_PART).contains("stylePrChange"));
    let back = export.restore();
    let actual = back.styles.get(&expected.id).unwrap();
    assert_eq!(actual.para, expected.para);
    assert_eq!(actual.chr, expected.chr);
    assert_eq!(actual.para_change.as_ref().unwrap().edit.previous, expected.para_change.unwrap().edit.previous);
    let changed = actual.chr_change.as_ref().unwrap();
    assert_eq!(changed.edit.previous, expected.chr_change.unwrap().edit.previous);
    assert_eq!(back.revisions[changed.edit.revision as usize].author, "Nora");
    assert_eq!(back.revisions[changed.edit.revision as usize].kind, RevisionKind::Format);
}

#[test]
fn tables_with_merges_round_trip() {
    let mut grid = Table::new(3, 3, 378.);
    grid.merge(0, 0, 0, 1);
    grid.merge(1, 2, 2, 2);
    grid.props.width = Some(378.);
    grid.props.align = Some(Align::Center);
    grid.props.indent = Some(4.);
    grid.props.borders = Some(Borders::all(Border::single(1.)));
    grid.props.cell_margins = Some([2., 6., 2., 6.]);
    grid.props.fixed = true;
    use skaf_docs_model::props::TableLookOption::*;
    grid.props.look = TableLook::with_enabled([HeaderRow, TotalRow, LastColumn, BandedColumns]);
    grid.props.shading = Some(Rgb(10, 20, 30));
    grid.props.caption = Some("Inventory".into());
    grid.rows[0].props = RowProps { height: Some(24.), height_rule: HeightRule::Exact, header: true, cant_split: true, ..Default::default() };
    grid.rows[1].props = RowProps { height: Some(18.), height_rule: HeightRule::AtLeast, ..Default::default() };
    let percent = &mut grid.rows[1].cells[0];
    percent.blocks = content("Backstock");
    percent.props.shading = Some(Rgb(220, 10, 15));
    percent.props.valign = Some(VAlign::Bottom);
    percent.props.text_direction = TextDirection::Up;
    percent.props.no_wrap = true;
    percent.props.margins = Some([2., 4., 6., 8.]);
    percent.props.width = None;
    percent.props.width_pct = Some(45.);
    percent.props.borders = Some(Borders::box_(Border { style: BorderStyle::Dashed, color: Some(Rgb(0, 90, 190)), ..Border::single(1.) }));
    grid.rows[2].cells[0].blocks = vec![Block::Grid(Table::new(1, 2, 88.)).into(), para_block(Paragraph::new())];
    let mut doc = model([text("Supply"), Paragraph::new()]);
    doc.body.insert(1, Block::Grid(grid.clone()).into());
    let back = round_trip(&doc);
    let actual = back.body[1].as_table().unwrap();
    assert_eq!(actual, &grid);
    assert_eq!(actual.rows[0].cells[0].span(), 2);
    assert_eq!(actual.rows[2].cells[2].props.vmerge, VMerge::Continue);
}

#[test]
fn sections_headers_footers_round_trip() {
    let mut doc = Document::new();
    let default_head = doc.add_part(PartKind::Header, content("Working draft"));
    let title_head = doc.add_part(PartKind::Header, content("Title"));
    let footer = |code| {
        let mut p = text("Sheet ");
        append(&mut p, field(code, "1"), &CharProps::default());
        vec![para_block(p)]
    };
    let first_footer = doc.add_part(PartKind::Footer, footer("PAGE"));
    let second_footer = doc.add_part(PartKind::Footer, footer("NUMPAGES"));
    let mut cover = SectionProps {
        title_page: true,
        page_num_start: Some(3),
        page_num_format: NumFormat::UpperRoman,
        valign: PageVAlign::Center,
        page_borders: Some(Borders::box_(Border::single(1.))),
        line_numbers: Some(LineNumbering { count_by: 4, start: 2, distance: 12., restart: LineNumberRestart::Section }),
        gutter: 24.,
        doc_grid: Some(DocGrid { kind: DocGridType::LinesAndChars, line_pitch: 18.5, char_space: -912 }),
        ..Default::default()
    };
    cover.headers.default = Some(default_head);
    cover.headers.first = Some(title_head);
    cover.footers.default = Some(first_footer);
    let mut wide = SectionProps { start: SectionStart::OddPage, rtl: true, doc_grid: Some(DocGrid::default()), ..Default::default() };
    wide.set_landscape(true);
    wide.columns = Columns { count: 2, space: 28., separator: true, widths: Vec::new() };
    wide.headers.default = Some(default_head);
    wide.footers.default = Some(second_footer);
    let final_page = SectionProps {
        start: SectionStart::Continuous,
        columns: Columns { count: 2, space: 12., separator: false, widths: vec![(188., 24.), (256., 0.)] },
        ..Default::default()
    };
    let expected = [cover, wide, final_page];
    for (index, section) in expected[..2].iter().enumerate() {
        let mut paragraph = text(&format!("Chapter {index}"));
        paragraph.section = Some(Box::new(section.clone()));
        doc.body.push(para_block(paragraph));
    }
    doc.body.push(para_block(text("Appendix")));
    doc.last_section = expected[2].clone();
    let restored = round_trip(&doc);
    let sections = restored.sections();
    let without_links = |section: &SectionProps| SectionProps { headers: Default::default(), footers: Default::default(), ..section.clone() };
    assert_eq!(sections.len(), 3);
    for ((_, got), want) in sections.iter().zip(expected.iter()) {
        assert_eq!(without_links(got), without_links(want));
    }
    let a = sections[0].1;
    let b = sections[1].1;
    assert!(b.landscape);
    assert_eq!(a.headers.default, b.headers.default);
    assert_eq!(labels(&restored, a.headers.default), "Working draft");
    assert_eq!(labels(&restored, a.headers.first), "Title");
    let id = a.footers.default.unwrap();
    assert_eq!(restored.parts[&id].blocks[0].as_para().unwrap().objects, [field("PAGE", "1")]);
    assert_eq!(labels(&restored, b.footers.default), "Sheet 1");
    assert_eq!(restored.parts[&a.headers.default.unwrap()].kind, PartKind::Header);
}

fn image(media: &str, size: [f32; 2], alt: &str, placement: Float) -> InlineObject {
    InlineObject::Image {
        media: media.to_owned(),
        w: size[0],
        h: size[1],
        alt: alt.to_owned(),
        float: placement,
        crop: [0.; 4],
        fx: Default::default(),
        ole: None,
    }
}

#[test]
fn images_round_trip() {
    let mut doc = Document::new();
    let png = sample_png();
    let id = doc.add_media(png.clone(), "png");
    let mut thumbnail = image(&id, [70., 40.], "Survey", Float { effect: [9., 12., 24., 27.], ..Default::default() });
    if let InlineObject::Image { crop, .. } = &mut thumbnail {
        *crop = [0.1, 0., 0.25, 0.05]
    }
    let frame = Float { wrap: Wrap::Square, h_rel: Anchor::Page, v_rel: Anchor::Margin, x: 30., y: 11.5, dist: 8., ..Default::default() };
    let aligned = Float {
        wrap: Wrap::Square,
        h_rel: Anchor::RightMargin,
        h_align: Some(FloatAlign::Center),
        v_rel: Anchor::TopMargin,
        v_align: Some(FloatAlign::End),
        dist: 8.,
        dist_top: 2.5,
        dist_bottom: 4.,
        ..Default::default()
    };
    let wrapped = [Wrap::Tight, Wrap::Through, Wrap::TopAndBottom, Wrap::BehindText, Wrap::InFrontOfText]
        .map(|wrap| image(&id, [12.; 2], "", Float { wrap, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, dist: 0., ..Default::default() }));
    let pictures = [thumbnail, image(&id, [90., 48.], "", frame), image(&id, [18.; 2], "", aligned)].into_iter().chain(wrapped).collect::<Vec<_>>();
    doc.body = vec![para_block(inline(pictures.iter().cloned()))];
    let back = round_trip(&doc);
    let mut objects = paragraph(&back, 0).objects.clone();
    objects.iter_mut().for_each(normalize_stack);
    assert_eq!(objects, pictures);
    assert_eq!(back.media.len(), 1);
    assert_eq!(back.media[&id].as_slice(), png.as_slice());
}

#[test]
fn hyperlinks_and_bookmarks_round_trip() {
    let mut paragraph = inline([InlineObject::BookmarkStart { name: "reading".into() }]);
    let links = [
        ("Online", CharProps { link: Some("https://example.com/find?q=a&mode=b".into()), underline: Some(Underline::Single), ..Default::default() }),
        ("Internal", CharProps { link: Some("#reading".into()), ..Default::default() }),
    ];
    for (title, props) in &links {
        paragraph.push_text(title, props);
        paragraph.push_text(" ", &CharProps::default());
    }
    append(&mut paragraph, InlineObject::BookmarkEnd { name: "reading".into() }, &CharProps::default());
    let back = round_trip(&model([paragraph.clone()]));
    let actual = back.body[0].as_para().unwrap();
    assert_eq!((&actual.text, &actual.objects), (&paragraph.text, &paragraph.objects));
    for (label, props) in &links {
        assert_eq!(actual.props_of_char(actual.text.find(label).unwrap()), props);
    }
    assert_eq!(back.bookmarks().len(), 1);
}

#[test]
fn comments_round_trip() {
    let mut doc = model([inline([InlineObject::CommentStart { id: 0 }])]);
    let block = Arc::make_mut(&mut doc.body[0]);
    if let Block::Text(p) = block {
        p.push_text("Discuss this paragraph", &CharProps::default());
        append(p, InlineObject::CommentEnd { id: 0 }, &CharProps::default());
    }
    for (id, author, note, parent, resolved) in [(0, "Mae", "Check spelling", None, true), (1, "Kai", "Revised", Some(0), false)] {
        let part = doc.add_part(PartKind::Comment, content(note));
        doc.comments.insert(
            id,
            Comment {
                author: author.into(),
                initials: author[..1].into(),
                date: "2026-06-01T11:00:00Z".into(),
                parent,
                resolved,
                part,
                ..Default::default()
            },
        );
    }
    let back = round_trip(&doc);
    assert_eq!(paragraph(&back, 0).objects, paragraph(&doc, 0).objects);
    assert_eq!(back.comments.len(), doc.comments.len());
    for (id, original) in &doc.comments {
        let actual = &back.comments[id];
        assert_eq!(Comment { part: original.part, durable_id: None, ..actual.clone() }, *original);
        assert_eq!(labels(&back, Some(actual.part)), labels(&doc, Some(original.part)));
        assert_eq!(back.parts[&actual.part].kind, PartKind::Comment);
    }
}

fn table_style(id: &str, parts: TableStyleParts) -> Style {
    Style { name: id.into(), id: id.into(), based_on: Some("TableGrid".into()), kind: StyleKind::Table, table: Some(parts), ..Default::default() }
}

#[test]
fn table_style_formatting_round_trips() {
    let mut doc = model([text("Grid")]);
    let parts = TableStyleParts {
        borders: Some(Borders { outer: [Some(Border::single(1.25)), None, None, None], ..Default::default() }),
        fill: Some(Rgb(220, 222, 230)),
        cell_margins: Some([2., 14.4, 0., 14.4]),
        band_size: Some(3),
        header_chr: CharProps { italic: Some(true), ..Default::default() },
        header_fill: Some(Rgb(242, 243, 140)),
        header_borders: Some(Borders::all(Border::single(1.75))),
        band_fill: Some(Rgb(240, 240, 242)),
        band_chr: CharProps { bold: Some(true), color: Some(TextColor::explicit(Rgb(18, 90, 120))), ..Default::default() },
        band_borders: Some(Borders::box_(Border::default())),
        ..Default::default()
    };
    let mut wanted = table_style("Stock", parts);
    wanted.para = ParaProps { align: Some(Align::Center), space_after: Some(0.), ..Default::default() };
    wanted.chr = CharProps { bold: Some(true), color: Some(TextColor::explicit(Rgb(170, 20, 30))), ..Default::default() };
    write_style(&mut doc, &wanted);
    assert_eq!(round_trip(&doc).styles.get(&wanted.id), Some(&wanted));
}

#[test]
fn every_table_style_part_round_trips() {
    let mut doc = model([text("A conditional style")]);
    let mut style = table_style("Regions", TableStyleParts::default());
    for (idx, region) in TablePart::ALL.into_iter().enumerate() {
        let byte = idx as u8;
        style.set_table_part(
            region,
            skaf_docs_model::styles::PartFormat {
                chr: CharProps {
                    bold: Some(idx % 2 != 0),
                    italic: Some(idx % 3 != 0),
                    size: Some(9. + idx as f32),
                    font: Some(format!("Family {idx}")),
                    underline: (idx % 4 == 1).then_some(Underline::Single),
                    color: Some(TextColor::explicit(Rgb(byte, 12, 230))),
                    ..Default::default()
                },
                fill: Some(Rgb(byte + 30, 210 - byte, 90)),
                borders: Some({
                    let mut edges = Borders::default();
                    edges.outer[3] = Some(Border::default());
                    edges.outer[0] = Some(Border { style: BorderStyle::Double, color: Some(Rgb(0, byte, 50)), ..Border::single(1.5) });
                    edges.outer[2] = Some(Border::single(0.75 + idx as f32 / 4.));
                    edges.seams[1] = (idx % 2 == 0).then(|| Border::single(0.5));
                    edges
                }),
                diagonal_borders: Some(Box::new(skaf_docs_model::props::CellDiagonalBorders {
                    top_left_to_bottom_right: Some(Border::single(1.)),
                    top_right_to_bottom_left: (idx % 2 == 1).then(|| Border::single(1.75)),
                })),
                align: Some([Align::Right, Align::Center, Align::Left][idx % 3]),
                v_align: Some([VAlign::Bottom, VAlign::Center, VAlign::Top][idx % 3]),
                ..Default::default()
            },
        );
    }
    write_style(&mut doc, &style);
    let back = round_trip(&doc);
    let saved = back.styles.get(&style.id).unwrap();
    assert_eq!(saved.table, style.table);
    for region in TablePart::ALL {
        assert_eq!(saved.table_part(region), style.table_part(region), "{}", region.ooxml());
    }
}

fn note(kind: NoteKind, id: u32, mark: &str) -> InlineObject {
    InlineObject::NoteRef { kind, id, custom: mark.to_owned() }
}

#[test]
fn notes_round_trip() {
    let mut doc = Document::new();
    let loc = [
        (NoteKind::Endnote, PartKind::Endnote, "Follow-up", "", Some("Second line")),
        (NoteKind::Footnote, PartKind::Footnote, "Supporting text", "", None),
        (NoteKind::Footnote, PartKind::Footnote, "Symbol note", "†", None),
    ];
    let mut p = text("Evidence ");
    let above = CharProps { vert_align: Some(VertAlign::Superscript), ..Default::default() };
    for (kind, part, value, mark, later) in loc {
        let id = doc.add_part(part, std::iter::once(value).chain(later).map(|value| para_block(text(value))).collect());
        append(&mut p, note(kind, id, mark), &above);
    }
    doc.body = vec![para_block(p.clone())];
    doc.settings.footnote_format = NumFormat::LowerLetter;
    doc.settings.endnote_format = NumFormat::UpperRoman;
    let back = round_trip(&doc);
    let actual = paragraph(&back, 0);
    assert_eq!((&actual.text, &actual.runs), (&p.text, &p.runs));
    assert_eq!(actual.objects.len(), loc.len());
    for (reference, (expected, _, value, mark, later)) in actual.objects.iter().zip(loc) {
        let InlineObject::NoteRef { kind, id, custom } = reference else { panic!("reference: {reference:?}") };
        assert_eq!((*kind, custom.as_str()), (expected, mark));
        assert_eq!(labels(&back, Some(*id)), std::iter::once(value).chain(later).collect::<Vec<_>>().join("\n"));
    }
    assert_eq!((back.settings.footnote_format, back.settings.endnote_format), (NumFormat::LowerLetter, NumFormat::UpperRoman));
}

#[test]
fn note_options_round_trip_per_section() {
    use skaf_docs_model::section::{NotePos, NoteProps, NoteRestart};
    let mut doc = model([text("Overview"), text("Schedule")]);
    doc.settings.footnote_format = NumFormat::UpperLetter;
    doc.settings.footnote_pr =
        NoteProps { pos: Some(NotePos::BeneathText), num_start: Some(5), num_restart: Some(NoteRestart::EachPage), ..Default::default() };
    doc.settings.endnote_pr = NoteProps { pos: Some(NotePos::SectEnd), ..Default::default() };
    let specific =
        NoteProps { num_fmt: Some(NumFormat::LowerRoman), num_start: Some(9), num_restart: Some(NoteRestart::EachSect), ..Default::default() };
    let ending = NoteProps { num_fmt: Some(NumFormat::Decimal), ..Default::default() };
    if let Block::Text(p) = Arc::make_mut(&mut doc.body[0]) {
        p.section = Some(Box::new(SectionProps { footnote_pr: specific, endnote_pr: ending, ..Default::default() }));
    }
    let export = Saved::of(&doc);
    export.order(
        MAIN_PART,
        &[
            "<w:footnotePr><w:numFmt w:val=\"lowerRoman\"/><w:numStart w:val=\"9\"/><w:numRestart w:val=\"eachSect\"/></w:footnotePr>",
            "<w:endnotePr",
            "<w:type",
        ],
    );
    let back = export.restore();
    assert_eq!((back.settings.footnote_pr, back.settings.endnote_pr), (doc.settings.footnote_pr, doc.settings.endnote_pr));
    assert_eq!(back.settings.footnote_format, NumFormat::UpperLetter);
    let sections = back.sections();
    assert_eq!((sections[0].1.footnote_pr, sections[0].1.endnote_pr), (specific, ending));
    assert!(sections[1].1.footnote_pr.is_empty());
    assert!(sections[1].1.endnote_pr.is_empty());
    assert_eq!(sections.iter().map(|(_, section)| back.note_options(section, false).num_start).collect::<Vec<_>>(), [9, 5]);
}

const NOTE_FILES: [(PartKind, NoteKind, &str, &str, &str); 2] = [
    (PartKind::Footnote, NoteKind::Footnote, FOOTNOTES_PART, "footnote", "FootnoteReference"),
    (PartKind::Endnote, NoteKind::Endnote, ENDNOTES_PART, "endnote", "EndnoteReference"),
];

fn note_marks(files: usize, symbol: &str, formatted: bool) -> Document {
    let mut doc = Document::new();
    let mut body = text("Claim");
    for &(part, kind, _, base, style) in &NOTE_FILES[..files] {
        let id = doc.add_part(part, Vec::new());
        let run = CharProps { style: formatted.then(|| style.into()), ..Default::default() };
        let mut p = Paragraph::new();
        append(&mut p, note(kind, id, symbol), &run);
        p.push_text(" Source detail.", &CharProps::default());
        if formatted {
            p.props.style = Some(if base == "footnote" { "FootnoteText" } else { "EndnoteText" }.into());
        }
        let mut blocks = vec![para_block(p)];
        if formatted {
            blocks.extend(content("Continuation"));
        }
        doc.parts.get_mut(&id).unwrap().blocks = blocks;
        append(&mut body, note(kind, id, symbol), &CharProps::default());
    }
    doc.body = vec![para_block(body)];
    doc
}

#[test]
fn note_never_references_itself() {
    let export = Saved::of(&note_marks(1, "", false));
    let xml = export.text(FOOTNOTES_PART);
    assert_eq!(xml.matches("<w:footnoteRef/>").count(), 1);
    assert!(!xml.contains("<w:footnoteReference"));
    let back = export.restore();
    let [InlineObject::NoteRef { id, .. }] = paragraph(&back, 0).objects.as_slice() else { panic!("one reference") };
    assert_eq!(labels(&back, Some(*id)).trim(), "Source detail.");
}

#[test]
fn custom_note_mark_stays_in_the_note() {
    let export = Saved::of(&note_marks(2, "*", false));
    for (_, _, file, base, _) in NOTE_FILES {
        let xml = export.text(file);
        assert!(xml.contains(r#"<w:t xml:space="preserve">*</w:t>"#), "{file}: {xml}");
        assert!(!xml.contains(&format!("<w:{base}Ref/>")), "{file}: {xml}");
    }
}

#[test]
fn word_note_mark_round_trips_once() {
    let mut doc = note_marks(2, "", true);
    for generation in 0..2 {
        let export = Saved::of(&doc);
        for (_, _, file, base, style) in NOTE_FILES {
            let xml = export.text(file);
            let marker = format!("<w:{base}Ref/>");
            assert_eq!(xml.matches(&marker).count(), 1, "{generation}: {file}");
            assert!(!xml.contains(&format!("<w:{base}Reference")), "{generation}: {file}");
            assert!(xml.contains(&format!(r#"<w:rStyle w:val="{style}"/></w:rPr>{marker}"#)), "{generation}: {file}");
        }
        doc = export.restore();
        assert_eq!(paragraph(&doc, 0).objects.len(), 2);
        for reference in &paragraph(&doc, 0).objects {
            let InlineObject::NoteRef { kind, id, .. } = reference else { panic!("wrong reference {reference:?}") };
            let blocks = &doc.parts[id].blocks;
            assert_eq!(blocks.len(), 2);
            assert_eq!(blocks[0].as_para().unwrap().objects, [note(*kind, *id, "")]);
            assert_eq!(blocks[0].as_para().unwrap().plain_text(), " Source detail.");
            assert!(blocks[1].as_para().unwrap().objects.is_empty());
        }
    }
}

fn contents_label() -> Paragraph {
    let mut title = text("Topics").styled("TOCHeading");
    append(&mut title, field(r#"TOC \o "1-2" \h \z \u"#, ""), &CharProps::default());
    title
}

#[test]
fn toc_field_wraps_its_entries() {
    let entries = [("Scope\t1", "TOC1"), ("Specifications\t3", "TOC2")];
    for count in [1, 2] {
        let lines = std::iter::once(contents_label())
            .chain(entries[..count].iter().map(|(value, style)| text(value).styled(style)))
            .chain([text("Document begins")]);
        let export = Saved::of(&model(lines));
        export.has(MAIN_PART, &[r#"<w:docPartGallery w:val="Table of Contents"/>"#]);
        let xml = export.text(MAIN_PART);
        let (offset, begin) = (xml.find("Scope").unwrap(), xml.find(r#"fldCharType="begin""#).unwrap());
        assert!(xml[..offset].rfind("</w:p>").unwrap() < begin && begin < offset);
        let last = if count == 1 { "Scope" } else { "Specifications" };
        export.order(MAIN_PART, &["<w:sdt>", "Topics", r#"fldCharType="begin""#, last, r#"fldCharType="end""#, "</w:sdt>", "Document begins"]);
        let back = export.restore();
        let paragraphs = top_text(&back);
        let expected = ["Topics"].into_iter().chain(entries[..count].iter().map(|(value, _)| *value)).chain(["Document begins"]).collect::<Vec<_>>();
        assert_eq!(paragraphs.iter().map(|p| p.plain_text()).collect::<Vec<_>>(), expected);
        assert!(matches!(paragraphs[0].objects.first(), Some(InlineObject::Field { instr, .. }) if instr.starts_with("TOC")));
        assert!(paragraphs[1].objects.is_empty());
        assert_eq!(paragraphs[1].props.style.as_deref(), Some("TOC1"));
    }
}

#[test]
fn cell_text_direction_round_trips() {
    let mut table = Table::new(1, 3, 450.);
    let expected = [TextDirection::Down, TextDirection::Horizontal, TextDirection::Up];
    for (cell, direction) in table.rows[0].cells.iter_mut().zip(expected) {
        cell.props.text_direction = direction;
    }
    let mut doc = model([text("After")]);
    doc.body.insert(0, Block::Grid(table).into());
    let archive = Saved::of(&doc);
    archive.has(MAIN_PART, &[r#"<w:textDirection w:val="tbRl"/>"#, r#"<w:textDirection w:val="btLr"/>"#]);
    assert_eq!(archive.text(MAIN_PART).matches("w:textDirection").count(), 2);
    let read = archive.restore();
    let restored = &read.body[0].as_table().unwrap().rows[0].cells;
    assert_eq!(restored.iter().map(|cell| cell.props.text_direction).collect::<Vec<_>>(), expected);
}

fn textbox(doc: &mut Document, value: &str, width: f32, height: f32) -> InlineObject {
    let mut frame = drawing(ShapeKind::TextBox, [width, height], Float::default(), None, None);
    let InlineObject::Shape { story, .. } = &mut frame else { unreachable!() };
    *story = Some(doc.add_part(PartKind::TextBox, content(value)));
    frame
}

#[test]
fn toc_field_skips_nested_stories() {
    let mut doc = model([text("Chapter body")]);
    let mut heading = text("Index").styled("TOCHeading");
    append(&mut heading, field(r#"TOC \o "1-1" \h \z \u"#, ""), &CharProps::default());
    let mut entry = text("Chapter\t8").styled("TOC1");
    for (paragraph, value) in [(&mut heading, "Heading box"), (&mut entry, "Entry box")] {
        append(paragraph, textbox(&mut doc, value, 72.0, 36.0), &CharProps::default());
    }
    doc.body.splice(0..0, [para_block(heading), para_block(entry)]);
    let package = Saved::of(&doc);
    let xml = package.text(MAIN_PART);
    assert_eq!(xml.matches("<w:txbxContent>").count(), 4);
    for box_xml in xml.split("<w:txbxContent>").skip(1) {
        assert!(!box_xml.split_once("</w:txbxContent>").unwrap().0.contains("fldCharType"));
    }
    for role in ["begin", "separate", "end"] {
        assert_eq!(xml.matches(&format!(r#"fldCharType="{role}""#)).count(), 1);
    }
    package.order(
        MAIN_PART,
        &[
            "</w:txbxContent>",
            "</w:txbxContent>",
            r#"fldCharType="begin""#,
            "</w:txbxContent>",
            "</w:txbxContent>",
            r#"fldCharType="end""#,
            "</w:sdt>",
        ],
    );
}

fn enable_tracking(doc: &mut Document) {
    doc.settings.track_changes = true;
    revision(doc, RevisionKind::Insert, "Marta");
    revision(doc, RevisionKind::Delete, "Ravi");
}

#[test]
fn tracked_changes_round_trip() {
    let mut doc = Document::new();
    enable_tracking(&mut doc);
    let deleted = CharProps { del: Some(1), bold: Some(true), ..Default::default() };
    let mut expected = text("original ");
    for (value, props) in [
        ("new\t", CharProps { ins: Some(0), ..Default::default() }),
        ("old", deleted.clone()),
        ("superseded", CharProps { ins: Some(0), del: Some(1), ..Default::default() }),
    ] {
        expected.insert_text(expected.len(), value, &props).unwrap();
    }
    append(&mut expected, field("DATE", "Monday"), &deleted);
    doc.body = vec![para_block(expected.clone())];
    let restored = round_trip(&doc);
    expect_paragraph(paragraph(&restored, 0), &expected);
    assert_eq!(restored.revisions, doc.revisions);
    assert!(restored.settings.track_changes);
}

fn equation(linear: &str, display: bool) -> InlineObject {
    InlineObject::Equation { linear: linear.into(), display, math: Default::default() }
}

fn assert_equation(object: &InlineObject, expected: (&str, bool)) {
    let InlineObject::Equation { linear, display, .. } = object else { panic!("{object:?}") };
    assert_eq!((linear.as_str(), *display), expected);
}

#[test]
fn tracked_equations_round_trip() {
    let mut doc = Document::new();
    enable_tracking(&mut doc);
    let cases = [("x+4", false, Some(0)), ("b=a^3", true, Some(1)), ("y=x^2", true, Some(0)), ("f=mx", false, Some(1)), ("z=3", false, None)];
    let mut expected = text("Solutions ");
    let mut containers = Vec::new();
    for (index, &(linear, display, change)) in cases.iter().enumerate() {
        let mut props = CharProps::default();
        let math_tag = if display { "m:oMathPara" } else { "m:oMath" };
        if let Some(id) = change {
            let (tag, change) = if id == 0 {
                props.ins = Some(0);
                ("w:ins", &doc.revisions[0])
            } else {
                props.del = Some(1);
                ("w:del", &doc.revisions[1])
            };
            containers.push(format!(r#"<{tag} w:id="{}" w:author="{}" w:date="{}"><{math_tag}>"#, index + 1, change.author, change.timing.local));
        }
        append(&mut expected, equation(linear, display), &props);
    }
    containers.push("</w:del><m:oMath>".into());
    doc.body = vec![para_block(expected.clone())];
    let package = Saved::of(&doc);
    package.order(MAIN_PART, &containers.iter().map(String::as_str).collect::<Vec<_>>());
    let restored = package.restore();
    let actual = paragraph(&restored, 0);
    assert_eq!(restored.revisions, doc.revisions);
    assert_eq!(actual.runs, expected.runs);
    assert_eq!(actual.objects.len(), cases.len());
    for (object, &(linear, display, _)) in actual.objects.iter().zip(&cases) {
        assert_equation(object, (linear, display));
    }
}

#[test]
fn nested_omath_para_revisions_read() {
    let skeleton = Saved::of(&model([text("Replace this fixture")]));
    let mut objects = String::new();
    for (id, tag, author, math) in [(41, "ins", "Sam", "x+2"), (42, "del", "Jun", "z-2")] {
        objects.push_str(&format!(
            r#"<w:{tag} w:id="{id}" w:author="{author}" w:date="2026-06-01T12:00:00Z"><m:oMath><m:r><m:t>{math}</m:t></m:r></m:oMath></w:{tag}>"#
        ));
    }
    let restored = skeleton
        .with_xml(MAIN_PART, |xml| {
            let (open, _) = xml.split_once("<w:body>").unwrap();
            format!("{open}<w:body><w:p><m:oMathPara>{objects}</m:oMathPara></w:p></w:body></w:document>")
        })
        .restore();
    let p = paragraph(&restored, 0);
    assert_eq!(p.objects.len(), 2);
    assert_equation(&p.objects[0], ("x+2", true));
    assert_equation(&p.objects[1], ("z-2", true));
    assert_eq!((p.runs[0].props.ins, p.runs[1].props.del), (Some(0), Some(1)));
    assert_eq!(restored.revisions.iter().map(|entry| entry.author.as_str()).collect::<Vec<_>>(), ["Sam", "Jun"]);
}

#[test]
fn tracked_paragraph_marks_round_trip() {
    let mut doc = Document::new();
    enable_tracking(&mut doc);
    let mut split = text("Paragraph split ");
    split.mark.ins = Some(0);
    let mut joined = text("Paragraph joined");
    joined.mark = CharProps { del: Some(1), bold: Some(true), ..Default::default() };
    let expected = [split, joined, text("Following text")];
    doc.body = expected.iter().cloned().map(para_block).collect();
    let package = Saved::of(&doc);
    package.has(MAIN_PART, &["<w:rPr><w:ins w:id=", "<w:rPr><w:del w:id="]);
    let restored = package.restore();
    assert_eq!(restored.revisions, doc.revisions);
    assert_eq!(restored.body.len(), expected.len());
    for (index, original) in expected.iter().enumerate() {
        expect_paragraph(paragraph(&restored, index), original);
    }
}

#[test]
fn fields_and_special_chars_round_trip() {
    let mut expected = text("one\ttwo\nthree\u{000C}four\u{000E}five\u{2011}six\u{00AD}seven  ");
    let props = CharProps { bold: Some(true), ..Default::default() };
    for (code, result, keep) in [("PAGE", "8", false), (r#"DATE \@ "M/d/yyyy""#, "3/9/2026", true), ("NUMPAGES", "", false)] {
        let mut object = field(code, result);
        if let InlineObject::Field { locked, .. } = &mut object {
            *locked = keep;
        }
        append(&mut expected, object, &props);
    }
    let restored = round_trip(&model([expected.clone()]));
    expect_paragraph(paragraph(&restored, 0), &expected);
}

const BEGIN_FIELD: &str = r#"<w:fldChar w:fldCharType="begin"/>"#;
const DIRTY_FIELD: &str = r#"<w:fldChar w:fldCharType="begin" w:dirty="true"/>"#;

fn import_dirty_begin(doc: &Document) -> Document {
    Saved::of(doc)
        .with_xml(MAIN_PART, |xml| {
            assert!(xml.contains(BEGIN_FIELD), "{xml}");
            xml.replacen(BEGIN_FIELD, DIRTY_FIELD, 1)
        })
        .restore()
}

#[test]
fn field_dirty_flag_round_trips() {
    let restored = import_dirty_begin(&model([inline([field("PAGE", "2"), field("DATE", "April")])]));
    let objects = &paragraph(&restored, 0).objects;
    assert!(matches!(objects.as_slice(), [InlineObject::Field { dirty: true, .. }, InlineObject::Field { dirty: false, .. }]));
    let package = Saved::of(&restored);
    package.order(MAIN_PART, &[DIRTY_FIELD, BEGIN_FIELD]);
    assert_eq!(package.text(MAIN_PART).matches("w:dirty").count(), 1);
}

#[test]
fn range_toc_dirty_flag_round_trips() {
    let mut toc = inline([InlineObject::FieldStart { instr: r#"TOC \o "1-3" \h \z \u"#.into(), locked: false, dirty: false }]);
    toc.insert_text(toc.len(), "Refresh this index", &CharProps::default()).unwrap();
    append(&mut toc, InlineObject::FieldEnd, &CharProps::default());
    let restored = import_dirty_begin(&model([
        toc,
        text("Introduction").styled("Heading1"),
        text("Overview"),
        text("Terminology").styled("Heading2"),
        text("Methods").styled("Heading1"),
    ]));
    let toc = paragraph(&restored, 0);
    assert!(matches!(toc.objects.as_slice(), [InlineObject::FieldStart { dirty: true, .. }, InlineObject::FieldEnd]));
    assert_eq!(toc.plain_text(), "Refresh this index");
    let package = Saved::of(&restored);
    package.order(MAIN_PART, &[DIRTY_FIELD, r#"fldCharType="separate""#, "Refresh this index", r#"fldCharType="end""#]);
    assert_eq!(package.text(MAIN_PART).matches("w:dirty").count(), 1);
}

#[test]
fn table_contextual_spacing_compatibility_flag_round_trips() {
    for (mode, allowed) in [11, 12, 14, 15].into_iter().flat_map(|mode| [(mode, true), (mode, false)]) {
        let mut doc = Document::new();
        doc.settings.compat_mode = Some(mode);
        doc.settings.allow_space_of_same_style_in_table = allowed;
        let package = Saved::of(&doc);
        let settings = package.restore().settings;
        assert_eq!((settings.compat_mode, settings.allow_space_of_same_style_in_table), (Some(mode), allowed));
        if allowed {
            package.order(SETTINGS_PART, &["<w:allowSpaceOfSameStyleInTable", "<w:compatSetting"]);
        }
    }
}

#[test]
fn compatibility_mode_round_trips() {
    let mut doc = Document::new();
    assert_eq!(round_trip(&doc).settings.compat_mode, Some(skaf_docs_model::COMPAT_MODE_CURRENT));
    for choice in [11, 12, 14, 15].map(Some) {
        doc.settings.compat_mode = choice;
        assert_eq!(round_trip(&doc).settings.compat_mode, choice);
    }
}

#[test]
fn attached_template_and_link_styles_round_trip() {
    let mut doc = Document::new();
    let location = "file:///D:/Design/Invoices & Orders.dotx";
    doc.settings.attached_template = Some(location.into());
    doc.settings.link_styles = true;
    doc.settings.mirror_margins = true;
    doc.settings.track_changes = true;
    let package = Saved::of(&doc);
    package.order(SETTINGS_PART, &["<w:mirrorMargins", "<w:attachedTemplate", "<w:linkStyles", "<w:trackRevisions"]);
    package.has("word/_rels/settings.xml.rels", &["relationships/attachedTemplate", r#"TargetMode="External""#, "Invoices &amp; Orders"]);
    let settings = package.restore().settings;
    assert_eq!((settings.attached_template.as_deref(), settings.link_styles), (Some(location), true));
    let settings = round_trip(&Document::new()).settings;
    assert_eq!((settings.attached_template, settings.link_styles), (None, false));
}

#[test]
fn gutter_at_top_survives_open_and_save() {
    for enabled in [true, false] {
        let mut doc = Document::new();
        doc.settings.gutter_at_top = enabled;
        for generation in 1..=2 {
            let package = Saved::of(&doc);
            let xml = package.text(SETTINGS_PART);
            assert_eq!(xml.matches("<w:gutterAtTop/>").count(), usize::from(enabled), "save {generation}");
            doc = package.restore();
            assert_eq!(doc.settings.gutter_at_top, enabled);
        }
    }
}

#[test]
fn zoom_round_trips() {
    let package = Saved::of(&Document::new());
    let default = r#"<w:zoom w:percent="100"/>"#;
    package.has(SETTINGS_PART, &[default]);
    for (input, output) in [
        (r#"w:val="fullPage" w:percent="64""#, r#"w:val="fullPage" w:percent="64""#),
        (r#"w:percent="87%""#, r#"w:percent="87""#),
        (r#"w:val="bestFit" w:percent="9000""#, r#"w:val="bestFit" w:percent="500""#),
        (r#"w:val="missing" w:percent="83""#, r#"w:percent="83""#),
    ] {
        let doc = package.with_xml(SETTINGS_PART, |xml| xml.replace(default, &format!("<w:zoom {input}/>"))).restore();
        Saved::of(&doc).has(SETTINGS_PART, &[&format!("<w:zoom {output}/>")]);
    }
}

#[test]
fn settings_core_theme_round_trip() {
    use skaf_docs_model::math::{BrkBin, BrkBinSub, MathProps};

    let mut doc = Document::new();
    let mut colors = doc.settings.theme_colors;
    colors[4] = Rgb(29, 101, 47);
    doc.settings = skaf_docs_model::Settings {
        even_odd_headers: true,
        mirror_margins: true,
        default_tab: 24.0,
        track_changes: true,
        auto_hyphenation: true,
        hyphenation_zone: 21.0,
        hyphenate_caps: false,
        consecutive_hyphen_limit: 3,
        math: Some(MathProps::new(BrkBin::Repeat, BrkBinSub::PlusMinus, 48.0, false)),
        page_color: Some(Rgb(244, 243, 212)),
        grid_h: 6.5,
        grid_v: 16.0,
        major_font: "Georgia".into(),
        minor_font: "Verdana".into(),
        theme_name: "Pine".into(),
        theme_colors: colors,
        protection: Some("readOnly".into()),
        ..doc.settings
    };
    let core = &mut doc.core;
    core.title = "R&D <Series>".into();
    core.subject = "Packaging".into();
    core.creator = "Lina".into();
    core.keywords = "test, theme".into();
    core.description = "Release draft".into();
    core.category = "Office".into();
    core.last_modified_by = "Fred".into();
    core.created = "2026-02-17T10:00:00Z".into();
    core.modified = "2026-02-22T18:30:00Z".into();
    core.revision = 11;
    let restored = round_trip(&doc);
    assert_eq!(restored.settings, doc.settings);
    assert_eq!(restored.core, doc.core);

    let watermark = Watermark::default();
    doc.settings.watermark = Some(watermark.clone());
    assert_eq!(round_trip(&doc).settings.watermark, Some(watermark));
}

fn all_headers(doc: &Document) -> impl Iterator<Item = (&u32, &skaf_docs_model::Part)> {
    doc.parts.iter().filter(|(_, part)| part.kind == PartKind::Header)
}

fn watermark_doc(mark: Watermark) -> Document {
    let mut doc = model([text("Watermark fixture")]);
    doc.settings.watermark = Some(mark);
    doc
}

#[test]
fn watermark_roundtrips() {
    let custom = Watermark {
        typography: From::from(("Draft & <approved>".into(), "Bookman".into())),
        ink: From::from((Rgb(24, 58, 91), false)),
        placement: From::from((false, None)),
    };
    for mark in [Watermark::default(), custom, {
        let mut mark = Watermark::default();
        mark.placement.size = Some([312.0, 72.0]);
        mark
    }] {
        let restored = round_trip(&watermark_doc(mark.clone()));
        assert_eq!(restored.settings.watermark, Some(mark));
        assert_eq!(top_text(&restored).len(), 1);
    }
}

#[test]
fn watermark_font_roundtrips_through_the_textpath_style() {
    for font in ["Courier", "Jo's Serif", "A;Font:Name", "A \"quoted\" face", "Trailing slash \\", "All \"three\"; yes: 'a\\", "'Antique'", "Serif'"]
    {
        let restored = round_trip(&watermark_doc({
            let mut mark = Watermark::default();
            mark.typography.font = font.into();
            mark
        }));
        assert_eq!(restored.settings.watermark.unwrap().typography.font, font);
    }
}

#[test]
fn watermark_font_name_writes_wellformed_css() {
    let doc = watermark_doc({
        let mut mark = Watermark::default();
        mark.typography.font = "Slash \\ and \n\"quote\"".into();
        mark
    });
    let xml = Saved::of(&doc).text("word/header1.xml");
    let style = xml.split_once(r#"v:textpath style=""#).unwrap().1.split_once('"').unwrap().0;
    assert!(!style.chars().any(char::is_control), "{style}");
    assert!(style.contains(r#"font-family:&quot;Slash \5c  and \22 quote\22 &quot;;"#), "{style}");
}

#[test]
fn watermark_without_header_gains_one() {
    let mut doc = watermark_doc(Watermark::default());
    for generation in 1..=2 {
        let package = Saved::of(&doc);
        package.has(
            "word/header1.xml",
            &["PowerPlusWaterMarkObject1", "rotation:315", r#"<v:fill opacity=".5"/>"#, r#"path="m0,0l21600,0m0,21600l21600,21600e""#],
        );
        assert_eq!(package.text("word/header1.xml").matches("<v:shape ").count(), 1, "save {generation}");
        package.has(MAIN_PART, &[r#"<w:headerReference w:type="default""#]);
        let next = package.restore();
        assert_eq!(next.settings.watermark, doc.settings.watermark);
        let mut headers = all_headers(&next);
        let (&id, header) = headers.next().unwrap();
        assert!(headers.next().is_none());
        drop(headers);
        assert_eq!(next.last_section.headers.default, Some(id));
        assert_eq!(header.blocks.len(), 1);
        let p = header.blocks[0].as_para().unwrap();
        assert!(p.text.is_empty() && p.objects.is_empty());
        doc = next;
    }
}

#[test]
fn watermark_joins_existing_headers() {
    let mut doc = watermark_doc(Watermark::default());
    let standard = doc.add_part(PartKind::Header, content("Page header"));
    let title = doc.add_part(PartKind::Header, content("Title header"));
    let footer = doc.add_part(PartKind::Footer, content("Page footer"));
    doc.last_section.title_page = true;
    doc.last_section.headers.default = Some(standard);
    doc.last_section.headers.first = Some(title);
    doc.last_section.footers.default = Some(footer);
    let package = Saved::of(&doc);
    for (path, count) in [("word/header1.xml", 1), ("word/header2.xml", 1), ("word/footer1.xml", 0)] {
        assert_eq!(package.text(path).matches("<v:shape ").count(), count, "{path}");
    }
    let restored = package.restore();
    assert_eq!(restored.settings.watermark, doc.settings.watermark);
    assert_eq!(all_headers(&restored).map(|(_, p)| p.blocks.len()).collect::<Vec<_>>(), [1, 1]);
    for (id, expected) in [(restored.last_section.headers.default, "Page header"), (restored.last_section.headers.first, "Title header")] {
        assert_eq!(labels(&restored, id), expected);
    }
}

fn linked_headers(even_pages: bool) -> Document {
    let mut doc = watermark_doc(Watermark::default());
    doc.settings.even_odd_headers = even_pages;
    let id = doc.add_part(PartKind::Header, content("Inherited header"));
    let mut before = text("Section A");
    let mut section = SectionProps { title_page: !even_pages, ..Default::default() };
    section.headers.default = Some(id);
    before.section = Some(Box::new(section));
    doc.last_section.title_page = !even_pages;
    doc.body.insert(0, para_block(before));
    doc
}

#[test]
fn watermark_header_respects_linking() {
    let doc = linked_headers(false);
    let restored = round_trip(&doc);
    let sections = restored.sections();
    let header = sections[0].1.headers;
    assert_eq!(labels(&restored, header.default), "Inherited header");
    assert_eq!(labels(&restored, Some(header.first.unwrap())), "");
    assert_eq!(sections[1].1.headers, Default::default());
    assert_eq!(all_headers(&restored).count(), 2);
    assert_eq!(restored.settings.watermark, doc.settings.watermark);
}

#[test]
fn watermark_in_table_only_header() {
    let mut doc = model([text("Body")]);
    let header = doc.add_part(PartKind::Header, vec![Arc::new(Block::Grid(Table::new(1, 2, 208.0)))]);
    doc.last_section.headers.default = Some(header);
    let plain = round_trip(&doc);
    doc.settings.watermark = Some(Watermark::default());
    let restored = round_trip(&doc);
    assert_eq!(restored.settings.watermark, doc.settings.watermark);
    assert_eq!(all_headers(&restored).next().unwrap().1.blocks, all_headers(&plain).next().unwrap().1.blocks);
}

#[test]
fn watermark_even_pages_header() {
    let doc = linked_headers(true);
    let restored = round_trip(&doc);
    let sections = restored.sections();
    let first = sections[0].1.headers;
    assert_eq!(labels(&restored, first.default), "Inherited header");
    assert!(first.even.is_some());
    assert_eq!(first.first, None);
    assert_eq!(sections[1].1.headers, Default::default());
    assert_eq!(restored.settings.watermark, doc.settings.watermark);
}

#[test]
fn blank_watermark_writes_nothing() {
    let package = Saved::of(&watermark_doc({
        let mut mark = Watermark::default();
        mark.typography.text = "    ".into();
        mark
    }));
    let restored = package.restore();
    assert_eq!(restored.settings.watermark, None);
    assert_eq!(all_headers(&restored).count(), 0);
    assert!(!package.text(MAIN_PART).contains("w:headerReference"));
}

fn varied_document() -> Document {
    let mut doc = Document::new();
    let asset = doc.add_media(sample_png(), "png");
    let head = doc.add_part(PartKind::Header, content("Workflow"));
    let footnote = doc.add_part(PartKind::Footnote, content("Configuration reference"));
    let comment = doc.add_part(PartKind::Comment, content("Review item"));
    doc.comments.insert(0, Comment { author: "Review team".into(), part: comment, ..Default::default() });
    let change = revision(&mut doc, RevisionKind::Insert, "Taylor");
    doc.last_section.headers.default = Some(head);
    let mut p = inline([InlineObject::CommentStart { id: 0 }]);
    for (value, props) in [
        ("Instruction ", CharProps::default()),
        ("important", CharProps { bold: Some(true), ..Default::default() }),
        (" reference", CharProps { link: Some("https://example.org/manual".into()), ..Default::default() }),
    ] {
        p.push_text(value, &props);
        if props.bold == Some(true) {
            append(&mut p, note(NoteKind::Footnote, footnote, ""), &CharProps::default());
        }
    }
    append(&mut p, InlineObject::CommentEnd { id: 0 }, &CharProps::default());
    let num = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
    let mut step = Paragraph::with_text("Configure the device", CharProps { ins: Some(change), ..Default::default() });
    step.props.numbering = Some(NumRef::new(num, 0));
    let mut table = Table::new(2, 2, 192.0);
    table.merge(0, 1, 1, 1);
    table.rows[0].cells[0] = Cell::with_text("Equipment");
    doc.body = vec![
        para_block(p),
        para_block(step),
        para_block(inline([image(&asset, [48.0, 24.0], "Diagram", Float::default())])),
        Arc::new(Block::Grid(table)),
        para_block(Paragraph::new()),
    ];
    doc.sources.push(Source {
        tag: "DeviceHandbook".into(),
        kind: "book".into(),
        author: "Cole, Avery".into(),
        title: "Device Handbook".into(),
        year: "2026".into(),
        editor: "Lan, Robin".into(),
        edition: "2".into(),
        issue: "3".into(),
        month: "05".into(),
        day: "18".into(),
        accessed: "2026-06-25".into(),
        doi: "10.1234/device.2026".into(),
        ..Default::default()
    });
    doc
}

#[test]
fn second_generation_is_stable() {
    let first = round_trip(&varied_document());
    assert_eq!(round_trip(&first), first);
}

#[test]
fn flat_opc_round_trip_equals_docx() {
    let doc = varied_document();
    let flat = skaf_docs_docx::write_flat(&doc).unwrap();
    let xml = std::str::from_utf8(&flat).unwrap();
    assert!(xml.starts_with("<?xml"));
    for marker in [r#"<?mso-application progid="Word.Document"?>"#, r#"pkg:name="/word/document.xml""#, "<pkg:binaryData>"] {
        assert!(xml.contains(marker), "{marker}");
    }
    assert_eq!(skaf_docs_docx::sniff_xml(&flat), skaf_docs_docx::XmlKind::FlatOpc);
    let mut unpacked = skaf_docs_docx::read_xml(&flat).unwrap();
    assert_eq!(unpacked.media.len(), 1);
    assert!(unpacked.passthrough.contains_key("word/fontTable.xml"));
    let mut packaged = round_trip(&doc);
    for entry in unpacked.passthrough.values_mut().chain(packaged.passthrough.values_mut()) {
        if let Some(ending) = entry.starts_with(b"<?xml").then(|| entry.iter().position(|&b| b == b'>')).flatten() {
            *entry = Arc::new(entry[ending + 1..].trim_ascii_start().to_vec());
        }
    }
    assert_eq!(unpacked, packaged);
}

#[test]
fn builtin_stylesheet_survives() {
    let doc = Document::new();
    let restored = round_trip(&doc);
    assert_eq!((&restored.styles, &restored.body, &restored.last_section), (&doc.styles, &doc.body, &doc.last_section));
}

#[test]
fn hostile_model_values_still_write() {
    let mut p = Paragraph::with_text(
        "bad\u{1}\u{FFFE} valid \u{3c}&>\"'",
        CharProps { size: Some(f32::NAN), spacing: Some(f32::INFINITY), font: Some("A<\"B".into()), ..Default::default() },
    );
    p.props.indent_left = Some(f32::NEG_INFINITY);
    p.props.line_spacing = Some(LineSpacing::Multiple(f32::NAN));
    let mut invalid_image = image("missing.png", [-8.0, f32::NAN], "", Float::default());
    if let InlineObject::Image { crop, .. } = &mut invalid_image {
        *crop = [f32::NAN; 4];
    }
    for object in [
        invalid_image,
        InlineObject::CommentEnd { id: u32::MAX },
        note(NoteKind::Endnote, 19283, ""),
        InlineObject::Opaque { format: "docx".into(), xml: "<w:r><w:t>kept</w:t></w:r>".into(), text: "kept".into() },
        InlineObject::Opaque { format: "docx".into(), xml: "<incomplete".into(), text: "readable".into() },
    ] {
        append(&mut p, object, &CharProps::default());
    }
    let mut doc = model([p]);
    doc.media.extend([("../ invalid/x".into(), Arc::new(b"GIF89a".to_vec())), (String::new(), Arc::new(vec![1, 3, 5]))]);
    let restored = round_trip(&doc);
    let result = paragraph(&restored, 0).plain_text();
    for text in ["valid <&>\"'", "kept", "readable"] {
        assert!(result.contains(text), "{result}");
    }
    assert!(!result.contains(['\u{1}', '\u{FFFE}']));
    assert!(restored.media.is_empty());
}

#[test]
fn ensure_empty_and_table_end_document_is_valid() {
    let mut doc = model([]);
    let empty = round_trip(&doc);
    assert_eq!(empty.body.len(), 1);
    assert_eq!(paragraph(&empty, 0).plain_text(), "");
    doc.body.push(Arc::new(Block::Grid(Table::new(1, 1, 90.0))));
    let with_table = round_trip(&doc);
    assert!(matches!(with_table.body.as_slice(), [first, last] if matches!(&**first, Block::Grid(_)) && last.as_para().is_some()));
}

#[test]
fn self_showing_text_box_saves_bounded() {
    let mut doc = model([]);
    let box_object = textbox(&mut doc, "Nested box", 50.0, 24.0);
    let InlineObject::Shape { story: Some(id), .. } = box_object else { panic!() };
    let mut repeated = text("Nested box");
    for _ in 0..30 {
        append(&mut repeated, box_object.clone(), &CharProps::default());
    }
    doc.parts.get_mut(&id).unwrap().blocks = vec![para_block(repeated)];
    doc.body.push(para_block(inline([box_object])));
    let package = Saved::of(&doc);
    assert!(package.0.len() < 200_000, "{}", package.0.len());
    assert!(package.restore().parts.values().any(|part| part.kind == PartKind::TextBox
        && part.blocks.iter().filter_map(|block| block.as_para()).any(|paragraph| paragraph.plain_text().contains("Nested box"))));
}

#[test]
fn char_border_written_between_u_and_shd() {
    let style =
        CharProps { underline: Some(Underline::Double), border: Some(Border::single(1.5)), shading: Some(Rgb(255, 240, 192)), ..Default::default() };
    let mut run = Paragraph::new();
    run.push_text("Border example", &style);
    let package = Saved::of(&model([run]));
    let border = r#"<w:bdr w:val="single" w:sz="12" w:space="0" w:color="auto"/>"#;
    package.order(MAIN_PART, &["<w:u ", border, "<w:shd "]);
    assert_eq!(package.text(MAIN_PART).matches(border).count(), 1);
}

use skaf_docs_model::effects::{Glow, Shadow, ShapeEffects};
use skaf_docs_model::para::{CanvasStyle, GroupChild};

fn drawing(kind: ShapeKind, size: [f32; 2], placement: Float, fill: Option<Fill>, stroke: Option<(Rgb, f32)>) -> InlineObject {
    let (color, stroke_width) = stroke.map_or((None, 0.0), |(color, width)| (Some(color), width));
    InlineObject::Shape {
        kind,
        w: size[0],
        h: size[1],
        float: placement,
        fill,
        stroke: color,
        stroke_width,
        story: None,
        effects: Default::default(),
        freeform: None,
        extra: Default::default(),
    }
}

fn group_box(
    size: [f32; 2],
    space: [f32; 2],
    float: Float,
    canvas: Option<CanvasStyle>,
    children: impl IntoIterator<Item = ([f32; 2], InlineObject)>,
) -> InlineObject {
    InlineObject::Group {
        w: size[0],
        h: size[1],
        ch_w: space[0],
        ch_h: space[1],
        float,
        canvas,
        children: children.into_iter().map(|([x, y], obj)| GroupChild { x, y, obj }).collect(),
    }
}

fn member_offsets(children: &[GroupChild]) -> Vec<[f32; 2]> {
    children.iter().map(|member| [member.x, member.y]).collect()
}

#[test]
fn shapes_textboxes_equations_dropcaps_round_trip() {
    let mut doc = model([]);
    let mut boxed = textbox(&mut doc, "Boxed heading", 128.0, 64.0);
    if let InlineObject::Shape { fill, stroke, stroke_width, float, .. } = &mut boxed {
        *fill = Some(Fill::solid(Rgb(253, 225, 205)));
        *stroke = Some(Rgb(20, 18, 36));
        *stroke_width = 1.25;
        *float = Float { wrap: Wrap::Square, h_rel: Anchor::Margin, v_rel: Anchor::Paragraph, x: 12.0, y: 15.0, dist: 0.0, ..Default::default() };
    }
    let star = drawing(ShapeKind::Star, [24.0, 24.0], Float::default(), None, None);
    let formula = "x=(-b±√(b^2-4ac))/2a";
    let initial = styled_paragraph("During a cold winter", ParaProps { drop_cap: Some(3), space_after: Some(6.0), ..Default::default() });
    doc.body = vec![para_block(inline([boxed.clone(), star.clone(), equation(formula, false)])), para_block(initial.clone())];
    let restored = round_trip(&doc);
    let objects = &paragraph(&restored, 0).objects;
    assert_eq!(objects.len(), 3);
    let mut actual = objects[0].clone();
    normalize_stack(&mut actual);
    let InlineObject::Shape { story, .. } = &mut actual else { panic!("{actual:?}") };
    assert_eq!(labels(&restored, *story), "Boxed heading");
    if let InlineObject::Shape { story: expected, .. } = boxed {
        *story = expected;
    }
    assert_eq!(actual, boxed);
    assert_eq!(objects[1], star);
    assert_equation(&objects[2], (formula, false));
    let InlineObject::Equation { math, .. } = &objects[2] else { panic!() };
    assert_eq!(math.nodes, skaf_docs_model::math::parse_linear(formula));
    assert_eq!(top_text(&restored).len(), 2);
    expect_paragraph(paragraph(&restored, 1), &initial);
}

fn sample_shadow(rot_with_shape: bool) -> Shadow {
    Shadow { color: Rgb(24, 40, 56), transparency: 60.0, blur: 4.0, distance: 3.0, angle: 135.0, rot_with_shape }
}

#[test]
fn groups_round_trip() {
    let mut doc = model([]);
    let payload = sample_png();
    let id = doc.add_media(payload.clone(), "png");
    let photo = image(&id, [48.0, 36.0], "Screenshot", Float::default());
    let mut oval = drawing(ShapeKind::Ellipse, [40.0, 22.0], Float::default(), Some(Fill::solid(Rgb(50, 180, 20))), None);
    if let InlineObject::Shape { effects, .. } = &mut oval {
        effects.shadow = Some(sample_shadow(false));
        effects.soft_edge = Some(2.5);
    }
    let caption = textbox(&mut doc, "Grouped note", 88.0, 36.0);
    let mut placement =
        Float { wrap: Wrap::Square, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 18.0, y: 24.0, dist: 9.0, ..Default::default() };
    let offsets = [[3., 4.], [132., 12.], [36., 48.]];
    let expected = group_box([216., 108.], [180., 90.], placement.clone(), None, offsets.into_iter().zip([photo, oval.clone(), caption]));
    doc.body.push(para_block(inline([expected])));
    let restored = round_trip(&doc);
    let InlineObject::Group { w, h, ch_w, ch_h, float, children, canvas } = &paragraph(&restored, 0).objects[0] else { panic!("expected a group") };
    assert_eq!([*w, *h, *ch_w, *ch_h], [216., 108., 180., 90.]);
    placement.z = float.z;
    assert_eq!(*float, placement);
    assert!(canvas.is_none());
    assert_eq!(member_offsets(children), offsets);
    let InlineObject::Image { media, w, h, alt, .. } = &children[0].obj else { panic!("expected a picture") };
    assert_eq!((*w, *h, alt.as_str()), (48.0, 36.0, "Screenshot"));
    assert_eq!(restored.media[media].as_slice(), payload);
    assert_eq!(children[1].obj, oval);
    let InlineObject::Shape { kind, w, h, story, .. } = &children[2].obj else { panic!("expected a text box") };
    assert_eq!((*kind, *w, *h), (ShapeKind::TextBox, 88.0, 36.0));
    assert_eq!(labels(&restored, *story), "Grouped note");
}

#[test]
fn drawing_canvas_round_trips() {
    let mut doc = model([]);
    let key = doc.add_media(sample_png(), "png");
    let size = [360.0, 198.0];
    let photo = image(&key, [64.0, 42.0], "Canvas photo", Float::default());
    let star = drawing(ShapeKind::Star, [63.0, 63.0], Float::default(), Some(Fill::solid(Rgb(234, 144, 12))), Some((Rgb(42, 25, 10), 1.25)));
    let style = CanvasStyle {
        fill: Some(Fill::Flat(skaf_docs_model::wordart::ColorOpacity { color: Rgb(215, 251, 235), transparency: 25.0 })),
        stroke: Some(Rgb(26, 76, 45)),
        stroke_width: 1.5,
    };
    let child_positions = [[14.0, 24.0], [252.0, 96.0]];
    doc.body.push(para_block(inline([group_box(
        size,
        size,
        Float::default(),
        Some(style.clone()),
        child_positions.into_iter().zip([photo, star.clone()]),
    )])));
    let package = Saved::of(&doc);
    package.has(MAIN_PART, &["wordprocessingCanvas", "<wpc:wpc>", "<wpc:bg>", "<wpc:whole>"]);
    let restored = package.restore();
    let InlineObject::Group { w, h, ch_w, ch_h, canvas, children, .. } = &paragraph(&restored, 0).objects[0] else { panic!("expected a canvas") };
    assert_eq!(([*w, *h], [*ch_w, *ch_h]), (size, size));
    assert_eq!(canvas.as_ref(), Some(&style));
    assert_eq!(member_offsets(children), child_positions);
    assert!(matches!(&children[0].obj, InlineObject::Image { w, h, alt, .. } if (*w, *h, alt.as_str()) == (64., 42., "Canvas photo")));
    assert_eq!(children[1].obj, star);
}

fn orientation(obj: &InlineObject) -> (f32, bool, bool) {
    let (_, _, placement) = obj.frame().unwrap();
    (placement.rot, placement.flip_h, placement.flip_v)
}

#[test]
fn rotated_drawing_canvas_round_trips() {
    let size = [195.0, 105.0];
    let canvas = |rot, flip_h| {
        let member = drawing(ShapeKind::Rectangle, [45.0, 38.0], Float { rot: 18.0, ..Default::default() }, Some(Fill::solid(Rgb(44, 20, 41))), None);
        let placement = Float { rot, flip_h, wrap: Wrap::Square, ..Default::default() };
        group_box(size, size, placement, Some(CanvasStyle::default()), [([9., 21.], member)])
    };
    let package = Saved::of(&model([inline([canvas(35.0, true), canvas(0.0, false)])]));
    let extension = format!(
        r#"<wpc:extLst><a:ext uri="{}"><a:xfrm rot="2100000" flipH="1"/></a:ext></wpc:extLst></wpc:wpc>"#,
        skaf_docs_model::interop::CANVAS_TRANSFORM
    );
    package.has(MAIN_PART, &[&extension]);
    assert_eq!(package.text(MAIN_PART).matches("<wpc:extLst>").count(), 1);
    let restored = package.restore();
    let objects = &paragraph(&restored, 0).objects;
    assert_eq!(objects.iter().map(orientation).collect::<Vec<_>>(), [(35., true, false), (0., false, false)]);
    let InlineObject::Group { children, canvas: Some(_), .. } = &objects[0] else { panic!("expected a canvas") };
    assert_eq!(children.len(), 1);
    assert_eq!(orientation(&children[0].obj), (18., false, false));
}

#[test]
fn floating_tables_round_trip() {
    use skaf_docs_model::props::TableFloat;
    let cases = [
        TableFloat {
            h_rel: Anchor::Margin,
            v_rel: Anchor::Paragraph,
            x: 0.0,
            y: -2.4,
            dist: [7., 0., 13., 4.],
            overlap: false,
            ..Default::default()
        },
        TableFloat { h_rel: Anchor::Page, v_rel: Anchor::Margin, h_align: Some(FloatAlign::Center), y: 48., overlap: true, ..Default::default() },
    ];
    let mut doc = model([text("After tables")]);
    for (index, positioning) in cases.into_iter().enumerate() {
        let mut table = Table::new(1, 2, 240.0);
        table.props.float = Some(positioning);
        doc.body.insert(index, Arc::new(Block::Grid(table)));
    }
    let restored = round_trip(&doc);
    for (block, positioning) in restored.body.iter().zip(cases) {
        let Block::Grid(table) = &**block else { panic!("{block:?}") };
        assert_eq!(table.props.float, Some(positioning));
    }
}

#[test]
fn list_level_overrides_round_trip() {
    use skaf_docs_model::numbering::{Counters, Level};
    let mut doc = Document::new();
    let lists = Arc::make_mut(&mut doc.numbering);
    let num = lists.add_list(ListKind::Numbered);
    let restart = lists.restart(num).unwrap();
    let level = Level { format: NumFormat::DecimalZero, text: "%1-%2".into(), indent: 27.0, hanging: 21.5, ..Default::default() };
    let instance = lists.nums.iter_mut().find(|item| item.id == restart).unwrap();
    instance.level_overrides.push((1, level.clone()));
    let expected_start = instance.start_overrides.clone();
    let restored = round_trip(&doc);
    let actual = restored.numbering.num(restart).unwrap();
    assert_eq!(actual.start_overrides, expected_start);
    assert_eq!(actual.level_overrides, [(1, level)]);
    let mut counter = Counters::default();
    for (depth, label) in [(0, "1."), (1, "1-01")] {
        assert_eq!(counter.next_label(&restored.numbering, restart, depth).unwrap().0, label);
    }
}

#[test]
fn ink_and_freeforms_round_trip_as_custom_geometry() {
    use skaf_docs_model::freeform::{FreePath, Freeform, InkTool};
    let ink = |data: Freeform, placement, width, color| {
        let mut object = drawing(
            ShapeKind::Freeform,
            [data.w, data.h],
            Float { wrap: placement, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, x: 33., y: 14., ..Default::default() },
            color,
            Some((Rgb(125, 18, 20), width)),
        );
        if let InlineObject::Shape { freeform, .. } = &mut object {
            *freeform = Some(Arc::new(data));
        }
        object
    };
    let triangle =
        Freeform { w: 38., h: 42., paths: vec![FreePath { pts: vec![[0., 42.], [18., 0.], [38., 42.]], closed: true }], ..Default::default() };
    let points = vec![[2., 3.], [27., 13.], [57., 6.]];
    let pen = Freeform { order: Some(8), ..Freeform::ink(InkTool::Pen, 60., 20., points) };
    let broad = Freeform::ink(InkTool::Highlighter, 68., 16., vec![[8., 8.], [60., 8.]]);
    let fill = ink(triangle, Wrap::Square, 1.25, Some(Fill::solid(Rgb(22, 144, 58))));
    let marker = ink(broad, Wrap::BehindText, 14., None);
    let stroke = ink(pen, Wrap::InFrontOfText, 2., None);
    let package = Saved::of(&model([inline([fill.clone(), marker, stroke.clone()])]));
    assert_eq!(package.text(MAIN_PART).matches("<a:custGeom>").count(), 3);
    package.has(
        MAIN_PART,
        &[
            r#"<a:path w="762000" h="254000" fill="none"><a:moveTo><a:pt x="25400" y="38100"/></a:moveTo><a:lnTo>"#,
            r#"<a:alpha val="50000"/>"#,
            r#"cap="rnd""#,
        ],
    );
    let restored = package.restore();
    let mut objects = paragraph(&restored, 0).objects.clone();
    objects.iter_mut().for_each(normalize_stack);
    assert_eq!(objects.len(), 3);
    assert_eq!(objects[0], fill);
    assert_eq!(objects[2], stroke);
    let InlineObject::Shape { freeform: Some(data), float, stroke_width, .. } = &objects[1] else { panic!("expected ink object") };
    assert_eq!((data.ink, data.alpha, float.wrap, *stroke_width), (Some(InkTool::Highlighter), 0.5, Wrap::BehindText, 14.0));
}

#[test]
fn shape_effects_round_trip() {
    let effects = ShapeEffects { shadow: Some(sample_shadow(false)), glow: Some(Glow::new(Rgb(189, 102, 26), 8.0, 40.0)), soft_edge: Some(2.5) };
    let mut object = drawing(ShapeKind::RoundedRectangle, [108.0, 54.0], Float::default(), Some(Fill::solid(Rgb(10, 80, 120))), None);
    if let InlineObject::Shape { effects: properties, .. } = &mut object {
        *properties = effects;
    }
    let package = Saved::of(&model([inline([object])]));
    package.order(
        MAIN_PART,
        &[
            "<a:effectLst>",
            r#"<a:outerShdw blurRad="50800" dist="38100" dir="8100000" algn="tr" rotWithShape="0"><a:srgbClr val="182838"><a:alpha val="40000"/>"#,
            r#"<a:glow rad="101600"><a:srgbClr val="BD661A"><a:alpha val="60000"/>"#,
            r#"<a:softEdge rad="31750"/>"#,
        ],
    );
    let restored = package.restore();
    let InlineObject::Shape { effects: actual, float, .. } = &paragraph(&restored, 0).objects[0] else { panic!() };
    assert_eq!(*actual, effects);
    assert_eq!(float.effect_extent(), effects.extent());
}

#[test]
fn equation_manual_breaks_round_trip() {
    use skaf_docs_model::math::{MNode, MRun, Math};
    let nodes: Vec<_> = [("p=q", None), ("+r", Some(1)), ("+s", Some(0))].map(|(text, brk)| MNode::Run(MRun { brk, ..MRun::new(text) })).into();
    let restored = round_trip(&model([inline([InlineObject::Equation {
        linear: "p=q+r+s".into(),
        display: true,
        math: Math { nodes: nodes.clone(), ..Default::default() },
    }])]));
    let InlineObject::Equation { math, .. } = &paragraph(&restored, 0).objects[0] else { panic!() };
    assert_eq!(math.nodes, nodes);
    assert!(restored.settings.math.is_none());
}

#[test]
fn rotation_and_flips_round_trip() {
    let mut doc = model([]);
    let key = doc.add_media(sample_png(), "png");
    let make = |kind, rot, flip_h, flip_v| {
        drawing(kind, [84.0, 42.0], Float { rot, flip_h, flip_v, wrap: Wrap::Square, ..Default::default() }, Some(Fill::solid(Rgb(32, 56, 12))), None)
    };
    let member = drawing(ShapeKind::Ellipse, [24.0, 18.0], Float { rot: 12.0, ..Default::default() }, None, None);
    let grouped = group_box([126., 72.], [126., 72.], Float { rot: 45.0, wrap: Wrap::Square, ..Default::default() }, None, [([0., 0.], member)]);
    let picture = image(&key, [100.0, 50.0], "Rotate photo", Float { rot: 30., effect: [6.; 4], ..Default::default() });
    doc.body.push(para_block(inline([
        picture,
        make(ShapeKind::Triangle, 90., true, false),
        make(ShapeKind::Rectangle, 315.5, false, true),
        grouped,
    ])));
    let package = Saved::of(&doc);
    package.has(
        MAIN_PART,
        &[
            r#"<a:xfrm rot="1800000">"#,
            r#"<a:xfrm rot="5400000" flipH="1">"#,
            r#"<a:xfrm rot="18930000" flipV="1">"#,
            r#"<wp:effectExtent l="149876" t="351163" r="149876" b="351163"/>"#,
        ],
    );
    let restored = package.restore();
    let objects = &paragraph(&restored, 0).objects;
    assert_eq!(
        objects.iter().map(orientation).collect::<Vec<_>>(),
        [(30., false, false), (90., true, false), (315.5, false, true), (45., false, false)]
    );
    for (index, expected) in [(0, 6.), (1, 0.)] {
        let extent = objects[index].frame().unwrap().2.effect;
        assert!(extent.iter().all(|component| (component - expected).abs() < 0.01), "{extent:?}");
    }
    let InlineObject::Group { children, .. } = &objects[3] else { panic!("expected group") };
    assert_eq!(orientation(&children[0].obj), (12., false, false));
}

#[test]
fn rotated_group_and_shadow_rotation_round_trip() {
    let children = [true, false].into_iter().enumerate().map(|(i, rot_with_shape)| {
        let mut member =
            drawing(ShapeKind::Rectangle, [48.0, 36.0], Float { rot: 25.0, ..Default::default() }, Some(Fill::solid(Rgb(111, 22, 44))), None);
        if let InlineObject::Shape { effects, .. } = &mut member {
            effects.shadow = Some(sample_shadow(rot_with_shape));
        }
        ([i as f32 * 48.0, 4.0], member)
    });
    let object = group_box([96., 42.], [96., 42.], Float { wrap: Wrap::Square, rot: 135., flip_h: true, ..Default::default() }, None, children);
    let package = Saved::of(&model([inline([object])]));
    package.has(MAIN_PART, &[r#"<wpg:grpSpPr><a:xfrm rot="8100000" flipH="1">"#, r#"rotWithShape="1""#, r#"rotWithShape="0""#]);
    let restored = package.restore();
    let object = &paragraph(&restored, 0).objects[0];
    assert_eq!(orientation(object), (135., true, false));
    let InlineObject::Group { children, .. } = object else { panic!() };
    assert_eq!(children.len(), 2);
    for (member, expected) in children.iter().zip([true, false]) {
        let InlineObject::Shape { effects, .. } = &member.obj else { panic!() };
        assert_eq!(effects.shadow.unwrap().rot_with_shape, expected);
        assert_eq!(orientation(&member.obj), (25., false, false));
    }
}

#[test]
fn bibliography_sources_round_trip() {
    fn record(tag: &str, kind: &str, title: &str, year: &str, author: &str) -> Source {
        Source { tag: tag.into(), kind: kind.into(), title: title.into(), year: year.into(), author: author.into(), ..Default::default() }
    }

    let expected = vec![
        Source {
            publisher: "Oak Press".into(),
            city: "Dublin".into(),
            editor: "Rowe, Casey".into(),
            edition: "3rd".into(),
            month: "11".into(),
            day: "18".into(),
            ..record("Soto2020", "book", "Urban Commons", "2020", "Soto, Dana; Shen, Ning")
        },
        Source {
            journal: "Archives Today".into(),
            volume: "14".into(),
            pages: "83-97".into(),
            url: "https://example.org/archives".into(),
            issue: "8".into(),
            doi: "10.2345/archives.2023".into(),
            ..record("Lewis2023", "article", "Digital Archives", "2023", "Lewis, Glen Anthony")
        },
        Source {
            url: "https://example.org".into(),
            accessed: "2025-06-22".into(),
            ..record("Web2025", "website", "Public Records", "2025", "Morgan")
        },
        Source { journal: "Reading the City".into(), pages: "7-25".into(), ..record("Park2024", "bookSection", "Maps", "2024", "Park, Anne") },
        Source { city: "York".into(), ..record("File2026", "other", "Uncatalogued Notes", "2026", "") },
    ];
    let mut doc = Document::new();
    doc.sources = expected.clone();
    for _ in 0..2 {
        let package = Saved::of(&doc);
        let main_parent = package.text("word/_rels/document.xml.rels");
        assert_eq!(main_parent.matches(r#"relationships/customXml""#).count(), 1);
        assert!(main_parent.contains(r#"Target="../customXml/item1.xml""#));
        assert!(!package.text("_rels/.rels").contains(r#"relationships/customXml""#));
        assert!(!package.text("[Content_Types].xml").contains(r#"PartName="/customXml/item1.xml""#));
        package.has(
            "[Content_Types].xml",
            &[
                r#"<Default Extension="xml" ContentType="application/xml"/>"#,
                r#"PartName="/customXml/itemProps1.xml" ContentType="application/vnd.openxmlformats-officedocument.customXmlProperties+xml""#,
            ],
        );
        assert!(!package.text("customXml/itemProps1.xml").is_empty());
        assert!(!package.text("customXml/_rels/item1.xml.rels").is_empty());
        let mut type_and_name = vec![
            r#"SelectedStyle="\APA.XSL""#,
            r#"StyleName="APA""#,
            "<b:Author><b:Author><b:NameList><b:Person>",
            "<b:Last>Soto</b:Last><b:First>Dana</b:First>",
            "<b:Last>Lewis</b:Last><b:First>Glen</b:First><b:Middle>Anthony</b:Middle>",
            "<b:Last>Morgan</b:Last>",
            "<b:Editor>",
            "<b:Last>Rowe</b:Last><b:First>Casey</b:First>",
        ];
        let fields = [
            ("SourceType", "Book"),
            ("SourceType", "JournalArticle"),
            ("SourceType", "InternetSite"),
            ("SourceType", "BookSection"),
            ("SourceType", "Misc"),
            ("Edition", "3rd"),
            ("Month", "11"),
            ("Day", "18"),
            ("Issue", "8"),
            ("DOI", "10.2345/archives.2023"),
            ("YearAccessed", "2025"),
            ("MonthAccessed", "06"),
            ("DayAccessed", "22"),
            ("Accessed", "2025-06-22"),
        ]
        .map(|(key, value)| format!("<b:{key}>{value}</b:{key}>"));
        type_and_name.extend(fields.iter().map(String::as_str));
        package.has("customXml/item1.xml", &type_and_name);
        doc = package.restore();
        assert_eq!(doc.sources, expected);
    }
}

#[test]
fn a_corporate_author_round_trips() {
    let mut doc = Document::new();
    doc.sources = vec![
        Source {
            tag: "Council".into(),
            kind: "report".into(),
            corporate: "Council of Architects".into(),
            title: "Annual Report".into(),
            year: "2025".into(),
            editor: "Lane, Jess".into(),
            ..Default::default()
        },
        Source {
            tag: "Guild".into(),
            corporate: "City Guild, Inc.".into(),
            author: "Stone, Rene".into(),
            title: "Handbook".into(),
            ..Default::default()
        },
    ];
    let package = Saved::of(&doc);
    package.has(
        "customXml/item1.xml",
        &["<b:Author><b:Author><b:Corporate>Council of Architects</b:Corporate></b:Author><b:Editor>", "<b:Corporate>City Guild, Inc.</b:Corporate>"],
    );
    assert!(!package.text("customXml/item1.xml").contains("<b:Last>Stone</b:Last>"));
    let restored = package.restore();
    let contributors = restored.sources.iter().map(|s| (s.corporate.as_str(), s.author.as_str(), s.editor.as_str())).collect::<Vec<_>>();
    assert_eq!(contributors, [("Council of Architects", "", "Lane, Jess"), ("City Guild, Inc.", "", "")]);
}

#[test]
fn wrap_polygons_round_trip() {
    use skaf_docs_model::wrap::{WrapPolygon, shape_outline};
    let polygon = WrapPolygon::new(true, [(-400, 20), (21600, 1400), (18000, 22100), (40, 21600)]).map(Arc::new);
    let tight = Float { wrap: Wrap::Tight, v_rel: Anchor::Paragraph, wrap_polygon: polygon, ..Default::default() };
    let through = Float { wrap: Wrap::Through, ..Default::default() };
    let objects = [
        drawing(ShapeKind::Rectangle, [84., 48.], tight.clone(), Some(Fill::solid(Rgb(13, 20, 31))), None),
        drawing(ShapeKind::Ellipse, [84., 48.], through, Some(Fill::solid(Rgb(13, 20, 31))), None),
    ];
    let package = Saved::of(&model([inline(objects)]));
    package.order(
        MAIN_PART,
        &[
            r#"<wp:wrapPolygon edited="1"><wp:start x="-400" y="20"/><wp:lineTo x="21600" y="1400"/>"#,
            r#"<wp:lineTo x="-400" y="20"/></wp:wrapPolygon>"#,
        ],
    );
    let restored = package.restore();
    let objects = &paragraph(&restored, 0).objects;
    let edited = objects[0].frame().unwrap().2;
    assert_eq!(*edited, Float { z: edited.z, ..tight });
    let generated = objects[1].frame().unwrap().2;
    let outline = shape_outline(ShapeKind::Ellipse, 84., 48., None).unwrap();
    assert_eq!(generated.wrap, Wrap::Through);
    assert_eq!(generated.wrap_polygon.as_deref(), WrapPolygon::from_unit(false, &outline).as_ref());
}

#[test]
fn enclosed_characters_round_trip_in_words_structure() {
    use skaf_docs_model::eq::{EncloseShape, EncloseStyle, Enclosure};
    let cases = [
        (EncloseShape::Circle, EncloseStyle::Shrink, Some(11.0)),
        (EncloseShape::Triangle, EncloseStyle::Enlarge, Some(11.0)),
        (EncloseShape::Square, EncloseStyle::Shrink, None),
        (EncloseShape::Diamond, EncloseStyle::Enlarge, None),
    ];
    let mut p = Paragraph::new();
    let enclosures = cases.map(|(shape, style, size)| {
        let value = Enclosure::new(shape, style, "学".into());
        append(&mut p, field(&value.instr(), &value.text), &CharProps { size, ..Default::default() });
        value
    });
    let package = Saved::of(&model([p]));
    package.has(MAIN_PART, &[r#"<w:instrText xml:space="preserve"> eq \o\ac(○</w:instrText>"#, r#"<w:sz w:val="15"/>"#]);
    let xml = package.text(MAIN_PART);
    assert!(!xml.contains("separate") && !xml.contains("enlarge"));
    let restored = package.restore();
    let objects = &paragraph(&restored, 0).objects;
    assert_eq!(objects.len(), enclosures.len());
    for (object, enclosure) in objects.iter().zip(enclosures) {
        let InlineObject::Field { instr, result, .. } = object else { panic!("{object:?}") };
        assert_eq!(result, &enclosure.text);
        assert_eq!(Enclosure::parse(instr), Some(enclosure));
    }
}

#[test]
fn ruby_phonetic_guide_round_trips_as_w_ruby() {
    use skaf_docs_model::para::RubyAlign;
    let annotation = InlineObject::Ruby {
        base: "東京".into(),
        ruby: "とうきょう".into(),
        align: RubyAlign::DistributeSpace,
        size: 6.,
        raise: 11.,
        base_size: 12.,
        lang: "ja-JP".into(),
        props: Box::new(CharProps { font: Some("Noto Serif CJK JP".into()), ..Default::default() }),
    };
    let mut p = text("Visit  next.");
    p.insert_object(6, annotation.clone(), &CharProps { bold: Some(true), ..Default::default() }).unwrap();
    let package = Saved::of(&model([p]));
    package.order(
        MAIN_PART,
        &[
            r#"<w:rubyAlign w:val="distributeSpace"/><w:hps w:val="12"/><w:hpsRaise w:val="22"/><w:hpsBaseText w:val="24"/><w:lid w:val="ja-JP"/>"#,
            "<w:rt><w:r>",
            ">とうきょう</w:t>",
            "<w:rubyBase><w:r><w:rPr><w:b/>",
            ">東京</w:t>",
        ],
    );
    let restored = package.restore();
    let p = paragraph(&restored, 0);
    assert_eq!(p.plain_text(), "Visit 東京 next.");
    assert_eq!(p.objects, [annotation]);
    assert_eq!(p.props_of_char(6).bold, Some(true));
}

#[test]
fn wrap_text_sides_round_trip() {
    use skaf_docs_model::para::WrapText;
    let rules = [
        (Wrap::Square, WrapText::Left, r#"<wp:wrapSquare wrapText="left"/>"#),
        (Wrap::Tight, WrapText::Right, r#"<wp:wrapTight wrapText="right">"#),
        (Wrap::Through, WrapText::Largest, r#"<wp:wrapThrough wrapText="largest">"#),
        (Wrap::Square, WrapText::BothSides, r#"<wp:wrapSquare wrapText="bothSides"/>"#),
    ];
    let pictures = rules.map(|(wrap, wrap_text, _)| {
        drawing(
            ShapeKind::Rectangle,
            [74., 40.],
            Float { wrap, wrap_text, v_rel: Anchor::Paragraph, ..Default::default() },
            Some(Fill::solid(Rgb(18, 19, 42))),
            None,
        )
    });
    let package = Saved::of(&model([inline(pictures)]));
    package.order(MAIN_PART, &rules.map(|(_, _, xml)| xml));
    let restored = package.restore();
    let actual = paragraph(&restored, 0)
        .objects
        .iter()
        .map(|object| {
            let (_, _, placement) = object.frame().unwrap();
            (placement.wrap, placement.wrap_text)
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, rules.map(|(wrap, side, _)| (wrap, side)));
    assert_eq!(WrapText::from_ooxml("middle"), None);
}

#[test]
fn alt_text_title_and_decorative_round_trip_for_every_object() {
    use skaf_docs_model::para::AltText;
    let mut doc = model([]);
    let id = doc.add_media(sample_png(), "png");
    let ellipse = |text: &str, decorative| {
        drawing(
            ShapeKind::Ellipse,
            [86., 38.],
            Float { alt: AltText { text: text.into(), decorative, ..Default::default() }, ..Default::default() },
            Some(Fill::solid(Rgb(40, 80, 120))),
            None,
        )
    };
    let objects = [
        image(&id, [104., 52.], "Harbor at dawn", Float { alt: AltText { title: "Harbor".into(), ..Default::default() }, ..Default::default() }),
        ellipse("Roads & \"paths\"", false),
        ellipse("", true),
        group_box(
            [120., 60.],
            [120., 60.],
            Float { alt: AltText { text: "Two regions".into(), ..Default::default() }, ..Default::default() },
            None,
            [([0., 0.], ellipse("West region", false))],
        ),
    ];
    let mut table = Table::new(2, 2, 260.0);
    table.props.caption = Some("Counts".into());
    table.props.description = Some("Counts by region".into());
    doc.body = vec![para_block(inline(objects)), Arc::new(Block::Grid(table))];
    let package = Saved::of(&doc);
    package.has(MAIN_PART, &[r#"{C183D7F6-B498-43B3-948B-1728B52AA6E4}"><adec:decorative xmlns:adec="http://schemas.microsoft.com/office/drawing/2017/decorative" val="1"/>"#]);
    package.order(MAIN_PART, &["<w:tblLook ", r#"<w:tblCaption w:val="Counts"/><w:tblDescription w:val="Counts by region"/></w:tblPr>"#]);
    let restored = package.restore();
    let objects = &paragraph(&restored, 0).objects;
    let values = objects.iter().map(|o| (o.alt_text(), o.frame().unwrap().2.alt.title.as_str(), o.is_decorative())).collect::<Vec<_>>();
    assert_eq!(values, [("Harbor at dawn", "Harbor", false), ("Roads & \"paths\"", "", false), ("", "", true), ("Two regions", "", false)]);
    let InlineObject::Group { children, .. } = &objects[3] else { panic!("expected group") };
    assert_eq!(children[0].obj.alt_text(), "West region");
    let Block::Grid(table) = &*restored.body[1] else { panic!("expected table") };
    assert_eq!((table.props.caption.as_deref(), table.props.description.as_deref()), (Some("Counts"), Some("Counts by region")));
}

#[test]
fn warps_and_glued_connectors_round_trip() {
    use skaf_docs_model::connector::{ConnEnd, MAX_SITE, ShapeExtra};
    use skaf_docs_model::wordart::TextWarp;
    fn extra(object: &InlineObject) -> &ShapeExtra {
        let InlineObject::Shape { extra, .. } = object else { panic!("{object:?}") };
        extra
    }
    let mut doc = model([]);
    let text_story = doc.add_part(PartKind::TextBox, content("Text on a curve"));
    let position =
        |x, flip_v| Float { x, y: 14., flip_v, wrap: Wrap::InFrontOfText, h_rel: Anchor::Column, v_rel: Anchor::Paragraph, ..Default::default() };
    let build = |kind, placement, attributes, story_id| {
        let mut shape = drawing(kind, [64., 37.], placement, None, Some((Rgb(12, 35, 56), 1.0)));
        if let InlineObject::Shape { story, extra, .. } = &mut shape {
            *story = story_id;
            *extra = attributes;
        }
        shape
    };

    let mut warp = TextWarp::new("textArchUp").unwrap();
    warp.set_adj("adj", 8_500_000);
    let art = ShapeExtra { id: 8, warp: Some(warp), ..Default::default() };
    let joint = ShapeExtra { start: Some(ConnEnd::new(8, 4)), end: Some(ConnEnd::new(12, 2)), arrow_end: true, ..Default::default() };
    let target = ShapeExtra { id: 12, ..Default::default() };
    doc.body.push(para_block(inline([
        build(ShapeKind::TextBox, position(0., false), art.clone(), Some(text_story)),
        build(ShapeKind::ElbowConnector, position(68., true), joint.clone(), None),
        build(ShapeKind::Ellipse, position(135., false), target.clone(), None),
        build(ShapeKind::Rectangle, position(204., false), ShapeExtra { id: 22, ..Default::default() }, None),
    ])));
    let restored = round_trip(&doc);
    let objects = &paragraph(&restored, 0).objects;
    assert_eq!((extra(&objects[0]), extra(&objects[1]), extra(&objects[2]), extra(&objects[3]).id), (&art, &joint, &target, 0));
    assert!(matches!(&objects[1], InlineObject::Shape { kind: ShapeKind::ElbowConnector, float, .. } if float.flip_v));
    let modified = Saved::of(&restored)
        .with_xml(MAIN_PART, |xml| {
            xml.replace(r#"prst="textArchUp""#, r#"prst="textInvalid""#).replace(r#"a:stCxn id="8" idx="4""#, r#"a:stCxn id="303" idx="99999999999""#)
        })
        .restore();
    let objects = &paragraph(&modified, 0).objects;
    assert_eq!(extra(&objects[0]).warp, None);
    assert_eq!(extra(&objects[1]).start, Some(ConnEnd::new(303, MAX_SITE)));
}

#[test]
fn page_background_picture_round_trips() {
    let mut doc = Document::new();
    let pixels = sample_png();
    let name = doc.add_media(pixels.clone(), "png");
    let color = Rgb(235, 231, 199);
    doc.settings.page_color = Some(color);
    doc.settings.page_picture = Some(skaf_docs_model::PagePicture { image: From::from((name, "Parchment".into())), fill_type: "tile".into() });
    for generation in 1..=2 {
        let restored = round_trip(&doc);
        let picture = restored.settings.page_picture.as_ref().unwrap();
        assert_eq!((picture.fill_type.as_str(), picture.image.title.as_str()), ("tile", "Parchment"));
        assert_eq!(restored.media[&picture.image.media].as_slice(), pixels, "save {generation}");
        assert_eq!(restored.settings.page_color, Some(color));
        doc = restored;
    }
}

#[test]
fn drop_cap_options_round_trip() {
    let values = [("Opening sequence", 2, None, Some(8.0), Some("Bookman")), ("Marginal heading", 4, Some(true), None, None)];
    let paragraphs = values.map(|(input, lines, margin, distance, face)| {
        let mut p = Paragraph::with_text(input, CharProps { font: Some("Georgia".into()), ..Default::default() });
        p.props.drop_cap = Some(lines);
        p.props.drop_cap_margin = margin;
        p.props.drop_cap_distance = distance;
        p.props.drop_cap_font = face.map(str::to_owned);
        p
    });
    let package = Saved::of(&model(paragraphs.clone()));
    package.has(MAIN_PART, &[r#"w:dropCap="drop" w:lines="2" w:hSpace="160""#, r#"w:dropCap="margin" w:lines="4""#, r#"w:ascii="Bookman""#]);
    let restored = package.restore();
    let actual = top_text(&restored);
    assert_eq!(actual.len(), paragraphs.len());
    for (actual, original) in actual.into_iter().zip(paragraphs) {
        expect_paragraph(actual, &original);
    }
}

#[test]
fn style_definition_property_changes_roundtrip() {
    let mut doc = Document::new();
    let change = revision(&mut doc, RevisionKind::Format, "Copy editor");
    let before = ParaProps { align: Some(Align::Right), space_after: Some(8.0), ..Default::default() };
    let before_char = CharProps { size: Some(12.0), bold: Some(false), ..Default::default() };
    let after = ParaProps { align: Some(Align::Center), space_after: Some(16.0), ..Default::default() };
    let after_char = CharProps { size: Some(16.0), bold: Some(true), ..Default::default() };
    let style = Style {
        id: "Aside".into(),
        name: "Editorial Aside".into(),
        kind: StyleKind::Paragraph,
        para: ParaProps { fmt_change: PropChange::boxed(change, before.clone()), ..after.clone() },
        chr: CharProps { fmt_change: PropChange::boxed(change, before_char.clone()), ..after_char.clone() },
        ..Default::default()
    };
    write_style(&mut doc, &style);
    let package = Saved::of(&doc);
    package.has(STYLES_PART, &["<w:pPrChange", "<w:rPrChange"]);
    let restored = package.restore();
    let actual = restored.styles.get(&style.id).unwrap();
    assert_eq!(actual.para, after);
    assert_eq!(actual.chr, after_char);
    assert_eq!(actual.para_change.as_ref().unwrap().edit.previous, before);
    assert_eq!(actual.chr_change.as_ref().unwrap().edit.previous, before_char);
}

#[test]
fn style_definition_level_only_numbering_resolves_from_based_on_chain() {
    let package = Saved::of(&model([text("Custom numbering")]));
    let restored = package.with_xml(STYLES_PART, |xml| {
        let (prefix, _) = xml.split_once("<w:style ").unwrap();
        let description = [
            r#"<w:style w:type="paragraph" w:styleId="Ancestor"><w:name w:val="Ancestor"/><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="61"/></w:numPr></w:pPr></w:style>"#,
            r#"<w:style w:type="paragraph" w:styleId="Intermediate"><w:name w:val="Intermediate"/><w:basedOn w:val="Ancestor"/></w:style>"#,
            r#"<w:style w:type="paragraph" w:styleId="Revised"><w:name w:val="Revised"/><w:basedOn w:val="Intermediate"/>"#,
            r#"<w:pPr><w:numPr><w:ilvl w:val="3"/><w:numId w:val="91"/></w:numPr>"#,
            r#"<w:pPrChange w:id="17" w:author="Ren" w:date="2026-06-01T10:00:00Z"><w:pPr><w:numPr><w:ilvl w:val="4"/></w:numPr></w:pPr></w:pPrChange>"#,
            "</w:pPr></w:style></w:styles>",
        ];
        format!("{prefix}{}", description.concat())
    }).restore();
    let actual = restored.styles.get("Revised").unwrap();
    assert_eq!(actual.para.numbering, Some(NumRef::new(91, 3)));
    assert_eq!(actual.para_change.as_ref().unwrap().edit.previous.numbering, Some(NumRef::new(61, 4)));
}

#[test]
fn style_revisions_continue_xml_id_sequence_past_body() {
    let mut doc = model([]);
    let insertion = revision(&mut doc, RevisionKind::Insert, "Kris");
    let formatting = revision(&mut doc, RevisionKind::Format, "Teo");
    let mut body = Paragraph::new();
    body.push_text("New text", &CharProps { ins: Some(insertion), ..Default::default() });
    doc.body.push(para_block(body));
    let original = CharProps { italic: Some(false), ..Default::default() };
    let style = Style {
        id: "CitationText".into(),
        name: "Citation Text".into(),
        kind: StyleKind::Paragraph,
        chr: CharProps { italic: Some(true), fmt_change: PropChange::boxed(formatting, original), ..Default::default() },
        ..Default::default()
    };
    write_style(&mut doc, &style);
    let package = Saved::of(&doc);
    package.has(MAIN_PART, &[r#"<w:ins w:id="1""#]);
    package.has(STYLES_PART, &[r#"<w:rPrChange w:id="2""#]);
    assert!(!package.text(STYLES_PART).contains(r#"<w:rPrChange w:id="1""#));
}
