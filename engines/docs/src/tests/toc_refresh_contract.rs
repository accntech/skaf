use super::*;
use serde_json::Value;
use skaf_docs_model::{CharProps, Document, InlineObject, Path};

fn call(edit: &mut Session, command: &str) -> Value {
    run(edit, command, json!({}))
}
fn point(edit: &mut Session, row: usize, offset: usize) {
    edit.set_selection(crate::Selection::caret(Pos::body(row, offset)));
}
fn heading(edit: &mut Session, row: usize, level: usize) {
    point(edit, row, 0);
    run(edit, "styles.apply", json!({"style":format!("Heading {level}")}));
}
fn reopen(edit: &Session, extension: &str) -> Session {
    let name = format!("index.{extension}");
    Session::new(crate::io::open_bytes(&name, &crate::io::save_bytes(&name, &edit.doc).unwrap()).unwrap())
}

#[test]
fn generated_toc_is_idempotent_and_refresh_does_not_leave_a_stale_layout() {
    let mut edit = Session::new(Document::from_text("Overview\nDetail"));
    heading(&mut edit, 0, 1);
    heading(&mut edit, 1, 2);
    call(&mut edit, "caret.docStart");
    call(&mut edit, "references.toc");
    let first = text(&edit);
    assert!(first.contains("Contents") && first.contains("Overview\t1"));
    let (rev, steps) = (edit.rev(), edit.undo_depth());
    let pages = edit.layout().pages.len();
    call(&mut edit, "references.updateToc");
    assert_eq!((edit.rev(), edit.undo_depth()), (rev, steps));
    assert_eq!(text(&edit).matches("Overview\t").count(), 1);
    call(&mut edit, "caret.docEnd");
    for value in ["Z".to_owned(), "page ".repeat(4000)] {
        run(&mut edit, "text.insert", json!({"text":value}));
    }
    assert!(edit.layout().pages.len() > pages);
}

#[test]
fn updating_a_reopened_toc_keeps_its_depth_and_tracks_heading_text_edits() {
    for extension in ["docx", "json"] {
        for (levels, extra) in [(1, false), (1, true), (4, false)] {
            let mut doc = vec!["Overview"];
            if extra {
                doc.push("Overview II");
            }
            let detail = doc.len();
            if levels == 1 {
                doc.push("Details");
            }
            let mut edit = Session::new(Document::from_text(&doc.join("\n")));
            for i in 0..detail {
                heading(&mut edit, i, 1);
            }
            if levels == 1 {
                heading(&mut edit, detail, 2);
            }
            point(&mut edit, 0, 0);
            run(&mut edit, "references.toc", json!({"levels":levels}));
            call(&mut edit, "references.updateToc");
            let expected = text(&edit);
            edit = reopen(&edit, extension);
            for cmd in ["references.updateToc", "references.updateToc", "references.updateFields"] {
                call(&mut edit, cmd);
                assert_eq!(text(&edit), expected, "{extension} {levels} {cmd}");
            }
            let (index, offset) = edit
                .doc
                .body
                .iter()
                .enumerate()
                .find_map(|(i, b)| {
                    let p = b.as_para()?;
                    (p.props.style.as_deref() == Some("Heading1") && p.plain_text() == "Overview").then(|| (i, p.text.find("Overview").unwrap()))
                })
                .unwrap();
            select(&mut edit, (index, offset), (index, offset + "Overview".len()));
            run(&mut edit, "text.insert", json!({"text":"Revised"}));
            let before = text(&edit);
            call(&mut edit, "references.updateToc");
            let after = text(&edit);
            assert_eq!(after.matches("Revised\t").count(), 1);
            assert!(!after.lines().any(|l| l == "Overview" || l.starts_with("Overview\t")));
            assert_eq!(after.matches("Overview II\t").count(), usize::from(extra));
            assert!(!after.contains("Details\t"));
            assert_eq!(after.lines().filter(|l| *l == "Details").count(), usize::from(levels == 1));
            assert!(edit.undo());
            assert_eq!(text(&edit), before);
            call(&mut edit, "references.updateToc");
            assert_eq!(text(&edit), after);
            edit = reopen(&edit, extension);
            call(&mut edit, "references.updateFields");
            assert_eq!(text(&edit), after);
        }
    }
}

