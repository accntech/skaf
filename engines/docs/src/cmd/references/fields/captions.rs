use super::{CmdError, CmdResult, Session, Value, p, sel_result};
use crate::Selection;
use skaf_docs_model::{
    Block, CharProps, Document, InlineObject, Paragraph, Path, Pos, StoryRef,
    para::{OBJ, Wrap},
    props::NumRef,
};

pub const CHAPTER_SEPARATORS: [&str; 5] = ["-", ".", ":", "—", "–"];

pub fn seq_format(name: &str) -> &'static str {
    match name {
        "upperRoman" | "ROMAN" => "ROMAN",
        "lowerRoman" | "roman" => "roman",
        "upperLetter" | "ALPHABETIC" => "ALPHABETIC",
        "lowerLetter" | "alphabetic" => "alphabetic",
        _ => "ARABIC",
    }
}

struct Insertion {
    story: StoryRef,
    anchor: Path,
    above: bool,
    leading_picture: bool,
    content: Paragraph,
}

impl Insertion {
    fn plan(editor: &Session, args: &Value, detail: &str) -> Result<Self, CmdError> {
        let focus = &editor.sel.drag.end;
        let mut anchor = Path::top(focus.path.0.first().copied().unwrap_or_default() as usize);
        let mut leading_picture = false;
        if let Some((loc, item)) = crate::cmd::objects::object_selection(editor) {
            leading_picture = loc.off == 0
                && loc.story == StoryRef::Body
                && loc.path.depth() == 0
                && matches!(item,InlineObject::Image{float,..} if float.wrap==Wrap::Inline);
            anchor = loc.paragraph.path;
        }
        let above = p::str(args, "position") == Some("above");
        let mut content = compose(args, detail)?;
        if above && leading_picture {
            content.props.keep_next = Some(true);
        }
        Ok(Self { anchor, story: focus.story, leading_picture, above, content })
    }

    fn apply(self, doc: &mut Document) -> Result<Pos, CmdError> {
        let Self { story, anchor, leading_picture, above, content } = self;
        let mut path = anchor.clone();
        if !above {
            path = anchor.with_last(anchor.last().saturating_add(1));
            if leading_picture {
                let cut = OBJ.len_utf8();
                if let Some(source) = doc.para(story, &anchor).filter(|p| p.len() > cut) {
                    // A continuation must not inherit the start of a page or a new list item.
                    let style = doc.styles.resolve_para(&source.props);
                    let numbered = source.props.numbering.or(style.numbering).is_some_and(|n| n.num() != 0);
                    let new_page = style.page_break_before;
                    path = doc.split_paragraph(&Pos::new(story, anchor.clone(), cut))?.paragraph.path;
                    if numbered || new_page {
                        let rest = doc.para_mut(story, &path)?;
                        if numbered {
                            rest.props.numbering = Some(NumRef::new(0, 0));
                        }
                        if new_page {
                            rest.props.page_break_before = Some(false);
                        }
                        rest.touch();
                    }
                }
                let image = doc.para_mut(story, &anchor)?;
                image.props.keep_next = Some(true);
                image.touch();
            }
        }
        let end = content.len();
        doc.insert_block(story, &path, Block::Text(content))?;
        Ok(Pos::new(story, path, end))
    }
}

fn compose(args: &Value, detail: &str) -> Result<Paragraph, CmdError> {
    let cleaned: String =
        p::str(args, "label").unwrap_or_default().chars().filter(|ch| !ch.is_control() && *ch != '"' && *ch != '\\').take(40).collect();
    let title = match cleaned.trim() {
        "" => "Figure",
        t => t,
    };
    let mut sequence = String::from("SEQ ");
    for (i, word) in title.split_whitespace().enumerate() {
        if i != 0 {
            sequence.push('_');
        }
        sequence.push_str(word);
    }
    sequence.push_str(" \\* ");
    sequence.push_str(seq_format(p::str(args, "format").unwrap_or_default()));
    let mut line = Paragraph::new().styled("Caption");
    let write = CharProps::default();
    let object = |instr| InlineObject::Field { instr, locked: false, dirty: false, code: false, result: String::new(), form: String::new() };
    if p::bool(args, "excludeLabel") != Some(true) {
        line.insert_text(0, &format!("{title} "), &write)?;
    }
    if let Some(rank @ 1..=9) = p::u64(args, "chapter") {
        let separator = p::str(args, "separator").filter(|s| CHAPTER_SEPARATORS.contains(s)).unwrap_or("-");
        line.insert_object(line.len(), object(format!("STYLEREF {rank} \\s")), &write)?;
        line.insert_text(line.len(), separator, &write)?;
        sequence.push_str(&format!(" \\s {rank}"));
    }
    line.insert_object(line.len(), object(sequence), &write)?;
    if !detail.is_empty() {
        line.insert_text(line.len(), &format!(": {detail}"), &write)?;
    }
    Ok(line)
}

pub(super) fn insert(editor: &mut Session, args: &Value) -> CmdResult {
    let insertion = Insertion::plan(editor, args, p::str(args, "text").unwrap_or_default())?;
    crate::cmd::para::ensure_builtin_style(editor, "Caption");
    let end = insertion.apply(&mut editor.doc)?;
    super::update_seq(editor)?;
    editor.sel = Selection::caret(end);
    sel_result(editor)
}

pub fn caption_preview(editor: &Session, args: &Value) -> Result<String, CmdError> {
    let insertion = Insertion::plan(editor, args, "")?;
    let mut draft = editor.doc.clone();
    let location = insertion.apply(&mut draft)?;
    super::renumber(&mut draft)?;
    Ok(draft.para_at(&location).map(Paragraph::plain_text).unwrap_or_default())
}
