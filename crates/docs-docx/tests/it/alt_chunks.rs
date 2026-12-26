//! Public Word import coverage for alternate-format parts and nested packages.
use skaf_docs_docx::{AltChunk, ReadOptions, read, read_with, write};
use skaf_docs_model::{Document, InlineObject, MissingPictureReason, Paragraph, Path, StoryRef, para_block};
use skaf_docs_opc::{PackageOut, RelsOut};
use std::cell::{Cell, RefCell};

const MAIN: &str = "word/document.xml";
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WORD: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const REF: &str = r#"<w:altChunk r:id="rContent"/>"#;
const MATCH_SOURCE: &str = r#"<w:altChunk r:id="rContent"><w:altChunkPr><w:matchSrc/></w:altChunkPr></w:altChunk>"#;

fn para(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn word_xml(tag: &str, content: &str) -> Vec<u8> {
    format!(r#"<w:{tag} xmlns:w="{W}" xmlns:r="{R}">{content}</w:{tag}>"#).into_bytes()
}

#[derive(Default)]
struct Fixture<'a> {
    part: Option<(&'a str, &'a str, &'a [u8])>,
    styles: Option<&'a str>,
    stories: Vec<(&'a str, &'a str, String)>,
}

impl<'a> Fixture<'a> {
    fn embed(file: &'a [u8]) -> Self {
        Self { part: Some(("docx", WORD, file)), ..Default::default() }
    }

    fn data(ext: &'a str, mime: &'a str, bytes: &'a [u8]) -> Self {
        Self { part: Some((ext, mime, bytes)), ..Default::default() }
    }

    fn styles(mut self, xml: &'a str) -> Self {
        self.styles = Some(xml);
        self
    }

    fn story(mut self, kind: &'a str, path: &'a str, content: String) -> Self {
        self.stories.push((kind, path, content));
        self
    }

    fn build(self, body: &str) -> Vec<u8> {
        let mut files = PackageOut::default();
        let mut root = RelsOut::default();
        root.add("officeDocument", MAIN, false);
        files.rels("", &root);
        let mut common = RelsOut::default();
        if let Some((ext, mime, bytes)) = self.part {
            let name = format!("word/afchunk.{ext}");
            common.add("aFChunk", &format!("/{name}"), false);
            common.items[0].id = "rContent".into();
            files.xml_part(&name, mime, bytes.to_vec());
        }
        let mut main = common.clone();
        if let Some(styles) = self.styles {
            main.add("styles", "styles.xml", false);
            files.xml_part(
                "word/styles.xml",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml",
                word_xml("styles", styles),
            );
        }
        for (kind, name, data) in self.stories {
            main.add(kind, name, false);
            let path = format!("word/{name}");
            files.raw(&path, word_xml(kind, &data));
            files.rels(&path, &common);
        }
        files.rels(MAIN, &main);
        files.xml_part(MAIN, WORD, word_xml("document", &format!("<w:body>{body}<w:sectPr/></w:body>")));
        files.finish().unwrap()
    }
}

fn open_with(bytes: &[u8], callback: &dyn Fn(&AltChunk<'_>) -> Option<Document>) -> Document {
    read_with(bytes, &ReadOptions::new(None).with_importer(callback)).unwrap()
}

fn lines(doc: &Document) -> Vec<String> {
    doc.plain_text(StoryRef::Body).split('\n').map(str::to_owned).collect()
}

#[test]
fn a_chunk_comes_in_through_the_importer_where_it_stands() {
    let html = b"<p>Page heading</p><p>Page body</p>";
    let file = Fixture::data("htm", "application/xhtml+xml", html).build(&format!("{}{REF}{}", para("Start"), para("End")));
    let calls = RefCell::new(Vec::new());
    let doc = open_with(&file, &|part| {
        calls.borrow_mut().push((part.part.to_owned(), part.content_type.to_owned(), part.bytes.to_vec()));
        Some(Document::from_text("Page heading\nPage body"))
    });
    assert_eq!(lines(&doc), ["Start", "Page heading", "Page body", "End"]);
    assert_eq!(calls.into_inner(), [("word/afchunk.htm".into(), "application/xhtml+xml".into(), html.to_vec())]);
    assert_eq!(lines(&read(&file).unwrap()), ["Start", "End"]);
}

fn bookmark_at_chunk(prefix: &str, paragraph: usize) {
    let body = format!(r#"{prefix}<w:bookmarkStart w:id="87" w:name="Annex"/>{REF}<w:bookmarkEnd w:id="87"/>{}"#, para("Outside"));
    let package = Fixture::data("html", "text/html", b"<p>Target</p>").build(&body);
    let doc = open_with(&package, &|_| Some(Document::from_text("Target")));
    let marks = doc.bookmarks();
    assert_eq!(marks.len(), 1);
    assert_eq!((marks[0].0.as_str(), &marks[0].1.path, marks[0].1.off), ("Annex", &Path::top(paragraph), 0));
}

#[test]
fn a_bookmark_opened_before_a_chunk_at_the_start_of_the_body_is_kept() {
    bookmark_at_chunk("", 0);
}

#[test]
fn a_bookmark_opened_between_a_table_and_a_chunk_starts_the_chunk() {
    bookmark_at_chunk(&format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", para("In the table")), 1);
}

#[test]
fn permission_ranges_of_chunks_and_their_host_stay_apart() {
    let start = |who, name| format!(r#"<w:permStart w:id="7" w:{who}="{name}"/>"#);
    let end = r#"<w:permEnd w:id="7"/>"#;
    let child = Fixture::default().build(&format!("<w:p>{}<w:r><w:t>Attachment</w:t></w:r>{end}</w:p>", start("ed", "Ari")));
    let file = Fixture::embed(&child)
        .build(&format!("<w:p>{}<w:r><w:t>Start</w:t></w:r></w:p>{REF}{REF}<w:p><w:r><w:t>End</w:t></w:r>{end}</w:p>", start("edGrp", "everyone")));
    let doc = read(&file).unwrap();
    for current in [&doc, &read(&write(&doc).unwrap()).unwrap()] {
        assert_eq!(lines(current), ["Start", "Attachment", "Attachment", "End"]);
        let ranges = current.perm_ranges();
        let distinct: std::collections::BTreeSet<_> = ranges.iter().map(|range| range.id).collect();
        assert_eq!(distinct.len(), 3);
        let host = ranges.iter().find(|range| range.audience.group == "everyone").unwrap();
        assert_eq!((&host.start.path, &host.end.path), (&Path::top(0), &Path::top(3)));
        assert!(ranges.iter().filter(|r| r.audience.editor == "Ari").all(|r| r.start.path == r.end.path));
    }
}

fn anchor(id: u32, text: &str) -> String {
    format!(
        r#"<w:p><w:commentRangeStart w:id="{id}"/><w:r><w:t>{text}</w:t></w:r><w:commentRangeEnd w:id="{id}"/><w:r><w:commentReference w:id="{id}"/></w:r></w:p>"#
    )
}

fn annotation(id: u32, author: &str, body: &str) -> String {
    format!(r#"<w:comment w:id="{id}" w:author="{author}">{body}</w:comment>"#)
}

fn annotated_chunk() -> Vec<u8> {
    Fixture::default().story("comments", "comments.xml", annotation(3, "External editor", &para("Imported remark"))).build(&anchor(3, "Quoted text"))
}

fn authors(doc: &Document, text: &str) -> Vec<String> {
    std::iter::once(&doc.body)
        .chain(doc.parts.values().map(|part| &part.blocks))
        .flat_map(|blocks| blocks.iter().filter_map(|block| block.as_para()))
        .filter(|p| p.text.contains(text))
        .flat_map(|p| &p.objects)
        .filter_map(|object| match object {
            InlineObject::CommentStart { id } => Some(doc.comments[id].author.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_chunk_in_a_footnote_keeps_its_comments_beside_the_documents() {
    let file = Fixture::embed(&annotated_chunk())
        .story("footnotes", "footnotes.xml", format!(r#"<w:footnote w:id="19">{REF}</w:footnote>"#))
        .story("comments", "comments.xml", annotation(3, "Host editor", &para("Local remark")))
        .build(&format!(r#"{}<w:p><w:r><w:footnoteReference w:id="19"/></w:r></w:p>"#, anchor(3, "Leading text")));
    let doc = read(&file).unwrap();
    assert_eq!(doc.comments.len(), 2);
    assert_eq!(authors(&doc, "Leading text"), ["Host editor"]);
    assert_eq!(authors(&doc, "Quoted text"), ["External editor"]);
}

#[test]
fn a_chunk_in_a_comment_keeps_its_comments_beside_the_documents() {
    let notes = annotation(3, "Host editor", &format!("{}{REF}", para("Quoted file follows"))) + &annotation(8, "Reviewer", &para("My own remark"));
    let file =
        Fixture::embed(&annotated_chunk()).story("comments", "comments.xml", notes).build(&(anchor(3, "First line") + &anchor(8, "Second line")));
    let doc = read(&file).unwrap();
    assert_eq!(doc.comments.len(), 3);
    assert_eq!(authors(&doc, "First line"), ["Host editor"]);
    assert_eq!(authors(&doc, "Second line"), ["Reviewer"]);
    assert_eq!(authors(&doc, "Quoted text"), ["External editor"]);
}

#[test]
fn a_wordprocessing_chunk_is_read_without_an_importer_and_flows_in_its_section() {
    let child = Fixture::default().build(&(para("A1") + &para("A2")));
    let package = Fixture::embed(&child).build(&format!("{}{REF}{}", para("Cover"), para("Appendix")));
    let doc = read(&package).unwrap();
    assert_eq!(lines(&doc), ["Cover", "A1", "A2", "Appendix"]);
    assert_eq!(doc.sections().len(), 1);
}

fn styled(text: &str, id: &str) -> String {
    format!(r#"<w:p><w:pPr><w:pStyle w:val="{id}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
}

fn named(id: &str, default: bool, extra: &str) -> String {
    let default = if default { r#" w:default="1""# } else { "" };
    format!(r#"<w:style w:type="paragraph" w:styleId="{id}"{default}><w:name w:val="{id}"/>{extra}</w:style>"#)
}

fn defaults(size: u8, after: Option<u32>) -> String {
    let spacing = after.map_or_else(String::new, |n| format!(r#"<w:pPrDefault><w:pPr><w:spacing w:after="{n}"/></w:pPr></w:pPrDefault>"#));
    format!(r#"<w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="{size}"/></w:rPr></w:rPrDefault>{spacing}</w:docDefaults>"#)
}

#[test]
fn match_src_gives_each_renamed_style_its_own_id() {
    let style = |name: &str, size: u8| named(name, false, &format!(r#"<w:rPr><w:sz w:val="{size}"/></w:rPr>"#));
    let host = style("Quote", 22) + &style("Quote1", 24);
    let mut source = style("Quote", 20) + &style("Quote1", 28);
    for index in 2..11 {
        source += &style(&format!("Quote{index}"), 16);
    }
    let child = Fixture::default().styles(&source).build(&(styled("First", "Quote") + &styled("Second", "Quote1")));
    let file = Fixture::embed(&child).styles(&host).build(&format!("{}{MATCH_SOURCE}", para("Host")));
    let doc = read(&file).unwrap();
    for current in [&doc, &read(&write(&doc).unwrap()).unwrap()] {
        let first = current.para(StoryRef::Body, &Path::top(1)).unwrap();
        let second = current.para(StoryRef::Body, &Path::top(2)).unwrap();
        assert_ne!(first.props.style, second.props.style);
        let size = |p: &Paragraph| current.styles.resolve_char(p.props.style.as_deref(), p.props_of_char(0)).size;
        assert_eq!((size(first), size(second)), (10.0, 14.0));
    }
}

#[test]
fn match_src_keeps_a_word_chunks_own_formatting() {
    let host = defaults(22, Some(200))
        + &named("Normal", true, r#"<w:pPr><w:spacing w:after="248" w:line="248" w:lineRule="exact"/></w:pPr>"#)
        + &named("Subtitle", false, "<w:rPr><w:i/></w:rPr>");
    let source = defaults(24, None) + &named("Normal", true, "") + &named("Subtitle", false, r#"<w:basedOn w:val="Normal"/>"#);
    let child = Fixture::default().styles(&source).build(&(para("Plain") + &styled("Deck", "Subtitle")));
    for (reference, wanted) in [(MATCH_SOURCE, [(0.0, 12.0, false); 2]), (REF, [(12.4, 11.0, false), (10.0, 11.0, true)])] {
        let file = Fixture::embed(&child).styles(&host).build(&format!("{}{reference}", para("Leading")));
        let doc = read(&file).unwrap();
        let properties = |i| {
            let p = doc.para(StoryRef::Body, &Path::top(i)).unwrap();
            let character = doc.styles.resolve_char(p.props.style.as_deref(), p.props_of_char(0));
            (doc.styles.resolve_para(&p.props).space_after, character.size, character.italic)
        };
        assert_eq!(properties(0), (12.4, 11.0, false));
        assert_eq!([properties(1), properties(2)], wanted);
    }
}

#[test]
fn nested_wordprocessing_chunks_stop_at_a_depth() {
    let mut child = Fixture::default().build(&para("Terminal"));
    for n in 0..8 {
        child = Fixture::embed(&child).build(&format!("{}{REF}", para(&format!("Container {n}"))));
    }
    let content = lines(&read(&child).unwrap());
    assert_eq!(content.first().map(String::as_str), Some("Container 7"));
    assert!(content.len() >= 4);
    assert!(!content.iter().any(|line| line == "Terminal"));
}

#[test]
fn a_chunks_pictures_come_with_it() {
    let file = Fixture::data("htm", "text/html", b"<img>").build(&format!("{}{REF}", para("Pictures")));
    let doc = open_with(&file, &|_| {
        let mut child = Document::new();
        let image = InlineObject::Image {
            media: child.add_media(vec![9, 42, 2], "png"),
            w: 12.0,
            h: 18.0,
            alt: "Imported photo".into(),
            float: Default::default(),
            crop: [0.0; 4],
            ole: None,
            fx: Default::default(),
        };
        let mut p = Paragraph::new();
        p.push_object(image, &Default::default());
        child.body = vec![para_block(p)];
        Some(child)
    });
    let pictures: Vec<_> = doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| p.objects.iter()).collect();
    let [InlineObject::Image { media, .. }] = pictures.as_slice() else { panic!("must import one image") };
    assert_eq!(doc.media[media].as_slice(), [9, 42, 2]);
}

#[test]
fn a_file_brings_in_a_bounded_number_of_chunks() {
    let file = Fixture::data("htm", "text/html", b"<p>entry</p>").build(&REF.repeat(300));
    let count = Cell::new(0);
    let doc = open_with(&file, &|_| {
        count.set(count.get() + 1);
        Some(Document::from_text("entry"))
    });
    assert_eq!(count.get(), 256);
    assert_eq!(lines(&doc).len(), 256);
}

#[test]
fn hostile_chunks_never_panic() {
    for (ext, mime, bytes) in [("docx", WORD, &b"PK\x03\x04 partial"[..]), ("htm", "text/html", b""), ("bin", "", b"\x00\xff")] {
        let file = Fixture::data(ext, mime, bytes).build(&format!("{REF}{REF}{}", para("End")));
        assert_eq!(lines(&open_with(&file, &|_| None)), ["End"]);
    }
    let missing = Fixture::default().build(&format!("{REF}<w:altChunk/>{}", para("Kept")));
    assert_eq!(lines(&read(&missing).unwrap()), ["Kept"]);
}

fn bad_picture(id: &str) -> String {
    format!(
        r#"<w:r><w:drawing>
          <wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing">
            <wp:extent cx="254000" cy="254000"/><wp:docPr id="1" name="Missing image"/>
            <a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
              <a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
                  <pic:nvPicPr><pic:cNvPr id="0" name="Photo"/><pic:cNvPicPr/></pic:nvPicPr>
                  <pic:blipFill><a:blip r:embed="{id}"/></pic:blipFill>
                  <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="254000" cy="254000"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr>
                </pic:pic>
              </a:graphicData>
            </a:graphic>
          </wp:inline>
        </w:drawing></w:r>"#
    )
}

fn with_missing_pictures(count: usize, external: bool, repeats: usize) -> Document {
    let mut files = PackageOut::default();
    let mut root = RelsOut::default();
    root.add("officeDocument", MAIN, false);
    files.rels("", &root);
    let mut links = RelsOut::default();
    let mut runs = String::new();
    for i in 0..count {
        let target = if external { format!("https://test.invalid/photo/{i}.png") } else { format!("media/absent-{i}.png") };
        runs += &bad_picture(&links.add("image", &target, external));
    }
    files.rels(MAIN, &links);
    files.xml_part(MAIN, WORD, word_xml("document", &format!("<w:body><w:p>{runs}</w:p><w:sectPr/></w:body>")));
    let attached = files.finish().unwrap();
    let host = Fixture::embed(&attached).build(&(para("Body") + &REF.repeat(repeats)));
    read(&host).unwrap()
}

#[test]
fn a_picture_dropped_inside_a_chunk_is_recorded_against_the_chunk() {
    for (external, reason) in [(false, MissingPictureReason::MissingPart), (true, MissingPictureReason::ExternalTarget)] {
        let doc = with_missing_pictures(1, external, 1);
        let [diagnostic] = doc.missing_pictures.list.as_slice() else { panic!("need one diagnostic") };
        assert_eq!(diagnostic.story(), "word/afchunk.docx > word/document.xml");
        assert_eq!(diagnostic.reason, reason);
    }
}

#[test]
fn a_chunks_total_of_dropped_pictures_counts_past_the_list() {
    let cap = skaf_docs_model::MAX_MISSING_PICTURES;
    let doc = with_missing_pictures(cap + 44, false, 1);
    assert_eq!(doc.missing_pictures.list.len(), cap);
    assert!(doc.missing_pictures.truncated);
    assert_eq!(doc.missing_pictures.total, (cap + 44) as u64);
}

#[test]
fn a_chunk_imported_twice_counts_its_dropped_pictures_past_the_list_once() {
    let cap = skaf_docs_model::MAX_MISSING_PICTURES;
    let doc = with_missing_pictures(cap + 44, false, 2);
    assert_eq!(doc.missing_pictures.list.len(), cap);
    assert_eq!(doc.missing_pictures.total, (cap + 44) as u64);
}
