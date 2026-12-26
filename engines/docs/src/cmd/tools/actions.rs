use std::collections::HashSet;

use serde_json::Map;
use skaf_docs_model::{Block, Blocks, BuildingBlock, CharProps, edit::Fragment, table::MAX_COLS};

use crate::cmd::{delete_selection, sel_result};
use crate::{CmdError, CmdResult, Selection, Session, p};
use crate::{
    Registry, RibbonLayout,
    cmd::{
        insert::MAX_TABLE_ROWS,
        mailings::{CsvLimits, MAX_TEXT_BYTES, parse_csv},
    },
    keymap::{AssignError, Binding, Chord, registry_keymap},
};
use serde_json::{Value, json};
use skaf_docs_model::{Document, Pos, StoryRef};
use std::sync::Arc;

fn language_tag(raw: &str) -> Result<String, CmdError> {
    skaf_docs_proof::lang::normalize_tag(raw)
        .ok_or_else(|| CmdError::Params(format!("`lang` must be a language tag such as pl-PL or en-US, not {raw:?}")))
}

/// Choose the proofing language that new documents inherit.
pub(super) fn preferred_language(s: &mut Session, args: &Value) -> CmdResult {
    let tag = language_tag(p::str(args, "lang").ok_or_else(|| CmdError::Params("Specify a language in `lang`.".into()))?)?;
    s.prefs.default_language = Some(tag.clone());
    Ok(json!({"preferred": tag}))
}

pub(super) fn language(s: &mut Session, args: &Value) -> CmdResult {
    let whole = if let Some(scope) = args.get("scope").filter(|v| !v.is_null()) {
        match scope.as_str() {
            Some("document") => true,
            Some("selection") => false,
            _ => return Err(CmdError::Params(format!("`scope` must be \"selection\" or \"document\", not {scope}"))),
        }
    } else {
        false
    };
    if let Some(mode) = s.doc.settings.protection.as_deref().filter(|_| whole) {
        return Err(CmdError::Disabled(format!("To change the document proofing language, first stop protection ({mode}).")));
    }

    let mut lang = p::str(args, "lang").map(language_tag).transpose()?;
    let no_proof = p::bool(args, "noProof");
    let detect = p::bool(args, "detect");
    if let Some(detect) = detect {
        s.prefs.detect_language = detect;
    }
    let make_default = p::bool(args, "default") == Some(true);
    if make_default {
        let language = lang.as_ref().ok_or_else(|| CmdError::Params("Set `lang` when setting `default`.".into()))?;
        let style_book = Arc::make_mut(&mut s.doc.styles);
        style_book.default_chr.lang = Some(language.clone());
        if let Some(normal) = style_book.styles.iter_mut().find(|style| style.id == "Normal")
            && normal.chr.lang.is_some()
        {
            normal.chr.lang = Some(language.clone());
        }
    }
    if lang.is_none() && no_proof.is_none() {
        if detect.is_some() {
            return Ok(json!({"detect": s.prefs.detect_language}));
        }
        lang = Some("en-US".into());
    }
    let format = |props: &mut CharProps| {
        if let Some(tag) = lang.as_ref() {
            props.lang = Some(tag.clone());
        }
        if let Some(state) = no_proof {
            props.no_proof = Some(state);
        }
    };
    let output = if whole { format_all_stories(s, &format)? } else { crate::cmd::format::apply(s, &format)? };
    if make_default {
        s.prefs.default_language = lang;
    }
    Ok(output)
}

