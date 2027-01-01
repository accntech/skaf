use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use document::{
    Path as DocPath,
    para::{OBJ, PAGE_BREAK, Run},
};

use super::{
    Block, Blocks, CharProps, CmdError, CmdResult, Document, InlineObject, MergeState, Paragraph, Part, PartKind, SectionProps, SectionStart,
    Session, StoryRef, Value, json, p, para_block,
};
use crate::cmd::references::{field_arg, field_words, first_field_argument};

pub(super) fn step(s: &mut Session, delta: i64) -> CmdResult {
    let current = i64::try_from(s.merge.record).unwrap_or(i64::MAX);
    go_to(s, current.saturating_add(delta))
}

pub(super) fn go_to(s: &mut Session, requested: i64) -> CmdResult {
    let limit = s.merge.rows.len().max(1);
    let record = usize::try_from(requested.max(0)).unwrap_or(usize::MAX).min(limit - 1);
    s.merge.record = record;
    s.merge.preview = true;
    refresh(s);
    Ok(json!({"record": record + 1, "of": limit}))
}

const ADDRESS_FIELDS: [(&str, &[&str]); 9] = [
    ("firstName", &["firstname", "first", "givenname"]),
    ("lastName", &["lastname", "last", "surname", "familyname"]),
    ("company", &["company", "organization", "companyname"]),
    ("address", &["address", "addressline1", "address1", "street"]),
    ("city", &["city", "town"]),
    ("state", &["state", "province", "region"]),
    ("postal", &["postalcode", "zip", "zipcode", "postcode"]),
    ("country", &["country"]),
    ("title", &["title", "courtesytitle"]),
];

fn address_columns(headers: &[String]) -> [Option<usize>; ADDRESS_FIELDS.len()] {
    let mut columns = [None; ADDRESS_FIELDS.len()];
    for (index, header) in headers.iter().enumerate() {
        let name: String = header.chars().filter(|&c| c != ' ' && c != '_').map(|c| c.to_ascii_lowercase()).collect();
        if let Some(field) = ADDRESS_FIELDS.iter().position(|(_, aliases)| aliases.contains(&name.as_str())) {
            columns[field].get_or_insert(index);
        }
    }
    columns
}

pub(super) fn address_map(headers: &[String]) -> Value {
    let parts =
        ADDRESS_FIELDS.into_iter().zip(address_columns(headers)).map(|((key, _), index)| (key.to_owned(), json!(index.map(|index| &headers[index]))));
    Value::Object(parts.collect())
}

fn fallback_key(s: &str) -> String {
    s.chars().map(|c| if c == ' ' { '_' } else { c.to_ascii_lowercase() }).collect()
}

struct Columns {
    exact: HashMap<String, usize>,
    fallback: HashMap<String, Option<usize>>,
}

impl Columns {
    fn build(headers: &[String]) -> Self {
        let mut exact = HashMap::with_capacity(headers.len());
        let mut fallback = HashMap::with_capacity(headers.len());
        for (index, name) in headers.iter().enumerate() {
            exact.entry(name.to_ascii_lowercase()).or_insert(index);
            fallback.entry(fallback_key(name)).and_modify(|entry| *entry = None).or_insert(Some(index));
        }
        Self { exact, fallback }
    }

    fn find(&self, field: &str) -> Option<usize> {
        self.exact.get(&field.to_ascii_lowercase()).copied().or_else(|| self.fallback.get(&fallback_key(field)).copied().flatten())
    }
}

pub fn field_column(headers: &[String], name: &str) -> Option<usize> {
    // Single-name lookups avoid allocating a full index.
    if let Some(index) = headers.iter().position(|header| header.eq_ignore_ascii_case(name)) {
        return Some(index);
    }
    let key = fallback_key(name);
    let mut matches = headers.iter().enumerate().filter(|(_, header)| fallback_key(header) == key);
    let (first, _) = matches.next()?;
    matches.next().is_none().then_some(first)
}

pub(super) struct Recipients<'a> {
    rows: &'a [Vec<String>],
    columns: Columns,
    address: [Option<usize>; ADDRESS_FIELDS.len()],
}

