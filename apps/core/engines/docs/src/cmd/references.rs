//! Word field instructions and the editor commands that manage references.
mod fields;
mod notes;
mod numbers;
mod properties;
mod toc;

pub use fields::{
    CHAPTER_SEPARATORS, REFERENCE_NOT_FOUND, caption_preview, output_fields, refresh_date_fields, seq_format, update_fields, update_fields_in,
    update_seq,
};
pub(crate) use fields::{page_at, page_formats, page_label, page_text};
pub(super) use notes::note_options;
pub use properties::{bookmark_text, date_picture};
pub use toc::{caret_in_toc, leader, level_range, toc_instr, update_toc};
pub(crate) use toc::{headings, toc_bookmark};
#[cfg(test)]
use {
    fields::output_fields_with,
    toc::{cached_toc_tabs, toc_range},
};

use super::{delete_selection, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde_json::{Value, json};
#[cfg(test)]
use document::Block;
use document::{
    Paragraph, PartKind, Path, Pos, StoryRef,
    numbering::{Counters, LevelSuffix},
    para::{InlineObject, NoteKind},
    para_block,
    props::{CharProps, TabAlign, TabLeader, TabStop},
    section::NumFormat,
};

#[derive(Default, Clone, PartialEq, Debug)]
pub struct FieldCode<Text = String> {
    pub name: Text,
    pub args: Vec<Text>,
    options: Vec<OptionWord<Text>>,
}

#[derive(Default, Clone, PartialEq, Debug)]
struct OptionWord<Text> {
    key: char,
    value: Option<Text>,
}

impl<Text> FieldCode<Text> {
    pub fn switches(&self) -> impl Iterator<Item = (char, Option<&Text>)> {
        self.options.iter().map(|word| (word.key, word.value.as_ref()))
    }
}

pub(super) struct FieldWord {
    pub(super) start: usize,
    pub(super) quoted: bool,
    pub(super) text: String,
}

// Keep a slice of the remaining input. Offsets are byte offsets in the
// original UTF-8 instruction, including any opening quotation mark.
struct Words<'a> {
    remaining: &'a str,
    size: usize,
}

impl Iterator for Words<'_> {
    type Item = FieldWord;
    fn next(&mut self) -> Option<Self::Item> {
        let input = self.remaining.trim_start();
        let first = *input.as_bytes().first()?;
        let start = self.size - input.len();
        if first != b'"' {
            let end = input.find(|c: char| c == '"' || c.is_whitespace()).unwrap_or(input.len());
            self.remaining = &input[end..];
            return Some(FieldWord { start, quoted: false, text: input[..end].to_owned() });
        }
        let mut body = &input[1..];
        let mut text = String::new();
        while let Some(cursor) = body.find(['"', '\\']) {
            text.push_str(&body[..cursor]);
            let stop = body.as_bytes()[cursor] == b'"';
            body = &body[cursor + 1..];
            if stop {
                self.remaining = body;
                return Some(FieldWord { start, quoted: true, text });
            }
            let Some(escaped) = body.chars().next() else {
                text.push('\\');
                break;
            };
            text.push(escaped);
            body = &body[escaped.len_utf8()..];
        }
        // Word accepts an unterminated last argument.
        text.push_str(body);
        self.remaining = "";
        Some(FieldWord { start, quoted: true, text })
    }
}

pub(super) fn field_words_with_offsets(input: &str) -> impl Iterator<Item = FieldWord> + '_ {
    Words { remaining: input, size: input.len() }
}

pub(super) fn first_field_argument(input: &str) -> Option<(std::ops::Range<usize>, String)> {
    let mut words = Words { remaining: input, size: input.len() };
    words.next()?;
    let word = words.next()?;
    Some((word.start..input.len() - words.remaining.len(), word.text))
}

pub fn field_words(input: &str) -> Vec<(String, bool)> {
    field_words_with_offsets(input).map(|FieldWord { text, quoted, .. }| (text, quoted)).collect()
}

