//! Exercise cross-reference fields through the DOCX reader, editor history
//! and writer. Each example uses its own numbering definitions.
use serde_json::json;
use skaf_docs_engine::{Session, io};
use skaf_docs_model::{InlineObject, PartKind, Path, StoryRef, numbering::Level, section::NumFormat};
use std::fmt::Write;

const NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STALE: &str = "unrefreshed";

fn numbering() -> String {
    let mut xml = format!("<w:numbering xmlns:w='{NS}'>");
    let templates = [["%1.", "%1.%2", "(%3)"], ["%1", "%1.%2", "%1.%2.%3"], ["%1", "%1.%2", "(%3)"], ["%1.", "(%2)", ""], ["%1.", "%1.%2", "(%3)"]];
    for (id, levels) in templates.iter().enumerate() {
        write!(xml, "<w:abstractNum w:abstractNumId='{id}'><w:multiLevelType w:val='multilevel'/>").unwrap();
        for (index, pattern) in levels.iter().enumerate().filter(|(_, p)| !p.is_empty()) {
            let style = if pattern.starts_with('(') { "lowerLetter" } else { "decimal" };
            write!(xml, "<w:lvl w:ilvl='{index}'><w:start w:val='1'/><w:numFmt w:val='{style}'/><w:lvlText w:val='{pattern}'/></w:lvl>").unwrap();
        }
        xml.push_str("</w:abstractNum>");
    }
    for index in 0..templates.len() {
        write!(xml, "<w:num w:numId='{}'><w:abstractNumId w:val='{index}'/></w:num>", index + 1).unwrap();
    }
    xml + "</w:numbering>"
}

fn open(rows: &str) -> Session {
    let link = |kind: &str, path: &str| {
        format!(
            "<Relationships xmlns='http://schemas.openxmlformats.org/package/2006/relationships'><Relationship Type='{REL}/{kind}' Target='{path}' Id='link1'/></Relationships>"
        )
    };
    let parts = [
        ("word/document.xml", format!("<w:document xmlns:w='{NS}'><w:body>{rows}</w:body></w:document>")),
        ("word/numbering.xml", numbering()),
        ("word/_rels/document.xml.rels", link("numbering", "numbering.xml")),
        ("_rels/.rels", link("officeDocument", "word/document.xml")),
    ];
    let mut package = skaf_docs_archive::Writer::new();
    for (path, xml) in parts {
        package.add(path, xml.as_bytes(), skaf_docs_archive::Compression::Deflated).unwrap();
    }
    Session::new(io::open_bytes("numbered.docx", &package.finish().unwrap()).unwrap())
}

fn row(list: u8, level: u8, run: &str) -> String {
    let mut xml = "<w:p>".to_owned();
    if list != 0 {
        write!(xml, "<w:pPr><w:numPr><w:ilvl w:val='{level}'/><w:numId w:val='{list}'/></w:numPr></w:pPr>").unwrap();
    }
    if run.starts_with('<') {
        xml.push_str(run);
    } else {
        write!(xml, "<w:r><w:t>{run}</w:t></w:r>").unwrap();
    }
    xml + "</w:p>"
}
fn mark(id: u16, name: &str, text: &str) -> String {
    format!("<w:bookmarkStart w:name='{name}' w:id='{id}'/><w:r><w:t>{text}</w:t></w:r><w:bookmarkEnd w:id='{id}'/>")
}
fn reference(instruction: &str, value: &str, lock: bool) -> String {
    let attr = if lock { " w:fldLock='true'" } else { "" };
    format!(
        "<w:r><w:fldChar w:fldCharType='begin'{attr}/></w:r>
    <w:r><w:instrText xml:space='preserve'> REF {instruction} </w:instrText></w:r>
    <w:r><w:fldChar w:fldCharType='separate'/></w:r><w:r><w:t>{value}</w:t></w:r>
    <w:r><w:fldChar w:fldCharType='end'/></w:r>"
    )
}
fn refs(keys: &[&str]) -> String {
    keys.iter().map(|key| reference(key, STALE, false)).collect()
}
fn values(s: &Session, story: StoryRef) -> Vec<(String, String)> {
    let mut actual = vec![];
    s.doc.visit_paragraphs(story, |_, para| {
        for item in &para.objects {
            if let InlineObject::Field { instr, result, .. } = item {
                actual.push((instr.trim().to_owned(), result.clone()));
            }
        }
    });
    actual
}
fn refresh(session: &mut Session) -> Vec<String> {
    session.run("references.updateFields", &json!({"all":true})).unwrap();
    values(session, StoryRef::Body).into_iter().map(|(_, v)| v).collect()
}
fn outline(id: u8) -> String {
    row(id, 0, "Chapter") + &row(id, 1, "Topic") + &row(id, 2, &mark(id.into(), "_Point", "A clause"))
}