fn format_all_stories(s: &mut Session, change: &dyn Fn(&mut CharProps)) -> CmdResult {
    let parts: Vec<_> = s.doc.parts.keys().copied().collect();
    for story in [StoryRef::Body].into_iter().chain(parts.into_iter().map(StoryRef::part)) {
        for path in s.doc.para_paths(story) {
            let para = s.doc.para_mut(story, &path)?;
            para.format(0, para.len(), change)?;
            change(&mut para.mark);
            para.touch();
        }
    }
    let tracking = s.doc.settings.track_changes && s.prefs.markup.track_formatting;
    if !tracking {
        for entry in &mut s.doc.glossary {
            format_glossary(&mut entry.blocks, skaf_docs_model::PARA_WALK_DEPTH, change);
        }
    }
    if let Some(pending) = &mut s.pending {
        change(pending);
    }
    let mut result = sel_result(s)?;
    if let Value::Object(ref mut info) = result {
        info.insert("scope".into(), json!("document"));
        if tracking {
            info.insert("glossarySkipped".into(), Value::Bool(true));
        }
    }
    Ok(result)
}

fn format_glossary(blocks: &mut Blocks, depth: usize, change: &dyn Fn(&mut CharProps)) {
    for block in blocks {
        match Arc::make_mut(block) {
            Block::Text(para) => {
                let _ = para.format(0, para.len(), change);
                change(&mut para.mark);
                para.touch();
            }
            Block::Grid(table) if depth > 0 => {
                for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                    format_glossary(&mut cell.blocks, depth - 1, change);
                }
            }
            Block::Grid(_) => {}
        }
    }
}

pub(super) fn macros(s: &mut Session, args: &Value) -> CmdResult {
    if let Some(definition) = args.get("define") {
        let name = p::str(definition, "name").unwrap_or("Macro");
        let mut steps = Vec::new();
        for step in definition.get("steps").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = p::str(step, "command") {
                let params = step.get("params").cloned().unwrap_or_else(|| Value::Object(Map::new()));
                steps.push((id.to_owned(), params));
            }
        }
        s.macros.insert(name.into(), steps);
    }
    if let Some(name) = p::str(args, "delete") {
        s.macros.remove(name);
    }
    if let Some(name) = p::str(args, "run") {
        let saved = s.macros.get(name).ok_or_else(|| CmdError::Params(format!("no macro `{name}`")))?;
        let count = saved.len();
        let steps: Vec<_> = saved.iter().take(10_000).filter(|(id, _)| id != "tools.macros").cloned().collect();
        for (command, params) in steps {
            s.run(&command, &params)?;
        }
        return Ok(json!({"ran": name, "steps": count}));
    }

    let list = s
        .macros
        .iter()
        .map(|(name, steps)| {
            let commands = Value::Array(steps.iter().map(|(id, params)| json!({"command": id, "params": params})).collect());
            (name.clone(), commands)
        })
        .collect();
    Ok(Value::Object(list))
}

fn glossary_entry(doc: &Document, name: &str, gallery: &str) -> Option<usize> {
    let mut first = None;
    for (index, entry) in doc.glossary.iter().enumerate() {
        if entry.name == name {
            if entry.gallery == gallery {
                return Some(index);
            }
            first.get_or_insert(index);
        }
    }
    first
}

fn save_building_block(s: &mut Session, name: &str, gallery: &str, persistent: bool) -> Result<(), CmdError> {
    let (start, end) = s.sel.ordered();
    if start == end {
        return Err(CmdError::Params("Select content before saving it.".into()));
    }
    if persistent && name.trim().is_empty() {
        return Err(CmdError::Params("Name the building block before saving it.".into()));
    }
    let mut fragment = s.doc.copy_range(&start, &end);
    if !persistent {
        fragment.record_radio_origin(s.document_id());
        s.building_blocks.insert(name.into(), fragment);
    } else {
        let blocks = fragment.blocks.into_iter().map(Arc::new).collect();
        if let Some(entry) = s.doc.glossary.iter_mut().find(|item| item.name == name && item.gallery == gallery) {
            entry.blocks = blocks;
        } else {
            s.doc.glossary.push(BuildingBlock {
                name: name.into(),
                gallery: gallery.into(),
                category: "General".into(),
                blocks,
                ..BuildingBlock::default()
            });
        }
    }
    Ok(())
}

