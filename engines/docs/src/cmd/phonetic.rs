//! Edit a reading above one contiguous string of base characters.
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use serde_json::{Value, json};
use skaf_docs_model::{
    InlineObject, Pos,
    para::{OBJ, RubyAlign, ruby_offset, ruby_raise},
};

const LIMIT: usize = 255;
const MAX_PT: f32 = 1584.;
const GUIDE: &str = "format.phonetic";
const PARAMETERS: &str = r#"Optionally set the guide text in "ruby" or supply null. Numeric "size" and "offset" control placement. For "align" use center, distributeLetter, distributeSpace, left, right or rightVertical."#;

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec::new(GUIDE, "Add pronunciation guide", "Home › Font", run).params(PARAMETERS)]
}

fn printable(c: char) -> bool {
    c != OBJ && !c.is_control()
}
fn caption(text: &str) -> String {
    text.chars().filter(|c| printable(*c)).take(LIMIT).collect()
}

struct Request {
    reading: String,
    align: Option<RubyAlign>,
    size: Option<f32>,
    offset: Option<f32>,
}

impl Request {
    fn parse(args: &Value, value: &Value) -> Result<Self, CmdError> {
        let mut reading = match value {
            Value::String(input) => caption(input),
            Value::Null => String::new(),
            _ => return Err(CmdError::Params("Supply a string or null for `ruby`.".into())),
        };
        reading.truncate(reading.trim_end().len());
        let skip = reading.len() - reading.trim_start().len();
        reading.drain(..skip);
        let align = p::str(args, "align")
            .map(|name| RubyAlign::from_ooxml(name).ok_or_else(|| CmdError::Params(format!("unknown alignment `{name}`"))))
            .transpose()?;
        Ok(Self {
            reading,
            align,
            offset: p::f32(args, "offset").map(|v| v.clamp(-MAX_PT, MAX_PT)),
            size: p::f32(args, "size").map(|v| v.clamp(1., MAX_PT)),
        })
    }
}

fn points(s: &Session, at: &Pos) -> f32 {
    let Some(line) = s.doc.para_at(at) else { return 10.5 };
    let style = s.doc.styles.resolve_char(line.props.style.as_deref(), line.props_of_char(at.off));
    if style.size.is_finite() { style.size.clamp(1., MAX_PT) } else { 10.5 }
}
fn small(size: f32) -> f32 {
    (0.5 * size.floor()).max(1.)
}
fn missing() -> CmdError {
    CmdError::Failed("Select text that has a phonetic guide.".into())
}

/// Resolve the selection once. For an insertion point between readings prefer
/// the following object, then the preceding one.
fn current(s: &Session) -> Option<(Pos, &InlineObject)> {
    let (mut at, stop) = s.sel.ordered();
    if at.story != stop.story || at.path != stop.path {
        return None;
    }
    let width = OBJ.len_utf8();
    let distance = stop.off.checked_sub(at.off)?;
    if distance != 0 && distance != width {
        return None;
    }
    let line = s.doc.para_at(&at)?;
    let get = |offset| line.object_at(offset).filter(|item| matches!(item, InlineObject::Ruby { .. }));
    if let Some(item) = get(at.off) {
        return Some((at, item));
    }
    if distance != 0 {
        return None;
    }
    at.off = at.off.checked_sub(width)?;
    let item = get(at.off)?;
    Some((at, item))
}

pub fn state(s: &Session) -> Value {
    if let Some((at, InlineObject::Ruby { base, ruby, size, base_size, raise, align, .. })) = current(s) {
        let original = if *base_size > 0. { *base_size } else { points(s, &at) };
        let gap = ruby_offset(*raise, original, *size);
        let offset = (gap * 10.).round() / 10. + 0.;
        return json!({"existing":true,"size":size,"align":align.ooxml(),"ruby":ruby,"base":base,"offset":offset});
    }
    let (a, b) = s.sel.ordered();
    let base = if a.story == b.story && a.path == b.path { caption(&s.selected_text()) } else { String::new() };
    json!({"existing":false,"size":small(points(s,&a)),"align":"center","ruby":"","base":base,"offset":0.0})
}

fn run(s: &mut Session, args: &Value) -> CmdResult {
    let Some(value) = args.get("ruby") else {
        s.push_ui_request(json!({"open":"phonetic"}));
        return Ok(state(s));
    };
    let request = Request::parse(args, value)?;
    let selection = match current(s) {
        Some((anchor, _)) => update(s, anchor, request)?,
        None if request.reading.is_empty() => return Err(missing()),
        None => insert(s, request)?,
    };
    s.sel = selection;
    Ok(state(s))
}

fn update(s: &mut Session, anchor: Pos, request: Request) -> Result<Selection, CmdError> {
    let mut focus = anchor.clone();
    focus.off += OBJ.len_utf8();
    if request.reading.is_empty() {
        let line = s.doc.para_at(&anchor).ok_or_else(missing)?;
        let Some(InlineObject::Ruby { base, .. }) = line.object_at(anchor.off) else { return Err(missing()) };
        let original = base.clone();
        let format = line.props_of_char(anchor.off).clone();
        s.doc.delete_range(&anchor, &focus)?;
        focus = s.doc.insert_text(&anchor, &original, &format)?;
    } else {
        let fallback = points(s, &anchor);
        let line = s.doc.para_mut(anchor.story, &anchor.path)?;
        let Some(InlineObject::Ruby { ruby, size, base_size, align, raise, .. }) = line.object_at_mut(anchor.off) else { return Err(missing()) };
        if !base_size.is_finite() || *base_size <= 0. {
            *base_size = fallback
        }
        let gap = request.offset.unwrap_or_else(|| ruby_offset(*raise, *base_size, *size));
        *size = request.size.unwrap_or(*size);
        *raise = ruby_raise(gap, *base_size, *size).clamp(0., MAX_PT);
        *align = request.align.unwrap_or(*align);
        *ruby = request.reading;
        line.touch();
    }
    Ok(Selection::new(anchor, focus))
}

