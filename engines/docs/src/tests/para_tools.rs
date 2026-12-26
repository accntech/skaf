//! Paragraph operations must preserve objects, formatting, selection scope
//! and the distinction between physical deletion and tracked deletion.
use crate::{Selection, Session};
use serde_json::{Value, json};
use skaf_docs_model::{Document, InlineObject, Paragraph, Path, Pos, RevisionKind, StoryRef, para::PAGE_BREAK};

struct Draft(Session);
impl Draft {
    fn paragraphs(input: &str) -> Self {
        Self(Session::new(Document::from_text(input)))
    }
    fn line(input: &str) -> Self {
        let mut doc = Self::paragraphs("");
        doc.command("text.insert", json!({"text":input}));
        doc
    }
    fn command(&mut self, op: &str, args: Value) -> Value {
        self.0.run(op, &args).unwrap_or_else(|error| panic!("failed {op} with {args}: {error}"))
    }
    fn select(&mut self, start: usize, row: usize, end: usize) {
        self.0.sel = Selection::new(Pos::body(0, start), Pos::body(row, end));
    }
    fn all(&mut self) {
        self.command("select.all", json!({}));
    }
    fn apply(&mut self, op: &str) {
        self.all();
        self.command(&format!("para.{op}"), json!({"scope":"all"}));
    }
    fn visible(&self) -> String {
        self.0.doc.plain_text(StoryRef::Body)
    }
    fn first(&self) -> &Paragraph {
        self.0.doc.para(StoryRef::Body, &Path::top(0)).unwrap()
    }
    fn track(&mut self, on: bool) {
        self.command("review.trackChanges", json!({"value":on}));
    }
    fn indent(&mut self, left: i32, first: i32) {
        self.command("para.indents", json!({"left":left,"firstLine":first}));
    }
    fn erase(&mut self, offset: usize) {
        crate::cmd::track_delete(&mut self.0, &Pos::body(0, offset), &Pos::body(0, offset + 1)).unwrap();
    }
    fn refused(&mut self, command: &str, scope: &str, reason: &str) {
        self.all();
        let before = self.0.doc.clone();
        let err = self.0.run(command, &json!({"scope":scope})).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
        assert_eq!(self.0.doc, before);
    }
}

#[test]
fn inserted_breaks_and_block_boundaries_are_distinct() {
    for (tool, result, count) in [("removeLineBreaks", "Aβ界", 1), ("convertBreaks", "A\nβ\n界", 3)] {
        let mut doc = Draft::line("A\nβ\n界");
        assert_eq!(doc.0.doc.body.len(), 1);
        doc.apply(tool);
        assert_eq!(doc.0.doc.body.len(), count);
        assert_eq!(doc.visible(), result);
        assert!(doc.0.undo());
        assert_eq!(doc.first().text, "A\nβ\n界");
        assert_eq!(doc.0.doc.body.len(), 1);
    }
}

#[test]
fn blank_spacing_can_include_or_exclude_the_final_row() {
    for (op, after, tail) in [("para.blankBetween", false, ""), ("para.blankBetween", true, "\n"), ("para.separateParagraphs", false, "\n")] {
        let mut doc = Draft::paragraphs("North\nWest\nEast");
        doc.all();
        doc.command(op, json!({"scope":"all","after":after}));
        assert_eq!(doc.visible(), format!("North\n\nWest\n\nEast{tail}"));
    }
}

#[test]
fn remove_blank_keeps_section_markers() {
    let mut doc = Draft::paragraphs("X\n\n\nY\n\nZ");
    doc.apply("removeBlank");
    assert_eq!(doc.visible(), "X\nY\nZ");
    let mut doc = Draft::paragraphs("top\n\nbottom");
    doc.0.doc.para_mut(StoryRef::Body, &Path::top(1)).unwrap().section = Some(Default::default());
    doc.apply("removeBlank");
    assert_eq!(doc.0.doc.body.len(), 3);
    assert!(doc.0.doc.body[1].as_para().unwrap().section.is_some());
}

#[test]
fn whitespace_only_changes_the_requested_runs() {
    let mut doc = Draft::paragraphs(&format!("α   β   \n γ  \t  δ   {PAGE_BREAK}  ε\t  "));
    doc.apply("removeExtraSpaces");
    assert_eq!(doc.visible(), format!("α β \n γ \t δ {PAGE_BREAK} ε\t "));
    let mut other = Draft::paragraphs("  Left\nCenter\n   Right");
    other.apply("trimLeadingSpaces");
    assert_eq!(other.visible(), "Left\nCenter\nRight");
}