fn building_block(s: &Session, name: &str, gallery: &str) -> Result<Fragment, CmdError> {
    if let Some(saved) = s.building_blocks.get(name) {
        let mut fragment = saved.clone();
        s.remap_pasted_radio_forms(&mut fragment)?;
        return Ok(fragment);
    }
    let index = glossary_entry(&s.doc, name, gallery).ok_or_else(|| CmdError::Params(format!("The Quick Part named `{name}` was not found.")))?;
    let blocks: Vec<_> = s.doc.glossary[index].blocks.iter().map(|b| b.as_ref().clone()).collect();
    let media = s.doc.media_of_blocks(&blocks);
    Ok(Fragment::new(blocks, Default::default(), media))
}

pub(super) fn quick_parts(s: &mut Session, args: &Value, gallery: &str) -> CmdResult {
    let persistent = p::str(args, "in") == Some("document");
    if let Some(name) = p::str(args, "save") {
        save_building_block(s, name, gallery, persistent)?;
    }
    if let Some(name) = p::str(args, "delete") {
        let deleted = !persistent && s.building_blocks.remove(name).is_some();
        if !deleted && let Some(index) = glossary_entry(&s.doc, name, gallery) {
            s.doc.glossary.remove(index);
        }
    }
    if let Some(name) = p::str(args, "insert") {
        let fragment = building_block(s, name, gallery)?;
        let target = delete_selection(s)?;
        s.sel = Selection::caret(s.doc.insert_fragment(&target, &fragment)?);
    }
    let mut all_names: Vec<&str> = s.building_blocks.keys().map(String::as_str).collect();
    let mut listed: HashSet<_> = all_names.iter().copied().collect();
    let mut document = Vec::new();
    for entry in s.doc.glossary.iter().filter(|item| item.gallery == gallery) {
        document.push(entry.name.as_str());
        if listed.insert(&entry.name) {
            all_names.push(&entry.name);
        }
    }
    Ok(json!({"parts": all_names, "document": document}))
}

pub(super) fn hf_nav(s: &mut Session, direction: i32) -> CmdResult {
    let StoryRef(Some(current)) = s.sel.drag.end.story else {
        return Err(CmdError::Disabled("Open a header or footer for editing.".into()));
    };
    let mut found = HashSet::new();
    let mut destinations = Vec::new();
    for (_, section) in s.doc.sections() {
        let h = &section.headers;
        let f = &section.footers;
        destinations.extend([h.default, h.first, h.even, f.default, f.first, f.even].into_iter().flatten().filter(|id| found.insert(*id)));
    }
    let next = if destinations.is_empty() {
        current
    } else {
        let position = destinations.iter().position(|&id| id == current).unwrap_or(0);
        let offset = (position as i64 + i64::from(direction)).rem_euclid(destinations.len() as i64);
        destinations[offset as usize]
    };
    s.sel = Selection::caret(s.doc.start_of(StoryRef::part(next)));
    sel_result(s)
}

pub(super) fn select_similar(s: &mut Session, _: &Value) -> CmdResult {
    const RETURN_LIMIT: usize = 500;
    let start = s.sel.ordered().0;
    let desired = s.doc.para_at(&start).map(|paragraph| paragraph.props_of_char(start.off).clone()).unwrap_or_default();
    let mut runs = 0;
    let mut samples = Vec::new();
    for path in s.doc.para_paths(start.story) {
        if let Some(para) = s.doc.para(start.story, &path) {
            for (range, _) in para.run_ranges().filter(|(_, style)| **style == desired) {
                runs += 1;
                if samples.len() < RETURN_LIMIT {
                    let position = |off| Pos::new(start.story, path.clone(), off);
                    samples.push(Selection::new(position(range.start), position(range.end)));
                }
            }
        }
    }
    if let Some(first) = samples.first().cloned() {
        s.sel = first;
        s.column = None;
        s.column_mode = false;
        s.pending = None;
    }
    if runs > 1 {
        s.status = format!("The first of {runs} runs with similar formatting is now selected.");
    }
    Ok(json!({"runs": runs, "ranges": samples, "truncated": runs > RETURN_LIMIT}))
}

