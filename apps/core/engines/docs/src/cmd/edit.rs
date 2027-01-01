//! Edit commands and retained clipboard data. Search plans own the expensive
//! per-query state, while navigation and editing have separate lifetimes.
use super::{find_pattern, pos_json, sel_result};
use crate::{CmdError, CmdResult, CommandSpec as Spec, Selection, Session, p};
use serde_json::{Value, json};
use document::{
    Pos, StoryRef,
    edit::Fragment,
    props::{CharProps, ParaProps},
};
mod search;
use search::SearchPlan;
pub(crate) use search::{Found, search, search_full};

pub const LINKED_CLIPBOARD_LOCATION: &str = "Home › Clipboard";
const HISTORY: &str = "Quick Access Toolbar";
const PANE: &str = "Home › Clipboard › Clipboard Pane";
const PASTE: &str = "Home › Clipboard › Paste";
const HOME: &str = "Home › Editing";
const FIND: &str = "Home › Editing › Find";
const INPUT: &str = r#"Supply clipboard data as "text", "html" or "rtf". The optional "privateClipboard" switch is a boolean."#;
const ITEM: &str = r#"{"index": n (newest item is 0)}"#;
const NEXT: &str = r#"Optionally set the search "text" and the boolean switches "matchCase", "wholeWord" and "regex"."#;
const FORMAT_KEYS: &str = "Mod+Shift+C";
const WEB_KEYS: &str = "Mod+Alt+Shift+C / Mod+Shift+C";

fn history(s: &mut Session, redo: bool, count: Option<u64>) -> CmdResult {
    if count == Some(0) {
        return Err(CmdError::Params("Supply a positive `count`.".into()));
    }
    if s.step_lifts_protection(redo) {
        let id = match (redo, count) {
            (true, _) => "redo",
            (_, Some(_)) => "undoTo",
            _ => "undo",
        };
        return Err(CmdError::Disabled(format!("edit.{id}: use Stop Protection to lift the document's protection")));
    }
    if let Some(limit) = count {
        let steps = s.undo_depth().min(usize::try_from(limit).unwrap_or(usize::MAX));
        let done = s.undo_steps(steps);
        let mut reply = sel_result(s)?;
        reply["undone"] = json!(done);
        reply["depth"] = json!(s.undo_depth());
        return Ok(reply);
    }
    if redo {
        s.redo();
    } else {
        s.undo();
    }
    sel_result(s)
}

fn open_dialog(s: &mut Session, v: &Value) -> CmdResult {
    let tab = p::str(v, "tab").unwrap_or("replace");
    if !["replace", "goto", "find"].contains(&tab) {
        return Err(CmdError::Params(format!("`tab` is find, replace or goto, not `{tab}`")));
    }
    let request = json!({"open":tab});
    s.push_ui_request(request.clone());
    Ok(request)
}