#[test]
fn fixed_width_steps_preserve_unrepresentable_spaces() {
    for (spaces, prior, points, remainder) in [(3, 0, 216, 0), (24, 0, 1584, 2), (2, 1548, 1548, 2), (1, 1512, 1584, 0)] {
        let mut d = Draft::paragraphs(&format!("{}z\nother", " ".repeat(spaces)));
        d.indent(0, prior);
        d.apply("spacesToIndent");
        assert_eq!(d.first().props.indent_first, Some(points as f32));
        assert_eq!(d.visible(), format!("{}z\nother", " ".repeat(remainder)));
    }
}

#[test]
fn cancelling_indents_have_format_history_without_an_insertion() {
    for first in [-72, 144] {
        for tracked in [false, true] {
            let mut d = Draft::paragraphs("text");
            d.indent(72, first);
            d.track(tracked);
            d.apply("indentToSpaces");
            if tracked {
                let has = |kind| d.0.doc.revisions.iter().any(|change| change.kind == kind);
                assert!(has(RevisionKind::Format));
                assert_eq!(has(RevisionKind::Insert), first > 0);
                d.command("review.acceptAll", json!({}));
            }
            let props = &d.first().props;
            assert_eq!((props.indent_left, props.indent_first), (Some(0.), Some(0.)));
            assert_eq!(d.visible(), if first < 0 { "text" } else { "   text" });
        }
    }
}

#[test]
fn local_edits_do_not_leak_to_an_adjacent_paragraph() {
    for (tool, expected) in [("para.blankBetween", "A\n\nB\nC"), ("para.separateParagraphs", "A\n\nB\n\nC")] {
        let mut d = Draft::paragraphs("A\nB\nC");
        d.select(0, 1, 1);
        d.command(tool, json!({}));
        assert_eq!(d.visible(), expected);
    }
    let mut d = Draft::paragraphs("A\n\nB\n\nC");
    d.0.sel = Selection::caret(Pos::body(1, 0));
    d.command("para.removeBlank", json!({}));
    assert_eq!(d.visible(), "A\nB\n\nC");
    let mut d = Draft::paragraphs("1  2\n3  4");
    d.select(0, 0, 4);
    d.command("para.removeExtraSpaces", json!({}));
    assert_eq!(d.visible(), "1 2\n3  4");
    let mut d = Draft::line("red\nblue");
    d.command("text.newParagraph", json!({}));
    d.command("text.insert", json!({"text":"tail"}));
    d.select(0, 0, 8);
    d.command("para.convertBreaks", json!({}));
    assert_eq!(d.0.doc.body.last().unwrap().as_para().unwrap().text, "tail");
}

#[test]
fn moved_runs_keep_styles_and_object_references() {
    let mut d = Draft::paragraphs("a   bc  ");
    d.select(4, 0, 6);
    d.command("format.bold", json!({"value":true}));
    d.0.sel = Selection::caret(d.0.doc.end_of(StoryRef::Body));
    d.command("insert.field", json!({"instr":"AUTHOR","result":"R"}));
    let id = d.command("references.footnote", json!({"text":"source"}))["id"].as_u64().unwrap();
    d.0.sel = Selection::caret(d.0.doc.end_of(StoryRef::Body));
    d.command("text.insert", json!({"text":"   suffix"}));
    d.apply("removeExtraSpaces");
    let p = d.first();
    assert!(p.text.starts_with("a bc "), "{:?}", p.text);
    assert!((2..=3).all(|at| p.props_of_char(at).bold == Some(true)));
    assert!(p.objects.iter().any(|obj| matches!(obj, InlineObject::NoteRef { .. })));
    assert!(p.objects.iter().any(|obj| matches!(obj, InlineObject::Field { .. })));
    assert!(d.0.doc.parts.contains_key(&(id as u32)));
}