fn invalid_shortcut(text: &str) -> CmdError {
    CmdError::Params(format!("`{text}` isn't a key (e.g. Mod+Shift+K, Alt+F7, F2)"))
}

fn shortcut_pair(args: &Value) -> Result<(&str, Binding), CmdError> {
    let key = p::req_str(args, "key")?;
    let binding = Binding::parse(key).map_err(|_| invalid_shortcut(key))?;
    Ok((p::req_str(args, "command")?, binding))
}

pub(super) fn customize_keyboard(s: &mut Session, args: &Value) -> CmdResult {
    let mut map = registry_keymap(&s.registry, s.keymap());
    let mut response = Map::new();
    let changes = (|| -> Result<(), CmdError> {
        if p::bool(args, "reset") == Some(true) {
            map.reset_all();
        }
        if let Some(assignment) = args.get("assign") {
            let (id, key) = shortcut_pair(assignment)?;
            let replaced = map.assign(id, key).map_err(|err| {
                let detail = match err {
                    AssignError::UnknownCommand => format!("unknown command `{id}`"),
                    other => other.to_string(),
                };
                CmdError::Params(detail)
            })?;
            response.insert("replaced".into(), json!(replaced));
        }
        if let Some(removal) = args.get("remove") {
            let (id, key) = shortcut_pair(removal)?;
            response.insert("removed".into(), Value::Bool(map.remove(id, &key)));
        }
        if let Some(id) = p::str(args, "command") {
            if s.registry.get(id).is_none() {
                return Err(CmdError::Params(format!("The command `{id}` was not found.")));
            }
            let keys: Vec<_> = map.bindings(id).iter().map(Binding::text).collect();
            response.insert("keys".into(), json!(keys));
        }
        if let Some(key) = p::str(args, "key") {
            let chord = Chord::parse(key).map_err(|_| invalid_shortcut(key))?;
            response.insert("assignedTo".into(), json!(map.holder(&chord)));
            response.insert("key".into(), json!(chord.portable()));
        }
        Ok(())
    })();
    *s.keymap_mut() = map.into_overrides();
    changes?;
    if response.is_empty() && p::bool(args, "reset") != Some(true) {
        s.push_ui_request(json!({"open":"customizeKeyboard"}));
    }
    response.insert("custom".into(), json!(s.keymap()));
    Ok(Value::Object(response))
}

/// Add word boundaries to dispatch IDs so a query can use either the exact
/// identifier or the words a person would use to describe it.
fn command_words(id: &str) -> String {
    let mut words = String::with_capacity(id.len());
    let mut lower = false;
    for ch in id.chars() {
        if !ch.is_alphanumeric() {
            words.push(' ');
        } else {
            if lower && ch.is_uppercase() {
                words.push(' ');
            }
            words.extend(ch.to_lowercase());
        }
        lower = ch.is_lowercase();
    }
    words
}

/// Common editing terms and their equivalents in the command vocabulary.
fn command_synonyms(word: &str) -> &'static [&'static str] {
    const WORDS: &[&[&str]] = &[
        &["add", "create", "insert", "new", "start"],
        &["change", "choose", "configure", "set", "switch"],
        &["clear", "delete", "erase", "remove"],
        &["back", "earlier", "left", "previous"],
        &["forward", "later", "next", "right"],
        &["digit", "number", "numeral"],
        &["equation", "formula", "math"],
        &["font", "text", "typeface"],
        &["format", "formatting", "style", "styling"],
        &["image", "photo", "picture"],
        &["ink", "pen", "stroke"],
        &["align", "justify", "justification"],
        &["decrease", "reduce", "shrink"],
        &["enlarge", "grow", "increase"],
        &["annotate", "comment", "note"],
        &["collection", "gallery", "library", "preset"],
        &["audit", "check", "inspect", "inspection"],
    ];
    WORDS.iter().copied().find(|set| set.contains(&word)).unwrap_or_default()
}

