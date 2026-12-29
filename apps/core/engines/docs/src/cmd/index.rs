//! XE marks stay in the source story. The generated index consists of one
//! field followed by ListEntry paragraphs, optionally in their own section.
use crate::{CmdError, CmdResult, CommandSpec, Session, cmd, p};
use cmd::{
    citations,
    references::{self, FieldCode},
};
use document::{
    InlineObject, Paragraph, Path, Pos, StoryRef,
    collate::{SortKey, heading_letter, sort_key},
    para::OBJ,
    para_block,
    props::{CharProps, TabAlign, TabLeader, TabStop},
    section::{SectionProps, SectionStart},
};
use layout::{DocLayout, Placed, ViewMode, para::ClKind};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
const BODY: StoryRef = StoryRef::Body;
const ENTRY_STYLE: &str = "ListEntry";

pub fn specs() -> Vec<CommandSpec> {
    let group = "References › Index";
    let mark=CommandSpec::new("references.markEntry","Tag index entry",group,mark)
        .key(cmd::non_mac("Alt+Shift+X"))
        .params(r#"{"entry"?: string, "all"?: bool, "text"?: string, "bookmark"?: string, "subentry"?: string, "crossReference"?: string, "bold"?: bool, "italic"?: bool}"#);
    let insert=CommandSpec::new("references.index","Build an index",group,insert)
        .params(r#"{"headings"?: bool, "columns"?: 1-4, "type"?: "runIn" | "indented", "tabLeader"?: "dot" | "hyphen" | "underscore" | "none", "rightAlign"?: bool}"#);
    vec![
        mark,
        insert,
        CommandSpec::new("references.updateIndex", "Refresh index", group, |s, _| {
            location(s)?;
            citations::update_generated(s)?;
            cmd::sel_result(s)
        }),
    ]
}

fn clean(text: &str) -> String {
    let filtered: String = text.chars().filter(|ch| !ch.is_control() && *ch != '"').take(200).collect();
    filtered.trim().into()
}
fn entry(s: &Session, v: &Value, name: &str) -> Result<String, CmdError> {
    let mut code = format!("XE \"{name}");
    let arg = |key| p::str(v, key).map(clean).filter(|a| !a.is_empty());
    if let Some(sub) = arg("subentry") {
        code.push(':');
        code.push_str(&sub);
    }
    code.push('"');
    if let Some(label) = arg("crossReference") {
        code.push_str(&format!(" \\t \"{label}\""));
    } else if let Some(key) = p::str(v, "bookmark").map(str::trim).filter(|a| !a.is_empty()) {
        if !s.doc.bookmarks().iter().any(|(id, _)| id == key) {
            return Err(CmdError::Params(format!("no bookmark `{key}`")));
        }
        code.push_str(" \\r ");
        code.push_str(&references::field_arg(key));
    }
    for (option, flag) in [("bold", " \\b"), ("italic", " \\i")] {
        if p::bool(v, option) == Some(true) {
            code.push_str(flag);
        }
    }
    Ok(code)
}

fn whole(p: &Paragraph, code: &str, needle: &str) -> Option<usize> {
    if let Some(style) = &p.props.style
        && (style == ENTRY_STYLE || style.starts_with("TOC"))
    {
        return None;
    }
    if p.objects.iter().any(|obj| matches!(obj,InlineObject::Field{instr,..} if instr==code)) {
        return None;
    }
    p.text.match_indices(needle).find_map(|(index, value)| {
        let after = index + value.len();
        let edges = [p.text[..index].chars().next_back(), p.text[after..].chars().next()];
        (!edges.into_iter().flatten().any(char::is_alphanumeric)).then_some(after)
    })
}

fn mark(s: &mut Session, v: &Value) -> CmdResult {
    let selected = std::cell::OnceCell::new();
    let selection = || selected.get_or_init(|| s.selected_text()).as_str();
    let title = clean(p::str(v, "entry").unwrap_or_else(selection));
    if title.is_empty() {
        return Err(CmdError::Params("Supply `entry` or select a word in the document.".into()));
    }
    let code = entry(s, v, &title)?;
    let hidden = CharProps { hidden: Some(true), ..Default::default() };
    let field = || InlineObject::Field { result: String::new(), form: String::new(), code: false, instr: code.clone(), dirty: false, locked: false };
    let mut total = 0usize;
    if p::bool(v, "all") == Some(true) {
        let key = p::str(v, "text")
            .unwrap_or_else(|| {
                let text = selection().trim();
                if text.is_empty() { &title } else { text }
            })
            .to_owned();
        if key.is_empty() {
            return Err(CmdError::Params("Enter a search term.".into()));
        }
        for path in s.doc.para_paths(BODY) {
            if let Some(off) = s.doc.para(BODY, &path).and_then(|p| whole(p, &code, &key)) {
                s.doc.insert_object(&Pos::new(BODY, path, off), field(), &hidden)?;
                total += 1;
            }
        }
        s.clamp_selection();
    } else {
        let end = s.sel.ordered().1;
        s.doc.insert_object(&end, field(), &hidden)?;
        total = 1;
    }
    Ok(json!({"marked":total,"entry":title}))
}

pub fn index_instr(options: &Value) -> String {
    let mut parts = vec!["INDEX".to_owned()];
    if p::bool(options, "headings") != Some(false) {
        parts.push("\\h \"A\"".into());
    }
    let n = p::u64(options, "columns").unwrap_or_default().clamp(1, 4);
    if n != 1 {
        parts.push(format!("\\c \"{n}\""));
    }
    if p::bool(options, "rightAlign") == Some(true) {
        parts.push("\\e \"\t\"".into());
    }
    if p::str(options, "type") == Some("runIn") {
        parts.push("\\r".into());
    }
    parts.join(" ")
}
fn is_index(raw: &str) -> bool {
    FieldCode::parse(raw).name == "INDEX"
}
fn inline(p: &Paragraph) -> Option<&str> {
    p.objects.iter().find_map(|item| match item {
        InlineObject::Field { instr, .. } if is_index(instr) => Some(instr.as_str()),
        _ => None,
    })
}
fn index_field(s: &Session) -> Option<(usize, String)> {
    s.doc.body.iter().enumerate().find_map(|(i, b)| Some((i, inline(b.as_para()?)?.into())))
}

// An existing range field may require conversion. Validate its entire story
// before inserting a second field or changing any index settings.
fn location(s: &Session) -> Result<bool, CmdError> {
    let mut present = false;
    let mut late = false;
    for scope in s.doc.shown_stories() {
        for path in s.doc.para_paths(scope) {
            let Some(para) = s.doc.para(scope, &path) else { continue };
            for (at, obj) in para.objects_with_offsets() {
                let (InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. }) = obj else { continue };
                if !is_index(instr) {
                    continue;
                }
                if scope != BODY || path.depth() != 0 {
                    return Err(CmdError::Failed("Move the index to the main text before running Update Index.".into()));
                }
                present = true;
                late |= matches!(obj, InlineObject::FieldStart { .. }) && para.text[..at].chars().any(|c| c != OBJ && !c.is_whitespace());
            }
        }
    }
    if late {
        return Err(CmdError::Failed("To update the index, place it at the beginning of its own paragraph in the main text.".into()));
    }
    Ok(present)
}
fn laid_out_leader(layout: &DocLayout, path: Path, offset: usize) -> Option<TabLeader> {
    for &(sheet, item) in layout.index.get(&(BODY, path))? {
        let Some(Placed::Lines { para, l0, l1, .. }) = layout.pages.get(sheet).and_then(|p| p.items.get(item)) else { continue };
        for line in para.lines.get(*l0..*l1)? {
            for slot in line.c0..line.c1 {
                if para.clusters.get(slot).is_some_and(|cluster| cluster.kind == ClKind::Tab && cluster.start == offset) {
                    let style = line.leaders.iter().find(|pair| pair.0 == slot);
                    return Some(style.map_or(TabLeader::None, |pair| pair.1));
                }
            }
        }
    }
    None
}

fn measure(s: &mut Session, tabs: Vec<(usize, usize)>) -> Option<TabLeader> {
    if tabs.is_empty() {
        return None;
    }
    let probe = |layout: &DocLayout| tabs.iter().find_map(|&(i, off)| laid_out_leader(layout, Path::top(i), off));
    if s.view.mode == ViewMode::Print
        && !s.view.field_codes
        && !s.view.read_mode
        && let Some(visible) = probe(&s.layout())
    {
        return Some(visible);
    }
    if let Some(printed) = probe(&s.output_layout_of(&s.doc, false, false)) {
        return Some(printed);
    }
    let mut revealed = s.doc.clone();
    for &(index, at) in &tabs {
        if let Ok(p) = revealed.para_mut(BODY, &Path::top(index)) {
            let _ = p.format(at, at + 1, &|c| c.hidden = Some(false));
        }
    }
    probe(&s.output_layout_of(&revealed, false, false)).or_else(|| {
        let mut agreed = None;
        for (i, _) in tabs {
            let p = s.doc.body.get(i)?.as_para()?;
            for stop in s.doc.styles.resolve_para(&p.props).tabs {
                if agreed.is_some_and(|old| old != stop.appearance.leader) {
                    return None;
                }
                agreed = Some(stop.appearance.leader);
            }
        }
        agreed
    })
}

fn entries(s: &Session, first: usize) -> impl Iterator<Item = &Paragraph> {
    s.doc.body.iter().skip(first).map_while(|b| b.as_para().filter(|p| citations::is_list_entry(p)))
}
fn leader(s: &mut Session, field: usize) -> Option<TabLeader> {
    let tabs = entries(s, field + 1).enumerate().filter_map(|(k, p)| Some((field + 1 + k, p.text.rfind('\t')?))).collect();
    measure(s, tabs)
}
pub(in crate::cmd) fn wrapped_entry_leader(s: &mut Session, i: usize, start: usize, last: usize, end: usize) -> Option<TabLeader> {
    let mut tabs = Vec::new();
    for (index, b) in s.doc.body.iter().enumerate().take(last.saturating_add(1)).skip(i) {
        let Some(p) = b.as_para() else { continue };
        let lo = if index == i { start } else { 0 };
        let hi = if index == last { end } else { p.len() };
        if let Some(k) = p.text.get(lo..hi).and_then(|chunk| chunk.rfind('\t')) {
            tabs.push((index, lo + k));
        }
    }
    measure(s, tabs)
}
pub fn index_settings(s: &mut Session) -> Option<(FieldCode, Option<TabLeader>)> {
    if let Some((index, code)) = index_field(s) {
        return Some((FieldCode::parse(&code), leader(s, index)));
    }
    for index in 0..s.doc.body.len() {
        if let Some((raw, a, b, c)) = citations::wrapped_list(s, index) {
            let field = FieldCode::parse(&raw);
            if field.name == "INDEX" {
                return Some((field, wrapped_entry_leader(s, index, a, b, c)));
            }
        }
    }
    None
}
fn insert(s: &mut Session, v: &Value) -> CmdResult {
    let existing = location(s)?;
    let tab = p::str(v, "tabLeader").map(references::leader).or_else(|| index_settings(s)?.1).unwrap_or(TabLeader::Dot);
    let raw = index_instr(v);
    if !existing {
        citations::generated_list(s, &raw, "Index", None)?;
    } else if index_field(s).is_none() {
        citations::update_generated(s)?;
    }
    if let Some((i, _)) = index_field(s) {
        let p = s.doc.para_mut(BODY, &Path::top(i))?;
        for obj in &mut p.objects {
            if let InlineObject::Field { instr, .. } = obj
                && is_index(instr)
            {
                instr.clone_from(&raw);
            }
        }
        p.touch();
        rebuild_from(s, i, Some(tab), raw)?;
    } else if existing {
        return Err(CmdError::Failed("Rebuild the existing index with Update Index.".into()));
    }
    s.clamp_selection();
    cmd::sel_result(s)
}

#[derive(Default)]
struct Entry {
    labels: Vec<String>,
    refs: Vec<(String, CharProps)>,
    seen: HashMap<(usize, String), usize>,
    links: Vec<String>,
    unique: HashSet<String>,
}

impl Entry {
    fn add(&mut self, code: &FieldCode, at: usize, text: String) {
        let index = *self.seen.entry((at, text.clone())).or_insert_with(|| {
            self.refs.push((text, CharProps::default()));
            self.refs.len() - 1
        });
        let props = &mut self.refs[index].1;
        if code.has('b') {
            props.bold = Some(true);
        }
        if code.has('i') {
            props.italic = Some(true);
        }
    }
    fn write(&self, line: &mut Paragraph, separator: &str) {
        for (i, (value, props)) in self.refs.iter().enumerate() {
            line.push_text(if i == 0 { separator } else { ", " }, &CharProps::default());
            line.push_text(value, props);
        }
        let emph = CharProps { italic: Some(true), ..Default::default() };
        for (i, value) in self.links.iter().enumerate() {
            line.push_text(if self.refs.is_empty() && i == 0 { ". " } else { "; " }, &CharProps::default());
            line.push_text(value, &emph);
        }
    }
}

type Catalog = BTreeMap<Vec<SortKey>, Entry>;
fn catalog(s: &mut Session, language: Option<&str>) -> Catalog {
    let formats = references::page_formats(s);
    let layout = s.page_layout();
    let resolve =
        |pos: &Pos| references::page_at(&layout, &formats, pos).map(|(i, n, f)| (i, references::page_text(n, f))).unwrap_or_else(|| (0, "1".into()));
    let mut requests = Vec::new();
    let mut ends = HashMap::new();
    let mut starts = HashMap::new();
    for path in s.doc.para_paths(BODY) {
        let Some(p) = s.doc.para(BODY, &path) else { continue };
        for (at, obj) in p.objects_with_offsets() {
            let position = || Pos::new(BODY, path.clone(), at);
            match obj {
                InlineObject::BookmarkEnd { name } => {
                    ends.entry(name.as_str()).or_insert_with(position);
                }
                InlineObject::Field { instr, .. } => {
                    let code = FieldCode::parse(instr);
                    if code.name == "XE" {
                        requests.push((code, position()));
                    }
                }
                _ => (),
            }
        }
    }
    if requests.iter().any(|(code, _)| code.arg('r').is_some()) {
        for (name, pos) in s.doc.bookmarks() {
            starts.entry(name).or_insert(pos);
        }
    }
    let mut tree = Catalog::new();
    for (field, point) in requests {
        let Some(key) = field.args.first() else { continue };
        let mut labels = Vec::new();
        let mut path = Vec::new();
        for title in key.split(':').map(str::trim).filter(|s| !s.is_empty()).take(9) {
            path.push(sort_key(title, language));
            labels.push(title.to_string());
            tree.entry(path.clone()).or_insert_with(|| Entry { labels: labels.clone(), ..Default::default() });
        }
        let Some(entry) = tree.get_mut(&path) else { continue };
        if let Some(link) = field.arg('t') {
            if entry.unique.insert(link.into()) {
                entry.links.push(link.into());
            }
            continue;
        }
        let range = field.arg('r').and_then(|name| Some((starts.get(name)?, ends.get(name))));
        let (index, mut label) = resolve(range.map_or(&point, |pair| pair.0));
        if let Some((_, Some(end))) = range {
            let (page, after) = resolve(end);
            if page > index {
                label.push('–');
                label.push_str(&after);
            }
        }
        entry.add(&field, index, label);
    }
    tree
}

fn line(title: &str, level: usize) -> Paragraph {
    let mut result = Paragraph::new().styled(ENTRY_STYLE);
    result.props.indent_left = Some((1 + level) as f32 * 18.);
    result.props.indent_first = Some(-18.);
    result.push_text(title, &CharProps::default());
    result
}
fn render(entries: Catalog, code: &FieldCode, language: Option<&str>) -> Vec<Paragraph> {
    let heading = code.switches().find(|&(key, _)| key == 'h').map(|(_, arg)| arg.is_some_and(|v| !v.is_empty()));
    let compact = code.has('r');
    let separator = code.arg('e').unwrap_or(", ");
    let mut output = Vec::<Paragraph>::new();
    let mut previous = None;
    let mut first_child = true;
    for (_, entry) in entries {
        let Some(main) = entry.labels.first() else { continue };
        if compact && entry.labels.len() > 1 {
            if let Some(parent) = output.last_mut() {
                parent.push_text(if first_child { ": " } else { "; " }, &CharProps::default());
                first_child = false;
                parent.push_text(&entry.labels[1..].join(", "), &CharProps::default());
                entry.write(parent, ", ");
            }
            continue;
        }
        first_child = true;
        if let Some(print) = heading {
            let next = heading_letter(main, language);
            if previous != next && (print || previous.is_some()) {
                output.push(line(if print { next.as_deref().unwrap_or("") } else { "" }, 0));
            }
            previous = next;
        }
        let depth = entry.labels.len() - 1;
        let mut row = line(&entry.labels[depth], depth);
        entry.write(&mut row, separator);
        output.push(row);
    }
    output
}

pub fn rebuild(s: &mut Session, i: usize, selected: Option<TabLeader>) -> Result<(), CmdError> {
    match s.doc.body.get(i).and_then(|b| b.as_para()).and_then(inline).map(str::to_owned) {
        Some(code) => rebuild_from(s, i, selected, code),
        None => Ok(()),
    }
}
fn section(s: &Session, index: usize) -> SectionProps {
    s.doc.sections().get(s.doc.section_index_of(index)).map(|(_, props)| (*props).clone()).unwrap_or_default()
}
pub fn rebuild_from(s: &mut Session, i: usize, selected: Option<TabLeader>, instr: String) -> Result<(), CmdError> {
    let field = FieldCode::parse(&instr);
    let first = i.checked_add(1).filter(|&at| at <= s.doc.body.len()).ok_or_else(|| CmdError::Params("missing index field".into()))?;
    let leader = selected.or_else(|| leader(s, i)).unwrap_or(TabLeader::Dot);
    let mut old = None;
    let mut count = 0;
    for p in entries(s, first) {
        if let Some(props) = p.section.as_deref() {
            old = Some(props.clone());
        }
        count += 1;
    }
    if count != 0 {
        s.doc.body.drain(first..first + count);
        s.touch();
    }
    let lang = s.doc.body[i].as_para().and_then(|p| cmd::para_lang(&s.doc, p)).or_else(|| cmd::default_lang(s));
    let n = field.arg('c').and_then(|cols| cols.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, 4);
    let mut lines = render(catalog(s, lang.as_deref()), &field, lang.as_deref());
    let width = section(s, first);
    let gap = old.as_ref().unwrap_or(&width).columns.space;
    let tab =
        TabStop { pos: ((width.text_width() - gap * (n - 1) as f32) / n as f32 - 0.5).max(18.), appearance: From::from((TabAlign::Right, leader)) };
    let last = i + lines.len();
    for p in &mut lines {
        if p.text.contains('\t') {
            p.props.tabs = Some(vec![tab]);
        }
    }
    // Move the following body once, even for indexes with many thousands of entries.
    s.doc.body.splice(first..first, lines.into_iter().map(para_block));
    if n > 1 && last > i {
        if s.doc.body.len() <= last + 1 {
            s.doc.body.push(para_block(Paragraph::new()));
        }
        let after = section(s, last + 1);
        let head = s.doc.para_mut(BODY, &Path::top(i))?;
        let split = head.section.is_none();
        if split {
            head.section = Some(Box::new(after.clone()));
        }
        let mut multi = old.unwrap_or(after);
        multi.start = SectionStart::Continuous;
        multi.page_num_start = None;
        multi.columns.count = n;
        multi.columns.widths.clear();
        s.doc.para_mut(BODY, &Path::top(last))?.section = Some(Box::new(multi));
        if split {
            let following = s.doc.section_mut(last + 1);
            following.page_num_start = None;
            following.start = SectionStart::Continuous;
        }
    } else if old.is_some() {
        let head = s.doc.para_mut(BODY, &Path::top(i))?;
        if let Some(saved) = head.section.take() {
            head.touch();
            let following = s.doc.section_mut(i);
            following.page_num_start = saved.page_num_start;
            following.start = saved.start;
        }
    }
    s.touch();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{Document, PartKind};
    fn example() -> Session {
        Session::new(Document::from_text("River bank\nriver\nRiver path\nEstuary"))
    }
    fn add(s: &mut Session, title: &str) {
        s.run("references.markEntry", &json!({"entry":title})).unwrap();
    }
    fn generate(s: &mut Session, options: Value) -> usize {
        s.run("caret.docEnd", &json!({})).unwrap();
        s.run("references.index", &options).unwrap();
        index_field(s).unwrap().0
    }
    fn wrap(p: &mut Paragraph, at: usize) {
        let code = InlineObject::FieldStart { form: String::new(), locked: false, dirty: false, instr: index_instr(&json!({})) };
        for op in [InlineObject::FieldEnd, code] {
            p.insert_object(at, op, &CharProps::default()).unwrap();
        }
    }
    #[test]
    fn quotes_do_not_turn_bookmark_names_into_switches() {
        let mut s = example();
        for key in ["Simple", "Two \"words\" \\b"] {
            let mark = InlineObject::BookmarkStart { name: key.into() };
            s.doc.para_mut(BODY, &Path::top(0)).unwrap().insert_object(0, mark, &CharProps::default()).unwrap();
            let instr = entry(&s, &json!({"bookmark":format!(" {key} ")}), "Water").unwrap();
            let parsed = FieldCode::parse(&instr);
            assert_eq!(parsed.arg('r'), Some(key));
            assert!(!parsed.has('b'));
        }
        assert!(entry(&s, &json!({"bookmark":"gone"}), "Town").is_err());
    }

    #[test]
    fn rebuilds_merge_duplicate_pages_keep_emphasis_and_restore_section() {
        let mut s = example();
        s.run("select.text", &json!({"text":"River"})).unwrap();
        s.run("references.markEntry", &json!({"subentry":"Delta","bold":true})).unwrap();
        s.run("references.markEntry", &json!({"entry":"Water","crossReference":"See River"})).unwrap();
        for expected in [2, 0] {
            let marked = s.run("references.markEntry", &json!({"entry":"River","all":true})).unwrap();
            assert_eq!(marked["marked"], expected);
        }
        let i = generate(&mut s, json!({"rightAlign":true,"tabLeader":"hyphen","type":"runIn","columns":2}));
        let text = |s: &Session| entries(s, i + 1).map(Paragraph::plain_text).collect::<Vec<_>>();
        assert_eq!(text(&s), ["R", "River\t1: Delta, 1", "W", "Water. See River"]);
        let row = s.doc.body[i + 2].as_para().unwrap();
        assert!(row.runs.iter().any(|run| run.props.bold == Some(true)));
        let end = s.doc.body[i + 4].as_para().unwrap().section.as_ref().unwrap();
        assert_eq!((end.start, end.columns.count), (SectionStart::Continuous, 2));
        generate(&mut s, json!({"rightAlign":true}));
        s.run("references.updateIndex", &json!({})).unwrap();
        assert_eq!(text(&s), ["R", "River\t1", "Delta\t1", "W", "Water. See River"]);
        assert!(entries(&s, i + 1).all(|row| row.section.is_none()));
        assert_eq!(index_settings(&mut s).unwrap().1, Some(TabLeader::Hyphen));
    }

    #[test]
    fn visible_tabs_override_hidden_entries_and_style_fallbacks() {
        let mut s = example();
        s.view.marks = false;
        s.prefs.marks.set_hidden(false);
        for name in ["Lake", "Spring"] {
            add(&mut s, name);
        }
        let i = generate(&mut s, json!({"headings":false,"rightAlign":true}));
        for (hide, second, expected) in
            [(false, TabLeader::None, TabLeader::None), (false, TabLeader::Dot, TabLeader::Dot), (true, TabLeader::Hyphen, TabLeader::Hyphen)]
        {
            for (index, hidden, pattern) in [(i + 1, true, TabLeader::Hyphen), (i + 2, hide, second)] {
                let row = s.doc.para_mut(BODY, &Path::top(index)).unwrap();
                row.props.tabs.as_mut().unwrap()[0].appearance.leader = pattern;
                let at = row.text.find('\t').unwrap();
                row.format(at, at + 1, &|props| props.hidden = Some(hidden)).unwrap();
            }
            s.touch();
            assert_eq!(index_settings(&mut s).unwrap().1, Some(expected));
            s.run("references.updateIndex", &json!({})).unwrap();
            assert_eq!(leader(&mut s, i), Some(expected));
        }
        let head = s.doc.para_mut(BODY, &Path::top(i)).unwrap();
        let offset = head.object_offsets()[0];
        head.delete(0, offset).unwrap();
        let raw = inline(head).unwrap().to_owned();
        head.objects[0] = InlineObject::FieldStart { form: String::new(), instr: raw, locked: false, dirty: false };
        head.touch();
        let tail = s.doc.para_mut(BODY, &Path::top(i + 2)).unwrap();
        tail.insert_object(tail.len(), InlineObject::FieldEnd, &CharProps::default()).unwrap();
        s.touch();
        assert_eq!(index_settings(&mut s).unwrap().1, Some(TabLeader::Hyphen));
        s.run("references.updateIndex", &json!({})).unwrap();
        assert!(s.doc.field_ranges(BODY).is_empty());
    }

    #[test]
    fn active_headers_and_nested_fields_are_never_duplicated() {
        for (first, title) in [(true, true), (false, false), (true, false)] {
            let mut s = example();
            let mut header = Paragraph::new();
            wrap(&mut header, 0);
            let part = s.doc.add_part(PartKind::Header, vec![para_block(header)]);
            let page = &mut s.doc.last_section;
            page.title_page = title;
            if first {
                page.headers.first = Some(part);
            } else {
                page.headers.default = Some(part);
            }
            add(&mut s, "Rivers");
            s.run("caret.docEnd", &json!({})).unwrap();
            assert_eq!(s.run("references.index", &json!({})).is_ok(), first && !title);
            assert_eq!(index_field(&s).is_some(), first && !title);
        }
        for place in ["insert.table", "insert.textBox"] {
            for existing in [true, false] {
                let mut s = example();
                add(&mut s, "Creek");
                if existing {
                    generate(&mut s, json!({}));
                }
                s.run("caret.docStart", &json!({})).unwrap();
                s.run(place, &json!({"rows":1,"cols":1,"text":"border"})).unwrap();
                let (story, path) = if place == "insert.table" {
                    (BODY, s.doc.para_paths(BODY).into_iter().find(|path| path.depth() > 0).unwrap())
                } else {
                    let id = *s.doc.parts.iter().find(|(_, part)| part.kind == PartKind::TextBox).unwrap().0;
                    (StoryRef::part(id), Path::top(0))
                };
                wrap(s.doc.para_mut(story, &path).unwrap(), 0);
                s.run("caret.docEnd", &json!({})).unwrap();
                for command in ["references.updateIndex", "references.index"] {
                    assert!(s.run(command, &json!({})).is_err());
                    assert_eq!(index_field(&s).is_some(), existing);
                }
            }
        }
    }
    #[test]
    fn wrapped_field_must_start_its_paragraph() {
        for valid in [true, false] {
            let mut s = example();
            add(&mut s, "Stream");
            let mut p = Paragraph::with_text(if valid { "" } else { "before" }, CharProps::default());
            let at = p.len();
            wrap(&mut p, at);
            s.doc.body.push(para_block(p));
            s.touch();
            let inserted = s.run("references.index", &json!({"columns":2}));
            assert_eq!(inserted.is_ok(), valid);
            if valid {
                assert_eq!(index_settings(&mut s).unwrap().0.arg('c'), Some("2"));
            } else {
                assert!(s.run("references.updateIndex", &json!({})).is_err());
            }
        }
    }
}