#[test]
fn decimal_and_alphabetic_templates_keep_their_context() {
    let modes = [r"_Point \w \h", r"_Point \n \h", r"_Point \r \h", r"_Point \h"];
    for (list, full, label) in [(1, "1.1(a)", "(a)"), (2, "1.1.1", "1.1.1"), (3, "1.1(a)", "(a)")] {
        let mut s = open(&(outline(list) + &row(0, 0, &refs(&modes))));
        assert_eq!(refresh(&mut s), [full, label, full, "A clause"]);
        let stored = values(&s, StoryRef::Body);
        for (actual, key) in stored.iter().zip(modes) {
            assert_eq!(actual.0, format!("REF {key}"));
        }
    }
    let mut s = open(&(row(1, 0, &refs(&[r"_Nested \r"])) + &row(1, 1, "Parent") + &row(1, 2, &mark(1, "_Nested", "Child"))));
    assert_eq!(refresh(&mut s), ["1.1(a)"]);
}

#[test]
fn relative_context_depends_on_both_the_list_and_its_parent() {
    let mut body = row(4, 0, "Intro")
        + &row(4, 1, "History")
        + &row(4, 0, &mark(1, "_Root", "Policy"))
        + &row(4, 1, "Scope")
        + &row(4, 1, &mark(2, "_Child", "Responsibilities"));
    let child = r"_Child \r \h";
    body += &row(4, 1, &refs(&[child, r"_Root \r \h"]));
    body += &row(4, 0, "Next");
    body += &row(4, 1, &refs(&[child]));
    body += &row(1, 0, "Unrelated");
    body += &row(1, 1, &refs(&[child]));
    body += &row(0, 0, &refs(&[child, r"_Root \n \h"]));
    assert_eq!(refresh(&mut open(&body)), ["(b)", "2", "2(b)", "2(b)", "2(b)", "2"]);
}

#[test]
fn merged_rows_do_not_increment_the_counter_twice() {
    let first = row(5, 2, &mark(1, "_Start", "Original cell"));
    let continuation = row(5, 2, "");
    let grid = format!(
        "<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w='3600'/></w:tblGrid>
    <w:tr><w:tc><w:tcPr><w:vMerge w:val='restart'/></w:tcPr>{first}</w:tc></w:tr>
    <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr>{continuation}</w:tc></w:tr></w:tbl>"
    );
    let text = row(4, 1, &refs(&[r"_Start \r \h"])) + &grid + &row(5, 2, &mark(2, "_Next", "After table")) + &row(0, 0, &refs(&[r"_Next \r \h"]));
    assert_eq!(refresh(&mut open(&text)), ["(a)", "(b)"]);
}

#[test]
fn numeric_templates_leave_the_existing_prefix_intact() {
    let local = refs(&[r"_Point \r"]);
    let text = outline(2) + &row(2, 2, &local) + &row(2, 1, "Sibling") + &row(2, 2, &local) + &row(0, 0, &refs(&[r"_Point \w"]));
    assert_eq!(refresh(&mut open(&text)), ["1.1.1"; 3]);

    let pair = refs(&[r"_Last \r", r"_Parent \r"]);
    let book = row(2, 0, "First")
        + &row(2, 0, &pair)
        + &row(2, 1, "First subheading")
        + &row(2, 1, &mark(2, "_Parent", "Second subheading"))
        + &row(2, 2, "First item")
        + &row(2, 2, &mark(3, "_Last", "Second item"))
        + &row(2, 2, &pair)
        + &row(2, 1, &pair);
    assert_eq!(refresh(&mut open(&book)), ["2.2.2", "2.2", "2.2.2", "2.2", "2.2.2", "2.2"]);
}

#[test]
fn relative_references_compare_the_entire_bookmark_with_the_field() {
    let both = refs(&[r"_Chapter \p", r"_Chapter \r \p", r"_Chapter \n \t"]);
    let text = row(0, 0, &both) + &row(1, 0, &mark(1, "_Chapter", "Start")) + &row(0, 0, &both);
    let mut session = open(&text);
    assert_eq!(refresh(&mut session), ["below", "1 below", "1", "above", "1 above", "1"]);
    let around = format!("{}{}{}", refs(&[r"_Side \p"]), mark(2, "_Side", "here"), refs(&[r"_Side \p"]));
    assert_eq!(refresh(&mut open(&row(0, 0, &around))), ["below", "above"]);
    let overlap = format!("<w:bookmarkStart w:name='_Long' w:id='3'/>{}<w:bookmarkEnd w:id='3'/>", refs(&[r"_Long \p"]));
    assert_eq!(refresh(&mut open(&row(0, 0, &overlap))), [STALE]);
}