fn insert(s: &mut Session, request: Request) -> Result<Selection, CmdError> {
    let (anchor, end) = s.sel.ordered();
    if anchor == end || anchor.story != end.story || anchor.path != end.path {
        return Err(CmdError::Failed("Select text in one paragraph before adding a phonetic guide.".into()));
    }
    let para = s.doc.para_at(&anchor).ok_or_else(|| CmdError::Failed("Make the selection inside a paragraph.".into()))?;
    let base = para.text.get(anchor.off..end.off).unwrap_or_default();
    // Reject oversized selections while they are still borrowed.
    if base.chars().nth(LIMIT).is_some() {
        return Err(CmdError::Failed(format!("a phonetic guide covers at most {LIMIT} characters")));
    }
    if base.is_empty() || !base.chars().all(printable) {
        return Err(CmdError::Failed("Choose plain text for the phonetic guide and exclude objects, tabs and breaks.".into()));
    }
    let mut format = para.props_of_char(anchor.off).clone();
    if format.sym_font.is_some()
        && para.run_ranges().any(|(range, props)| range.start < end.off && range.end > anchor.off && props.sym_font != format.sym_font)
    {
        format = format.without_symbol();
    }
    let base_size = points(s, &anchor);
    let size = request.size.unwrap_or_else(|| small(base_size));
    let reading = InlineObject::Ruby {
        size,
        base_size,
        align: request.align.unwrap_or_default(),
        raise: ruby_raise(request.offset.unwrap_or_default(), base_size, size).clamp(0., MAX_PT),
        base: base.into(),
        ruby: request.reading,
        props: Default::default(),
        lang: String::new(),
    };
    s.doc.delete_range(&anchor, &end)?;
    let focus = s.doc.insert_object(&anchor, reading, &format)?;
    Ok(Selection::new(anchor, focus))
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{Document, StoryRef};

    fn select(text: &str, word: &str) -> Session {
        let mut session = Session::new(Document::from_text(text));
        session.run("select.text", &json!({"text":word})).unwrap();
        session
    }

    #[test]
    fn a_phonetic_guide_takes_a_symbol_font_only_over_symbols() {
        for suffix in ["ab", "\u{f0fb}"] {
            let text = format!("\u{f0fc}{suffix}");
            let mut s = select(&text, &text);
            let mixed = suffix.is_ascii();
            let stop = if mixed { 3 } else { text.len() };
            s.doc.format_range(&Pos::body(0, 0), &Pos::body(0, stop), &|fmt| fmt.sym_font = Some("Wingdings".into())).unwrap();
            s.run(GUIDE, &json!({"ruby":"guide"})).unwrap();
            let line = s.doc.para_at(&Pos::body(0, 0)).unwrap();
            assert_eq!(line.props_of_char(0).sym_font.as_deref(), (!mixed).then_some("Wingdings"));
        }
    }

    #[test]
    fn phonetic_guide_applies_edits_removes_and_undoes() {
        let src = "Learn 日本 today";
        let mut s = select(src, "日本");
        let initial = s.run(GUIDE, &json!({"ruby":"にほん","align":"distributeSpace"})).unwrap();
        assert_eq!(initial, json!({"existing":true,"ruby":"にほん","size":6.0,"align":"distributeSpace","base":"日本","offset":0.0}));
        assert_eq!(s.doc.plain_text(StoryRef::Body), src);
        let changed = s.run(GUIDE, &json!({"offset":2,"ruby":" ニホン "})).unwrap();
        assert_eq!(changed["offset"], 2.);
        assert_eq!(changed["ruby"], "ニホン");
        assert_eq!(s.doc.para_at(&s.sel.drag.end).unwrap().objects.len(), 1);
        s.run(GUIDE, &json!({"ruby":null})).unwrap();
        assert_eq!(s.selected_text(), "日本");
        for expected in [changed, initial] {
            s.run("edit.undo", &json!({})).unwrap();
            assert_eq!(state(&s), expected);
        }
        s.run("edit.undo", &json!({})).unwrap();
        assert!(s.doc.para_at(&s.sel.drag.end).unwrap().objects.is_empty());
        assert_eq!(s.doc.plain_text(StoryRef::Body), src);
        s.run("select.text", &json!({"text":"Learn"})).unwrap();
        let dialog = s.run(GUIDE, &json!({})).unwrap();
        assert_eq!(dialog["base"], "Learn");
        assert_eq!(dialog["existing"], false);
        assert!(s.run(GUIDE, &json!({"ruby":"x","align":"diagonal"})).is_err());
    }

    #[test]
    fn limit_counts_characters_before_replacing_selection() {
        let text = "森".repeat(LIMIT + 1);
        let mut s = select(&text, &text);
        assert!(s.run(GUIDE, &json!({"ruby":"forest"})).is_err());
        assert_eq!(s.selected_text(), text);
        let mut s = select("森", "森");
        let output = s.run(GUIDE, &json!({"ruby":text})).unwrap();
        assert_eq!(output["ruby"].as_str().unwrap().chars().count(), LIMIT);
    }
}