impl<'a> Recipients<'a> {
    pub(super) fn new(merge: &'a MergeState) -> Self {
        Self { rows: &merge.rows, columns: Columns::build(&merge.headers), address: address_columns(&merge.headers) }
    }

    fn get(&self, row: usize, column: Option<usize>) -> &'a str {
        column.and_then(|column| self.rows.get(row)?.get(column)).map_or("", String::as_str)
    }

    pub(super) fn address(&self, row: usize) -> String {
        let [first, last, company, street, city, region, postal, country, title] = self.address.map(|column| self.get(row, column));
        let name = joined([title, first, last], " ");
        let region = joined([region, postal], " ");
        let town = joined([city, &region], ", ");
        joined([&name, company, street, &town, country], "\n")
    }

    fn greeting(&self, row: usize) -> String {
        let name = joined([self.get(row, self.address[0]), self.get(row, self.address[1])], " ");
        if name.is_empty() { "Dear Sir or Madam,".into() } else { format!("Dear {name},") }
    }

    fn field(&self, row: usize, name: &str, instr: &str) -> (String, bool) {
        use crate::cmd::table_formula::{format_picture, merge_field_picture, parse_number};
        use layout::fields::apply_case_switch;
        let source = self.get(row, self.columns.find(name));
        let picture = merge_field_picture(instr);
        let formatted = picture.as_ref().and_then(|(picture, _)| {
            (!source.contains('%')).then(|| parse_number(source, None)).flatten().map(|number| format_picture(number, picture))
        });
        let is_numeric = formatted.is_some();
        let val = formatted.unwrap_or_else(|| source.to_owned());
        if let Some((_, Some(span))) = picture {
            (apply_case_switch(&instr[span.end..], apply_case_switch(&instr[..span.start], val)), is_numeric)
        } else {
            (apply_case_switch(instr, val), is_numeric)
        }
    }
}

fn joined<const N: usize>(parts: [&str; N], separator: &str) -> String {
    let mut out = String::new();
    for part in parts.into_iter().filter(|part| !part.is_empty()) {
        if !out.is_empty() {
            out.push_str(separator);
        }
        out.push_str(part);
    }
    out
}

pub(super) fn mergefield_name(instr: &str) -> Option<String> {
    let instr = instr.trim();
    let span = instr.find(|c: char| c == '"' || c.is_whitespace()).unwrap_or(instr.len());
    let (kind, rest) = instr.split_at(span);
    kind.eq_ignore_ascii_case("MERGEFIELD").then(|| field_words(rest).into_iter().next().map_or_else(String::new, |(name, _)| name))
}

#[derive(Clone, Copy)]
enum RuleKind {
    Show,
    Advance,
    Omit,
}

struct Rule<'a> {
    kind: RuleKind,
    name: String,
    field: &'a str,
    rest: &'a str,
}

impl Rule<'_> {
    fn evaluation(&self, data: &Recipients<'_>, row: usize) -> Action {
        let rest = self.rest.trim_start();
        let operator_end = rest.bytes().take_while(|byte| matches!(byte, b'<' | b'=' | b'>')).count();
        let (operator, terms) = rest.split_at(operator_end);
        let mut terms = field_words(terms).into_iter();
        let operand = terms.next().map_or_else(String::new, |(term, _)| term);
        let (result, numeric_picture) = data.field(row, &self.name, self.field);
        let numeric =
            |text: &str| if numeric_picture { crate::cmd::table_formula::parse_number(text, None) } else { text.trim().parse::<f64>().ok() };
        let order = numeric(&result).zip(numeric(&operand)).map_or_else(|| Some(result.cmp(&operand)), |(a, b)| a.partial_cmp(&b));
        let yes = match operator {
            "<>" => order != Some(Ordering::Equal),
            "<" => order == Some(Ordering::Less),
            ">" => order == Some(Ordering::Greater),
            "<=" => order.is_some_and(|order| order.is_le()),
            ">=" => order.is_some_and(|order| order.is_ge()),
            _ => order == Some(Ordering::Equal),
        };
        match self.kind {
            RuleKind::Show => Action::Text(terms.filter(|(_, quoted)| *quoted).nth(usize::from(!yes)).map_or_else(String::new, |(text, _)| text)),
            RuleKind::Advance if yes => Action::Advance,
            RuleKind::Omit if yes => Action::Omit,
            _ => Action::Text(String::new()),
        }
    }
}