fn command_topic(id: &str) -> &str {
    if id.starts_with("developer.") {
        return "form content control";
    }
    match id {
        "format.growFont" | "format.shrinkFont" => "size",
        "file.versions" => "history revisions",
        "file.listTemplates" => "personal templates",
        "styles.setDefault" => "template documents",
        "tools.autocorrect" => "typing options",
        "review.newComment" => "selection annotation",
        "para.widowControl" => "isolated lines orphan",
        "hf.next" | "hf.previous" => "section",
        _ => "",
    }
}

#[derive(Clone, Copy)]
enum MatchQuality {
    Literal,
    Related,
}

fn command_match(command: &crate::CommandSpec, terms: &HashSet<&str>) -> Option<MatchQuality> {
    let fields = [command.label, command.location, command.id].map(str::to_lowercase);
    let literal = |term: &str| fields.iter().any(|field| field.contains(term));
    if terms.iter().all(|term| literal(term)) {
        return Some(MatchQuality::Literal);
    }
    let identifier = command_words(command.id);
    let topic = command_topic(command.id);
    let contains = |term: &str| literal(term) || identifier.contains(term) || topic.contains(term);
    terms
        .iter()
        .all(|&term| {
            contains(term)
                || term.strip_suffix('s').is_some_and(|singular| singular.len() >= 3 && contains(singular))
                || command_synonyms(term).iter().any(|synonym| contains(synonym))
        })
        .then_some(MatchQuality::Related)
}

pub(super) fn search_commands(s: &mut Session, args: &Value) -> CmdResult {
    let Some(query) = p::str(args, "query") else {
        s.push_ui_request(json!({"open":"commands"}));
        return Ok(json!({"matches":[]}));
    };
    let query = query.trim().to_lowercase();
    let terms: HashSet<_> = query.split_whitespace().collect();
    let (mut exact, mut related) = (Vec::new(), Vec::new());
    if !terms.is_empty() {
        for command in s.registry.all() {
            match command_match(command, &terms) {
                Some(MatchQuality::Literal) => exact.push(command),
                Some(MatchQuality::Related) if related.len() < 50 => related.push(command),
                _ => {}
            }
            if exact.len() == 50 {
                break;
            }
        }
    }
    let matches: Vec<_> = exact
        .into_iter()
        .chain(related)
        .take(50)
        .map(|command| json!({"id":command.id,"label":command.label,"location":command.location,"shortcut":command.shortcut}))
        .collect();
    Ok(json!({"matches": matches}))
}

fn movement(args: &Value) -> Result<i64, CmdError> {
    args.get("by").and_then(Value::as_i64).ok_or_else(|| CmdError::Params("Provide a whole number such as -1 or 1 for `by`.".into()))
}

