//! Reference commands shared by menus and the command API.
mod cross_refs;
mod generated;
mod render;
mod sources;
mod styles;

use super::{delete_selection, references::FieldCode, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde_json::{Value, json};
use skaf_docs_model::{
    Block, Document, Paragraph, Path, Pos, Source, StoryRef,
    collate::{heading_letter, sort_key},
    para::InlineObject,
    props::{CharProps, TabAlign, TabLeader, TabStop},
};

pub(crate) use cross_refs::leading_breaks;
pub use cross_refs::{caption_labels, ref_targets};
pub use generated::{figures_instr, update_generated};
pub(crate) use generated::{generated_list, starts_generated_list};
pub(super) use generated::{is_list_entry, wrapped_list};
pub use render::{cite, entry};
pub use sources::update_citations;
pub use styles::{Cite, CiteStyle, Name, Names, Order, STYLES, find_style, style};

fn choose_style(session: &mut Session, request: &Value) -> CmdResult {
    let requested = p::str(request, "style").unwrap_or("APA");
    let Some(choice) = find_style(requested) else {
        let names = STYLES.iter().map(|entry| entry.name).collect::<Vec<_>>();
        return Err(CmdError::Params(format!("style must be one of {names:?}")));
    };
    choice.name.clone_into(&mut session.bib_style);
    session.doc.settings.bib_style = Some(session.bib_style.clone());
    update_citations(session)?;
    Ok(json!({"style":choice.name}))
}

fn bibliography(session: &mut Session, args: &Value) -> CmdResult {
    let heading = p::str(args, "title").unwrap_or_else(|| style(&session.bib_style).bibliography_heading());
    generated_list(session, "BIBLIOGRAPHY", heading, None)?;
    sel_result(session)
}

fn refresh(session: &mut Session, _: &Value) -> CmdResult {
    update_generated(session)?;
    sel_result(session)
}

fn authority(session: &mut Session, args: &Value) -> CmdResult {
    let text = match p::str(args, "entry") {
        Some(value) => value.to_owned(),
        None => session.selected_text().trim().to_owned(),
    };
    if text.is_empty() {
        return Err(CmdError::Params("Choose a citation in the document or supply `entry`.".into()));
    }
    let argument = super::references::quoted(&text.replace('"', ""));
    let field = InlineObject::Field {
        instr: format!(r"TA \l {argument}"),
        result: String::new(),
        code: false,
        dirty: false,
        locked: false,
        form: String::new(),
    };
    let properties = CharProps { hidden: Some(true), ..Default::default() };
    let position = session.sel.ordered().1;
    session.doc.insert_object(&position, field, &properties)?;
    Ok(json!({"entry":text}))
}

fn authorities(session: &mut Session, _: &Value) -> CmdResult {
    generated_list(session, "TOA", "Table of Authorities", None)?;
    sel_result(session)
}

fn researcher(session: &mut Session, _: &Value) -> CmdResult {
    session.status = "Researcher needs an online service. Skaf Docs keeps your documents offline.".into();
    Ok(json!({"available":false}))
}

pub fn specs() -> Vec<CommandSpec> {
    const BOOKS: &str = "References › Citations & Bibliography";
    const FIGURES: &str = "References › Captions";
    const LEGAL: &str = "References › Table of Authorities";
    let command = CommandSpec::new;
    vec![
        command("references.sources","Manage citation sources",BOOKS,sources::sources)
            .params(r#"{"add"?: Source, "remove"?: tag, "import"?: path to Sources.xml} Returns the current source list."#),
        command("references.citation","Cite a source",BOOKS,sources::citation)
            .params(r#"{"tag"?: string, "source"?: Source, "pages"?: string} A source updates the matching tag or creates a record. Omit tag to cite that record."#),
        command("references.citationStyle","Choose reference style",BOOKS,choose_style)
            .params(r#"{"style": "APA|Chicago|GB/T 7714|GOST (name sort)|GOST (title sort)|Harvard (Anglia)|IEEE|ISO 690 (author-date)|ISO 690 (numerical)|MLA|SIST02|Turabian"} Word style names are accepted."#),
        command("references.bibliography","Insert works cited",BOOKS,bibliography).params(r#"{"title"?: string}"#),
        command("references.tableOfFigures","List illustrations",FIGURES,generated::table_of_figures)
            .params(r#"{"label"?: "Figure|Table|Equation" or custom label, "includeLabel"?: bool, "pageNumbers"?: bool, "rightAlign"?: bool, "tabLeader"?: "dot|hyphen|underscore|none"}"#),
        command("references.updateFigures","Refresh illustration list",FIGURES,refresh),
        command("references.markCitation","Tag legal citation",LEGAL,authority).params(r#"{"entry"?: string}"#).key(super::non_mac("Alt+Shift+I")),
        command("references.tableOfAuthorities","List legal citations",LEGAL,authorities),
        command("references.updateAuthorities","Refresh legal citations",LEGAL,refresh),
        command("insert.crossReference","Refer to another item","Insert › Links",cross_refs::cross_ref)
            .params(r#"{"to": "heading|bookmark|figure|table|equation|label:<Name>", "target": string, "show"?: "text|page|number|aboveBelow"} Supply {} to list valid targets."#),
        command("references.noteOptions","Footnote and Endnote","References › Footnotes",super::references::note_options)
            .params(r#"{"kind"?: "footnote|endnote", "pos"?: "pageBottom|beneathText|sectEnd|docEnd", "numFmt"?: "decimal|lowerRoman|upperRoman|lowerLetter|upperLetter|…", "numStart"?: 1-32767, "numRestart"?: "continuous|eachSect|eachPage", "scope"?: "document|section", "footnoteFormat"?: …, "endnoteFormat"?: …} Use eachPage for footnotes only. Supply {} for the options at the caret."#),
        command("references.researcher","Look up sources","References › Research",researcher).pure(),
    ]
}

#[cfg(test)]
use generated::ENTRY_STYLE;
#[cfg(test)]
mod tests;
