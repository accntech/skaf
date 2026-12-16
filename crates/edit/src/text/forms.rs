//! Make text in ordinary Form XObjects available to the existing paragraph editor.
//!
//! This replaces each supported placement's `Do`, never the shared form object. The same
//! source glyph operators become page content; no cover rectangle or replacement text box is
//! added. Unsupported compositing and malformed streams stay intact.

use craft_pdf::cos::content::Matrix;
use craft_pdf::cos::{Dict, Document, Object};

use super::{ContentStream, Read, content_streams, joined, page_dict, rewritten_contents, splice};
use crate::{EditError, ungroup};

/// Result of preparing one page. Refused groups remain in the page, with an actionable reason.
#[derive(Clone, Debug, Default)]
pub struct Preparation {
    pub expanded: usize,
    pub refused: Vec<String>,
    pub repaired_fonts: usize,
}

/// How many levels of nested groups preparation opens on one page. Text nested deeper stays
/// grouped and is reported in [`Preparation::refused`].
const MAX_LEVELS: usize = 8;

/// What preparing one page may decode, and add to its content, in all.
const MAX_PREPARED_BYTES: usize = 16 << 20;

use craft_pdf::cos::{
    DecodeBudget, ObjRef, Stream,
    content::{Op, serialize_ops},
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

fn child(doc: &Document, dict: &Dict, key: &[u8]) -> Dict {
    dict.get(key).and_then(|obj| doc.dict(obj)).unwrap_or_default()
}
fn invalid(reason: &str) -> EditError {
    EditError::Invalid(reason.to_owned())
}
fn validated(doc: &Document, dict: &Dict) -> Result<Vec<ContentStream>, EditError> {
    let parts = content_streams(doc, dict)?;
    if parts.iter().all(|p| p.read == Read::Whole) { Ok(parts) } else { Err(invalid("the page has a missing or unreadable content stream")) }
}
struct Delta {
    count: usize,
    inserted: Vec<Range<usize>>,
    retry: HashMap<usize, String>,
}
struct PreparationPass {
    report: Preparation,
    decode: DecodeBudget,
    remaining: usize,
    visited: usize,
    settled: HashSet<ObjRef>,
}
impl PreparationPass {
    fn expand(&mut self, doc: &mut Document, page: usize, depth: usize, delta: Option<Delta>) -> Result<Option<Delta>, EditError> {
        let p = page_dict(doc, page)?;
        let originals = validated(doc, &p.dict)?;
        let layout = joined(&originals);
        let syntax = layout.parse();
        if syntax.skipped != 0 {
            return Err(invalid("the page has unreadable content; grouped text was left unchanged"));
        }
        let ops = syntax.ops;
        let mut previous = delta.filter(|state| state.count == ops.len());
        let mut retry = HashMap::new();
        let mut insert: HashMap<usize, Vec<Op>> = HashMap::new();
        let mut resources = child(doc, &p.dict, b"Resources");
        let space = ungroup::page_blend_space(doc, &p.dict);
        let mut blocked = HashSet::new();
        let mut opened = HashSet::new();
        let mut images = crate::page_images(doc, page)?;
        images.retain(|s| s.is_form);
        images.sort_by_key(|s| s.op);
        for image in images {
            let i = image.op;
            let Some(op) = ops.get(i) else { continue };
            if image.object.is_some_and(|id| self.settled.contains(&id)) {
                continue;
            }
            if let Some(ref mut state) = previous
                && !state.inserted.iter().any(|range| range.contains(&i))
            {
                let Some(msg) = state.retry.remove(&i) else { continue };
                if depth == MAX_LEVELS || !op.last_name().is_some_and(|key| ungroup::merges_without_renaming(doc, &resources, key)) {
                    retry.insert(i, msg);
                    continue;
                }
                if let Some(k) = self.report.refused.iter().position(|r| *r == msg) {
                    self.report.refused.swap_remove(k);
                }
            } else {
                self.visited += 1;
                if self.visited > 64 {
                    return Err(invalid("too many grouped text placements on this page (limit 64); the page was left unchanged"));
                }
            }
            let mut placement = match ungroup::ungroup_ops(doc, &resources, &ops, i, space.as_ref(), Matrix(image.matrix), &mut self.decode) {
                Err(problem) => {
                    let description = format!("{}: {}", image.name, problem.error);
                    if problem.intrinsic {
                        blocked.extend(image.object)
                    }
                    if problem.renaming {
                        retry.insert(i, description.clone());
                    }
                    self.report.refused.push(description);
                    continue;
                }
                Ok(result) => result,
            };
            match placement.shows_text {
                Some(false) => {
                    self.settled.extend(image.object);
                    continue;
                }
                None => {
                    self.report.refused.push(format!("{}: it draws recursive forms, or nested content that can't be checked", image.name));
                    continue;
                }
                Some(true) if depth >= MAX_LEVELS => {
                    self.report.refused.push(format!("{}: its text is grouped more than {MAX_LEVELS} levels deep", image.name));
                    continue;
                }
                _ => (),
            }
            let cost = serialize_ops(&placement.ops).len();
            self.remaining = self
                .remaining
                .checked_sub(cost)
                .ok_or_else(|| invalid("grouped page content exceeds the 16 MiB editing budget; the page was left unchanged"))?;
            if !placement.patterns.is_empty() {
                let mut dict = child(doc, &placement.resources, b"Pattern");
                for (name, object) in placement.patterns {
                    dict.set(name, Object::Ref(doc.add(object)))
                }
                placement.resources.set(b"Pattern".to_vec(), Object::Dict(dict));
            }
            resources = placement.resources;
            insert.insert(i, placement.ops);
            opened.extend(image.object);
            self.report.expanded += 1
        }
        if insert.is_empty() {
            return Ok(None);
        }
        self.settled.extend(blocked.difference(&opened).copied());
        // Move pending retry positions while walking the original instructions in splice order.
        let mut next = Delta { count: 0, inserted: vec![], retry: HashMap::new() };
        let content = splice(&layout, &ops, |i| {
            let at = next.count;
            if let Some(data) = insert.remove(&i) {
                next.count += data.len();
                next.inserted.push(at..next.count);
                (data, false)
            } else {
                if let Some(note) = retry.remove(&i) {
                    next.retry.insert(at, note);
                }
                next.count += 1;
                (vec![], true)
            }
        });
        let value = rewritten_contents(doc, &originals, content)?;
        doc.update_dict(p.obj, |dict| {
            dict.set(b"Resources".to_vec(), Object::Dict(resources));
            dict.set(b"Contents".to_vec(), value)
        })?;
        Ok(Some(next))
    }
}
pub fn prepare(doc: &mut Document, page: usize) -> Result<Preparation, EditError> {
    let mut stage = doc.clone();
    let mut state = PreparationPass {
        decode: DecodeBudget::new(MAX_PREPARED_BYTES, 0),
        remaining: MAX_PREPARED_BYTES,
        settled: HashSet::new(),
        visited: 0,
        report: Preparation::default(),
    };
    let mut delta = None;
    for depth in 0..=MAX_LEVELS {
        delta = state.expand(&mut stage, page, depth, delta)?;
        if delta.is_none() {
            break;
        }
    }
    let mut result = state.report;
    result.refused.sort_unstable();
    result.refused.dedup();
    result.repaired_fonts = repair_fonts(&mut stage, page)?;
    if result.expanded + result.repaired_fonts == 0 {
        return Ok(result);
    }
    for reason in &result.refused {
        stage.note_repair(format!("Grouped text left intact: {reason}"))
    }
    if result.expanded != 0 {
        stage.note_repair(format!("Prepared {} grouped text placement(s) on page {} for direct source-text editing", result.expanded, page + 1))
    }
    *doc = stage;
    Ok(result)
}
pub fn grouped_text_at(doc: &Document, page: usize, image: usize) -> Result<bool, EditError> {
    let images = crate::page_images(doc, page)?;
    let Some(form) = images.get(image).filter(|i| i.is_form) else { return Ok(false) };
    let leaf = page_dict(doc, page)?;
    let data = validated(doc, &leaf.dict)?;
    let syntax = joined(&data).parse();
    if syntax.skipped != 0 {
        return Ok(false);
    }
    let scope = child(doc, &leaf.dict, b"Resources");
    let blend = ungroup::page_blend_space(doc, &leaf.dict);
    let choice =
        ungroup::ungroup_ops(doc, &scope, &syntax.ops, form.op, blend.as_ref(), Matrix(form.matrix), &mut DecodeBudget::new(MAX_PREPARED_BYTES, 0));
    Ok(choice.map_or_else(|e| e.renaming, |v| v.shows_text.unwrap_or_default()))
}
fn repair_fonts(doc: &mut Document, page: usize) -> Result<usize, EditError> {
    use std::io::Write;
    let leaf = page_dict(doc, page)?;
    let mut resources = child(doc, &leaf.dict, b"Resources");
    let mut fonts = child(doc, &resources, b"Font");
    let mut pending = vec![];
    let mut visited = 0;
    for (key, value) in fonts.iter() {
        let Some(mut font) = doc.dict(value) else { continue };
        let Some(base) = font.name(b"BaseFont") else { continue };
        if !base.windows(b"THSarabunPSK".len()).any(|s| s == b"THSarabunPSK") {
            continue;
        }
        visited += 1;
        if visited > 64 {
            return Err(invalid("too many legacy Thai font maps to repair safely; the page was left unchanged"));
        }
        let Some(codes) = baya_pdf_fonts::pdf::recovered_thai_map(doc, &font) else { continue };
        let Some(mapping) = font.get(b"ToUnicode").map(|r| doc.resolve(r)) else { continue };
        let Object::Stream(stream) = &*mapping else { continue };
        let mut data = DecodeBudget::new(1 << 20, 0).decode_strict(doc, stream)?;
        let Some(end) = data.windows(7).rposition(|w| w == b"endcmap") else { continue };
        let rest = data.split_off(end);
        let _ = writeln!(&mut data, "\n{} beginbfchar", codes.len());
        for (code, c) in codes {
            let _ = writeln!(&mut data, "<{code:04x}> <{:04x}>", c as u32);
        }
        data.extend_from_slice(b"endbfchar\n");
        data.extend_from_slice(&rest);
        let map = doc.add(Object::Stream(Stream::flate(Dict::new(), &data)));
        font.set(b"ToUnicode".to_vec(), Object::Ref(map));
        pending.push((key.clone(), Object::Ref(doc.add(Object::Dict(font)))))
    }
    let count = pending.len();
    if count == 0 {
        return Ok(0);
    }
    for (k, obj) in pending {
        fonts.set(k, obj)
    }
    resources.set(b"Font".to_vec(), Object::Dict(fonts));
    doc.update_dict(leaf.obj, |d| d.set(b"Resources".to_vec(), Object::Dict(resources)))?;
    doc.note_repair(format!(
        "Recovered the damaged legacy THSarabunPSK Thai character map in {count} page font(s); original glyph programs were preserved"
    ));
    Ok(count)
}