fn update_ribbon(layout: &mut RibbonLayout, registry: &Registry, args: &Value, answer: &mut Map<String, Value>) -> Result<(), CmdError> {
    let invalid = CmdError::Params;
    if let Some(replacement) = args.get("layout") {
        let mut next = RibbonLayout::from_value(replacement);
        next.retain_known(registry);
        *layout = next;
    }
    if let Some(reset) = args.get("reset") {
        match reset {
            Value::Bool(true) => *layout = RibbonLayout::default(),
            Value::String(which) if which == "ribbon" => layout.reset_ribbon(),
            Value::String(which) if which == "qat" => layout.reset_qat(),
            _ => return Err(invalid("`reset` is true, \"ribbon\" or \"qat\"".into())),
        }
    }
    if let Some(tab) = p::str(args, "hide") {
        layout.set_hidden(tab, true).map_err(invalid)?;
    }
    if let Some(tab) = p::str(args, "show") {
        layout.set_hidden(tab, false).map_err(invalid)?;
    }
    if let Some(create) = args.get("newTab") {
        let tab = layout.new_tab(p::str(create, "name"), p::str(create, "after")).map_err(invalid)?;
        answer.insert("tab".into(), json!(tab));
    }
    if let Some(create) = args.get("newGroup") {
        let group = layout.new_group(p::req_str(create, "tab")?, p::str(create, "name")).map_err(invalid)?;
        answer.insert("group".into(), json!(group));
    }
    if let Some(add) = args.get("add") {
        let added = layout
            .add(registry, p::req_str(add, "tab")?, p::req_str(add, "group")?, p::req_str(add, "command")?, p::str(add, "after"))
            .map_err(invalid)?;
        answer.insert("added".into(), json!(added));
    }
    if let Some(remove) = args.get("remove") {
        layout.remove(p::req_str(remove, "tab")?, p::str(remove, "group"), p::str(remove, "command")).map_err(invalid)?;
    }
    if let Some(rename) = args.get("rename") {
        let name = layout.rename(p::req_str(rename, "tab")?, p::str(rename, "group"), p::req_str(rename, "to")?).map_err(invalid)?;
        answer.insert("name".into(), json!(name));
    }
    if let Some(mv) = args.get("move") {
        layout.move_by(p::req_str(mv, "tab")?, p::str(mv, "group"), p::str(mv, "command"), movement(mv)?).map_err(invalid)?;
    }
    if let Some(id) = p::str(args, "qatAdd") {
        answer.insert("added".into(), json!(layout.qat_add(registry, id, None).map_err(invalid)?));
    }
    if let Some(id) = p::str(args, "qatRemove") {
        answer.insert("removed".into(), json!(layout.qat_remove(id)));
    }
    if let Some(mv) = args.get("qatMove") {
        layout.qat_move(p::req_str(mv, "command")?, movement(mv)?).map_err(invalid)?;
    }
    Ok(())
}

pub(super) fn customize_ribbon(s: &mut Session, args: &Value) -> CmdResult {
    let open = !["layout", "reset", "newTab", "newGroup", "add", "remove", "rename", "move", "qatMove"].iter().any(|key| args.get(key).is_some())
        && !["hide", "show", "qatAdd", "qatRemove"].iter().any(|key| p::str(args, key).is_some());
    let mut answer = Map::new();
    update_ribbon(&mut s.ribbon, &s.registry, args, &mut answer)?;
    answer.insert("tabs".into(), json!(s.ribbon.tabs().as_ref()));
    answer.insert("qat".into(), json!(s.ribbon.qat()));
    if open {
        s.push_ui_request(json!({"open":"customizeRibbon"}));
    }
    Ok(Value::Object(answer))
}