enum MergeField<'a> {
    Value { name: String, instr: &'a str },
    Address,
    Greeting,
    RecordNumber,
    Next,
    Rule(Rule<'a>),
    InactiveRule,
}

impl<'a> MergeField<'a> {
    fn parse(instr: &'a str) -> Option<Self> {
        if let Some(name) = mergefield_name(instr) {
            return Some(Self::Value { name, instr });
        }
        let tag = instr.split_whitespace().next()?;
        let is = |expected| tag.eq_ignore_ascii_case(expected);
        if is("ADDRESSBLOCK") {
            return Some(Self::Address);
        }
        if is("GREETINGLINE") {
            return Some(Self::Greeting);
        }
        if is("MERGEREC") {
            return Some(Self::RecordNumber);
        }
        if is("NEXT") {
            return Some(Self::Next);
        }
        let kind = if is("IF") {
            RuleKind::Show
        } else if is("NEXTIF") {
            RuleKind::Advance
        } else if is("SKIPIF") {
            RuleKind::Omit
        } else {
            return None;
        };
        let rule = instr.split_once('{').and_then(|(_, rest)| {
            let (field, rest) = rest.split_once('}').unwrap_or((rest, ""));
            let name = mergefield_name(field)?;
            Some(Rule { kind, name, field, rest })
        });
        rule.map(Self::Rule).or_else(|| (!matches!(kind, RuleKind::Show)).then_some(Self::InactiveRule))
    }

    fn name(self) -> Option<String> {
        match self {
            Self::Value { name, .. } | Self::Rule(Rule { name, .. }) => Some(name),
            _ => None,
        }
    }

    fn placeholder(&self) -> String {
        match self {
            Self::Value { name, .. } => format!("«{name}»"),
            Self::Address => "«AddressBlock»".into(),
            Self::Greeting => "«GreetingLine»".into(),
            _ => String::new(),
        }
    }

    fn for_record(&self, data: &Recipients<'_>, row: usize) -> Action {
        match self {
            Self::Value { name, instr } => Action::Text(data.field(row, name, instr).0),
            Self::Address => Action::Text(data.address(row)),
            Self::Greeting => Action::Text(data.greeting(row)),
            Self::RecordNumber => Action::Text(row.saturating_add(1).to_string()),
            Self::Next => Action::Advance,
            Self::Rule(rule) => rule.evaluation(data, row),
            Self::InactiveRule => Action::Text(String::new()),
        }
    }
}

enum Action {
    Text(String),
    Omit,
    Advance,
}

fn object_field(object: &InlineObject) -> Option<MergeField<'_>> {
    let InlineObject::Field { instr, .. } = object else { return None };
    MergeField::parse(instr)
}

#[cfg(test)]
pub(super) fn placeholder(instr: &str) -> Option<String> {
    MergeField::parse(instr).map(|field| field.placeholder())
}

fn merge_stories(doc: &Document) -> impl Iterator<Item = StoryRef> + '_ {
    std::iter::once(StoryRef::Body).chain(header_parts(doc).map(|(id, _)| StoryRef::part(id)))
}

fn header_parts(doc: &Document) -> impl Iterator<Item = (u32, &Part)> {
    doc.parts.iter().filter_map(|(&id, part)| matches!(part.kind, PartKind::Header | PartKind::Footer).then_some((id, part)))
}

