//! Structured queries and metadata updates for file automation.
use super::{CmdError, CmdResult, Document, MAX_CUSTOM_NAME, MAX_CUSTOM_VALUE, Session, StoryRef, Value, cmd, json, p};
use skaf_docs_model::{Block, Blocks, InlineObject, Paragraph, para::OBJ};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Linked<'a> {
    #[serde(borrow)]
    link_target: Option<&'a str>,
    value: &'a str,
}

fn custom(doc: &mut Document, input: &Value) -> Result<(), CmdError> {
    let props = input.as_object().ok_or_else(|| CmdError::Params("In `custom`, map names to text, linked text values or null.".into()))?;
    let mut updates = Vec::new();
    for (name, val) in props {
        let invalid =
            || CmdError::Params(format!("For custom property `{name}`, supply up to {MAX_CUSTOM_VALUE} bytes of text, a linked text value or null."));
        let (text, link) = match val {
            Value::Null => continue,
            Value::String(raw) => (raw.as_str(), None),
            _ => {
                let data: Linked<'_> = serde::Deserialize::deserialize(val).map_err(|_| invalid())?;
                (data.value, Some(data.link_target))
            }
        };
        if text.len() > MAX_CUSTOM_VALUE {
            return Err(invalid());
        }
        if name.trim().is_empty() || name.chars().nth(MAX_CUSTOM_NAME).is_some() {
            return Err(CmdError::Params(format!("Use 1 to {MAX_CUSTOM_NAME} characters for a custom property name.")));
        }
        if link.flatten().is_some_and(|target| target.len() > MAX_CUSTOM_VALUE) {
            return Err(CmdError::Params(format!("Limit bookmark targets in custom properties to {MAX_CUSTOM_VALUE} bytes.")));
        }
        updates.push((name, text, link));
    }
    // Validate the whole batch before deleting anything. Names are matched
    // without case, so apply removals before assigning replacements.
    for (name, _) in props.iter().filter(|(_, value)| value.is_null()) {
        doc.remove_custom_prop(name);
    }
    for (name, text, target) in updates {
        doc.set_custom_prop(name, text);
        if let Some(bookmark) = target
            && let Some(row) = doc.custom_props.iter_mut().find(|x| x.name.eq_ignore_ascii_case(name))
        {
            row.link_target = bookmark.map(String::from);
        }
    }
    Ok(())
}
pub(super) fn properties(s: &mut Session, v: &Value) -> CmdResult {
    if let Some(changes) = v.get("custom") {
        custom(&mut s.doc, changes)?;
    }
    let metadata = &mut s.doc.core;
    for (field, dest) in [
        ("comments", &mut metadata.description),
        ("category", &mut metadata.category),
        ("title", &mut metadata.title),
        ("author", &mut metadata.creator),
        ("keywords", &mut metadata.keywords),
        ("subject", &mut metadata.subject),
    ] {
        if let Some(text) = p::str(v, field) {
            text.clone_into(dest);
        }
    }
    let mut result = json!(metadata);
    result["custom"] = json!(s.doc.custom_props);
    Ok(result)
}
fn general(doc: &Document, pages: usize) -> Value {
    json!({"properties":doc.core,"comments":doc.comments.len(),"pages":pages,"trackChanges":doc.settings.track_changes,"words":doc.word_count()})
}
pub(super) fn info(s: &mut Session, _: &Value) -> CmdResult {
    let l = s.layout();
    let mut output = general(&s.doc, l.pages.len());
    output["dirty"] = json!(s.dirty);
    output["path"] = json!(s.path.as_ref().map(|p| p.to_string_lossy()));
    output["sections"] = json!(s.doc.sections().len());
    output["paragraphs"] = json!(s.doc.paragraph_count());
    output["layoutMs"] = json!(l.ms);
    output["encrypted"] = json!(s.password.is_some());
    Ok(output)
}
#[derive(Default)]
struct Fields(Vec<Value>);
impl Fields {
    fn push(&mut self, code: &str, value: &str, cut: bool) {
        let name = skaf_docs_layout::fields::field_name(code);
        let depends = ["PAGE", "STYLEREF", "PAGEREF", "SECTION", "NUMPAGES", "SECTIONPAGES"].contains(&name.as_str());
        let mut entry = json!({"perPage":depends,"result":value,"code":code.trim()});
        if cut {
            entry["resultTruncated"] = Value::Bool(true);
        }
        self.0.push(entry);
    }
    fn scan(&mut self, blocks: &Blocks, level: usize) -> Option<()> {
        if level > 8 {
            return None;
        }
        for block in blocks {
            match block.as_ref() {
                Block::Grid(t) => {
                    for cell in t.rows.iter().flat_map(|r| &r.cells) {
                        self.scan(&cell.blocks, level + 1)?;
                    }
                }
                Block::Text(p) => {
                    for obj in &p.objects {
                        if let InlineObject::Field { instr, result, .. } = obj {
                            if self.0.len() == 200 {
                                return None;
                            }
                            self.push(instr, result, false);
                        }
                    }
                }
            }
        }
        Some(())
    }
    fn ranges(&mut self, doc: &Document, story: StoryRef) -> Option<()> {
        for range in doc.field_ranges(story) {
            if self.0.len() == 200 {
                return None;
            }
            let first = range.markers.content_start(OBJ.len_utf8());
            let contents = doc.copy_range(&first, &range.end).plain_text();
            let mut visible = contents.chars().filter(|&c| c != OBJ);
            let label: String = visible.by_ref().take(2000).collect();
            self.push(&range.instr, &label, visible.next().is_some());
        }
        Some(())
    }
}