fn range_seed(locked: bool) -> Session {
    let mut edit = Session::new(Document::from_text("Cover page.\nStale reference\t8\nPlans\nDeadlines"));
    let p = edit.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap();
    p.insert_object(p.len(), InlineObject::FieldEnd, &CharProps::default()).unwrap();
    p.insert_object(0, InlineObject::FieldStart { instr: r#"TOC \o "1-2" \h"#.into(), locked, dirty: false }, &CharProps::default()).unwrap();
    heading(&mut edit, 2, 1);
    heading(&mut edit, 3, 2);
    reopen(&edit, "docx")
}

#[test]
fn imported_range_updates_one_field_or_preserves_its_locked_result() {
    for locked in [true, false] {
        let mut edit = range_seed(locked);
        let initial = text(&edit);
        assert_eq!(edit.doc.field_ranges(StoryRef::Body).len(), 1);
        call(&mut edit, "references.updateToc");
        let refreshed = text(&edit);
        if locked {
            assert_eq!(refreshed, initial);
            continue;
        }
        assert!(refreshed.starts_with("Cover page.\n") && !refreshed.contains("Stale reference"));
        for title in ["Plans\t", "Deadlines\t"] {
            assert_eq!(refreshed.matches(title).count(), 1);
        }
        assert!(edit.doc.field_ranges(StoryRef::Body).is_empty());
        for cmd in ["references.updateToc", "references.updateFields", "references.toc"] {
            call(&mut edit, cmd);
            assert_eq!(text(&edit), refreshed);
        }
        while edit.undo() {}
        assert_eq!(text(&edit), initial);
        assert_eq!(edit.doc.field_ranges(StoryRef::Body).len(), 1);
    }
}

#[test]
fn update_field_is_offered_at_toc_boundaries_after_each_save() {
    let mut edit = range_seed(false);
    let check = |edit: &mut Session| {
        let entries = edit
            .doc
            .body
            .iter()
            .enumerate()
            .filter_map(|(index, b)| {
                let p = b.as_para()?;
                p.props.style.as_deref().is_some_and(|style| style.starts_with("TOC")).then_some((index, p.len()))
            })
            .collect::<Vec<_>>();
        assert!(!entries.is_empty());
        for (n, (row, length)) in entries.into_iter().enumerate() {
            if n == 0 && length == 0 {
                continue;
            }
            for offset in 0..=length {
                point(edit, row, offset);
                assert!(!crate::cmd::fields::selected(edit).is_empty() || crate::cmd::references::caret_in_toc(edit), "{row}:{offset}");
            }
        }
    };
    let mut count = None;
    for _ in 0..3 {
        call(&mut edit, "references.updateToc");
        check(&mut edit);
        assert!(count.is_none_or(|n| n == edit.doc.body.len()));
        count = Some(edit.doc.body.len());
        edit = reopen(&edit, "docx");
        check(&mut edit);
    }
}

fn styled(style: &str, runs: &str) -> String {
    format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr>{runs}</w:p>"#)
}
fn run_text(content: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{content}</w:t></w:r>"#)
}

#[test]
fn a_separate_end_paragraph_preserves_one_toc_control_across_refreshes() {
    let begin = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>TOC \o "1-3" \h \z \u</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
    let closing = r#"<w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#;
    let entries = [
        styled("TOCHeading", &run_text("Contents")),
        styled("TOC1", &format!("{begin}{}", run_text("Plans\t1"))),
        styled("TOC2", &run_text("Deadlines\t1")),
    ]
    .join("");
    let body = format!(
        r#"<w:sdt><w:sdtPr><w:id w:val="-4321"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent>{entries}{closing}</w:sdtContent></w:sdt>{}{}"#,
        styled("Heading1", &run_text("Plans")),
        styled("Heading2", &run_text("Deadlines"))
    );
    let mut edit = Session::new(skaf_docs_docx::read(&docx_with_styles(&body, "")).unwrap());
    let mut count = None;
    for _ in 0..3 {
        call(&mut edit, "references.updateToc");
        let bytes = skaf_docs_docx::write(&edit.doc).unwrap();
        let mut archive = skaf_docs_archive::Archive::open(&bytes, skaf_docs_archive::Limits::new(512, 8 << 20)).unwrap();
        let xml = String::from_utf8(archive.read("word/document.xml", 1 << 20).unwrap().unwrap()).unwrap();
        assert_eq!(xml.matches("<w:sdt>").count(), 1);
        let (before, control) = xml.split_once("<w:sdt>").unwrap();
        let (inside, after) = control.split_once("</w:sdt>").unwrap();
        assert!(!before.contains(">Contents<"));
        assert!(inside.contains(">Contents<"));
        for entry in ["TOC1", "TOC2"] {
            assert!(inside.contains(&format!(r#"<w:pStyle w:val="{entry}"/>"#)));
        }
        assert!(after.contains(">Plans<"));
        edit = Session::new(skaf_docs_docx::read(&bytes).unwrap());
        assert!(count.is_none_or(|v| v == edit.doc.body.len()));
        count = Some(edit.doc.body.len());
    }
}

fn imported_toc(title_style: &str, second: u32, columns: bool, localized: bool) -> Session {
    let id = |standard: &str, alias: &str| if localized { alias.to_owned() } else { standard.to_owned() };
    let ids = [
        id(title_style, "SommaireTitre"),
        id("TOC1", "SommaireUn"),
        id(&format!("TOC{second}"), "SommaireSecond"),
        id("Heading1", "TitreUn"),
        id(&format!("Heading{second}"), "TitreSecond"),
    ];
    let property_style = if localized {
        [
            (r#"<w:spacing w:after="120"/>"#, r#"<w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:b/>"#),
            (r#"<w:spacing w:after="120"/><w:ind w:left="260"/>"#, "<w:i/>"),
        ]
    } else {
        [("", ""), (r#"<w:ind w:left="260"/>"#, "")]
    };
    let styles = [
        style_xml(&ids[0], if title_style == "Normal" { "Normal" } else { "TOC Heading" }, "", ""),
        style_xml(&ids[1], "toc 1", property_style[0].0, property_style[0].1),
        style_xml(&ids[2], &format!("toc {second}"), property_style[1].0, property_style[1].1),
        style_xml(&ids[3], "heading 1", r#"<w:outlineLvl w:val="0"/>"#, ""),
        style_xml(&ids[4], &format!("heading {second}"), &format!(r#"<w:outlineLvl w:val="{}"/>"#, second - 1), ""),
    ]
    .join("");
    let sect = |count: u8, continuous: bool| {
        format!(
            r#"<w:sectPr>{}<w:pgSz w:w="12000" w:h="16840"/><w:pgMar w:top="1440" w:right="1720" w:bottom="1440" w:left="1720" w:header="700" w:footer="700" w:gutter="0"/><w:cols w:num="{count}" w:space="720"/></w:sectPr>"#,
            if continuous { r#"<w:type w:val="continuous"/>"# } else { "" }
        )
    };
    let tab = if columns && localized { r#"<w:tabs><w:tab w:val="right" w:leader="dot" w:pos="3920"/></w:tabs>"# } else { "" };
    let flags = format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>TOC \o "1-{second}" \h \z \u</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#
    );
    let row = |style: &str, with: &str, text: &str| format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/>{tab}</w:pPr>{with}{}</w:p>"#, run_text(text));
    let section_line = |count, continuous| format!("<w:p><w:pPr>{}</w:pPr></w:p>", sect(count, continuous));
    let break_above = if columns { section_line(1, false) } else { String::new() };
    let toc = format!(
        "{}{break_above}{}{}<w:p><w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>",
        styled(&ids[0], &run_text("Contents")),
        row(&ids[1], &flags, "Overview\t1"),
        row(&ids[2], "", "Checklist\t1")
    );
    let control = if columns {
        format!(
            r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent>{toc}</w:sdtContent></w:sdt>{}"#,
            section_line(2, true)
        )
    } else {
        toc
    };
    let body = format!("{control}{}{}{}", styled(&ids[3], &run_text("Overview")), styled(&ids[4], &run_text("Checklist")), sect(1, false));
    let mut edit = Session::new(skaf_docs_docx::read(&docx_with_styles(&body, &styles)).unwrap());
    call(&mut edit, "references.updateToc");
    edit
}

fn contents_entries(edit: &Session) -> Vec<(usize, &skaf_docs_model::Paragraph)> {
    edit.doc
        .body
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let line = b.as_para()?;
            line.props.style.as_ref().is_some_and(|id| id.starts_with("TOC") && id != "TOCHeading").then_some((i, line))
        })
        .collect()
}
fn columns(edit: &Session) -> Vec<u32> {
    edit.doc.sections().iter().map(|(_, section)| section.columns.count).collect()
}
fn signature(edit: &Session) -> Vec<(String, bool, String)> {
    edit.doc
        .body
        .iter()
        .filter_map(|b| b.as_para())
        .map(|p| (p.props.style.clone().unwrap_or_default(), p.section.is_some(), p.plain_text()))
        .collect()
}

#[test]
fn refreshing_localized_tocs_keeps_styles_columns_and_tab_stops() {
    let edit = imported_toc("TOCHeading", 3, false, true);
    let entries = contents_entries(&edit);
    assert_eq!(entries.len(), 2);
    for (entry, (bold, italic, left)) in entries.iter().zip([(true, false, 0.), (false, true, 13.)]) {
        let line = entry.1;
        let chr = edit.doc.styles.resolve_char(line.props.style.as_deref(), line.props_of_char(0));
        assert_eq!((chr.bold, chr.italic, edit.doc.styles.resolve_para(&line.props).indent_left), (bold, italic, left));
        if bold {
            assert_eq!(chr.font, "Arial");
        }
    }

    let mut edit = imported_toc("TOCHeading", 2, true, true);
    let mut size = None;
    for _ in 0..3 {
        call(&mut edit, "references.updateToc");
        let entries = contents_entries(&edit);
        let labels = entries.iter().map(|(_, e)| (e.props.style.as_deref().unwrap(), e.plain_text())).collect::<Vec<_>>();
        assert_eq!(labels, [("TOC1", "Overview\t2".to_owned()), ("TOC2", "Checklist\t2".to_owned())]);
        assert_eq!(edit.doc.styles.get("TOC2").unwrap().para.indent_left, Some(13.));
        for (_, item) in &entries {
            let edge = item.props.tabs.as_ref().unwrap().iter().find(|t| t.appearance.align == skaf_docs_model::props::TabAlign::Right).unwrap();
            assert!((edge.pos - 196.).abs() < 1.0, "right tab: {}", edge.pos);
        }
        assert!(edit.doc.body[entries[0].0 - 1].as_para().unwrap().section.is_some());
        edit = reopen(&edit, "docx");
        assert!(size.is_none_or(|n| n == edit.doc.body.len()));
        size = Some(edit.doc.body.len());
    }
    assert_eq!(columns(&edit), [1, 2, 1]);
    run(&mut edit, "references.toc", json!({"levels":2}));
    assert_eq!(columns(&edit), [1, 2, 1]);
    assert_eq!(text(&edit).matches("Contents").count(), 1);
    call(&mut edit, "references.removeToc");
    assert_eq!(columns(&edit), [2, 1]);
    assert!(!text(&edit).contains("Contents"));
}

#[test]
fn replacing_or_removing_a_toc_over_a_break_keeps_the_intended_structure() {
    let mut edit = imported_toc("TOCHeading", 2, true, false);
    let before = signature(&edit);
    let expected = [
        ("TOCHeading", false, "Contents"),
        ("", true, ""),
        ("TOC1", false, "Overview\t2"),
        ("TOC2", false, "Checklist\t2"),
        ("", true, ""),
        ("Heading1", false, "Overview"),
        ("Heading2", false, "Checklist"),
    ]
    .map(|(style, section, label)| (style.to_owned(), section, label.to_owned()));
    assert_eq!(before, expected);
    assert_eq!(columns(&edit), [1, 2, 1]);
    point(&mut edit, 0, 2);
    run(&mut edit, "references.toc", json!({"levels":1}));
    let mut reduced = before.clone();
    reduced.remove(3);
    assert_eq!(signature(&edit), reduced);
    assert_eq!(columns(&edit), [1, 2, 1]);
    assert!(edit.doc.body[1].as_para().unwrap().objects.iter().any(|o| matches!(o,InlineObject::Field{instr,..} if instr.contains(r#"\o "1-1""#))));
    assert!(edit.sel.drag.end.path.last() > contents_entries(&edit).last().unwrap().0);
    run(&mut edit, "text.insert", json!({"text":"note"}));
    assert_eq!(signature(&edit)[0].2, "Contents");
    assert!(signature(&edit).iter().any(|(st, _, label)| label == "note" && !st.starts_with("TOC")));
    call(&mut edit, "edit.undo");
    run(&mut edit, "references.toc", json!({"levels":2,"title":"Index"}));
    let mut renamed = before.clone();
    renamed[0].2 = "Index".into();
    assert_eq!(signature(&edit), renamed);
    assert_eq!(columns(&edit), [1, 2, 1]);
    for _ in 0..2 {
        call(&mut edit, "edit.undo");
    }
    assert_eq!(signature(&edit), before);
    assert_eq!(columns(&edit), [1, 2, 1]);

    for style in ["TOCHeading", "Normal"] {
        let mut edit = imported_toc(style, 2, true, false);
        let before = signature(&edit);
        call(&mut edit, "references.removeToc");
        if style == "Normal" {
            assert_eq!(columns(&edit), [1, 2, 1]);
            assert_eq!(signature(&edit)[0].2, "Contents");
        } else {
            assert_eq!(signature(&edit), expected[4..]);
            assert_eq!(columns(&edit), [2, 1]);
            call(&mut edit, "edit.undo");
            assert_eq!(signature(&edit), before);
            run(&mut edit, "references.toc", json!({"levels":2}));
            call(&mut edit, "references.removeToc");
            assert_eq!(columns(&edit), [2, 1]);
            assert!(signature(&edit).iter().all(|(st, _, label)| !st.starts_with("TOC") && label != "Contents"));
        }
    }
}

fn field(instruction: &str, result: &str, dirty: bool) -> InlineObject {
    InlineObject::Field { instr: instruction.into(), result: result.into(), locked: false, dirty, code: false, form: String::new() }
}
const CONTENTS: &str = r#"TOC \o "1-3" \h \z \u"#;
fn place(edit: &mut Session, index: usize, offset: usize, object: InlineObject) {
    edit.doc.para_mut(StoryRef::Body, &Path::top(index)).unwrap().insert_object(offset, object, &CharProps::default()).unwrap();
}
fn start(instruction: &str, dirty: bool) -> InlineObject {
    InlineObject::FieldStart { instr: instruction.into(), locked: false, dirty }
}
fn surround(edit: &mut Session, index: usize, instruction: &str, dirty: bool) {
    let last = edit.doc.body[index].as_para().unwrap().len();
    place(edit, index, last, InlineObject::FieldEnd);
    place(edit, index, 0, start(instruction, dirty));
}
fn main_xml(edit: &Session) -> String {
    let docx = skaf_docs_docx::write(&edit.doc).unwrap();
    let mut archive = skaf_docs_archive::Archive::open(&docx, skaf_docs_archive::Limits::new(512, 8 << 20)).unwrap();
    String::from_utf8(archive.read("word/document.xml", 1 << 20).unwrap().unwrap()).unwrap()
}

#[test]
fn the_menu_offers_refresh_only_for_the_range_that_refresh_updates() {
    let mut edit = Session::new(Document::from_text("Introduction\nSummary\nResults\nStatistics"));
    surround(&mut edit, 0, r#"TOC \o "1-2""#, false);
    surround(&mut edit, 2, CONTENTS, false);
    for (row, offers_refresh) in [(0, true), (2, false)] {
        point(&mut edit, row, 1);
        assert_eq!(crate::cmd::references::caret_in_toc(&mut edit), offers_refresh);
    }
}

#[test]
fn toc_refresh_replaces_the_cached_string_and_exports_a_complete_field_span() {
    let mut edit = Session::new(Document::from_text("\nResults\nAppendix"));
    place(&mut edit, 0, 0, field(CONTENTS, "Temporary index", false));
    assert!(text(&edit).contains("Temporary index"));
    heading(&mut edit, 1, 1);
    heading(&mut edit, 2, 2);
    call(&mut edit, "references.updateToc");
    for item in ["Results", "Appendix"] {
        assert!(text(&edit).contains(&format!("{item}\t")));
    }
    assert!(!text(&edit).contains("Temporary index"));

    let xml = main_xml(&edit);
    let (_, from_start) = xml.split_once(r#"w:fldCharType="begin""#).unwrap();
    let (entries, after) = from_start.rsplit_once(r#"w:fldCharType="end""#).unwrap();
    assert!(entries.contains("Results") && entries.contains("Appendix"));
    assert!(!entries.contains("Temporary index"));
    assert!(!after.contains(r#"w:val="TOC1""#));
}

#[test]
fn dirty_flags_record_which_fields_still_require_an_update() {
    let mut edit = Session::new(Document::from_text("Details"));
    edit.doc.core.title = "Quarterly Review".into();
    for instruction in ["TITLE", "NUMWORDS", r"UNKNOWN \x"] {
        let offset = edit.doc.body[0].as_para().unwrap().len();
        place(&mut edit, 0, offset, field(instruction, "", true));
    }
    call(&mut edit, "references.updateFields");
    let fields = &edit.doc.body[0].as_para().unwrap().objects;
    for (index, expected) in [false, false, true].into_iter().enumerate() {
        assert!(matches!(&fields[index], InlineObject::Field { dirty, .. } if *dirty == expected));
    }
    assert!(matches!(&fields[0], InlineObject::Field { result, .. } if result == "Quarterly Review"));
}

#[test]
fn imported_toc_stays_dirty_through_a_save_then_refresh_clears_it_until_undo() {
    fn dirty(edit: &Session) -> Option<bool> {
        edit.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| &p.objects).find_map(|o| match o {
            InlineObject::FieldStart { dirty, .. } => Some(*dirty),
            _ => None,
        })
    }
    let mut edit = Session::new(Document::from_text("Index pending\nScope\nexplanatory text\nReview\nAppendix"));
    surround(&mut edit, 0, CONTENTS, true);
    for (index, level) in [(1, 1), (3, 2), (4, 1)] {
        heading(&mut edit, index, level);
    }
    edit = reopen(&edit, "docx");
    assert_eq!(dirty(&edit), Some(true));
    assert_eq!(dirty(&reopen(&edit, "docx")), Some(true));
    call(&mut edit, "references.updateToc");
    let updated = text(&edit);
    assert!(!updated.contains("Index pending"));
    for entry in ["Scope\t", "Review\t", "Appendix\t"] {
        assert_eq!(updated.matches(entry).count(), 1);
    }
    assert!(edit.doc.field_ranges(StoryRef::Body).is_empty());
    assert_eq!(dirty(&reopen(&edit, "docx")), Some(false));
    assert!(edit.undo());
    assert_eq!(dirty(&edit), Some(true));
    assert!(text(&edit).contains("Index pending"));
}

use skaf_docs_model::props::{NumRef, TabAlign, TabLeader, TabStop};
use skaf_docs_model::{ListKind, Paragraph};

fn entries(edit: &Session) -> impl Iterator<Item = (usize, &Paragraph)> {
    edit.doc.body.iter().enumerate().filter_map(|(i, b)| {
        let p = b.as_para()?;
        let st = p.props.style.as_deref()?;
        (st.starts_with("TOC") && st != "TOCHeading").then_some((i, p))
    })
}
fn style(edit: &mut Session, row: usize, name: &str) {
    point(edit, row, 0);
    run(edit, "styles.apply", json!({ "style":name }));
}
fn tab(pos: f32, align: TabAlign, leader: TabLeader) -> TabStop {
    TabStop { pos, appearance: From::from((align, leader)) }
}
fn toc_edge(edit: &Session) -> f32 {
    let sections = edit.doc.sections();
    let layout = &sections[0].1;
    layout.margin_left + layout.text_width()
}
fn number_headings(edit: &mut Session) {
    let num = Arc::make_mut(&mut edit.doc.numbering).add_list(ListKind::Numbered);
    for p in edit.doc.body.iter_mut().map(Arc::make_mut).filter_map(|b| match b {
        skaf_docs_model::Block::Text(p) => Some(p),
        _ => None,
    }) {
        let level = match p.props.style.as_deref() {
            Some("Heading1") => 0,
            Some("Heading2") => 1,
            _ => continue,
        };
        p.props.numbering = Some(NumRef::new(num, level));
    }
}
fn paged_toc(names: &[&str], preface: bool) -> Session {
    let mut edit = s();
    if preface {
        run(&mut edit, "text.insert", json!({"text":"Preface"}));
        call(&mut edit, "para.heading1");
        call(&mut edit, "text.newParagraph");
        call(&mut edit, "text.pageBreak");
    }
    call(&mut edit, "references.toc");
    call(&mut edit, "caret.docEnd");
    for name in names {
        call(&mut edit, "text.pageBreak");
        run(&mut edit, "text.insert", json!({"text":name}));
        call(&mut edit, "para.heading1");
        call(&mut edit, "text.newParagraph");
    }
    call(&mut edit, "references.updateToc");
    edit
}

#[test]
fn imported_toc_layout_uses_its_own_page_width_for_every_level_and_wrapped_heading() {
    let long = "A comprehensive overview of the results from the first quarter, detailing key findings and their implications for the coming year";
    let mut edit = Session::new(Document::from_text(&format!("Contents\n\nIndex unavailable\n\nScope\n{long}\nBackground\nAppendix")));
    let p = &mut Arc::make_mut(&mut edit.doc.styles).get_mut("TOC2").unwrap().para;
    p.indent_first = Some(-23.);
    p.indent_left = Some(37.);
    p.tabs = Some(vec![tab(77., TabAlign::Left, TabLeader::None), tab(468., TabAlign::Right, TabLeader::Dot)]);
    place(&mut edit, 1, 0, start(CONTENTS, false));
    place(&mut edit, 3, 0, InlineObject::FieldEnd);
    style(&mut edit, 0, "TOC Heading");
    style(&mut edit, 1, "TOC 1");
    for (row, level) in [(4, 2), (5, 2), (6, 1), (7, 1)] {
        heading(&mut edit, row, level);
    }
    point(&mut edit, 7, 0);
    run(&mut edit, "layout.break", json!({"kind":"nextPage"}));
    call(&mut edit, "caret.docEnd");
    run(&mut edit, "layout.orientation", json!({"value":"landscape"}));
    edit = reopen(&edit, "docx");
    call(&mut edit, "select.all");
    call(&mut edit, "references.updateFields");
    let title = edit.doc.body[0].as_para().unwrap();
    assert_eq!(title.props.style.as_deref(), Some("TOCHeading"));
    assert_eq!(title.plain_text(), "Contents");

    let edge = toc_edge(&edit);
    let pages = edit.layout();
    let lines: Vec<_> = entries(&edit).collect();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0].0, 1);
    assert!(!lines[0].1.plain_text().is_empty());
    for (i, p) in lines {
        let number = pages.caret(&Pos::body(i, p.text.rfind('\t').unwrap() + 1)).unwrap();
        let end = pages.caret(&Pos::body(i, p.len())).unwrap();
        assert!((end.x - edge).abs() < 2., "{:?}", p.plain_text());
        assert_eq!(number.page, end.page);
        assert!(number.x > edge - 30.);
    }
    let before = text(&edit);
    call(&mut edit, "references.updateToc");
    assert_eq!(text(&edit), before);
}

#[test]
fn toc_entries_follow_heading_pages_before_and_after_the_toc() {
    for (preface, first) in [(false, 2), (true, 3)] {
        let edit = paged_toc(&["Scope", "Findings", "Summary"], preface);
        let actual = text(&edit);
        if preface {
            assert!(actual.contains("Preface\t1"));
        }
        for (i, name) in ["Scope", "Findings", "Summary"].into_iter().enumerate() {
            assert!(actual.contains(&format!("{name}\t{}", first + i)), "{actual}");
        }
    }
}

#[test]
fn toc_page_numbers_are_saved_as_bookmark_references_and_used_by_print_layout() {
    let mut edit = paged_toc(&["Scope", "Results"], false);
    let expected = text(&edit);
    assert!(expected.contains("Scope\t2") && expected.contains("Results\t3"));
    let pagerefs: Vec<_> = entries(&edit)
        .flat_map(|(_, p)| p.objects.iter())
        .filter_map(|o| match o {
            InlineObject::Field { instr, result, .. } => Some((instr, result)),
            _ => None,
        })
        .collect();
    assert_eq!(pagerefs.len(), 2);
    for ((instruction, value), page) in pagerefs.into_iter().zip(["2", "3"]) {
        let mark = instruction.strip_prefix("PAGEREF ").unwrap().strip_suffix(" \\h").unwrap();
        assert!(mark.starts_with("_Toc"));
        assert!(edit.doc.bookmarks().iter().any(|(name, _)| name == mark));
        assert_eq!(value, page);
    }
    assert_eq!(main_xml(&edit).matches("PAGEREF _Toc").count(), 2);
    edit = reopen(&edit, "docx");
    call(&mut edit, "references.updateFields");
    assert_eq!(text(&edit), expected);

    let before_heading = edit
        .doc
        .body
        .iter()
        .position(|b| b.as_para().is_some_and(|p| p.props.style.as_deref() == Some("Heading1") && p.text.contains("Scope")))
        .unwrap();
    point(&mut edit, before_heading, 0);
    call(&mut edit, "text.pageBreak");
    let values = |layout: &skaf_docs_layout::DocLayout| {
        layout.pages[0]
            .items
            .iter()
            .filter_map(|line| match line {
                skaf_docs_layout::Placed::Lines { para, .. } => Some(&para.shown),
                _ => None,
            })
            .flatten()
            .map(|entry| entry.1.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(values(&edit.layout()), ["2", "3"]);
    let printed = edit.export_layout();
    assert_eq!(printed.pages.len(), 4);
    assert_eq!(values(&printed), ["3", "4"]);
    assert!(text(&edit).contains("Scope\t2"));
    let settings = Default::default();
    let image = crate::io_ext::render_png(&edit.doc, 0, 1., &settings).unwrap();
    assert!(image == skaf_docs_render::render_page(&edit.doc, &printed.pages[0], 1., &Default::default()).to_png());
}

fn numbered(configure: impl FnOnce(&mut skaf_docs_model::StyleSheet)) -> Session {
    let mut edit = Session::new(Document::from_text(
        "Design\nConstraints\nImplementation\nReview\nChanges\nRelease\nOperations\nMetrics\nSustainment\nForecast\nSummary",
    ));
    configure(Arc::make_mut(&mut edit.doc.styles));
    for index in 0..11 {
        heading(&mut edit, index, if index == 1 { 2 } else { 1 });
    }
    number_headings(&mut edit);
    point(&mut edit, 0, 0);
    call(&mut edit, "references.toc");
    edit
}
fn toc_paragraphs(edit: &mut Session) -> impl Iterator<Item = &mut Paragraph> {
    edit.doc
        .body
        .iter_mut()
        .filter_map(|b| match Arc::make_mut(b) {
            skaf_docs_model::Block::Text(p) => Some(p),
            _ => None,
        })
        .filter(|p| p.props.style.as_deref().is_some_and(|st| st.starts_with("TOC") && st != "TOCHeading"))
}
fn left(pos: f32) -> TabStop {
    tab(pos, TabAlign::Left, TabLeader::None)
}

#[test]
fn numbered_entries_retain_list_separators_and_a_level_two_page_leader() {
    let mut edit = paged_toc(&["Scope", "Results"], false);
    number_headings(&mut edit);
    call(&mut edit, "references.updateToc");
    assert!(text(&edit).contains("1.\tScope\t2") && text(&edit).contains("2.\tResults\t3"));

    let mut edit = numbered(|_| {});
    for p in edit.doc.body.iter_mut().filter_map(|b| match Arc::make_mut(b) {
        skaf_docs_model::Block::Text(p) => Some(p),
        _ => None,
    }) {
        if p.props.style.as_deref().is_some_and(|st| st.starts_with("TOC") && st != "TOCHeading") {
            p.props.tabs = None;
        }
        for mark in &mut p.objects {
            if let InlineObject::Field { instr, .. } = mark
                && instr.starts_with("TOC")
            {
                instr.push_str(r#" \n "1-1""#);
            }
        }
    }
    for _ in 0..2 {
        call(&mut edit, "references.updateToc");
    }
    let leaders: Vec<_> = entries(&edit)
        .filter(|(_, p)| p.props.style.as_deref() == Some("TOC2"))
        .map(|(_, p)| p.props.tabs.iter().flatten().find(|t| t.appearance.align == TabAlign::Right).map(|t| t.appearance.leader))
        .collect();
    assert_eq!(leaders, [Some(TabLeader::Dot)]);
}

#[test]
fn generated_number_tabs_account_for_number_width_and_skip_overridden_positions() {
    fn check(edit: &mut Session, exact: impl Fn(&str) -> bool) {
        let edge = toc_edge(edit);
        let pages = edit.layout();
        let rows: Vec<_> = entries(edit).collect();
        assert_eq!(rows.len(), 11);
        assert!(rows.iter().any(|(_, p)| p.text.starts_with("10.\t")));
        assert!(rows.iter().any(|(_, p)| p.props.style.as_deref() == Some("TOC2")));
        for (index, p) in rows {
            let t = p.text.find('\t').unwrap();
            let number = pages.caret(&Pos::body(index, t)).unwrap();
            let title = pages.caret(&Pos::body(index, t + 1)).unwrap();
            let page = pages.caret(&Pos::body(index, p.text.rfind('\t').unwrap() + 1)).unwrap();
            let gap = title.x - number.x;
            assert!((1. ..11.5).contains(&gap) && (!exact(&p.text) || gap > 10.5), "{} {gap}", p.plain_text());
            assert!(page.top == title.top && page.x > edge - 30.);
        }
    }
    let full_gap = |_: &str| true;
    let first_each_level = |t: &str| t.starts_with("1.\t") || t.starts_with("a.\t");
    let mut edit = numbered(|_| {});
    check(&mut edit, full_gap);
    call(&mut edit, "references.updateToc");
    check(&mut edit, first_each_level);
    check(
        &mut numbered(|styles| {
            let p = &mut styles.get_mut("TOC1").unwrap().para;
            p.indent_left = Some(4.);
            p.indent_first = Some(-4.);
            styles.get_mut("TOC2").unwrap().para.tabs = Some(vec![left(5.)]);
        }),
        full_gap,
    );
    check(
        &mut numbered(|styles| {
            let c = &mut styles.get_mut("TOC1").unwrap().chr;
            c.scale = Some(200.);
            c.spacing = Some(3.);
        }),
        full_gap,
    );

    let mut edit = numbered(|_| {});
    Arc::make_mut(&mut edit.doc.styles).get_mut("TOC2").unwrap().para.tabs = Some(vec![left(60.)]);
    for row in toc_paragraphs(&mut edit).filter(|p| p.props.style.as_deref() == Some("TOC2")) {
        row.props.tabs = Some(vec![left(13.), tab(60., TabAlign::Clear, TabLeader::None)]);
    }
    call(&mut edit, "references.updateToc");
    check(&mut edit, first_each_level);

    let edit = numbered(|styles| {
        let p = &mut styles.get_mut("TOC1").unwrap().para;
        p.indent_left = Some(30.);
        p.indent_first = Some(-30.);
        styles.get_mut("TOC2").unwrap().para.tabs = Some(vec![left(60.)]);
    });
    for (_, row) in entries(&edit) {
        let stops: Vec<_> = row.props.tabs.iter().flatten().filter_map(|t| (t.appearance.align == TabAlign::Left).then_some(t.pos)).collect();
        assert!(stops.is_empty() || stops == [60.], "{} {stops:?}", row.plain_text());
    }
}