/// Put source column names in the Word field codes while retaining their switches.
pub fn bind_merge_fields(doc: &mut Document, names: &BTreeMap<String, String>) {
    if names.is_empty() {
        return;
    }
    let stories: Vec<_> = merge_stories(doc).collect();
    for story in stories {
        let mut edits = Vec::new();
        doc.visit_paragraphs(story, |path, paragraph| {
            let fields: Vec<_> = paragraph
                .objects
                .iter()
                .enumerate()
                .filter_map(|(index, object)| {
                    let InlineObject::Field { instr, .. } = object else { return None };
                    let scope = match MergeField::parse(instr)? {
                        MergeField::Value { .. } => 0..instr.len(),
                        MergeField::Rule(_) => {
                            let start = instr.find('{')? + 1;
                            let end = instr[start..].find('}').map_or(instr.len(), |end| start + end);
                            start..end
                        }
                        _ => return None,
                    };
                    let (range, old) = first_field_argument(&instr[scope.clone()])?;
                    let new = names.get(&old)?;
                    (old != *new).then_some((index, (scope.start + range.start)..(scope.start + range.end), old, new))
                })
                .collect();
            if !fields.is_empty() {
                edits.push((DocPath(path.to_vec()), fields));
            }
        });
        for (path, edits) in edits {
            if let Ok(paragraph) = doc.para_mut(story, &path) {
                for (index, range, old, new) in edits {
                    if let Some(InlineObject::Field { instr, result, .. }) = paragraph.objects.get_mut(index) {
                        instr.replace_range(range, &field_arg(new));
                        if *result == format!("«{old}»") {
                            *result = format!("«{new}»");
                        }
                    }
                }
                paragraph.touch();
            }
        }
    }
}

pub fn merge_fields(doc: &Document) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for story in merge_stories(doc) {
        for path in doc.para_paths(story) {
            let Some(paragraph) = doc.para(story, &path) else { continue };
            for field in paragraph.objects.iter().filter_map(object_field) {
                if let Some(name) = field.name()
                    && seen.insert(name.clone())
                {
                    names.push(name);
                }
            }
        }
    }
    names
}

pub fn has_merge_fields(doc: &Document) -> bool {
    has_fields(&doc.body, 0) || header_parts(doc).any(|(_, part)| has_fields(&part.blocks, 0))
}

pub(super) fn update_after_recipient_change(editor: &mut Session) {
    // Installing or filtering a list is allowed even in a protected document,
    // but the merge field results belong to that document's protected content.
    let may_write = !crate::cmd::protect::enforced(&editor.doc);
    update_merge_fields(editor, may_write);
}

pub fn refresh(editor: &mut Session) {
    update_merge_fields(editor, true);
}

enum MergeProjection<'a> {
    Template,
    Preview { merge: &'a MergeState, recipients: OnceCell<Recipients<'a>> },
}

impl<'a> MergeProjection<'a> {
    fn for_state(merge: &'a MergeState) -> Self {
        if merge.preview && !merge.rows.is_empty() { Self::Preview { merge, recipients: OnceCell::new() } } else { Self::Template }
    }

    fn show(&self, field: MergeField<'_>, row: &mut usize) -> String {
        match self {
            Self::Template => field.placeholder(),
            Self::Preview { merge, recipients } => {
                let data = recipients.get_or_init(|| Recipients::new(merge));
                match field.for_record(data, *row) {
                    Action::Text(text) => text,
                    Action::Advance => {
                        *row = row.saturating_add(1).min(data.rows.len());
                        String::new()
                    }
                    Action::Omit => String::new(),
                }
            }
        }
    }
}

fn update_merge_fields(s: &mut Session, may_write: bool) {
    if !may_write {
        return;
    }
    let stories: Vec<_> = merge_stories(&s.doc).collect();
    let projection = MergeProjection::for_state(&s.merge);
    let mut paths = Vec::new();
    let mut changes = Vec::new();
    for story in stories {
        let mut row = s.merge.record;
        s.doc.visit_paragraphs(story, |route, paragraph| {
            if paragraph.objects.iter().any(|obj| matches!(obj, InlineObject::Field { .. })) {
                paths.push(DocPath(route.to_vec()));
            }
        });
        for path in paths.drain(..) {
            let Some(paragraph) = s.doc.para(story, &path) else { continue };
            changes.extend(paragraph.objects.iter().enumerate().filter_map(|(index, object)| {
                let field = object_field(object)?;
                let value = projection.show(field, &mut row);
                matches!(object, InlineObject::Field { result, .. } if *result != value).then_some((index, value))
            }));
            if !changes.is_empty()
                && let Ok(paragraph) = s.doc.para_mut(story, &path)
            {
                for (index, value) in changes.drain(..) {
                    if let Some(InlineObject::Field { result, .. }) = paragraph.objects.get_mut(index) {
                        *result = value;
                    }
                }
                paragraph.touch();
            }
            changes.clear();
        }
    }
    s.touch();
}

