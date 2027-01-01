//! Handlers shared by the command palette and ribbon.
use super::{actions as act, autocorrect, compare, inspect};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, cmd, p};
use serde_json::{Value, json};
use document::{Block, CharProps, InlineObject, Paragraph, StoryRef, para_block};
use std::sync::Arc;

fn replay(s: &mut Session, _: &Value) -> CmdResult {
    let (command, args) = s.last_command.clone().ok_or_else(|| CmdError::Failed("nothing to repeat".into()))?;
    s.run(&command, &args)
}

enum RecordingChange<'a> {
    Started(&'a str),
    Saved { name: String, steps: usize },
}

fn toggle_recording<'a>(s: &mut Session, name: &'a str) -> RecordingChange<'a> {
    match s.recording.take() {
        Some((name, actions)) => {
            let steps = actions.len();
            s.macros.insert(name.clone(), actions);
            RecordingChange::Saved { name, steps }
        }
        None => {
            s.recording = Some((name.to_owned(), vec![]));
            RecordingChange::Started(name)
        }
    }
}

fn record(s: &mut Session, v: &Value) -> CmdResult {
    let name = p::str(v, "name").unwrap_or("Macro1");
    match toggle_recording(s, name) {
        RecordingChange::Started(name) => Ok(json!({"name":name,"recording":true})),
        RecordingChange::Saved { name, steps } => Ok(json!({"steps":steps,"saved":name,"recording":false})),
    }
}

fn restrict(s: &mut Session, v: &Value) -> CmdResult {
    let choice = p::str(v, "mode").unwrap_or("readOnly");
    s.run("review.restrict", &json!({"mode":choice}))
}