fn summarize(doc: &Document, index: usize, p: &Paragraph, show: bool) -> Value {
    let style = p.props.style.as_deref().unwrap_or("Normal");
    let mut data = json!({"len":p.len(),"type":"paragraph","style":style,"index":index});
    if show {
        data["text"] = Value::String(p.plain_text());
    }
    if p.section.is_some() {
        data["sectionBreak"] = Value::Bool(true);
    }
    if let Some(id) = p.props.numbering.filter(|n| n.num() > 0) {
        data["list"] = json!({"level":id.level(),"num":id.num()});
    }
    if !p.props.is_empty() {
        data["props"] = json!(p.props);
    }
    let mut lang = Vec::new();
    let mut styled = Vec::new();
    let mut seen = 0;
    for (span, props) in p.run_ranges() {
        if styled.len() < 50 && !props.is_empty() {
            styled.push(json!({"props":props,"start":span.start,"end":span.end}));
        }
        if !span.is_empty() {
            seen += 1;
            if seen <= 50
                && let Some(tag) = doc.styles.resolve_char(p.props.style.as_deref(), props).lang
            {
                lang.push(json!({"lang":tag,"start":span.start,"end":span.end}));
            }
        }
        if seen > 50 && styled.len() == 50 {
            break;
        }
    }
    if seen > 50 {
        data["languageRunsTruncated"] = json!(true);
    }
    if !lang.is_empty() {
        data["languageRuns"] = Value::Array(lang);
    }
    if !styled.is_empty() {
        data["runs"] = Value::Array(styled);
    }
    if !p.objects.is_empty() {
        let mut pos = 0;
        let mut previous = 0;
        data["objects"] = p
            .objects_with_offsets()
            .map(|(offset, obj)| {
                pos += offset.saturating_sub(previous);
                let width = obj.plain_text().len();
                let mut result = serde_json::to_value(obj).unwrap_or_default();
                if result.is_object() {
                    result["off"] = json!(offset);
                    result["textAt"] = json!(pos);
                    result["textLen"] = json!(width);
                }
                previous = offset + OBJ.len_utf8();
                pos += width;
                result
            })
            .collect();
    }
    data
}
pub(super) fn inspect(s: &mut Session, args: &Value) -> CmdResult {
    let show = p::bool(args, "text").unwrap_or(true);
    let count = s.layout().pages.len();
    let doc = &s.doc;
    let mut out = general(doc, count);
    out["blocks"] = doc
        .body
        .iter()
        .take(2000)
        .enumerate()
        .map(|(i, block)| match block.as_ref() {
            Block::Text(para) => summarize(doc, i, para, show),
            Block::Grid(t) => {
                let mut item = json!({"style":t.props.style,"cols":t.cols(),"rows":t.rows.len(),"index":i,"type":"table"});
                item["cells"] = t
                    .rows
                    .iter()
                    .map(|row| {
                        row.cells
                            .iter()
                            .map(|cell| {
                                let mut lines = cell.blocks.iter().filter_map(|b| b.as_para()).map(Paragraph::plain_text);
                                let mut text = lines.next().unwrap_or_default();
                                for line in lines {
                                    text.push('\n');
                                    text.push_str(&line);
                                }
                                Value::String(text)
                            })
                            .collect::<Value>()
                    })
                    .collect();
                item
            }
        })
        .collect();
    out["parts"] = doc
        .parts
        .iter()
        .map(|(id, part)| {
            let scope = StoryRef::part(*id);
            let mut entry = json!({"text":doc.plain_text(scope),"kind":part.kind,"id":id});
            let mut fields = Fields::default();
            if fields.scan(&part.blocks, 0).and_then(|()| fields.ranges(doc, scope)).is_none() {
                entry["fieldsTruncated"] = json!(true);
            }
            if !fields.0.is_empty() {
                entry["fields"] = Value::Array(fields.0);
            }
            entry
        })
        .collect();
    out["canUndo"] = json!(s.can_undo());
    out["canRedo"] = json!(s.can_redo());
    out["selection"] = json!({"text":s.selected_text(),"focus":cmd::pos_json(&s.sel.drag.end),"anchor":cmd::pos_json(&s.sel.drag.start)});
    out["defaultLanguage"] = json!(cmd::doc_lang(doc));
    out["sections"] = doc.sections().iter().map(|(index, section)| json!({"props":section,"endBlock":index})).collect();
    Ok(out)
}