/// Resolve one-based merge bounds into a zero-based, exclusive range.
pub fn merge_range(s: &Session, v: &Value) -> Result<(usize, usize), CmdError> {
    let count = s.merge.rows.len();
    let range = match v.get("records") {
        None | Some(Value::Null) => numbered_records(v, count)?,
        Some(Value::String(mode)) if mode.trim() == "all" => numbered_records(v, count)?,
        Some(Value::String(mode)) if mode.trim() == "current" => {
            let start = s.merge.record.min(count.saturating_sub(1));
            start..start.saturating_add(1).min(count)
        }
        _ => return Err(CmdError::Params("Choose all or current for `records`.".into())),
    };
    if range.is_empty() {
        return Err(CmdError::Failed(format!("no records from {} to {} (the list has {count})", range.start.saturating_add(1), range.end)));
    }
    Ok((range.start, range.end))
}

fn numbered_records(args: &Value, count: usize) -> Result<std::ops::Range<usize>, CmdError> {
    let mut bounds = [1, count];
    for (slot, name) in bounds.iter_mut().zip(["from", "to"]) {
        let Some(input) = args.get(name).filter(|value| !value.is_null()) else { continue };
        match input.as_u64() {
            Some(n @ 1..) => *slot = usize::try_from(n).unwrap_or(usize::MAX),
            _ => return Err(CmdError::Params(format!("`{name}` must be a positive record number"))),
        }
    }
    Ok(bounds[0] - 1..bounds[1].min(count))
}

const MAX_DEPTH: usize = 32;
const MAX_MERGED_BLOCKS: usize = 200_000;
const MAX_OUTPUT_ITEMS: usize = 1_000_000;
const MAX_OUTPUT_BYTES: usize = 256 << 20;

#[derive(Default)]
struct Usage {
    items: usize,
    bytes: usize,
}

impl Usage {
    fn charge(&mut self, items: usize, bytes: usize) -> Result<(), CmdError> {
        self.items = self.items.saturating_add(items);
        self.bytes = self.bytes.saturating_add(bytes);
        if self.items > MAX_OUTPUT_ITEMS || self.bytes > MAX_OUTPUT_BYTES {
            return Err(CmdError::Failed("the merged document exceeds the output limit; choose fewer records".into()));
        }
        Ok(())
    }

