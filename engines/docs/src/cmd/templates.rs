//! Explicit template loading and style transfer for the Organizer.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde_json::{Value, json};
use skaf_docs_model::{
    Document,
    numbering::{Level, Numbering, NumberingIndex},
    styles::{Style, StyleKind, StyleSheet},
};

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

const PATH_LIMIT: usize = 32_768;
const STYLE_LIMIT: usize = 10_000;
const NAME_LIMIT: usize = 253;
const TEMPLATE_GROUP: &str = "View › Templates › Templates and Add-ins";
const ORGANIZER_GROUP: &str = "View › Templates › Organizer";

pub fn specs() -> Vec<CommandSpec> {
    macro_rules! template {
        ($id:literal, $label:literal, $action:expr, $params:literal) => {
            CommandSpec::new(concat!("tools.", $id), $label, TEMPLATE_GROUP, $action).params($params)
        };
    }
    macro_rules! organizer {
        ($id:literal, $label:literal, $action:expr, $params:literal) => {
            CommandSpec::new(concat!("styles.", $id), $label, ORGANIZER_GROUP, $action).params($params)
        };
    }
    vec![
        CommandSpec::new("tools.templates", "Manage templates and extensions", "View › Templates", |s, _| Ok(attached_state(s)))
            .params(r#"{} → {"template": path|null, "linkStyles": bool}"#)
            .pure(),
        template!("attachTemplate", "Attach Template", attach, r#"{"path": string, "linkStyles"?: bool, "update"?: bool, "data"?: base64}"#),
        template!("detachTemplate", "Detach Template", detach, "{}"),
        template!("linkStyles", "Update Styles Automatically from the Template", link, r#"{"value"?: bool (omitted toggles)}"#),
        template!(
            "updateStyles",
            "Refresh Styles from the Template",
            refresh,
            r#"{"path"?: string (defaults to the attached template), "data"?: base64}"#
        ),
        organizer!("organizer", "Organizer", inspect, r#"{"path"?: string, "data"?: base64} → document and optional file styles"#).pure(),
        organizer!("copyFrom", "Copy Styles", copy, r#"{"path": string, "data"?: base64, "styles": [name or id]} → added, replaced, skipped"#),
        organizer!("rename", "Rename Style", rename, r#"{"style": string (supply a style ID or display name), "name": string}"#),
    ]
}

fn attached_state(session: &Session) -> Value {
    let settings = &session.doc.settings;
    json!({"template": settings.attached_template, "linkStyles": settings.link_styles})
}

fn attach(session: &mut Session, args: &Value) -> CmdResult {
    let path = p::req_str(args, "path")?.trim();
    if path.is_empty() {
        return Err(CmdError::Params("Provide a value for `path`.".into()));
    }
    validate_length(path)?;
    let source = if p::bool(args, "update") == Some(true) { Some(load(path, p::str(args, "data"), session.path.as_deref())?) } else { None };
    session.doc.settings.attached_template = Some(path.to_owned());
    if let Some(enabled) = p::bool(args, "linkStyles") {
        session.doc.settings.link_styles = enabled;
    }
    let mut report = attached_state(session);
    if let Some(source) = source {
        report["updated"] = apply_template_styles(&mut session.doc, &source);
        super::para::touch_all(session);
    }
    Ok(report)
}

fn detach(session: &mut Session, _: &Value) -> CmdResult {
    session.doc.settings.link_styles = false;
    session.doc.settings.attached_template = None;
    Ok(attached_state(session))
}

fn link(session: &mut Session, args: &Value) -> CmdResult {
    let active = &mut session.doc.settings.link_styles;
    *active = p::bool(args, "value").unwrap_or(!*active);
    Ok(attached_state(session))
}

fn refresh(session: &mut Session, args: &Value) -> CmdResult {
    let template = p::str(args, "path")
        .or(session.doc.settings.attached_template.as_deref())
        .ok_or_else(|| CmdError::Params("Supply a `path` because this document has no attached template.".into()))?;
    let source = load(template, p::str(args, "data"), session.path.as_deref())?;
    let report = apply_template_styles(&mut session.doc, &source);
    super::para::touch_all(session);
    Ok(report)
}

pub fn apply_template_styles(doc: &mut Document, source: &Document) -> Value {
    let styles = Arc::make_mut(&mut doc.styles);
    styles.default_chr.clone_from(&source.styles.default_chr);
    styles.default_para.clone_from(&source.styles.default_para);
    transfer(doc, source, source.styles.styles.iter().map(|style| style.id.as_str()))
}

fn inspect(session: &mut Session, args: &Value) -> CmdResult {
    let mut response = json!({"document": style_list(&session.doc)});
    if let Some(path) = p::str(args, "path") {
        let source = load(path, p::str(args, "data"), session.path.as_deref())?;
        response["file"] = json!({"path": path, "styles": style_list(&source)});
    }
    Ok(response)
}

pub fn style_list(doc: &Document) -> Value {
    let mut catalog = doc.styles.styles.iter().collect::<Vec<_>>();
    catalog.sort_by_cached_key(|style| style.name.to_lowercase());
    catalog.into_iter().map(organizer_entry).collect()
}

fn organizer_entry(style: &Style) -> Value {
    let category = match style.kind {
        StyleKind::Character => "character",
        StyleKind::Numbering => "numbering",
        StyleKind::Paragraph => "paragraph",
        StyleKind::Table => "table",
    };
    json!({"id":style.id,"name":style.name,"type":category,"builtIn":style.builtin})
}

fn copy(session: &mut Session, args: &Value) -> CmdResult {
    let filename = p::req_str(args, "path")?;
    let requested: Vec<&str> = match args.get("styles") {
        Some(Value::String(name)) => vec![name],
        Some(Value::Array(values)) => values.iter().filter_map(Value::as_str).take(STYLE_LIMIT).collect(),
        _ => return Err(CmdError::Params("Provide style names as a list in `styles`.".into())),
    };
    if requested.is_empty() {
        return Err(CmdError::Params("Add at least one entry in `styles`.".into()));
    }
    let source = load(filename, p::str(args, "data"), session.path.as_deref())?;
    let index = SourceStyles::new(&source.styles);
    let resolved = requested
        .into_iter()
        .map(|name| {
            index.find(name).map(|style| style.id.as_str()).ok_or_else(|| CmdError::Params(format!("`{filename:.120}` has no style `{name:.120}`")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let result = transfer_with_index(&mut session.doc, &source, index, resolved);
    super::para::touch_all(session);
    Ok(result)
}

fn rename(session: &mut Session, args: &Value) -> CmdResult {
    let query = p::req_str(args, "style")?;
    let wanted = p::req_str(args, "name")?.trim();
    let id = editable_name(session, query, wanted)?;
    let styles = Arc::make_mut(&mut session.doc.styles);
    let entry = styles.get_mut(&id).ok_or_else(|| CmdError::Failed("the selected style disappeared".into()))?;
    wanted.clone_into(&mut entry.name);
    super::para::touch_all(session);
    Ok(json!({"id":id,"name":wanted}))
}

fn editable_name(session: &Session, query: &str, name: &str) -> Result<String, CmdError> {
    if !(1..=NAME_LIMIT).contains(&name.chars().take(NAME_LIMIT + 1).count()) {
        return Err(CmdError::Params(format!("a style name has 1 to {NAME_LIMIT} characters")));
    }
    let sheet = &session.doc.styles;
    let Some(current) = sheet.find(query) else { return Err(CmdError::Params(format!("no style `{query:.120}`"))) };
    if current.builtin {
        return Err(CmdError::Failed(format!("The built-in style `{}` cannot be renamed.", current.name)));
    }
    for other in &sheet.styles {
        if other.id != current.id && name.eq_ignore_ascii_case(&other.name) {
            return Err(CmdError::Failed(format!("Choose a different style name. The name `{name}` already exists.")));
        }
    }
    if current.kind == StyleKind::Table {
        super::table_style::check_normal_table_name(session, name, Some(&current.id))?;
    }
    Ok(current.id.clone())
}

fn validate_length(input: &str) -> Result<(), CmdError> {
    if input.len() > PATH_LIMIT { Err(CmdError::Params("Supply a shorter value for `path`.".into())) } else { Ok(()) }
}

fn load(name: &str, data: Option<&str>, sibling: Option<&Path>) -> Result<Document, CmdError> {
    validate_length(name)?;
    let path = if data.is_some() {
        PathBuf::from(name)
    } else {
        local_path(name, sibling).ok_or_else(|| CmdError::Failed(format!("`{name:.120}` is not a local file")))?
    };
    let format = path.extension().and_then(|extension| extension.to_str()).unwrap_or("");
    if format.is_empty() || ["txt", "text"].into_iter().any(|suffix| format.eq_ignore_ascii_case(suffix)) {
        return Err(CmdError::Params(format!("`{name:.120}` is not a document or template with styles")));
    }
    if let Some(encoded) = data {
        let symbols = encoded.bytes().filter(|byte| !matches!(byte, b'=' | b' ' | b'\r' | b'\n' | b'\t'));
        let bytes_limit = crate::io::MAX_READ_FILE as usize;
        let symbol_limit = bytes_limit / 3 * 4 + (bytes_limit % 3).div_ceil(2) + bytes_limit % 3;
        if symbols.take(symbol_limit.saturating_add(1)).count() > symbol_limit {
            return Err(CmdError::Failed("template is larger than 2 GB".into()));
        }
        let document = super::insert::base64_decode(encoded).ok_or_else(|| CmdError::Params("The base64 value could not be decoded.".into()))?;
        crate::io::open_bytes(name, &document).map_err(CmdError::Failed)
    } else {
        crate::io::open_path(&path).map_err(CmdError::Failed)
    }
}

pub fn local_path(target: &str, base: Option<&Path>) -> Option<PathBuf> {
    let target = target.trim();
    if target.len() > PATH_LIMIT {
        return None;
    }
    let file_uri = target.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"));
    let decoded = if file_uri { decode_path(&target[5..])? } else { Cow::Borrowed(target) };
    let text = if file_uri && let Some(authority) = decoded.strip_prefix("//") {
        if authority.starts_with('/') {
            authority
        } else {
            let (name, _) = authority.split_once('/')?;
            if !name.eq_ignore_ascii_case("localhost") {
                return None;
            }
            authority.get(name.len()..)?
        }
    } else {
        &decoded
    };

    if text.is_empty() || text.chars().any(char::is_control) || is_network_path(text) || (!file_uri && text.contains("://")) {
        return None;
    }
    let text = if file_uri && text.strip_prefix('/').is_some_and(has_drive) { &text[1..] } else { text };
    let path = Path::new(text);
    let resolved = if !has_drive(text) && path.is_relative() {
        if let Some(directory) = base.and_then(Path::parent) { directory.join(path) } else { path.to_path_buf() }
    } else {
        path.to_path_buf()
    };
    (!is_network_path(&resolved.to_string_lossy())).then_some(resolved)
}

fn has_drive(text: &str) -> bool {
    matches!(text.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', ..])
}

pub(crate) fn is_network_path(text: &str) -> bool {
    let byte = text.as_bytes();
    let slash = |byte| matches!(byte, b'/' | b'\\');
    let [first, second, tail @ ..] = byte else { return false };
    if !slash(*first) {
        return false;
    }
    let prefixed_device = match (*second, tail) {
        (b'?', [b'?', separator, ..]) => slash(*separator),
        (other, [b'?' | b'.', separator, ..]) => slash(other) && slash(*separator),
        _ => false,
    };
    if prefixed_device {
        let rest = &text[4..];
        !has_drive(rest) || rest.as_bytes().get(2).is_some_and(|b| !slash(*b))
    } else {
        slash(*second)
    }
}

fn decode_path(input: &str) -> Option<Cow<'_, str>> {
    let Some(first) = input.find('%') else { return Some(Cow::Borrowed(input)) };
    let mut result = Vec::with_capacity(input.len());
    result.extend_from_slice(&input.as_bytes()[..first]);
    let mut cursor = input.as_bytes().get(first..)?;
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    while let [head, tail @ ..] = cursor {
        if let (b'%', [high, low, rest @ ..]) = (*head, tail)
            && let (Some(high), Some(low)) = (nibble(*high), nibble(*low))
        {
            result.push(high * 16 + low);
            cursor = rest;
        } else {
            result.push(*head);
            cursor = tail;
        }
    }
    String::from_utf8(result).ok().map(Cow::Owned)
}

struct SourceStyles<'a> {
    sequence: &'a [Style],
    ids: HashMap<&'a str, usize>,
    names: HashMap<String, usize>,
}

impl<'a> SourceStyles<'a> {
    fn new(sheet: &'a StyleSheet) -> Self {
        let sequence = &sheet.styles;
        let mut ids = HashMap::with_capacity(sequence.len());
        let mut names = HashMap::with_capacity(sequence.len());
        for (index, style) in sequence.iter().enumerate() {
            ids.entry(style.id.as_str()).or_insert(index);
            names.entry(style.name.to_ascii_lowercase()).or_insert(index);
        }
        Self { sequence, ids, names }
    }

    fn find(&self, name: &str) -> Option<&'a Style> {
        let index = self.ids.get(name).or_else(|| self.names.get(&name.to_ascii_lowercase()))?;
        self.sequence.get(*index)
    }

    fn get(&self, id: &str) -> Option<&'a Style> {
        self.sequence.get(*self.ids.get(id)?)
    }
}

struct TargetStyles {
    ids: HashSet<String>,
    names: HashMap<String, usize>,
    suffixes: HashMap<String, usize>,
}

impl TargetStyles {
    fn new(sheet: &StyleSheet) -> Self {
        let mut target =
            Self { ids: HashSet::with_capacity(sheet.styles.len()), names: HashMap::with_capacity(sheet.styles.len()), suffixes: HashMap::new() };
        for (index, style) in sheet.styles.iter().enumerate() {
            target.ids.insert(style.id.clone());
            target.names.entry(style.name.to_ascii_lowercase()).or_insert(index);
        }
        target
    }

    fn named(&self, style: &Style) -> Option<usize> {
        self.names.get(&style.name.to_ascii_lowercase()).copied()
    }

    fn claim(&mut self, style: &Style) -> String {
        if self.ids.insert(style.id.clone()) {
            return style.id.clone();
        }
        let stem: String = style.name.chars().filter(|letter| letter.is_alphanumeric()).collect();
        let stem = if stem.is_empty() { String::from("Style") } else { stem };
        if self.ids.insert(stem.clone()) {
            return stem;
        }
        let number = self.suffixes.entry(stem.clone()).or_insert(1);
        loop {
            let candidate = format!("{stem}{number}");
            *number += 1;
            if self.ids.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

pub fn copy_styles(doc: &mut Document, source: &Document, ids: &[String]) -> Value {
    transfer(doc, source, ids.iter().map(String::as_str))
}

fn transfer<'a>(doc: &mut Document, source: &'a Document, ids: impl IntoIterator<Item = &'a str>) -> Value {
    transfer_with_index(doc, source, SourceStyles::new(&source.styles), ids)
}

fn transfer_with_index<'a>(doc: &mut Document, source: &'a Document, input: SourceStyles<'a>, ids: impl IntoIterator<Item = &'a str>) -> Value {
    let mut output = TargetStyles::new(&doc.styles);
    let mut selected = HashSet::new();
    let mut remaining = Vec::new();
    for id in ids {
        remaining.push(id);
        while let Some(id) = remaining.pop().filter(|_| selected.len() < STYLE_LIMIT) {
            let Some(style) = input.get(id) else { continue };
            if !selected.insert(style.id.as_str()) {
                continue;
            }
            if let Some(base) = style.based_on.as_deref().and_then(|id| input.get(id)).filter(|style| output.named(style).is_none()) {
                remaining.push(&base.id);
            }
            if let Some(linked) = style.linked.as_deref().and_then(|id| input.get(id)).filter(|linked| linked.linked.as_deref() == Some(&style.id)) {
                remaining.push(&linked.id);
            }
        }
        if selected.len() >= STYLE_LIMIT {
            break;
        }
    }

    let sheet = Arc::make_mut(&mut doc.styles);
    let mut copied = HashMap::with_capacity(selected.len());
    let mut chosen = Vec::with_capacity(selected.len());
    let mut added = Vec::new();
    let mut replaced = Vec::new();
    let mut skipped = Vec::new();
    for style in input.sequence.iter().filter(|style| selected.contains(style.id.as_str())) {
        let index = if let Some(index) = output.named(style) {
            if sheet.styles[index].kind != style.kind {
                skipped.push(style.name.as_str());
                continue;
            }
            replaced.push(style.name.as_str());
            index
        } else {
            added.push(style.name.as_str());
            sheet.styles.len()
        };

        let mut record = style.clone();
        if let Some(old) = sheet.styles.get_mut(index) {
            record.id.clone_from(&old.id);
            record.builtin |= old.builtin;
            *old = record;
        } else {
            record.id = output.claim(style);
            output.names.insert(style.name.to_ascii_lowercase(), index);
            sheet.styles.push(record);
        }
        copied.insert(style.id.as_str(), index);
        chosen.push((style, index));
    }

    let copied_ids: HashMap<_, _> = copied.iter().map(|(&id, &index)| (id, sheet.styles[index].id.clone())).collect();
    let reference = |id: &str| copied.get(id).copied().or_else(|| output.named(input.get(id)?));
    let mut imported = ImportLists::new(source, &doc.numbering);
    for (style, index) in chosen {
        let sheet = &doc.styles.styles;
        let resolved = |id: usize| sheet.get(id).map(|s| s.id.clone());
        let parent = style.based_on.as_deref().and_then(reference).filter(|&id| id != index).and_then(resolved);
        let next = style.next.as_deref().and_then(reference).and_then(resolved);
        let linked = style.linked.as_deref().and_then(|id| copied.get(id).copied()).and_then(resolved);
        let rebind = |id: &str| copied_ids.get(id).cloned().or_else(|| output.ids.contains(id).then(|| id.to_owned()));
        let mut numbering = style.para.numbering;
        if let Some(n) = &mut numbering
            && n.num() != 0
        {
            if let Some(mapped) = imported.copy(doc, n.num(), rebind) {
                n.set_definition(mapped);
            } else {
                numbering = None;
            }
        }
        let record = &mut Arc::make_mut(&mut doc.styles).styles[index];
        record.based_on = parent;
        record.next = next;
        record.linked = linked;
        record.para.numbering = numbering;
        record.numbering_from_base &= numbering.is_none();
    }
    super::fmt_revisions::recompute_inherited_numbering(Arc::make_mut(&mut doc.styles));
    json!({"added": added, "replaced": replaced, "skipped": skipped})
}

struct ImportLists<'a> {
    source: &'a Document,
    index: NumberingIndex<'a>,
    next_abs: Option<u32>,
    next_list: Option<u32>,
    next_bullet: Option<u32>,
    next_media: usize,
    definitions: HashMap<u32, u32>,
    lists: HashMap<u32, u32>,
    bullets: HashMap<u32, u32>,
}

impl<'a> ImportLists<'a> {
    fn new(source: &'a Document, target: &Numbering) -> Self {
        Self {
            source,
            index: NumberingIndex::new(&source.numbering),
            next_abs: target.abstracts.iter().map(|item| item.id).max().map_or(Some(0), |id| id.checked_add(1)),
            next_list: target.nums.iter().map(|item| item.id).max().map_or(Some(1), |id| id.checked_add(1)),
            next_bullet: target.bullets.last_key_value().map_or(Some(0), |(&id, _)| id.checked_add(1)),
            next_media: 1,
            definitions: HashMap::new(),
            lists: HashMap::new(),
            bullets: HashMap::new(),
        }
    }

    fn level(&mut self, doc: &mut Document, record: &mut Level, style: &impl Fn(&str) -> Option<String>) {
        record.style = record.style.as_deref().and_then(style);
        record.picture = record.picture.and_then(|id| self.picture(doc, id));
    }

    fn picture(&mut self, doc: &mut Document, source: u32) -> Option<u32> {
        if let Some(&mapped) = self.bullets.get(&source) {
            return Some(mapped);
        }
        let mut bullet = self.source.numbering.bullets.get(&source)?.clone();
        let id = self.next_bullet?;
        if let Some(key) = bullet.media.take()
            && let Some(asset) = self.source.media.get(&key)
        {
            let target = match doc.media.get(&key) {
                Some(current) if current.as_slice() == asset.as_slice() => key,
                None => {
                    doc.media.insert(key.clone(), Arc::clone(asset));
                    key
                }
                Some(_) => {
                    let extension = Path::new(&key)
                        .extension()
                        .and_then(|part| part.to_str())
                        .filter(|ext| ext.len() <= 12 && ext.bytes().all(|byte| byte.is_ascii_alphanumeric()))
                        .unwrap_or("bin");
                    loop {
                        let generated = format!("templateBullet{}.{}", self.next_media, extension);
                        self.next_media = self.next_media.checked_add(1)?;
                        if !doc.media.contains_key(&generated) {
                            doc.media.insert(generated.clone(), Arc::clone(asset));
                            break generated;
                        }
                    }
                }
            };
            bullet.media = Some(target);
        }
        Arc::make_mut(&mut doc.numbering).bullets.insert(id, bullet);
        self.bullets.insert(source, id);
        self.next_bullet = id.checked_add(1);
        Some(id)
    }

    fn copy(&mut self, doc: &mut Document, source: u32, style: impl Fn(&str) -> Option<String>) -> Option<u32> {
        if let Some(&mapped) = self.lists.get(&source) {
            return Some(mapped);
        }
        let mut instance = self.index.num(source)?.clone();
        let id = self.next_list?;
        let abstract_id = if let Some(&existing) = self.definitions.get(&instance.abstract_id) {
            existing
        } else {
            let mut definition = self.index.abstract_of(source)?.clone();
            let new = self.next_abs?;
            self.definitions.insert(definition.id, new);
            self.next_abs = new.checked_add(1);
            definition.id = new;
            definition.style_link = definition.style_link.as_deref().and_then(&style);
            for level in &mut definition.levels {
                self.level(doc, level, &style);
            }
            Arc::make_mut(&mut doc.numbering).abstracts.push(definition);
            new
        };
        for (_, level) in &mut instance.level_overrides {
            self.level(doc, level, &style);
        }
        instance.id = id;
        instance.abstract_id = abstract_id;
        Arc::make_mut(&mut doc.numbering).nums.push(instance);
        self.next_list = id.checked_add(1);
        self.lists.insert(source, id);
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{
        numbering::{ListKind, PictureBullet},
        props::NumRef,
    };

    fn template() -> Document {
        let mut doc = Document::new();
        let number = Arc::make_mut(&mut doc.numbering).add_list(ListKind::Numbered);
        let sheet = Arc::make_mut(&mut doc.styles);
        sheet.get_mut("Heading1").unwrap().chr.size = Some(26.5);
        for (id, parent) in [("Evidence", "Normal"), ("Finding", "Evidence"), ("Steps", "Normal")] {
            let mut style = Style { id: id.into(), name: id.into(), based_on: Some(parent.into()), ..Default::default() };
            if id == "Finding" {
                style.chr.italic = Some(true);
            }
            if id == "Steps" {
                style.para.numbering = Some(NumRef::new(number, 0));
            }
            sheet.upsert(style);
        }
        doc
    }

    fn fixture() -> (tempfile::TempDir, String) {
        let folder = tempfile::tempdir().unwrap();
        let filename = folder.path().join("Design.dotx");
        crate::io::save_path(&filename, &template()).unwrap();
        (folder, filename.to_str().unwrap().to_owned())
    }

    fn command(editor: &mut Session, action: &str, args: Value) -> Value {
        editor.run(action, &args).unwrap()
    }

    fn assert_imported(doc: &Document) {
        let entry = |id: &str| doc.styles.get(id).unwrap();
        assert_eq!(entry("Heading1").chr.size, Some(26.5));
        assert_eq!(entry("Finding").based_on.as_deref(), Some("Evidence"));
        let reference = entry("Steps").para.numbering.unwrap().num();
        assert!(doc.numbering.nums.iter().any(|instance| instance.id == reference));
    }

    #[test]
    fn refresh_restores_the_previous_catalog_and_can_be_replayed() {
        let (folder, file) = fixture();
        let mut book = Session::new(Document::new());
        let original = book.doc.styles.clone();
        let result = command(&mut book, "tools.attachTemplate", json!({"path":file}));
        assert_eq!(result["template"], file);
        let summary = command(&mut book, "tools.updateStyles", json!({}));
        assert!(summary["replaced"].as_array().unwrap().iter().filter_map(Value::as_str).any(|n| n.eq_ignore_ascii_case("Heading 1")));
        assert_imported(&book.doc);
        // Neither history direction should need to re-open a template.
        folder.close().unwrap();
        for action in ["edit.undo", "edit.redo", "edit.undo"] {
            command(&mut book, action, json!({}));
            if action == "edit.redo" {
                assert_imported(&book.doc);
            } else {
                assert_eq!(book.doc.styles, original);
            }
        }
        assert!(book.run("tools.updateStyles", &json!({"path":file})).is_err());
        assert_eq!(book.doc.styles, original);
    }

    #[test]
    fn organizer_history_keeps_ids_and_discards_failed_renames() {
        let (_hold, file) = fixture();
        let mut book = Session::new(Document::new());
        let index = command(&mut book, "styles.organizer", json!({"path":file}));
        assert_eq!(index["document"], style_list(&book.doc));
        assert!(index["file"]["styles"].as_array().unwrap().iter().any(|item| item["name"] == "Finding"));
        let initial = book.doc.styles.clone();
        let copied = command(&mut book, "styles.copyFrom", json!({"path":file,"styles":["Finding"]}));
        assert_eq!(copied["added"], json!(["Evidence", "Finding"]));
        let after_copy = book.doc.styles.clone();
        assert_eq!(after_copy.get("Finding").unwrap().chr.italic, Some(true));
        let rename = |from: &str, to: &str| json!({"style":from, "name":to});
        command(&mut book, "styles.rename", rename("Finding", "Observation"));
        let renamed = book.doc.styles.clone();
        assert_eq!(renamed.find("Observation").unwrap().id, "Finding");
        for invalid in [rename("Observation", "Evidence"), rename("Normal", "Manuscript")] {
            assert!(book.run("styles.rename", &invalid).is_err());
            assert_eq!(book.doc.styles, renamed);
        }
        for (action, expected) in [("edit.undo", &after_copy), ("edit.undo", &initial), ("edit.redo", &after_copy), ("edit.redo", &renamed)] {
            command(&mut book, action, json!({}));
            assert_eq!(&book.doc.styles, expected);
        }
    }

    #[test]
    fn relative_template_resolution_is_an_explicit_user_action() {
        let (folder, file) = fixture();
        let document = folder.path().join("Inspection.docx");
        let mut draft = Document::new();
        draft.settings.link_styles = true;
        draft.settings.attached_template = Some("Design.dotx".into());
        crate::io::save_path(&document, &draft).unwrap();
        for available in [true, false] {
            let mut book = Session::new(Document::new());
            if !available {
                std::fs::remove_file(&file).unwrap();
            }
            command(&mut book, "file.open", json!({"path": document}));
            assert_eq!(book.doc.settings.attached_template, draft.settings.attached_template);
            assert!(book.doc.settings.link_styles && !book.dirty);
            assert_eq!(book.doc.styles.get("Heading1").unwrap().chr.size, draft.styles.get("Heading1").unwrap().chr.size);
            assert!(book.doc.styles.get("Finding").is_none());
            let outcome = book.run("tools.updateStyles", &json!({}));
            assert_eq!(outcome.is_ok(), available, "{outcome:?}");
            if available {
                assert_imported(&book.doc);
            }
        }
    }

    #[test]
    fn supplied_template_bytes_are_independent_of_the_document_location() {
        let binary = skaf_docs_docx::write(&template()).unwrap();
        let input = json!({"path":"Design.dotx","data":crate::cmd::insert::base64_encode(&binary)});
        for origin in ["//?/C:/work/Report.docx", "//server/shared/Report.docx"] {
            let mut session = Session::new(Document::new());
            session.path = Some(origin.into());
            let mut attach = input.clone();
            attach["update"] = Value::Bool(true);
            command(&mut session, "tools.attachTemplate", attach);
            assert_eq!(session.doc.styles.get("Heading1").unwrap().chr.size, Some(26.5));
            command(&mut session, "tools.updateStyles", input.clone());
            let catalog = command(&mut session, "styles.organizer", input.clone());
            let names = catalog["file"]["styles"].as_array().unwrap();
            assert!(names.iter().any(|item| item["name"] == "Finding"));
            let mut apply = input.clone();
            apply["styles"] = json!(["Finding"]);
            command(&mut session, "styles.copyFrom", apply);
            assert!(session.doc.styles.get("Finding").is_some());
        }
    }
    #[test]
    fn missing_bytes_do_not_trigger_relative_network_reads() {
        let mut session = Session::new(Document::new());
        session.path = Some("//server/shared/Report.docx".into());
        let denied = session.run("tools.updateStyles", &json!({"path":"Design.dotx"})).unwrap_err();
        assert!(denied.to_string().contains("not a local file"));
    }

    #[test]
    fn template_references_become_local_paths() {
        for (path, base, expected) in [
            ("file:///C:/Users/A%20B/T.dotx", None, "C:/Users/A B/T.dotx"),
            ("file:///home/a/T.dotx", None, "/home/a/T.dotx"),
            ("file://localhost/home/a/T.dotx", None, "/home/a/T.dotx"),
            ("T.dotx", Some("/docs/Letter.docx"), "/docs/T.dotx"),
            ("T.dotx", Some("//?/C:/docs/Letter.docx"), "//?/C:/docs/T.dotx"),
        ] {
            assert_eq!(local_path(path, base.map(Path::new)), Some(expected.into()), "{path}");
        }
        let host_paths = [
            r"\\evil.example\share\T.dotx",
            "//evil.example/share/T.dotx",
            r"\\?\UNC\evil.example\share\T.dotx",
            "file://evil.example/share/T.dotx",
            "file:////evil.example/share/T.dotx",
            "FILE://Evil.Example/T.dotx",
            r"\??\UNC\evil.example\share\T.dotx",
            "/??/UNC/evil.example/share/T.dotx",
            r"\??/UNC\evil.example\share\T.dotx",
            r"\??\GLOBALROOT\Device\Mup\evil.example\share\T.dotx",
            r"\\.\UNC\evil.example\share\T.dotx",
            "https://example.com/T.dotx",
            "FILE:%2f%2f%2f%2fexample/share/T.dotx",
            "file:///tmp/%00.dotx",
        ];
        for invalid in host_paths {
            for base in [None, Some(Path::new("/docs/Letter.docx"))] {
                assert!(local_path(invalid, base).is_none(), "{invalid}");
            }
        }
        for relative in ["T.dotx", "file:T.dotx"] {
            assert!(local_path(relative, Some(Path::new("//server/share/input.docx"))).is_none());
        }
        for local in
            [r"\??\C:\Templates\T.dotx", r"\??\C:", r"\\?\C:\Templates\T.dotx", r"\\.\C:\Templates\T.dotx", "//?/C:/Templates/T.dotx", r"\\?\C:"]
        {
            assert!(!is_network_path(local), "{local}");
        }
        for remote in
            [r"\??\C:evil", r"\\?\UNC\host\share\T.dotx", "//./UNC/host/share/T.dotx", r"\\host\share\T.dotx", r"\\?\C:evil", r"\\.\PhysicalDrive0"]
        {
            assert!(is_network_path(remote), "{remote}");
        }
        for literal in ["100%", "%zz%4"] {
            assert_eq!(decode_path(literal).as_deref(), Some(literal));
        }
    }

    #[test]
    fn copying_a_numbered_style_carries_bullet_images_and_list_overrides() {
        let mut src = template();
        let asset = Arc::new(vec![1, 2, 3]);
        src.media.insert("bullet.png".into(), Arc::clone(&asset));
        let list = src.styles.get("Steps").unwrap().para.numbering.unwrap().num();
        let numbering = Arc::make_mut(&mut src.numbering);
        numbering.bullets.insert(3, PictureBullet { size: [10., 10.], media: Some("bullet.png".into()) });
        numbering.abstracts[0].levels[0].picture = Some(3);
        numbering.abstracts[0].restart_after_section_break = true;
        numbering
            .nums
            .iter_mut()
            .find(|entry| entry.id == list)
            .unwrap()
            .level_overrides
            .push((0, Level { picture: Some(3), style: Some("Steps".into()), ..Level::default() }));

        let mut dest = Document::new();
        dest.media.insert("bullet.png".into(), Arc::new(vec![4, 5, 6]));
        copy_styles(&mut dest, &src, &["Steps".into()]);
        let inserted = dest.styles.find("Steps").unwrap().para.numbering.unwrap().num();
        let index = NumberingIndex::new(&dest.numbering);
        let abstract_list = index.abstract_of(inserted).unwrap();
        let definition = &abstract_list.levels[0];
        let instance = &index.num(inserted).unwrap().level_overrides[0].1;
        assert!(abstract_list.restart_after_section_break);
        assert_eq!(definition.picture, instance.picture);
        assert_eq!(instance.style.as_deref(), Some("Steps"));
        let mapped = definition.picture.unwrap();
        let target = &dest.numbering.bullets[&mapped].media.clone().unwrap();
        assert_ne!(target, "bullet.png");
        assert!(Arc::ptr_eq(&dest.media[target], &asset));
        assert_eq!(dest.media["bullet.png"].as_slice(), &[4, 5, 6]);
    }
}