impl FieldCode {
    pub fn parse(input: &str) -> Self {
        let mut pieces = field_words_with_offsets(input);
        let mut code = Self::default();
        let Some(keyword) = pieces.next() else {
            return code;
        };
        code.name = keyword.text.trim_start_matches('=').to_ascii_uppercase();
        // Only the first plain argument after a switch belongs to it.
        let mut awaiting = None::<usize>;
        for token in pieces {
            let flag = !token.quoted && token.text.starts_with('\\');
            if let Some(index) = awaiting.take()
                && !flag
                && let Some(word) = code.options.get_mut(index)
            {
                word.value = Some(token.text);
                continue;
            }
            if flag && let Some(letter) = token.text[1..].chars().next() {
                awaiting = Some(code.options.len());
                code.options.push(OptionWord { key: letter.to_ascii_lowercase(), value: None });
            } else {
                code.args.push(token.text);
            }
        }
        code
    }

    fn lookup(&self, key: char) -> Option<&Option<String>> {
        self.options.iter().find(|word| word.key == key).map(|word| &word.value)
    }
    pub fn has(&self, key: char) -> bool {
        self.lookup(key).is_some()
    }
    pub fn arg(&self, key: char) -> Option<&str> {
        self.lookup(key)?.as_deref()
    }
    pub fn is_table_of_figures(&self) -> bool {
        self.name == "TOC" && self.options.iter().any(|word| matches!(word.key, 'a' | 'c'))
    }
}

pub fn quoted(value: &str) -> String {
    let mut output = String::with_capacity(value.len().saturating_add(2));
    output.push('"');
    let mut cursor = 0;
    for (position, _) in value.match_indices(['"', '\\']) {
        output.push_str(&value[cursor..position]);
        output.push('\\');
        cursor = position;
    }
    output.push_str(&value[cursor..]);
    output.push('"');
    output
}

pub fn field_arg(value: &str) -> String {
    match value {
        "" => quoted(value),
        _ if value.contains(['"', '\\']) || value.contains(char::is_whitespace) => quoted(value),
        _ => value.to_owned(),
    }
}

fn change_notes(editor: &mut Session, params: &Value) -> CmdResult {
    let to = p::req_str(params, "to")?;
    let targets = match to {
        "swap" => [true, true],
        "footnotes" | "footnote" => [false, true],
        "endnotes" | "endnote" => [true, false],
        _ => return Err(CmdError::Params(format!("unknown `to` {to:?}; use endnote, footnote or swap"))),
    };
    let converted = if let Some(raw) = params.get("id") {
        let id = raw.as_u64().and_then(|id| u32::try_from(id).ok())
            .ok_or_else(|| CmdError::Params("`id` must be a note part ID.".into()))?;
        let matches = match editor.doc.parts.get(&id).map(|part| part.kind) {
            Some(PartKind::Footnote) => targets[0],
            Some(PartKind::Endnote) => targets[1],
            _ => return Err(CmdError::Failed("The selected note no longer exists.".into())),
        };
        usize::from(matches && editor.doc.convert_note(id))
    } else {
        editor.doc.convert_notes(targets[0], targets[1])
    };
    Ok(json!({ "converted":converted }))
}

fn list_notes(editor: &mut Session, _: &Value) -> CmdResult {
    let entries = editor
        .doc
        .parts
        .iter()
        .filter(|(_, part)| matches!(part.kind, PartKind::Endnote | PartKind::Footnote))
        .map(|(&id, part)| {
            let text = editor.doc.plain_text(StoryRef::part(id));
            json!({"id":id,"text":text,"kind":part.kind})
        })
        .collect();
    Ok(Value::Array(entries))
}

fn jump(editor: &mut Session, _: &Value) -> CmdResult {
    let refs = notes::note_refs(editor, Some(NoteKind::Footnote));
    if let Some(target) = refs.iter().find(|pos| **pos > editor.sel.drag.end).or_else(|| refs.first()) {
        editor.sel = Selection::caret(target.clone());
    }
    sel_result(editor)
}

fn refresh(editor: &mut Session, args: &Value) -> CmdResult {
    if let Some(raw) = args.get("at") {
        let at = super::parse_pos(raw).ok_or_else(|| CmdError::Params("Specify the field position in `at`.".into()))?;
        fields::update_field_at(editor, &at)?;
        return sel_result(editor);
    }
    update_fields_in(editor, args.get("all") == Some(&Value::Bool(true)))?;
    super::fields::show_results(editor)?;
    sel_result(editor)
}

