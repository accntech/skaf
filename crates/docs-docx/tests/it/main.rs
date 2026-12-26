//! Round-trip checks use an in-memory package so each test controls the original
//! contents and can inspect every exported relationship before reopening it.
use skaf_docs_model::Document;
use std::collections::BTreeMap;

const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN: &str = "word/document.xml";
const LINKS: &str = "word/_rels/document.xml.rels";

struct Package(BTreeMap<String, Vec<u8>>);
impl Package {
    fn new(body: &str) -> Self {
        let mut pkg = Self(BTreeMap::new());
        pkg.put(MAIN, format!(r#"<w:document xmlns:w="{WORD}" xmlns:r="{REL}"><w:body>{body}</w:body></w:document>"#));
        pkg.relations("_rels/.rels", &[("main", "officeDocument", MAIN)]);
        pkg
    }
    fn put(&mut self, name: &str, bytes: impl Into<Vec<u8>>) {
        self.0.insert(name.into(), bytes.into());
    }
    fn relations(&mut self, part: &str, list: &[(&str, &str, &str)]) {
        let mut xml = skaf_docs_xml::Writer::document();
        xml.open("Relationships", &[("xmlns", "http://schemas.openxmlformats.org/package/2006/relationships")]);
        for &(id, kind, target) in list {
            let ty = if kind.contains("://") { kind.into() } else { format!("{REL}/{kind}") };
            xml.tag("Relationship")
                .attr("Id", id)
                .attr("Type", ty)
                .attr("Target", target)
                .attr_opt("TargetMode", target.contains("://").then_some("External"))
                .empty();
        }
        xml.close();
        self.put(part, xml.into_bytes());
    }
    fn open(self) -> Document {
        let files: Vec<_> = self.0.into_iter().collect();
        let archive = skaf_docs_opc::zip_entries(&files).unwrap();
        skaf_docs_docx::read(&archive).unwrap()
    }
    fn save(doc: &Document) -> Self {
        use skaf_docs_archive::{Archive, Limits};
        let bytes = skaf_docs_docx::write(doc).expect("export");
        let mut zip = Archive::open(&bytes, Limits::new(1024, 64 << 20)).unwrap();
        let keys = zip.names().map(|key| key.into_owned()).collect::<Vec<_>>();
        let mut files = BTreeMap::new();
        for key in keys {
            let bytes = zip.read(&key, 16 << 20).unwrap().unwrap();
            assert!(files.insert(key.clone(), bytes).is_none(), "duplicate entry {key}");
        }
        Self(files)
    }
    fn text(&self, key: &str) -> &str {
        std::str::from_utf8(&self.0[key]).unwrap()
    }
    fn xml(&self, name: &str) -> skaf_docs_xml::El {
        skaf_docs_xml::Options::default().strict().parse(&self.0[name]).unwrap()
    }
}

// Package contents and external links
mod alt_chunks;
mod custom_xml;
mod glossary;
mod missing_pictures;
mod office_records;
mod passthrough;
mod picture_links;
mod privacy;
mod settings_merge;

// Typography and writing direction
mod bidi;
mod bidi_runs;
mod char_units;
mod complex_script_inheritance;
mod default_font;
mod default_size;
mod east_asian_lang;
mod east_asian_layout;
mod ligatures;
mod run_props;
mod undefined_style;

// Graphics and text flow
mod drawing_payload;
mod positional_tabs;
mod section_text_direction;
mod strict_drawings;
mod text_boxes;
mod twips_wrap;
mod vml_shapes;

// Tables, fields and editing controls
mod border_lines;
mod cell_margin_inheritance;
mod citations;
mod content_controls;
mod heading_levels;
mod legacy_forms;
mod logical_borders;
mod nested_block_controls;
mod note_comments;
mod paragraph_shading;
mod row_property_exceptions;
mod toc_ranges;

// Interoperability and resource constraints
mod comment_save_cost;
mod content_control_save_cost;
mod fixtures;
mod malformed;
mod properties;
mod roundtrip;
mod word_xml;
mod wordml2003_write;

#[test]
fn table_grid_survives_a_partial_merge_and_two_saves() {
    use skaf_docs_model::{
        Block, Document,
        table::{Cell, Table},
    };
    let mut table = Table::new(3, 3, 360.);
    table.rows[0].cells[1] = Cell::with_text("Δοκιμή");
    table.merge(0, 1, 1, 2);
    let mut doc = Document::new();
    doc.body = vec![std::sync::Arc::new(Block::Grid(table))];
    for _ in 0..2 {
        let data = skaf_docs_docx::write(&doc).expect("write merged grid");
        doc = skaf_docs_docx::read(&data).expect("open merged grid");
        let first = doc.body.iter().find_map(|b| b.as_table()).expect("table");
        assert_eq!(first.cols(), 3);
        assert_eq!(first.vertical_extent(1, 1), Some((0, 2)));
        assert_eq!(first.rows[0].cells[1].span(), 2);
        assert!(first.rows[0].cells[1].blocks.iter().any(|part| part.as_para().is_some_and(|p| p.text == "Δοκιμή")));
    }
}