fn versions(s: &mut Session, v: &Value) -> CmdResult {
    // Resolve against the list the caller saw. Saving can evict its first item.
    let prior = match &v["restore"] {
        Value::Null => None,
        _ => {
            let raw = p::u64(v, "restore").ok_or_else(|| CmdError::Params("Provide zero or a positive whole number for restore.".into()))?;
            let entry = usize::try_from(raw).ok().and_then(|i| s.versions.get(i)).ok_or_else(|| CmdError::Params("no such version".into()))?;
            cmd::protect::check_version_restore(s)?;
            Some(entry.2.clone())
        }
    };
    if let Some(title) = p::str(v, "save") {
        s.versions.push((title.into(), cmd::now_iso(), s.doc.clone()));
        let expired = s.versions.len().saturating_sub(50);
        s.versions.drain(..expired);
    }
    if let Some(mut doc) = prior {
        s.checkpoint("Restore Version");
        let active = &s.doc.settings;
        let restored = &mut doc.settings;
        restored.protect_formatting = active.protect_formatting;
        restored.protect_hash.clone_from(&active.protect_hash);
        restored.protection.clone_from(&active.protection);
        s.doc = doc;
        s.math = None;
        s.note_body_replaced();
        s.touch();
        s.clamp_selection();
    }
    Ok(s.versions.iter().enumerate().map(|(index, (label, date, _))| json!({"date":date,"label":label,"index":index})).collect())
}
fn template(s: &mut Session, v: &Value) -> CmdResult {
    let raw = p::req_str(v, "path")?;
    let mut path = std::path::PathBuf::from(raw);
    if !cmd::user_templates::is_template_name(raw) {
        path.as_mut_os_string().push(".dotx");
    }
    let stamp = crate::io::save_path_checked(&path, &s.doc, None, &Default::default(), None).map_err(CmdError::Failed)?;
    if s.path.as_ref() == Some(&path) {
        s.disk_stamp = Some(stamp);
    }
    Ok(json!({"path":path}))
}
fn toggle(target: &mut bool, v: &Value) -> CmdResult {
    *target = p::bool(v, "value").unwrap_or(!*target);
    Ok(json!({"value":*target}))
}
fn compatibility(s: &mut Session, _: &Value) -> CmdResult {
    let opaque = s.doc.any_paragraph(StoryRef::Body, |p| p.objects.iter().any(|obj| matches!(obj, InlineObject::Opaque { .. })));
    let issues = opaque.then_some("Some embedded objects from the source are displayed as plain text.");
    Ok(json!({"issues":issues.as_slice()}))
}
fn share(s: &mut Session, _: &Value) -> CmdResult {
    s.push_ui_request(json!({"open":"saveAs"}));
    Ok(json!({"hint":"To share the document, save a copy or export to PDF or Word."}))
}
fn property(s: &mut Session, v: &Value) -> CmdResult {
    let field = p::str(v, "name").unwrap_or("Title").to_ascii_lowercase();
    let core = &s.doc.core;
    let value = match field.as_str() {
        "comments" | "description" => &core.description,
        "creator" | "author" => &core.creator,
        "category" => &core.category,
        "title" => &core.title,
        "keywords" => &core.keywords,
        "subject" => &core.subject,
        _ => return Err(CmdError::Params("unknown property".into())),
    };
    let instr = match field.as_str() {
        "title" => "TITLE".into(),
        "creator" | "author" => "AUTHOR".into(),
        _ => format!("DOCPROPERTY {field}"),
    };
    let item = InlineObject::Field { instr, result: value.clone(), form: String::default(), code: false, locked: false, dirty: false };
    let formatting = s.typing_props();
    let origin = cmd::delete_selection(s)?;
    s.sel = Selection::caret(s.doc.insert_object(&origin, item, &formatting)?);
    cmd::sel_result(s)
}
fn signature(s: &mut Session, v: &Value) -> CmdResult {
    let blocks = [Some("X ______________________________"), p::str(v, "signer"), p::str(v, "title")]
        .into_iter()
        .flatten()
        .filter(|line| !line.is_empty())
        .map(|line| Block::Text(Paragraph::with_text(line, CharProps::default()).styled("NoSpacing")))
        .collect();
    let snippet = document::edit::Fragment::new(blocks, Default::default(), Default::default());
    let at = cmd::delete_selection(s)?;
    s.sel = Selection::caret(s.doc.insert_fragment(&at, &snippet)?);
    cmd::sel_result(s)
}
fn grid(s: &mut Session, v: &Value) -> CmdResult {
    let values = act::spreadsheet_rows(v)?;
    let style = p::str(v, "style").map(String::from).or_else(|| cmd::table_style::table_style_id(s, "GridTable1Light"));
    let args = json!({"style":style,"rows":values.len().max(1),"cols":values.iter().map(Vec::len).max().unwrap_or_default().clamp(1,63)});
    s.run("insert.table", &args)?;
    let focus = &s.sel.drag.end;
    if let Some((id, _, _)) = focus.path.cell() {
        let table = s.doc.table_mut(focus.story, &id)?;
        if p::bool(v, "header") == Some(true)
            && let Some(row) = table.rows.first_mut()
        {
            row.props.header = true;
        }
        for (row, source) in table.rows.iter_mut().zip(values) {
            for (cell, label) in row.cells.iter_mut().zip(source) {
                cell.blocks.clear();
                cell.blocks.push(para_block(Paragraph::with_text(&label, Default::default())));
            }
        }
    }
    cmd::sel_result(s)
}
fn link(s: &mut Session, v: &Value) -> CmdResult {
    let index = cmd::page::section_end_of_focus(s);
    let section = s.doc.section_mut(index);
    if p::bool(v, "footer") == Some(true) {
        section.footers = Default::default();
    } else {
        section.headers = Default::default();
    }
    Ok(json!({"linked":true}))
}
fn distances(s: &mut Session, v: &Value) -> CmdResult {
    let index = cmd::page::section_end_of_focus(s);
    let section = s.doc.section_mut(index);
    for (name, points) in [("header", &mut section.header), ("footer", &mut section.footer)] {
        if let Some(value) = p::f32(v, name) {
            *points = value.clamp(0., 300.);
        }
    }
    Ok(json!({"footer":section.footer,"header":section.header}))
}
fn insets(s: &mut Session, v: &Value) -> CmdResult {
    let story = s.sel.drag.end.story;
    let (table, _, _) = s.sel.drag.end.path.cell().ok_or_else(|| CmdError::Disabled("not in a table".into()))?;
    let data = &s.doc.table(story, &table).ok_or_else(|| CmdError::Failed("no table".into()))?.props;
    let mut result = data.cell_margins.or_else(|| s.doc.styles.table_style(data.style.as_deref()?)?.parts.cell_margins).unwrap_or([0., 5.4, 0., 5.4]);
    for (key, n) in ["top", "left", "bottom", "right"].into_iter().zip(&mut result) {
        *n = p::f32(v, key).unwrap_or(*n).clamp(0., 144.);
    }
    s.doc.table_mut(story, &table)?.props.cell_margins = Some(result);
    for path in s.doc.para_paths(story) {
        if path.0.len() > table.0.len() && path.0.starts_with(&table.0) {
            s.doc.para_mut(story, &path)?.touch();
        }
    }
    cmd::sel_result(s)
}
fn paint(s: &mut Session, v: &Value) -> CmdResult {
    let width = p::f32(v, "width").unwrap_or(0.5);
    let kind = p::str(v, "kind").unwrap_or("all");
    s.run("table.borders", &json!({"color":p::str(v,"color"),"width":width,"kind":kind}))
}
fn restart(s: &mut Session, v: &Value) -> CmdResult {
    let focus = &s.sel.drag.end;
    let selected = s
        .doc
        .para_at(focus)
        .and_then(|para| para.props.numbering)
        .filter(|key| key.num() > 0)
        .ok_or_else(|| CmdError::Failed("not in a numbered list".into()))?;
    let lists = Arc::make_mut(&mut s.doc.numbering);
    let id = lists.restart(selected.num()).ok_or_else(|| CmdError::Failed("bad list".into()))?;
    if let Some(item) = lists.nums.iter_mut().find(|item| item.id == id) {
        item.start_overrides = vec![(selected.level(), start_number(v, "value"))];
    }
    let mut current = Some(focus.path.clone());
    while let Some(path) = current {
        let Some(key) = s.doc.para(focus.story, &path).and_then(|item| item.props.numbering).filter(|n| n.num() == selected.num()) else { break };
        let paragraph = s.doc.para_mut(focus.story, &path)?;
        paragraph.props.numbering = Some(document::props::NumRef::new(id, key.level()));
        paragraph.touch();
        current = s.doc.next_para(focus.story, &path);
    }
    cmd::sel_result(s)
}
fn start_number(v: &Value, key: &str) -> u32 {
    p::u64(v, key).unwrap_or(1).min(100000) as u32
}
fn define(s: &mut Session, v: &Value) -> CmdResult {
    let data = Arc::make_mut(&mut s.doc.numbering);
    let num = data.try_add_list(document::ListKind::Numbered)?;
    if let Some(base) = data.abstract_of(num).map(|abs| abs.id)
        && let Some(level) = data.abstracts.iter_mut().find(|a| a.id == base).and_then(|a| a.levels.first_mut())
    {
        level.start = start_number(v, "start");
        level.text = p::str(v, "text").unwrap_or("%1.").into();
        level.format = document::section::NumFormat::from_ooxml(p::str(v, "format").unwrap_or("decimal"));
    }
    cmd::para::fmt(s, &|props| {
        props.style = Some("ListParagraph".into());
        props.numbering = Some(document::props::NumRef::new(num, 0));
    })
}
fn markup(s: &mut Session, v: &Value) -> CmdResult {
    let response = toggle(&mut s.view.show_markup, v);
    s.relayout();
    response
}
fn extend(s: &mut Session, _: &Value) -> CmdResult {
    let (from, to) = s.sel.ordered();
    if from == to {
        return s.run("select.word", &json!({}));
    }
    if from.path == to.path
        && let Some(p) = s.doc.para_at(&from)
        && (from.off != 0 || to.off < p.len())
    {
        let sentence = p.sentence_at(from.off);
        let command = if sentence == (from.off, to.off) { "select.paragraph" } else { "select.sentence" };
        return s.run(command, &json!({}));
    }
    s.run("select.all", &json!({"whole":true}))
}
fn effect(s: &mut Session, v: &Value) -> CmdResult {
    let name = &mut s.doc.settings.theme_name;
    if let Some(end) = name.find(" (") {
        name.truncate(end);
    }
    name.push_str(" (");
    name.push_str(p::str(v, "name").unwrap_or("Subtle"));
    name.push(')');
    cmd::sel_result(s)
}
fn movement(s: &mut Session, sideways: bool) -> CmdResult {
    s.view.multi_page = sideways;
    s.view.single_column = !sideways;
    s.view.fit.clear();
    if sideways {
        s.view.fit.push_str("multiplePages");
    }
    let direction = if sideways { "sideToSide" } else { "vertical" };
    Ok(json!({"pageMovement":direction}))
}