pub fn specs() -> Vec<Spec> {
    let selection = |s: &Session| (s.sel.is_collapsed() && s.cell_range().is_none()).then_some("nothing is selected");
    let occupied = |s: &Session| s.clip_history.is_empty().then_some("The Clipboard pane has no copied items.");
    let clipboard = LINKED_CLIPBOARD_LOCATION;
    vec![
        Spec::new("edit.undo","Undo edit",HISTORY,|s,_|history(s,false,None)).pure().key("Mod+Z"),
        Spec::new("edit.undoTo","Undo Actions",HISTORY,|s,v|{
            let n=p::u64(v,"count").ok_or_else(||CmdError::Params("`count` (whole number, 1 or more) is required".into()))?;
            history(s,false,Some(n))
        }).pure().when(|s|(!s.can_undo()).then_some("No changes are available to undo.")).params(r#"{"count": n} Reverse up to n actions, starting with the most recent. Use a positive integer."#),
        Spec::new("edit.undoHistory","Undo History",HISTORY,|s,_|Ok(json!({"depth":s.undo_depth(),"undo":s.undo_history(),"redo":s.redo_label()}))).pure(),
        Spec::new("edit.redo","Redo edit",HISTORY,|s,_|history(s,true,None)).pure().key("Mod+Y / Mod+Shift+Z"),
        Spec::new("edit.cut","Cut selection",clipboard,|s,_|transfer(s,true)).when(selection).key("Mod+X"),
        Spec::new("edit.copy","Copy selection",clipboard,|s,_|transfer(s,false)).when(selection).pure().key("Mod+C / Mod+Insert"),
        Spec::new("edit.spike","Collect cut text","Editing",collect_spike).when(|s|s.sel.is_collapsed().then_some("nothing is selected")).key("Mod+F3"),
        Spec::new("edit.insertSpike","Insert collected cuts","Editing",consume_spike).when(|s|match (s.math.is_some(),s.building_blocks.contains_key(SPIKE)){
            (true,_)=>Some("Move the caret outside the equation first."),(_,false)=>Some("the Spike is empty"),_=>None
        }).key("Mod+Shift+F3"),
        Spec::new("edit.paste","Paste clipboard",clipboard,|s,v|paste_input(s,v,Placement::Auto)).params(INPUT).key("Mod+V / Shift+Insert"),
        Spec::new("edit.pasteNestedTable","Paste as Nested Table",PASTE,|s,v|paste_input(s,v,Placement::Nested))
            .params(r#"{"text"?: string, "html"?: string, "rtf"?: string, "privateClipboard"?: bool} Place a copied table inside the active cell."#),
        Spec::new("edit.pasteText","Paste: Keep Text Only",PASTE,plain_paste).key("Mod+Shift+Alt+V").params(r#"{"text"?: string}"#),
        Spec::new("edit.pasteMerge","Paste: Merge Formatting",PASTE,|s,v|paste_input(s,v,Placement::Merge)).params(INPUT),
        Spec::new("edit.clipboardPane","Open clipboard history",clipboard,|s,v|{
            let pane=&mut s.view.clipboard_pane;
            *pane=p::bool(v,"value").unwrap_or(!*pane);
            Ok(json!({"count":s.clip_history.len(),"value":*pane}))
        }).pure().params(r#"{"value"?: bool}"#),
        Spec::new("edit.clipboardItems","Clipboard Items",PANE,|s,_|Ok(s.clip_history.describe())).pure(),
        Spec::new("edit.pasteClipboardItem","Paste Clipboard Item",PANE,|s,v|paste_saved(s,Some(s.clip_history.index(v)?))).when(occupied).params(ITEM),
        Spec::new("edit.pasteAllClipboard","Paste All",PANE,|s,_|paste_saved(s,None)).when(occupied),
        Spec::new("edit.deleteClipboardItem","Delete Clipboard Item",PANE,|s,v|{
            let idx=s.clip_history.index(v)?;
            s.clip_history.entries.remove(idx);
            Ok(s.clip_history.describe())
        }).pure().when(occupied).params(ITEM),
        Spec::new("edit.clearClipboard","Clear All",PANE,|s,_|{s.clip_history.entries.clear();Ok(json!([]))}).pure(),
        Spec::new("edit.find","Find in document",HOME,|s,v|find(s,v,false)).pure().key("Mod+F")
            .params(r#"{"text": string, "matchCase"?: bool, "wholeWord"?: bool, "matchPrefix"?: bool, "matchSuffix"?: bool, "ignorePunct"?: bool, "ignoreSpace"?: bool, "wildcards"?: bool, "special"?: bool, "regex"?: bool} Set special to false for literal ^p and ^t."#),
        Spec::new("edit.advancedFind","Find by options",FIND,|s,v|find(s,v,true)).pure()
            .params(r#"{"text"?: string, "in"?: "main|selection", "highlight"?: bool, …edit.find options}"#),
        Spec::new("edit.findNext","Next match",FIND,|s,v|browse(s,v,true)).params(NEXT).pure().key("Mod+G / F3 / Shift+F4 / Mod+PageDown"),
        Spec::new("edit.findPrevious","Previous match",FIND,|s,v|browse(s,v,false)).params(NEXT).pure().key(super::mac_or("Mod+Shift+G / Mod+PageUp","Mod+PageUp")),
        Spec::new("edit.replace","Find and replace",HOME,replace).params(r#"{"text": string, "with": string, …edit.replaceAll options} Change a selected match, then advance. If the selection does not match, only advance. Returns {"replaced": 0 | 1, "remaining": n, "selected": {start, end} | null}."#),
        Spec::new("edit.findReplace","Find and Replace",HOME,open_dialog).pure().key(super::mac_or("Mod+H / Ctrl+H","Mod+H")).params(r#"{"tab"?: "find|replace|goto"} The default tab is replace."#),
        Spec::new("edit.replaceAll","Replace all matches","Home › Editing › Replace",replace_all)
            .params(r#"{"text": string, "with": string, …edit.find options} Change all displayed stories, including headers, footers, notes and text boxes. Use ^p for a paragraph, ^t for a tab, ^& for the match, ^c for clipboard text and \\1 for wildcard groups. Regex accepts $1, ${n}, ${name}, $0, $$, \\1, \\n and \\t. Smart quotes follow the preceding text and preserve existing curly pairs. Use ^034 or ^039 for straight quotes. Regex and literal modes leave quotes as typed."#),
        Spec::new("edit.goto","Jump to location",FIND,goto).pure().key("Mod+Alt+G / F5")
            .params(r#"{"page"?: n, "pageBy"?: int, "paragraph"?: n, "bookmark"?: string} Use negative pageBy to move back. Omit all fields to open Go To."#),
        Spec::new("edit.goBack","Return to last edit","Navigation",|s,_|{
            let Some(pos)=s.go_back() else{return Err(CmdError::Failed("The document has no earlier edit position.".into()))};
            s.goal_x=None;s.sel=Selection::caret(pos);sel_result(s)
        }).pure().key("Shift+F5 / Mod+Alt+Z"),
        Spec::new("edit.formatPainter","Paint formatting",clipboard,painter).pure().params(r#"{"sticky"?: bool}"#),
        Spec::new("edit.copyFormat","Copy text styling",clipboard,|s,_|{pick(s,BrushMode::Clipboard);sel_result(s)}).pure().key(if cfg!(target_arch="wasm32"){WEB_KEYS}else{FORMAT_KEYS}),
        Spec::new("edit.pasteFormat","Apply copied styling",clipboard,apply_format).key("Mod+Shift+V")
    ]
}

const SPIKE: &str = "Spike";
pub const CLIP_MAX_ITEMS: usize = 24;
const MIB: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ClipItem {
    pub text: String,
    pub fragment: Fragment,
    weight: usize,
}
impl ClipItem {
    pub fn preview(&self) -> String {
        let mut summary = String::new();
        let mut spacing = false;
        let mut width = 0;
        for ch in self.text.chars() {
            if ch.is_whitespace() || ch == document::para::OBJ {
                spacing = width != 0;
                continue;
            }
            if spacing {
                summary.push(' ');
                width += 1;
                spacing = false
            }
            if width >= 120 {
                summary.push('…');
                break;
            }
            summary.push(ch);
            width += 1;
        }
        summary
    }
}

#[derive(Default, Clone, Debug)]
pub struct ClipHistory {
    entries: Vec<ClipItem>,
}
impl ClipHistory {
    pub fn items(&self) -> &[ClipItem] {
        self.entries.as_slice()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn push(&mut self, fragment: &Fragment, text: &str) {
        if fragment.blocks.is_empty() || text.len() > 2 * MIB {
            return;
        }
        // Charge for both the editable text and its plain-text copy. Evict
        // old entries before cloning the incoming fragment.
        let units = fragment.parts.len().saturating_add(fragment.blocks.len()).saturating_add(1 + text.bytes().filter(|b| *b == b'\n').count());
        let weight = fragment.media.values().fold(units.saturating_mul(256).saturating_add(2 * text.len()), |n, asset| n.saturating_add(asset.len()));
        if weight > 4 * MIB || self.entries.first().is_some_and(|item| item.text == text && &item.fragment == fragment) {
            return;
        }
        let mut available = 24 * MIB - weight;
        let retain = self
            .entries
            .iter()
            .take(CLIP_MAX_ITEMS - 1)
            .take_while(|item| {
                if let Some(left) = available.checked_sub(item.weight) {
                    available = left;
                    true
                } else {
                    false
                }
            })
            .count();
        self.entries.truncate(retain);
        self.entries.insert(0, ClipItem { text: text.into(), fragment: fragment.clone(), weight });
    }

    fn describe(&self) -> Value {
        Value::Array(
            self.entries
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let (chars, objects) =
                        item.text.chars().fold((0usize, 0usize), |(n, o), ch| (n + 1, o + usize::from(ch == document::para::OBJ)));
                    json!({"preview":item.preview(),"objects":objects,"index":index,"chars":chars})
                })
                .collect(),
        )
    }
    fn index(&self, params: &Value) -> Result<usize, CmdError> {
        let raw = p::u64(params, "index").ok_or_else(|| CmdError::Params("Give a numeric `index`. The newest item is 0.".into()))?;
        match usize::try_from(raw) {
            Ok(i) if i < self.len() => Ok(i),
            _ => Err(CmdError::Params(format!("no clipboard item {raw} (there are {})", self.len()))),
        }
    }
}

/// Complete both exports before replacing any representation of the current clipboard.
pub(crate) fn copy_result(s: &mut Session, mut fragment: Fragment, text: String) -> CmdResult {
    use formats::{html, mathml, rtf};
    let document = s.document_id();
    fragment.source = Some(document);
    let mut content = fragment.to_document();
    content.numbering.clone_from(&s.doc.numbering);
    content.styles.clone_from(&s.doc.styles);
    if content.media.is_empty() {
        content.media.clone_from(&s.doc.media)
    }
    let failed = |kind, err: String| CmdError::Failed(format!("the copy cannot be exported as {kind}: {err}"));
    let rich = html::export_fragment(&content).map_err(|e| failed("HTML", e.to_string()))?;
    let interchange = rtf::export(&content).map_err(|e| failed("RTF", e.to_string()))?;
    let mut reply = json!({"text":&text});
    if !rich.is_empty() {
        reply["html"] = Value::String(rich.clone())
    }
    if !interchange.is_empty() {
        reply["rtf"] = Value::String(interchange.clone())
    }
    if let Some((source, block)) = fragment.sole_equation() {
        reply["mathml"] = json!(mathml::linear_to_mathml(source, block));
    }
    fragment.record_radio_origin(document);
    s.clipboard_styles = Some(content.styles);
    s.clipboard = Some(fragment);
    s.clipboard_rtf = interchange;
    s.clipboard_html = rich;
    s.clipboard_text = text;
    Ok(reply)
}

fn transfer(s: &mut Session, remove: bool) -> CmdResult {
    let (start, end) = s.sel.ordered();
    let table = super::table::selected_table(s);
    let cells = s.cell_range().filter(|_| table.is_none()).cloned();
    let selection = if let Some(path) = &table {
        s.doc.copy_block(start.story, path)
    } else {
        cells.as_ref().and_then(|r| s.doc.copy_table_cells(r.story, &r.table, r.rows, r.cols))
    };
    let reply = if let Some(fragment) = selection.or_else(|| (start != end).then(|| s.doc.copy_range(&start, &end))) {
        let plain = fragment.clipboard_text();
        let result = copy_result(s, fragment, plain)?;
        if let Some(copied) = s.clipboard.as_ref() {
            s.clip_history.push(copied, &s.clipboard_text)
        }
        result
    } else {
        json!({"text":""})
    };
    if remove {
        match (table, cells) {
            (Some(path), _) if !s.doc.settings.track_changes => {
                super::table::delete_table_at(s, &path)?;
            }
            (_, Some(range)) => super::table::clear_range_cells(s, &range)?,
            _ => {
                if !super::moves::cut_tracked(s)? {
                    super::delete_selection_effect(s)?;
                }
            }
        }
        super::controls::restore_placeholder(s)?;
    }
    Ok(reply)
}

fn collect_spike(s: &mut Session, _: &Value) -> CmdResult {
    let (start, end) = s.sel.ordered();
    if start == end {
        return Err(CmdError::Disabled("Select content before adding it to the Spike.".into()));
    }
    let snippet = s.doc.copy_range(&start, &end);
    if snippet.blocks.is_empty() {
        return Err(CmdError::Disabled("Choose another selection to add to the Spike.".into()));
    }
    let source = s.document_id();
    super::delete_selection_effect(s)?;
    super::controls::restore_placeholder(s)?;
    s.building_blocks.entry(SPIKE.into()).or_default().append_spike_piece(snippet, source)?;
    sel_result(s)
}
fn consume_spike(s: &mut Session, _: &Value) -> CmdResult {
    let Some(mut item) = s.building_blocks.get(SPIKE).cloned() else {
        return Err(CmdError::Disabled("Collect content in the Spike before inserting it.".into()));
    };
    s.remap_pasted_radio_forms(&mut item)?;
    super::paste::insert(s, item)?;
    s.building_blocks.remove(SPIKE);
    sel_result(s)
}

use super::paste::{self, Pasted};
enum Placement {
    Auto,
    Nested,
    Merge,
}
fn place(s: &mut Session, value: Pasted, mode: Placement) -> CmdResult {
    if let Pasted::Fragment(ref fragment) = value {
        let handled = match mode {
            Placement::Nested => false,
            Placement::Merge => super::paste_cells::paste_cells_with_appearance(s, fragment, super::paste_cells::Appearance::Local)?,
            Placement::Auto => super::paste_cells::paste_over_selection(s, fragment)?,
        };
        if handled {
            return sel_result(s);
        }
    }
    let automatic = matches!(mode, Placement::Auto);
    if automatic {
        super::column::delete_cell_segments(s)?;
    }
    match value {
        Pasted::Text(source) => paste::insert_text(s, &source)?,
        Pasted::Fragment(doc) if automatic => {
            paste::insert_spaced(s, doc)?;
        }
        Pasted::Fragment(doc) => {
            paste::insert_as_is_spaced(s, doc)?;
        }
    }
    sel_result(s)
}
fn paste_input(s: &mut Session, v: &Value, mode: Placement) -> CmdResult {
    let input = match mode {
        Placement::Merge => Pasted::Fragment(paste::merge_fragment(s, v)?),
        _ => paste::paste_content(s, v)?,
    };
    place(s, input, mode)
}
fn paste_saved(s: &mut Session, only: Option<usize>) -> CmdResult {
    let count = s.clip_history.len();
    let one = only.or_else(|| (count == 1).then_some(0));
    // Clone only the item being inserted, even for Paste All.
    for i in (0..count).rev().filter(|i| one.is_none_or(|k| k == *i)) {
        let mut piece = s.clip_history.entries[i].fragment.clone();
        s.remap_pasted_radio_forms(&mut piece)?;
        if one.is_some() {
            s.forget_carried();
            return place(s, Pasted::Fragment(piece), Placement::Auto);
        }
        if i + 1 == count {
            paste::insert_as_is_spaced(s, piece)?;
        } else {
            paste::insert_as_is(s, piece)?;
        }
    }
    sel_result(s)
}
fn plain_paste(s: &mut Session, params: &Value) -> CmdResult {
    use std::borrow::Cow;
    let source = match p::str(params, "text") {
        Some(text) => Cow::Borrowed(text),
        None => Cow::Owned(s.clipboard.as_ref().map(Fragment::plain_text).unwrap_or_default()),
    };
    if source.is_empty() {
        return Err(CmdError::Failed("The clipboard has no content to paste.".into()));
    }
    if source.contains('\n') {
        let mut plain = String::with_capacity(source.len());
        for line in source.split_inclusive('\n') {
            if let Some(body) = line.strip_suffix('\n') {
                plain.push_str(body.strip_suffix('\r').unwrap_or(body));
                plain.push('\r');
            } else {
                plain.push_str(line)
            }
        }
        super::paste_text_spaced(s, &plain)?;
    } else {
        super::paste_text_spaced(s, &source)?
    }
    sel_result(s)
}

fn update_query(s: &mut Session, args: &Value) {
    let previous = s.rev().wrapping_sub(1);
    let state = &mut s.find;
    state.highlights = None;
    if let Some(current) = state.results_revision.as_mut() {
        current.0 = previous
    }
    for (name, dest) in [("text", &mut state.query), ("with", &mut state.replace)] {
        if let Some(value) = p::str(args, name) {
            value.clone_into(dest)
        }
    }
    let options = &mut state.options;
    for (key, dest) in [
        ("matchCase", &mut options.match_case),
        ("wholeWord", &mut options.whole_word),
        ("fuzzy", &mut options.fuzzy),
        ("wildcards", &mut options.wildcards),
        ("regex", &mut options.regex),
        ("ignoreSpace", &mut options.ignore_space),
        ("ignorePunct", &mut options.ignore_punct),
        ("matchSuffix", &mut options.match_suffix),
        ("matchPrefix", &mut options.match_prefix),
    ] {
        if let Some(flag) = p::bool(args, key) {
            *dest = flag
        }
    }
    if let Some(codes) = p::bool(args, "special") {
        state.literal = !codes
    }
}

fn range_json((start, end): &(Pos, Pos)) -> Value {
    json!({"end":pos_json(end),"start":pos_json(start)})
}

fn refresh(s: &mut Session, story: StoryRef, within: Option<(Pos, Pos)>) -> Result<(), CmdError> {
    let mut hits = search(s, story)?;
    if let Some((left, right)) = &within {
        hits.retain(|(a, b)| a >= left && b <= right)
    }
    s.find.current = 0;
    s.find.set_results(hits, story, within.is_some());
    s.find.results_selection = within;
    s.find.results_revision = Some((s.rev(), story));
    Ok(())
}

fn choose(s: &mut Session, pivot: Pos, forward: bool) -> Option<usize> {
    let hits = &s.find.results;
    let size = hits.len();
    if size == 0 {
        return None;
    }
    let index = if forward {
        hits.partition_point(|(a, _)| *a < pivot) % size
    } else {
        hits.partition_point(|(_, b)| *b <= pivot).checked_sub(1).unwrap_or(size - 1)
    };
    let (anchor, focus) = hits[index].clone();
    s.find.current = index;
    s.sel = Selection::new(anchor, focus);
    Some(index)
}

fn find(s: &mut Session, args: &Value, advanced: bool) -> CmdResult {
    let no_text = p::str(args, "text").is_none();
    if advanced && no_text && args.get("highlight").is_none() {
        s.push_ui_request(json!({"open":"find"}));
        return Ok(json!({"count":s.find.results.len()}));
    }
    update_query(s, args);
    if !advanced && no_text {
        s.view.nav_pane = true;
        s.push_ui_request(json!({"focus":"navSearch"}));
        return Ok(json!({"count":s.find.results.len()}));
    }
    if advanced {
        let scope = match p::str(args, "in") {
            Some("selection") if s.sel.is_collapsed() => return Err(CmdError::Params("Select content before choosing `in: selection`.".into())),
            Some("selection") => Some(s.sel.ordered()),
            None | Some("main") => None,
            Some(key) => return Err(CmdError::Params(format!("`in` is main or selection, not `{key}`"))),
        };
        let story = scope.as_ref().map_or(StoryRef::Body, |(a, _)| a.story);
        refresh(s, story, scope)?;
        if let Some(enabled) = p::bool(args, "highlight") {
            s.find.highlight = enabled
        }
    } else {
        let cursor = s.sel.drag.end.clone();
        refresh(s, cursor.story, None)?;
        choose(s, cursor, true);
    }
    let hits = &s.find.results;
    let mut reply = json!({"count":hits.len(),"matches":hits.iter().take(200).map(range_json).collect::<Vec<_>>()});
    if advanced {
        reply["highlight"] = Value::Bool(s.find.highlight)
    }
    Ok(reply)
}

fn browse(s: &mut Session, v: &Value, forward: bool) -> CmdResult {
    update_query(s, v);
    let (low, high) = s.sel.ordered();
    refresh(s, s.sel.drag.end.story, None)?;
    let index = choose(s, if forward { high } else { low }, forward).ok_or_else(|| CmdError::Failed("The search found no matches.".into()))?;
    Ok(json!({"count":s.find.results.len(),"index":index}))
}

fn check_request(s: &Session, v: &Value, all: bool) -> Result<(), CmdError> {
    let mut unexpected = None;
    if all && !v.is_null() {
        let Some(fields) = v.as_object() else { return Err(CmdError::Params("Search parameters must be an object.".into())) };
        for (key, raw) in fields {
            let (valid, kind) = match key.as_str() {
                "text" | "with" => (raw.is_string(), "string"),
                "matchCase" | "wholeWord" | "matchPrefix" | "matchSuffix" | "regex" | "wildcards" | "special" | "ignoreSpace" | "ignorePunct" => {
                    (raw.is_boolean(), "boolean")
                }
                _ => {
                    unexpected.get_or_insert(key);
                    continue;
                }
            };
            if !valid && !raw.is_null() {
                return Err(CmdError::Params(format!("`{key}` must be a {kind}")));
            }
        }
    }
    if s.find.query.is_empty() && p::str(v, "text").is_none() {
        return Err(CmdError::Params("`text` (string) is required for this operation.".into()));
    }
    if let Some(key) = unexpected {
        return Err(CmdError::Params(format!("Search received an unknown parameter `{key}`.")));
    }
    Ok(())
}

fn replace(s: &mut Session, v: &Value) -> CmdResult {
    check_request(s, v, false)?;
    update_query(s, v);
    let story = s.sel.drag.end.story;
    let (start, end) = s.sel.ordered();
    let replacement = search_full(s, story, true)?.into_iter().find_map(|hit| (hit.a == start && hit.b == end).then_some(hit.replacement).flatten());
    let changed = replacement.is_some();
    if let Some(text) = replacement {
        super::paste_text(s, &text)?;
        s.edit_after = Some(Selection::new(start, s.sel.drag.end.clone()));
    }
    // The dialog can advance without disturbing the navigation pane's scope.
    let next = s.sel.ordered().1;
    let remaining: Vec<_> = search_full(s, story, false)?.into_iter().map(|hit| (hit.a, hit.b)).collect();
    let selected = if remaining.is_empty() {
        Value::Null
    } else {
        let i = remaining.partition_point(|(a, _)| *a < next) % remaining.len();
        let (anchor, focus) = remaining[i].clone();
        s.sel = Selection::new(anchor, focus);
        range_json(&remaining[i])
    };
    Ok(json!({"selected":selected,"replaced":usize::from(changed),"remaining":remaining.len()}))
}

fn replace_all(s: &mut Session, args: &Value) -> CmdResult {
    check_request(s, args, true)?;
    update_query(s, args);
    let plan = SearchPlan::build(s, true)?;
    apply_all(s, plan)
}

fn apply_all(s: &mut Session, mut plan: SearchPlan) -> CmdResult {
    let editable = super::protect::editable_ranges(s);
    let mut queue = Vec::new();
    for story in s.doc.shown_stories() {
        let mut matches = plan.scan(s, story, true)?;
        matches.retain(|hit| {
            hit.replacement.is_some()
                && editable
                    .as_ref()
                    .is_none_or(|allowed| allowed.iter().any(|(left, right)| left.story == story && left <= &hit.a && &hit.b <= right))
        });
        if !matches.is_empty() {
            super::controls::check_deletions(s, story, matches.iter().map(|hit| (&hit.a, &hit.b)))?;
            queue.push(matches);
        }
    }
    // Only mutate after every story has passed validation and expansion.
    let total: usize = queue.iter().map(Vec::len).sum();
    let mut restore = s.doc.settings.track_changes.then(|| s.sel.clone());
    for batch in queue.into_iter().rev() {
        for change in batch.into_iter().rev() {
            let Found { a, b, replacement: Some(value) } = change else { continue };
            if let Some(caret) = &mut restore {
                let remember = a.story == caret.drag.end.story;
                s.sel = Selection::new(a, b);
                super::paste_text(s, &value)?;
                if remember {
                    caret.clone_from(&s.sel)
                }
            } else {
                replace_range(s, a, b, &value)?;
            }
        }
    }
    if let Some(caret) = restore {
        s.sel = caret
    }
    s.status = format!("All done. We made {total} replacements.");
    Ok(json!({"replaced":total}))
}

fn replace_range(s: &mut Session, start: Pos, end: Pos, text: &str) -> Result<(), CmdError> {
    let style = s.doc.para_at(&start).map(|para| para.props_of_char(start.off).clone().without_symbol()).unwrap_or_default();
    let mut point = s.doc.delete_range(&start, &end)?;
    let mut lines = text.split(['\r', '\u{2029}']).peekable();
    while let Some(line) = lines.next() {
        if !line.is_empty() {
            point = s.doc.insert_text(&point, line, &style)?
        }
        if lines.peek().is_some() {
            point = s.doc.split_paragraph(&point)?
        }
    }
    Ok(())
}

fn goto(s: &mut Session, args: &Value) -> CmdResult {
    let page = args
        .get("pageBy")
        .and_then(Value::as_i64)
        .map(|delta| {
            let here = s.layout().caret_on(&s.sel.drag.end, s.page_hint).map_or(0, |caret| caret.page);
            i64::try_from(here).unwrap_or(i64::MAX).saturating_add(1).saturating_add(delta).max(1) as u64
        })
        .or_else(|| p::u64(args, "page"));
    if let Some(number) = page {
        let pages = &s.layout().pages;
        let index = p::page_index(number).min(pages.len().saturating_sub(1));
        if let Some(pos) = pages.get(index).and_then(|sheet| {
            sheet.items.iter().find_map(|item| {
                let layout::Placed::Lines { story: StoryRef::Body, path, para, l0, .. } = item else { return None };
                Some(Pos::new(StoryRef::Body, path.clone(), para.lines.get(*l0)?.start))
            })
        }) {
            s.sel = Selection::caret(pos);
            s.page_hint = index;
        }
        s.push_ui_request(json!({"scrollTo":"caret"}));
    } else if let Some(key) = p::str(args, "bookmark") {
        s.sel = if key == "_top" {
            Selection::caret(Pos::body(0, 0))
        } else {
            let Some((anchor, focus)) = super::insert::bookmark_range(&s.doc, key) else {
                return Err(CmdError::Failed(format!("no bookmark `{key}`")));
            };
            Selection::new(anchor, focus)
        };
    } else if let Some(n) = p::u64(args, "paragraph") {
        if let Ok(i) = usize::try_from(n.saturating_sub(1))
            && let Some(path) = s.doc.para_paths(StoryRef::Body).into_iter().nth(i)
        {
            s.sel = Selection::caret(Pos::new(StoryRef::Body, path, 0))
        }
    } else {
        s.push_ui_request(json!({"open":"goto"}))
    }
    sel_result(s)
}

fn includes_paragraph(s: &Session, a: &Pos, b: &Pos) -> bool {
    a.path != b.path || a == b || (a.off == 0 && s.doc.para_at(b).is_some_and(|para| para.len() == b.off))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BrushMode {
    Clipboard,
    OneShot,
    Sticky,
}

fn pick(s: &mut Session, brush: BrushMode) {
    let (from, to) = s.sel.ordered();
    let source = s.doc.para_at(&from);
    let chars = source.map_or_else(CharProps::default, |para| para.props_of_char(from.off).clone().without_symbol().formatting());
    let block = includes_paragraph(s, &from, &to).then(|| source.map_or_else(ParaProps::default, |para| para.props.formatting()));
    s.painter = match brush {
        BrushMode::Clipboard => None,
        BrushMode::OneShot | BrushMode::Sticky => Some((chars.clone(), block.clone(), brush == BrushMode::Sticky)),
    };
    s.copied_format = Some((chars, block));
}

fn painter(s: &mut Session, args: &Value) -> CmdResult {
    let active = s.painter.take().is_none();
    if active {
        let mode = if p::bool(args, "sticky") == Some(true) { BrushMode::Sticky } else { BrushMode::OneShot };
        pick(s, mode);
    }
    Ok(json!({"active":active}))
}

fn apply_format(s: &mut Session, _: &Value) -> CmdResult {
    let (chars, paragraph, mode) = if let Some((c, p, sticky)) = &s.painter {
        (c, p, if *sticky { BrushMode::Sticky } else { BrushMode::OneShot })
    } else if let Some((c, p)) = &s.copied_format {
        (c, p, BrushMode::Clipboard)
    } else {
        return Err(CmdError::Failed("Copy formatting before applying it.".into()));
    };
    let (start, end) = s.sel.ordered();
    let apply = |properties: &mut CharProps| *properties = properties.cleared().overlaid(chars);
    if start != end {
        s.doc.format_range(&start, &end, &apply)?;
    } else if let Some(paragraph) = s.doc.para_at(&start) {
        let (lo, hi) = paragraph.word_at(start.off);
        let stop = paragraph.text.get(lo..hi).map_or(hi, |word| lo + word.trim_end().len());
        let mut first = start.clone();
        let mut last = end.clone();
        first.off = lo;
        last.off = stop;
        s.doc.format_range(&first, &last, &apply)?;
    }
    if let Some(style) = paragraph
        && (mode != BrushMode::Clipboard || includes_paragraph(s, &start, &end))
    {
        s.doc.format_paragraphs(&start, &end, &|target| target.clone_from(style))?;
    }
    if mode == BrushMode::OneShot {
        s.painter = None
    }
    sel_result(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{Binding, Chord, Overrides, registry_keymap};
    fn platform(keys: &'static str) -> crate::Registry {
        let mut entries = super::super::registry().all().to_vec();
        entries.iter_mut().find(|entry| entry.id == "edit.copyFormat").unwrap().shortcut = keys;
        crate::Registry::new(entries)
    }
    #[test]
    fn inspector_alias_keeps_all_other_accelerators_unique() {
        for keys in [FORMAT_KEYS, WEB_KEYS] {
            let registry = platform(keys);
            let mut bindings = std::collections::BTreeMap::new();
            for entry in registry.all() {
                for shortcut in entry.shortcut.split(" / ") {
                    if let Ok(key) = Chord::parse(shortcut) {
                        assert_eq!(bindings.insert(key, entry.id), None, "{shortcut}")
                    }
                }
            }
        }
    }
    #[test]
    fn reassigning_browser_alias_survives_reload() {
        let registry = platform(WEB_KEYS);
        let mut map = registry_keymap(&registry, &Overrides::default());
        let key = "Mod+Alt+Shift+C";
        let alias = Chord::parse(key).unwrap();
        let standard = Chord::parse(FORMAT_KEYS).unwrap();
        let copy = "edit.copyFormat";
        let binding = Binding::parse(key).unwrap();
        assert!(map.bindings(copy).iter().any(|b| b.chord == alias));
        assert!(map.remove(copy, &binding));
        assert!(map.holder(&alias).is_none());
        map.assign("format.bold", binding).unwrap();
        assert_eq!(map.holder(&alias), Some("format.bold"));
        assert_eq!(map.holder(&standard), Some(copy));
        let loaded = registry_keymap(&registry, &map.into_overrides());
        assert_eq!(loaded.holder(&alias), Some("format.bold"));
        assert_eq!(loaded.holder(&standard), Some(copy));
    }
}