fn apply_level(editor: &mut Session, args: &Value) -> CmdResult {
    let depth = p::u64(args, "level").unwrap_or_default().min(9) as u8;
    let level = depth.checked_sub(1).unwrap_or(9);
    super::para::fmt(editor, &|props| props.outline_level = Some(level))
}

pub fn specs() -> Vec<CommandSpec> {
    use CommandSpec as Cmd;
    const CONTENTS: &str = "References › Table of Contents";
    const NOTES: &str = "References › Footnotes";
    const INSERT_NOTE: &str = r#"{"text"?: string, "mark"?: string (custom reference mark)}"#;
    vec![
        Cmd::new("references.toc","Insert contents list",CONTENTS,toc::insert_toc).params(r#"{"levels"?: 1-9, "title"?: string (up to 1024 characters), "pageNumbers"?: bool, "rightAlign"?: bool, "tabLeader"?: "dot|hyphen|underscore|none", "hyperlinks"?: bool, "headingStyles"?: bool, "outlineLevels"?: bool, "tcFields"?: bool, "bookmark"?: string, "preserveTabs"?: bool, "preserveBreaks"?: bool, "styleLevels"?: {style name: 1-9}}. An empty object refreshes the current table."#),
        Cmd::new("references.updateToc","Refresh contents list",CONTENTS,|editor,_|{update_toc(editor)?;sel_result(editor)}),
        Cmd::new("references.removeToc","Delete contents list",CONTENTS,|editor,_|{
            if let Some((first,last))=toc::toc_range(editor){
                toc::remove_toc(editor,first,last)?;
                editor.clamp_selection();
            }
            sel_result(editor)
        }),
        Cmd::new("references.addText","Include in contents",CONTENTS,apply_level).params(r#"{"level": 0 (exclude) | 1-9}"#),
        Cmd::new("references.footnote","Add footnote",NOTES,|editor,args|notes::note(editor,args,NoteKind::Footnote)).params(INSERT_NOTE).key("Mod+Alt+F"),
        Cmd::new("references.endnote","Add endnote",NOTES,|editor,args|notes::note(editor,args,NoteKind::Endnote)).params(INSERT_NOTE).key(super::mac_or("Mod+Alt+E","Mod+Alt+D")),
        Cmd::new("references.convertNotes","Convert Notes",NOTES,change_notes).params(r#"{"to": "footnote" | "endnote" | "swap", "id"?: note part ID. Omit to convert all notes of the requested kind.}"#),
        Cmd::new("references.nextFootnote","Go to next note",NOTES,jump).pure().key(super::non_mac("Alt+Shift+> / Alt+Shift+.")),
        Cmd::new("references.notes","Display notes",NOTES,list_notes).pure(),
        Cmd::new("references.caption","Add a caption","References › Captions",fields::caption).params(r#"{"label"?: string, "text"?: string, "position"?: "above|below", "excludeLabel"?: bool, "format"?: "ARABIC|alphabetic|ALPHABETIC|roman|ROMAN", "chapter"?: 1-9, "separator"?: "-|.|:|—|–"}"#),
        Cmd::new("references.updateFields","Update Field","References",refresh).key("F9").params(r#"{"all"?: bool, "at"?: Pos} Update one field at its opening position, or update the current or all stories."#),
    ]
}

#[cfg(test)]
mod tests;

#[test]
fn fields_preserve_utf8_positions_and_quoted_switches() {
    let input = r#" α "名\🚀"\F "\\c" \h"#;
    let offsets = field_words_with_offsets(input).map(|w| w.start).collect::<Vec<_>>();
    assert_eq!(offsets, ["α", "\"名", "\\F", "\"\\\\c", "\\h"].map(|s| input.find(s).unwrap()));
    let result = FieldCode::parse(input);
    assert_eq!(result.args, ["名🚀"]);
    assert_eq!(result.arg('f'), Some("\\c"));
    assert!(result.has('h'));
    for s in ["", "\\", "two words", "😀", "\"a\" \\b"] {
        assert_eq!(field_words(&field_arg(s))[0].0, s);
    }
}