pub(super) fn spreadsheet_rows(args: &Value) -> Result<Vec<Vec<String>>, CmdError> {
    if let Some(input) = args.get("values") {
        let data = input.as_array().ok_or_else(|| CmdError::Params("Put the rows in an array named `values`.".into()))?;
        if !(1..=MAX_TABLE_ROWS).contains(&data.len()) {
            return Err(CmdError::Params(format!("`values` needs 1 to {MAX_TABLE_ROWS} rows")));
        }
        let mut width = None;
        return data
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let label = format!("`values` row {}", index + 1);
                let cells = row.as_array().ok_or_else(|| CmdError::Params(format!("{label} is not an array")))?;
                let len = cells.len();
                if !(1..=MAX_COLS).contains(&len) {
                    return Err(CmdError::Params(format!("{label} needs 1 to {MAX_COLS} cells")));
                }
                let first = *width.get_or_insert(len);
                if len != first {
                    return Err(CmdError::Params(format!("{label} has {len} cells, row 1 has {first}")));
                }
                cells
                    .iter()
                    .map(|cell| match cell {
                        Value::Null => Ok(String::new()),
                        Value::String(text) => Ok(text.clone()),
                        Value::Bool(flag) => Ok(flag.to_string()),
                        Value::Number(number) => Ok(number.to_string()),
                        _ => Err(CmdError::Params(format!("{label} holds a cell that is not text, a number, a boolean or null"))),
                    })
                    .collect()
            })
            .collect();
    }

    let limits = CsvLimits::new(MAX_COLS, MAX_TABLE_ROWS * MAX_COLS, MAX_TEXT_BYTES);
    let input = p::str(args, "csv").unwrap_or("A,B,C\n1,2,3\n4,5,6");
    match parse_csv(input, &limits) {
        Ok(rows) if rows.len() <= MAX_TABLE_ROWS => Ok(rows),
        Ok(_) => Err(CmdError::Failed(format!("Limit the table to {MAX_TABLE_ROWS} rows."))),
        Err(err) => Err(CmdError::Failed(format!("{err}; a table holds at most {MAX_TABLE_ROWS} rows of {MAX_COLS} columns"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreadsheet_inputs_share_the_cell_contract_and_keep_csv_fallback_explicit() {
        let rows = spreadsheet_rows(&json!({"values":[[true, 42, null, "literal"],[false, 3, "", "4"]]})).unwrap();
        assert_eq!(rows, [["true", "42", "", "literal"], ["false", "3", "", "4"]]);
        assert_eq!(spreadsheet_rows(&json!({"csv":"Name,Area\n\"Lake, South\",41"})).unwrap(), [["Name", "Area"], ["Lake, South", "41"]]);
        assert!(matches!(spreadsheet_rows(&json!({"values":null,"csv":"ignore,me"})), Err(CmdError::Params(_))));
        let wrong = spreadsheet_rows(&json!({"values":[["a","b"],["c"]]})).unwrap_err();
        assert!(wrong.to_string().contains("row 2 has 1 cells, row 1 has 2"));
    }

    #[test]
    fn command_search_and_ribbon_preferences_distinguish_queries_from_dialog_requests() {
        let mut session = Session::new(Document::new());
        let search = search_commands(&mut session, &json!({"query":"home italic"})).unwrap();
        assert!(search["matches"].as_array().unwrap().iter().any(|entry| entry["id"] == "format.italic"));
        assert!(session.ui_requests.is_empty());

        customize_ribbon(&mut session, &json!({"qatAdd":"format.italic"})).unwrap();
        assert!(session.ribbon.qat().contains(&"format.italic"));
        assert!(customize_ribbon(&mut session, &json!({"reset":"qat","rename":{"tab":"invalid"}})).is_err());
        assert!(!session.ribbon.qat().contains(&"format.italic"));
        assert!(session.ui_requests.is_empty());
        search_commands(&mut session, &json!({})).unwrap();
        customize_ribbon(&mut session, &json!({})).unwrap();
        assert_eq!(session.ui_requests, [json!({"open":"commands"}), json!({"open":"customizeRibbon"})]);
    }

    #[test]
    fn command_search_keeps_prior_editing_terms_and_reports_current_captions() {
        let mut session = Session::new(Document::from_text("Paper lantern"));
        for (query, expected) in [
            ("version history", "file.versions"),
            ("ink replay", "draw.replay"),
            ("font size decrease", "format.shrinkFont"),
            ("check box content control", "developer.checkBox"),
            ("annotation note", "review.newComment"),
            ("arrange.bringForward", "arrange.bringForward"),
        ] {
            let report = search_commands(&mut session, &json!({"query":query})).unwrap();
            let matches = report["matches"].as_array().unwrap();
            assert!(matches.len() <= 50);
            let item = matches.iter().find(|item| item["id"] == expected).unwrap_or_else(|| panic!("{query}: {report}"));
            assert_eq!(item["label"], session.registry.get(expected).unwrap().label);
        }
        session.run("caret.docEnd", &json!({})).unwrap();
        session.run("text.newParagraph", &json!({})).unwrap();
        let info = search_commands(&mut session, &json!({"query":"new paragraph"})).unwrap();
        let command = info["matches"].as_array().unwrap().iter().find(|item| item["id"] == "text.newParagraph").unwrap();
        assert_eq!(session.undo_label(), command["label"].as_str());
    }
}