pub(super) fn paragraph(s: &mut Session, args: &Value) -> CmdResult {
    let route = if let Some(value) = args.get("path") {
        <Vec<u32> as serde::Deserialize>::deserialize(value).map_err(|err| CmdError::Params(err.to_string()))?
    } else {
        vec![0]
    };
    let story = cmd::story_param(s, args);
    let para = s.doc.para(story, &skaf_docs_model::Path(route)).ok_or_else(|| CmdError::Params("The chosen position has no paragraph.".into()))?;
    let mut output = json!({"resolved":s.doc.styles.resolve_para(&para.props),"paragraph":para});
    let mut changes = vec![];
    for (span, style) in para.run_ranges() {
        if span.is_empty() || (style.ins.is_none() && style.del.is_none()) {
            continue;
        }
        let mut change = json!({"end":span.end,"start":span.start});
        for (key, value) in [("del", style.del), ("ins", style.ins)] {
            if let Some(id) = value {
                change[key] = json!(id);
            }
        }
        changes.push(change);
    }
    if !changes.is_empty() {
        output["revisionSpans"] = Value::Array(changes);
    }
    Ok(output)
}
pub(super) fn layout(s: &mut Session, _: &Value) -> CmdResult {
    let model = s.layout();
    let caret = model.caret_on(&s.sel.drag.end, s.page_hint).map(|spot| json!({"h":spot.height,"x":spot.x,"y":spot.top,"page":spot.page}));
    let mut result = json!({"ms":model.ms,"caret":caret});
    result["pages"]=model.pages.iter().map(|page|{
        let count:usize=page.items.iter().filter_map(|placed|match placed{
            skaf_docs_layout::Placed::Lines{l0,l1,..}=>Some(l1.saturating_sub(*l0)),
            _=>None
        }).sum();
        json!({"header":page.header_story,"footer":page.footer_story,"lines":count,"number":page.number,"section":page.section,"firstBlock":page.first_block,"w":page.w,"h":page.h})
    }).collect();
    Ok(result)
}