const PARTS: &str = r#"{"save"?: name, "in"?: "document", "insert"?: name, "delete"?: name} → {parts, document}"#;
const PROOF: &str = r#"{"enabled"?: bool, "replaceText"?, "twoInitialCaps"?, "capSentences"?, "capCells"?, "capDays"?, "capsLock"?, "smartQuotes"?, "fractions"?, "ordinals"?, "dashes"?, "links"?, "bullets"?, "numbering"?, "add"?, "remove"?, "reset"?}"#;
const RIBBON: &str = r#"{"hide"?: tab, "show"?: tab, "newTab"?: {name?, after?}, "newGroup"?: {tab, name?}, "add"?: {tab, group, command, after?}, "remove"?: {tab, group?, command?}, "reset"?: bool}"#;
const PREFS: &str = "File › Options";
const NAV: &str = "Header & Footer › Navigation";
const INFO: &str = "File › Info";
const GROUP: &str = "Insert › Text";
const ACCESS: &str = "Quick Access Toolbar";
const NUMBERS: &str = "Home › Paragraph › Numbering";
const MOVEMENT: &str = "View › Page Movement";
const MACROS: &str = "View › Macros";
const PART_MENU: &str = "Insert › Text › Quick Parts";
const FILE: &str = r#"{"path": string}"#;