#[test]
fn whole_story_cleanup_from_inside_a_cell() {
    for cols in [1, 2] {
        let mut d = Draft::paragraphs("leave   table");
        d.command("caret.docEnd", json!({}));
        d.command("insert.table", json!({"rows":1,"cols":cols}));
        let index = d.0.doc.body.iter().position(|b| b.as_table().is_some()).unwrap();
        d.0.sel = Selection::caret(Pos::new(StoryRef::Body, Path(vec![index as u32, 0, 0, 0]), 0));
        d.command("text.insert", json!({"text":"inside   cell"}));
        assert!(d.0.sel.drag.end.path.depth() > 0);
        d.command("para.removeExtraSpaces", json!({"scope":"all"}));
        assert!(d.visible().contains("leave table"));
        let row = &d.0.doc.body[index].as_table().unwrap().rows[0];
        assert_eq!(row.cells[0].blocks[0].as_para().unwrap().text, "inside cell");
    }
}

#[test]
fn locked_content_rejects_structural_and_text_operations() {
    for (content, command) in [("two   words", "para.removeExtraSpaces"), ("one\ntwo", "para.convertBreaks")] {
        let mut d = Draft::line(content);
        d.all();
        d.command("developer.richText", json!({"tag":"protected"}));
        d.command("developer.properties", json!({"control":"protected","lockEdit":true}));
        d.refused(command, "all", "can't be edited");
    }
}

#[test]
fn track_changes_supports_both_directions_of_indent_conversion() {
    for reverse in [false, true] {
        let initial = if reverse { "word" } else { "  word" };
        let mut d = Draft::paragraphs(initial);
        if reverse {
            d.indent(0, 144);
        }
        d.track(true);
        let tool = if reverse { "indentToSpaces" } else { "spacesToIndent" };
        d.apply(tool);
        if !reverse {
            assert_eq!(d.first().props.indent_first, Some(144.));
            d.apply(tool);
            assert_eq!(d.first().props.indent_first, Some(144.));
        }
        d.command("review.rejectAll", json!({}));
        assert_eq!(d.visible(), initial);
        assert_eq!(d.first().props.indent_first, reverse.then_some(144.));
    }
}

#[test]
fn inserted_space_has_no_stale_revision_from_an_adjacent_deletion() {
    let mut d = Draft::paragraphs("z");
    d.track(true);
    d.select(0, 0, 1);
    d.command("format.bold", json!({"value":true}));
    d.command("text.delete", json!({}));
    d.track(false);
    d.indent(0, 72);
    d.apply("indentToSpaces");
    let props = d.first().props_of_char(0);
    assert!(props.del.is_none() && props.ins.is_none() && props.fmt_change.is_none());
}

#[test]
fn repeated_deletion_has_one_effect() {
    let original = "a  b\n   x";
    let mut d = Draft::paragraphs(original);
    d.track(true);
    d.apply("trimLeadingSpaces");
    let count = d.0.doc.revisions.len();
    d.apply("trimLeadingSpaces");
    assert_eq!(d.0.doc.revisions.len(), count);
    assert!(d.0.doc.revisions.iter().any(|r| r.kind == RevisionKind::Delete));
    assert_eq!(d.visible(), original);
    d.command("review.acceptAll", json!({}));
    assert_eq!(d.visible(), "a  b\nx");
}

#[test]
fn deleted_separators_do_not_count_as_live_text() {
    for spaces in [2, 3] {
        let mut d = Draft::paragraphs(&format!("a{}b", " ".repeat(spaces)));
        d.track(true);
        d.erase(2);
        d.apply("removeExtraSpaces");
        if spaces == 3 {
            let deleted = |at| d.first().props_of_char(at).del.is_some();
            assert!(deleted(1) && deleted(2) && !deleted(3));
        }
        d.command("review.acceptAll", json!({}));
        assert_eq!(d.visible(), "a b");
    }
    let mut d = Draft::line("A\nB\nC");
    d.track(true);
    d.erase(1);
    d.apply("convertBreaks");
    assert_eq!(d.0.doc.body.len(), 2);
}

#[test]
fn scope_and_expansion_limits_fail_before_mutating() {
    Draft::paragraphs("unmodified").refused("para.removeExtraSpaces", "nonsense", "scope");
    Draft::line(&format!("{}last", "b\n".repeat(10_001))).refused("para.convertBreaks", "all", "at most");
    Draft::paragraphs(&"word\n".repeat(15_000)).refused("para.blankBetween", "all", "at most");
}