#[test]
fn suppress_a_literal_prefix_without_removing_number_delimiters() {
    let text = row(1, 0, &mark(1, "_Chapter", "Book")) + &row(0, 0, &refs(&[r"_Chapter \n", r"_Chapter \n \t"]));
    let mut session = open(&text);
    for def in &mut std::sync::Arc::make_mut(&mut session.doc.numbering).abstracts {
        def.levels[0].text = "Chapter (%1)".into();
    }
    assert_eq!(refresh(&mut session), ["Chapter (1)", "(1)"]);
}

#[test]
fn unverifiable_results_remain_cached() {
    let mut content = String::new();
    for (i, target) in [r"_Chapter \w \d /", r"_Absent \n \t", r"_Absent \r \p", r"_Absent \w", r"_Plain \n", r"_Chapter \n"].into_iter().enumerate()
    {
        content += &reference(target, &format!("cached-{i}"), i == 5);
    }
    let mut s = open(&(row(1, 0, &mark(1, "_Chapter", "Book")) + &row(0, 0, &content) + &row(0, 0, &mark(2, "_Plain", "Front matter"))));
    let before = values(&s, StoryRef::Body);
    assert_eq!(before.len(), 6);
    refresh(&mut s);
    assert_eq!(values(&s, StoryRef::Body), before);

    let mixed = reference(r"_Point \w", "1.1.1", false) + &refs(&[r"_Point \n"]);
    let mut s = open(&(outline(2) + &row(0, 0, &mixed)));
    let levels = &mut std::sync::Arc::make_mut(&mut s.doc.numbering).abstracts.iter_mut().find(|a| a.id == 1).unwrap().levels;
    for index in [1, 2] {
        levels[index].text = format!("%{}", index + 1);
    }
    assert_eq!(refresh(&mut s), ["1.1.1", "1"]);
}

fn attach_header(s: &mut Session, run: &str) -> StoryRef {
    let header = open(&row(0, 0, run)).doc.body[0].clone();
    let key = s.doc.add_part(PartKind::Header, vec![header]);
    s.doc.last_section.headers.default = Some(key);
    StoryRef::part(key)
}

#[test]
fn duplicate_names_resolve_to_the_first_body_target_in_every_story() {
    let book = row(4, 0, &mark(1, "_Shared", "Primary")) + &row(4, 0, &mark(2, "_Shared", "Other"));
    let mut s = open(&(book + &row(0, 0, &refs(&[r"_Shared \w \h"]).repeat(64)) + &row(0, 0, &refs(&[r"_Shared \h"]))));
    let header = attach_header(&mut s, &(mark(3, "_Shared", "Header") + &refs(&[r"_Shared \r \h"])));
    let starts = s.doc.bookmarks();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[0].1.path, Path::top(0));
    let found = refresh(&mut s);
    assert_eq!(found.len(), 65);
    assert!(found[..64].iter().all(|v| v == "1"));
    assert_eq!(found[64], "Primary");
    assert_eq!(values(&s, header)[0].1, "1");
}

#[test]
fn changes_are_undoable_and_survive_docx_output() {
    let mut s = open(&(row(4, 0, "Übersicht") + &row(4, 1, &mark(1, "_Entry", "șțăîâ")) + &row(0, 0, &refs(&[r"_Entry \w \h"]))));
    let header = attach_header(&mut s, &refs(&[r"_Entry \r \h"]));
    assert_eq!(refresh(&mut s), ["1(a)"]);
    assert_eq!(values(&s, header)[0].1, "1(a)");
    for (command, want) in [("edit.undo", STALE), ("edit.redo", "1(a)")] {
        s.run(command, &json!({})).unwrap();
        assert_eq!(values(&s, StoryRef::Body)[0].1, want);
    }
    let bytes = skaf_docs_docx::write(&s.doc).unwrap();
    let reopened = Session::new(io::open_bytes("saved.docx", &bytes).unwrap());
    assert_eq!(values(&s, StoryRef::Body), values(&reopened, StoryRef::Body));
}

#[test]
fn instance_overrides_cannot_rewrite_an_earlier_ancestor() {
    let rows = row(1, 0, "Root") + &row(6, 1, &mark(1, "_Term", "Policy")) + &row(0, 0, &refs(&[r"_Term \w"]));
    let mut s = open(&rows);
    let definitions = std::sync::Arc::make_mut(&mut s.doc.numbering);
    definitions.abstracts.iter_mut().find(|a| a.id == 0).unwrap().levels[0].text = "Rule %1.".into();
    let mut instance = definitions.nums.iter().find(|n| n.id == 1).unwrap().clone();
    instance.id = 6;
    let alternate = Level { text: "Book %1.%2.".into(), ..Level::default() };
    let letter = Level { text: "(%2)".into(), format: NumFormat::LowerLetter, ..Level::default() };
    instance.level_overrides = vec![(0, alternate), (1, letter)];
    definitions.nums.push(instance);
    assert_eq!(refresh(&mut s), ["Rule 1(a)"]);
}