pub fn specs() -> Vec<CommandSpec> {
    use CommandSpec as C;
    let read = |id, label, location, handler| C::new(id, label, location, handler).pure();
    vec![
        read("edit.repeat", "Repeat last action", ACCESS, replay).key("F4"),
        read("tools.recordMacro", "Start macro recording", MACROS, record).params(r#"{"name"?: string} Toggle recording."#),
        read("tools.macros", "Manage macros", MACROS, act::macros)
            .key("Alt+F8")
            .params(r#"{"define"?: {name, steps: [{command, params}]}, "run"?: name, "delete"?: name}"#),
        read("tools.autocorrect", "Manage typing corrections", "File › Options › Proofing", autocorrect::autocorrect_options).params(PROOF),
        read("tools.customizeKeyboard", "Edit keyboard shortcuts", PREFS, act::customize_keyboard)
            .params(r#"{"key"?, "command"?, "assign"?: {key, command}, "remove"?: {key, command}, "reset"?: bool}"#),
        read("tools.customizeRibbon", "Arrange ribbon commands", PREFS, act::customize_ribbon).params(RIBBON),
        read("tools.search", "Search", "Title Bar", act::search_commands)
            .key(cmd::non_mac("Alt+Q"))
            .params(r#"{"query"?: string} → up to 50 matching commands with labels and shortcuts"#),
        C::new("review.compare", "Compare versions", "Review › Compare", compare::compare).params(compare::COMPARE_PARAMS),
        C::new("review.combine", "Merge revisions", "Review › Compare", compare::combine).params(compare::COMBINE_PARAMS),
        read("file.accessibility", "Check document accessibility", "Review › Accessibility", inspect::accessibility),
        C::new("file.inspect", "Check for hidden data", INFO, inspect::inspect_doc)
            .params(r#"{"remove"?: ["comments", "properties", "headers", "hidden", "revisions"]} → {found, removed}"#),
        C::new("file.protect", "Set document protection", INFO, restrict)
            .params(r#"{"mode": "readOnly" | "comments" | "trackedChanges" | "none"} Use review.restrict to stop protection."#),
        read("file.versions", "Browse saved versions", INFO, versions).params(r#"{"restore"?: index, "save"?: label}"#),
        read("file.recover", "Restore an Unsaved Document", INFO, |s, v| s.recover(v))
            .params(r#"{"restore"?: recoveryId, "discard"?: recoveryId, "refresh"?: bool, "reclaimBackups"?: bool} Desktop only."#),
        read("file.newFromTemplate", "Create from template", "File › New", cmd::file::new_from_template)
            .params(r#"{"path": string, "password"?: string, "data"?: base64, "replaceBlank"?: bool}"#),
        read("file.saveTemplate", "Save reusable template", "File › Save As", template).params(FILE),
        read("file.autosave", "Save automatically", ACCESS, |s, v| toggle(&mut s.autosave, v)),
        read("file.compatibility", "Check file compatibility", INFO, compatibility),
        read("file.share", "Share document", "File", share),
        C::new("insert.quickParts", "Insert reusable content", GROUP, |s, v| act::quick_parts(s, v, document::QUICK_PARTS_GALLERY))
            .params(PARTS),
        C::new("insert.autoText", "Insert saved text", PART_MENU, |s, v| act::quick_parts(s, v, document::AUTO_TEXT_GALLERY))
            .params(PARTS)
            .key(cmd::non_mac("Alt+F3")),
        C::new("insert.docProperty", "Insert document metadata", PART_MENU, property)
            .params(r#"{"name"?: "Title" | "Author" | "Subject" | "Keywords" | "Comments" | "Category"}"#),
        C::new("insert.signatureLine", "Add signature space", GROUP, signature).params(r#"{"title"?: string, "signer"?: string}"#),
        C::new("insert.object", "Embed an object", GROUP, |s, v| s.run("insert.textFromFile", &json!({"path":p::req_str(v,"path")?}))).params(FILE),
        C::new("insert.spreadsheet", "Spreadsheet Table", "Insert › Tables", grid)
            .params(r#"{"values"?: rectangular array up to 1000 × 63, "csv"?: string, "style"?: table style, "header"?: bool}"#),
        C::new("layout.linkToPrevious", "Use previous section content", NAV, link).params(r#"{"footer"?: bool}"#).key(cmd::non_mac("Alt+Shift+R")),
        read("hf.next", "Next header or footer", NAV, |s, _| act::hf_nav(s, 1)),
        read("hf.previous", "Previous header or footer", NAV, |s, _| act::hf_nav(s, -1)),
        C::new("hf.position", "Header/Footer Position", "Header & Footer › Position", distances).params(r#"{"footer"?: pt, "header"?: pt}"#),
        C::new("table.cellMargins", "Set cell padding", "Table Layout › Alignment", insets)
            .params(r#"{"left"?: pt, "right"?: pt, "top"?: pt, "bottom"?: pt}"#),
        C::new("table.borderPainter", "Paint cell borders", "Table Design › Borders", paint),
        C::new("para.setNumberingValue", "Set list counter", NUMBERS, restart).params(r#"{"value": integer}"#),
        C::new("para.defineBullet", "Create bullet style", "Home › Paragraph › Bullets", cmd::lists::define_bullet)
            .params(r#"{"char"?: character, "font"?: string, "size"?: pt, "bold"?: bool, "italic"?: bool, "color"?: string, "align"?: string}"#),
        C::new("para.defineNumber", "Create numbering style", NUMBERS, define)
            .params(r#"{"format": numbering format, "start"?: integer, "text"?: string containing %1}"#),
        C::new("review.language", "Choose proofing language", "Review › Language", act::language)
            .params(r#"{"lang"?: BCP 47, "default"?: bool, "detect"?: bool, "noProof"?: bool}"#),
        read("review.language.preferred", "Set as Default Language", "File › Options › Language", act::preferred_language)
            .params(r#"{"lang": BCP 47 language tag}"#),
        read("review.showMarkup", "Choose visible changes", "Review › Tracking", markup),
        read("review.editor", "Review writing", "Home › Editor", |s, v| s.run("review.spelling", v)),
        read("select.similar", "Select Text That Shares the Formatting", "Home › Editing › Select", act::select_similar)
            .params("{} → {runs, ranges} (up to 500 selections)"),
        read("select.extend", "Extend Selection", "Editing › Selection", extend).key("F8"),
        C::new("design.effects", "Theme effects", "Design › Document Formatting", effect),
        read("view.immersive", "Open immersive reading", "View › Immersive", |s, _| {
            s.view.read_mode = !s.view.read_mode;
            Ok(json!({"value":s.view.read_mode}))
        }),
        read("view.vertical", "Scroll pages vertically", MOVEMENT, |s, _| movement(s, false)),
        read("view.sideToSide", "Scroll horizontally by page", MOVEMENT, |s, _| movement(s, true)),
    ]
}
