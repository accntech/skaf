//! Text input bindings. The native key dispatcher and command palette share these entries.
use super::{delete_selection, non_mac, sel_result, split_para, type_page_break, type_text, type_text_effect};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde_json::Value;
use skaf_docs_model::{
    Block, ListKind, Path, Pos, StoryRef, Table,
    para::{COLUMN_BREAK, NB_HYPHEN, NBSP, OBJ, PAGE_BREAK, SOFT_HYPHEN},
    props::{Border, BorderStyle, NumRef},
};

mod autoformat;
mod delete;
mod enter_tab;
mod unicode;

pub(crate) use autoformat::smart_quote;
pub(super) use delete::delete_text_selection_effect;
pub use enter_tab::MAX_TYPED_PARAGRAPHS;
pub(super) use unicode::page_break;
pub use unicode::{oem_code_page, system_code_pages, system_oem_code_page};

const fn edit(name: &'static str, title: &'static str, binding: &'static str, handler: fn(&mut Session, &Value) -> CmdResult) -> CommandSpec {
    CommandSpec::new(name, title, "Editing", handler).key(binding)
}

const fn symbol<const C: char>(name: &'static str, title: &'static str, binding: &'static str) -> CommandSpec {
    CommandSpec::new(name, title, "Insert › Symbols", |session, _| unicode::ins_char(session, C)).key(binding)
}

// Keep the command IDs and order stable for clients that enumerate the registry.
const BINDINGS: &[CommandSpec] = &[
    edit("text.insert", "Enter text", "", autoformat::insert)
        .params(r#"{"text": string, "raw"?: bool, "paragraphs"?: bool} (paragraphs creates one paragraph per line. Undo reverses up to 10,000 lines together)"#),
    edit("text.newParagraph", "Start paragraph", "Enter", enter_tab::new_paragraph),
    edit("text.lineBreak", "Break line", "Shift+Enter", enter_tab::line_break),
    CommandSpec::new("text.pageBreak", "Page Break", "Insert › Pages", |s, _| page_break(s)).key("Mod+Enter"),
    CommandSpec::new("text.columnBreak", "Start next column", "Layout › Breaks", |s, _| unicode::insert_break(s, COLUMN_BREAK)).key("Mod+Shift+Enter"),
    edit("text.tab", "Advance tab", "Tab", enter_tab::tab),
    edit("text.backTab", "Shift+Tab", "Shift+Tab", enter_tab::back_tab),
    edit("text.insertTab", "Insert tab character", if cfg!(target_os = "macos") { "Alt+Tab" } else { "Mod+Tab" }, |s, _| unicode::ins_char(s, '\t')),
    edit("text.backspace", "Delete preceding character", "Backspace", delete::backspace),
    edit("text.delete", "Delete following character", "Delete", delete::delete),
    edit("text.deleteWordBack", "Erase word to left", "Mod+Backspace / Alt+Backspace", delete::delete_word_back),
    edit("text.deleteSentenceBack", "Remove the Preceding Sentence", "Mod+Shift+Backspace", delete::delete_sentence_back),
    edit("text.deleteWordForward", "Erase word to right", "Mod+Delete / Alt+Delete", delete::delete_word_fwd),
    symbol::<NBSP>("text.nbsp", "Insert fixed space", "Mod+Shift+Space"),
    symbol::<NB_HYPHEN>("text.nbHyphen", "Insert fixed hyphen", "Mod+Shift+-"),
    symbol::<SOFT_HYPHEN>("text.optionalHyphen", "Insert soft hyphen", "Mod+-"),
    edit("text.toggleUnicode", "Switch character and code", non_mac("Alt+X"), unicode::toggle_unicode),
    edit("text.typeCode", "Type Character Code", "", unicode::insert_code)
        .params(r#"{"code": string (enter keypad digits as text, for example "0233"), "ansi"?: 874 | 1250–1258 (use for codes that start with zero. Defaults to 1252), "oem"?: 437 | 737 | 850 | 852 | 857 | 866 (use regional settings unless specified)}"#),
    symbol::<'—'>("text.emDash", "Em Dash", "Mod+Alt+-"),
    symbol::<'©'>("text.copyright", "Copyright Sign", non_mac("Mod+Alt+C")),
    symbol::<'®'>("text.registered", "Registered Sign", non_mac("Mod+Alt+R")),
    symbol::<'™'>("text.trademark", "Trademark Sign", non_mac("Mod+Alt+T")),
    symbol::<'…'>("text.ellipsis", "Ellipsis", non_mac("Mod+Alt+.")),
];

pub fn specs() -> Vec<CommandSpec> {
    BINDINGS.to_vec()
}