    fn measure(&mut self, blocks: &Blocks, depth: usize) -> Result<(), CmdError> {
        if depth > MAX_DEPTH {
            return Err(CmdError::Failed("the merged document contains tables nested too deeply".into()));
        }
        for block in blocks {
            match block.as_ref() {
                Block::Text(p) => self.charge(1usize.saturating_add(p.objects.len()).saturating_add(p.runs.len()), p.len())?,
                Block::Grid(table) => {
                    self.charge(1usize.saturating_add(table.rows.len()), 0)?;
                    for cell in table.rows.iter().flat_map(|row| &row.cells) {
                        self.charge(1, 0)?;
                        self.measure(&cell.blocks, depth + 1)?;
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn finish(s: &mut Session, params: &Value) -> CmdResult {
    finish_merge(s, params, p::str(params, "path"))
}

pub(super) fn print_documents(s: &mut Session, params: &Value) -> CmdResult {
    let merged = finish_merge(s, params, None)?;
    s.push_ui_request(json!({"open": "print"}));
    Ok(merged)
}

fn finish_merge(s: &mut Session, params: &Value, path: Option<&str>) -> CmdResult {
    let (from, to) = merge_range(s, params)?;
    let (target, count) = merged_document(&s.doc, &s.merge, from, to)?;
    if let Some(path) = path {
        crate::io::save_path(Path::new(path), &target).map_err(CmdError::Failed)?;
        return Ok(json!({"records": count, "path": path}));
    }
    s.add_document(target);
    s.dirty = true;
    Ok(json!({"records": count}))
}

/// Render only the requested record. A skip rule can exclude it from output.
pub fn merge_record(template: &Document, merge: &MergeState, record: usize) -> Result<Option<Document>, CmdError> {
    if record >= merge.rows.len() {
        return Err(CmdError::Params("Choose a record from the recipient list.".into()));
    }
    let (document, count) = merged_document(template, merge, record, record + 1)?;
    Ok((count != 0).then_some(document))
}

fn merged_document(template: &Document, merge: &MergeState, from: usize, to: usize) -> Result<(Document, usize), CmdError> {
    let directory = merge.kind == "directory";
    let data = Recipients::new(merge);
    let mut target = template.clone();
    target.body.clear();
    let headers: Vec<_> = header_parts(template).filter(|(_, part)| has_fields(&part.blocks, 0)).collect();
    let separate = !directory && !headers.is_empty();
    let mut used = Usage::default();
    let mut body_size = Usage::default();
    body_size.measure(&template.body, 0)?;
    let mut header_size = Usage::default();
    for (_, header) in &headers {
        header_size.measure(&header.blocks, 0)?;
    }
    let mut next = from;
    let mut count = 0;
    let mut first_kept = None;
    let mut section = None;
    while next < to {
        if target.body.len().saturating_add(template.body.len()) > MAX_MERGED_BLOCKS {
            return Err(CmdError::Failed("the merged document exceeds the output limit; choose fewer records".into()));
        }
        used.charge(body_size.items, body_size.bytes)?;
        let record = next;
        let mut letter = template.body.clone();
        let kept = render_blocks(&mut letter, &data, &mut next, to, 0, &mut used)?;
        next = next.saturating_add(1);
        if !kept {
            continue;
        }
        first_kept.get_or_insert(record);
        if separate {
            used.charge(header_size.items, header_size.bytes)?;
            let mut mappings = HashMap::with_capacity(headers.len());
            for &(id, header) in &headers {
                let mut blocks = header.blocks.clone();
                let mut row = record;
                render_blocks(&mut blocks, &data, &mut row, to, 0, &mut used)?;
                let fresh = target
                    .try_add_part(header.kind, blocks)
                    .map_err(|_| CmdError::Failed("Reduce the number of headers and footers before merging.".into()))?;
                if let Some(copy) = target.parts.get_mut(&fresh) {
                    copy.body = header.body;
                }
                mappings.insert(id, fresh);
            }
            let next_section = relink_letter(&mut letter, &template.last_section, &mappings);
            if let Some(previous) = section.replace(next_section) {
                let tail = last_paragraph(&mut target.body)?;
                tail.section = Some(Box::new(previous));
            }
        } else if count != 0 && !directory {
            let tail = last_paragraph(&mut target.body)?;
            let at = tail.len();
            let props = tail.props_at(at).clone();
            tail.insert_text(at, PAGE_BREAK.encode_utf8(&mut [0; 4]), &props)?;
        }
        target.body.extend(letter);
        count += 1;
    }
    if let Some(section) = section {
        for &(id, _) in &headers {
            target.parts.remove(&id);
        }
        target.last_section = section;
    } else {
        used.charge(header_size.items, header_size.bytes)?;
        for &(id, _) in &headers {
            if let Some(part) = target.parts.get_mut(&id) {
                let mut row = first_kept.unwrap_or(from);
                render_blocks(&mut part.blocks, &data, &mut row, to, 0, &mut used)?;
            }
        }
    }
    target.ensure_nonempty();
    Ok((target, count))
}

fn last_paragraph(blocks: &mut Blocks) -> Result<&mut Paragraph, CmdError> {
    if blocks.last().is_none_or(|block| !matches!(block.as_ref(), Block::Text(_))) {
        blocks.push(para_block(Paragraph::new()));
    }
    // The append above guarantees a paragraph at this index.
    let index = blocks.len() - 1;
    match Arc::make_mut(&mut blocks[index]) {
        Block::Text(paragraph) => Ok(paragraph),
        _ => Err(CmdError::Failed("could not append a merged section break".into())),
    }
}

fn relink_letter(letter: &mut Blocks, section: &SectionProps, mapping: &HashMap<u32, u32>) -> SectionProps {
    let mut first = true;
    let mut link = |section: &mut SectionProps| {
        for reference in [
            &mut section.headers.default,
            &mut section.headers.first,
            &mut section.headers.even,
            &mut section.footers.default,
            &mut section.footers.first,
            &mut section.footers.even,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(&mapped) = mapping.get(reference) {
                *reference = mapped;
            }
        }
        if first {
            section.start = SectionStart::NextPage;
            first = false;
        }
    };
    for block in letter {
        if block.as_para().is_some_and(|p| p.section.is_some())
            && let Block::Text(p) = Arc::make_mut(block)
            && let Some(section) = p.section.as_deref_mut()
        {
            link(section);
        }
    }
    let mut final_section = section.clone();
    link(&mut final_section);
    final_section
}

fn has_fields(blocks: &Blocks, depth: usize) -> bool {
    depth <= MAX_DEPTH
        && blocks.iter().any(|block| match block.as_ref() {
            Block::Text(paragraph) => paragraph.objects.iter().any(|object| object_field(object).is_some()),
            Block::Grid(table) => table.rows.iter().flat_map(|row| &row.cells).any(|cell| has_fields(&cell.blocks, depth + 1)),
        })
}

fn render_blocks(blocks: &mut Blocks, data: &Recipients<'_>, row: &mut usize, end: usize, depth: usize, used: &mut Usage) -> Result<bool, CmdError> {
    if depth > MAX_DEPTH {
        return Ok(true);
    }
    for block in blocks {
        match block.as_ref() {
            Block::Text(paragraph) => {
                let mut fields = Vec::new();
                for (offset, object) in paragraph.objects_with_offsets() {
                    let Some(field) = object_field(object) else { continue };
                    let selected = if *row < end { *row } else { data.rows.len() };
                    let value = match field.for_record(data, selected) {
                        Action::Text(value) => value,
                        Action::Omit => return Ok(false),
                        Action::Advance => {
                            *row = row.saturating_add(1).min(end);
                            String::new()
                        }
                    };
                    used.charge(1, value.len())?;
                    fields.push((offset, value));
                }
                if !fields.is_empty() {
                    *block = para_block(render_paragraph(paragraph, fields));
                }
            }
            Block::Grid(table) => {
                if table.rows.iter().flat_map(|row| &row.cells).any(|cell| has_fields(&cell.blocks, depth + 1))
                    && let Block::Grid(table) = Arc::make_mut(block)
                {
                    for cell in table.rows.iter_mut().flat_map(|row| &mut row.cells) {
                        if !render_blocks(&mut cell.blocks, data, row, end, depth + 1, used)? {
                            return Ok(false);
                        }
                    }
                }
            }
        }
    }
    Ok(true)
}

fn render_paragraph(source: &Paragraph, fields: Vec<(usize, String)>) -> Paragraph {
    let mut output = Paragraph::new();
    output.props.clone_from(&source.props);
    output.mark.clone_from(&source.mark);
    output.section.clone_from(&source.section);
    output.text = String::with_capacity(source.text.len());
    let mut originals = source.objects.iter();
    let mut formatting = source.run_ranges().peekable();
    let mut fields = fields.into_iter().peekable();
    let mut first_field = None;
    for (offset, scalar) in source.text.char_indices() {
        let object = if scalar == OBJ { originals.next() } else { None };
        while formatting.next_if(|(run, _)| run.end <= offset).is_some() {}
        let props = formatting.peek().map_or(&source.mark, |(_, props)| *props);
        let before = output.text.len();
        if let Some((_, value)) = fields.next_if(|(field, _)| *field == offset) {
            if value.contains(OBJ) {
                output.text.extend(value.chars().filter(|&scalar| scalar != OBJ));
            } else {
                output.text.push_str(&value);
            }
            if offset == 0 {
                first_field = Some((output.text.len(), props));
            }
        } else {
            output.text.push(scalar);
            if let Some(object) = object {
                output.objects.push(object.clone());
            }
        }
        let added = output.text.len() - before;
        if added > 0 {
            append_run(&mut output.runs, added, props);
        }
    }
    if let Some((_, props)) = first_field.filter(|(length, _)| *length == output.text.len()) {
        let (inserted, deleted, revision) = (output.mark.ins, output.mark.del, output.mark.fmt_change.take());
        output.mark.clone_from(props);
        (output.mark.ins, output.mark.del, output.mark.fmt_change) = (inserted, deleted, revision);
    }
    output
}

fn append_run(runs: &mut Vec<Run>, length: usize, props: &CharProps) {
    if let Some(last) = runs.last_mut().filter(|last| last.props == *props) {
        last.len += length;
    } else {
        runs.push(Run::new(length, props.clone()));
    }
}
