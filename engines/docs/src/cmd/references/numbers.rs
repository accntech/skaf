//! Numbered cross-references. Each entry captures the visible labels at its
//! location, including the ancestor levels each format already represents.
use super::{Counters, NumFormat, Path, StoryRef};
use skaf_docs_model::{Document, props::VMerge};
use std::collections::HashMap;

#[derive(Clone, Debug)]
struct Level {
    value: u32,
    active: bool,
    label: Option<String>,
    included: u16,
}
#[derive(Clone, Debug, Default)]
pub(super) struct ParaNumber {
    instance: u32,
    levels: Box<[Level]>,
}

fn continuation(doc: &Document, path: &Path) -> bool {
    let mut prefix = Path(Vec::new());
    for segment in path.0.as_chunks::<3>().0 {
        prefix.0.push(segment[0]);
        if let Some(table) = doc.table(StoryRef::Body, &prefix)
            && let Some(row) = table.rows.get(segment[1] as usize)
            && let Some(cell) = row.cells.get(segment[2] as usize)
            && cell.props.vmerge == VMerge::Continue
        {
            return true;
        }
        prefix.0.extend_from_slice(&segment[1..]);
    }
    false
}

pub(super) fn para_numbers(doc: &Document) -> HashMap<Path, ParaNumber> {
    let mut index = HashMap::new();
    let lists = &doc.numbering;
    let mut clock = Counters::default();
    for path in doc.para_paths(StoryRef::Body) {
        let Some(p) = doc.para(StoryRef::Body, &path) else {
            continue;
        };
        let item = p.props.numbering.or_else(|| doc.styles.resolve_para(&p.props).numbering);
        if let Some(id) = item
            && id.num() != 0
            && !continuation(doc, &path)
            && let Some((_, level)) = clock.next_label(lists, id.num(), id.level())
            && level.format != NumFormat::Bullet
        {
            let values = clock.values(lists, id.num()).unwrap_or_default();
            let active = clock.started(lists, id.num()).unwrap_or_default();
            let levels = (0..=id.level().min(8))
                .map(|depth| {
                    let included =
                        clock.current_template_levels(lists, id.num(), depth).into_iter().filter(|&n| n < 9).fold(0u16, |mask, n| mask | 1 << n);
                    Level {
                        value: values[depth as usize],
                        active: active[depth as usize],
                        label: clock.current_label(lists, id.num(), depth),
                        included,
                    }
                })
                .collect();
            index.insert(path, ParaNumber { instance: id.num(), levels });
        }
        if p.section.is_some() {
            clock.section_break(lists);
        }
    }
    index
}
/// Keep visible punctuation available between components. A period at the
/// end of the whole reference is not part of the referenced number.
struct LabelParts<'a> {
    prefix: &'a str,
    terminal: &'a str,
}

impl<'a> LabelParts<'a> {
    fn read(label: &'a str) -> Self {
        let trimmed = label.trim();
        let last_word = trimmed.trim_end_matches('.');
        Self { prefix: last_word.trim_end(), terminal: &trimmed[last_word.len()..] }
    }
}
pub(super) fn ref_number(numbers: &HashMap<Path, ParaNumber>, target: &Path, from: Option<&Path>, switch: char) -> Option<String> {
    let record = numbers.get(target)?;
    let (current, parents) = record.levels.split_last()?;
    let own = LabelParts::read(current.label.as_deref()?).prefix;
    if switch == 'n' {
        return Some(own.to_owned());
    }
    let relative = from.and_then(|place| numbers.get(place)).filter(|source| switch == 'r' && source.instance == record.instance);
    let begin = relative.map_or(0, |source| {
        parents
            .iter()
            .enumerate()
            .position(|(i, level)| level.active && source.levels.get(i).is_none_or(|ancestor| ancestor.value != level.value))
            .unwrap_or(parents.len())
    });
    let mut covered = current.included;
    // Word supports nine levels. Assemble the label once, without repeatedly
    // moving the already formatted suffix for each enclosing level.
    let mut parts = [""; 18];
    parts[parents.len() * 2] = own;
    let mut first = own.chars().next();
    for index in (begin..parents.len()).rev() {
        let ancestor = &parents[index];
        if !ancestor.active || covered & (1 << index) != 0 {
            continue;
        }
        let Some(label) = ancestor.label.as_deref() else {
            continue;
        };
        let LabelParts { prefix, terminal } = LabelParts::read(label);
        if first.is_some_and(char::is_alphanumeric) && prefix.ends_with(char::is_alphanumeric) {
            // A list's final period normally stays out of REF, but between
            // adjacent alphanumeric levels the existing delimiter is meaningful.
            if terminal.is_empty() {
                return None;
            }
            parts[index * 2 + 1] = terminal;
        }
        first = prefix.chars().next().or(first);
        parts[index * 2] = prefix;
        covered |= ancestor.included;
    }
    Some(parts.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compound_label_retains_ancestors_in_relative_references() {
        let entry = |label: &str, mask: u16| Level { value: 1, active: true, label: Some(label.into()), included: mask };
        let outer = Path(vec![0]);
        let inner = Path(vec![1]);
        let index = HashMap::from([
            (outer.clone(), ParaNumber { instance: 7, levels: Box::new([entry("1.", 1)]) }),
            (inner.clone(), ParaNumber { instance: 7, levels: Box::new([entry("1.", 1), entry("1.1.", 3), entry("(a)", 4)]) }),
        ]);
        for (mode, want) in [('n', "(a)"), ('w', "1.1(a)"), ('r', "1.1(a)")] {
            assert_eq!(ref_number(&index, &inner, Some(&outer), mode).as_deref(), Some(want));
        }
    }

    #[test]
    fn field_update_keeps_an_original_period_between_alphanumeric_levels() {
        use crate::Session;
        use serde_json::json;
        use skaf_docs_model::{ListKind, numbering::Level, para::InlineObject, props::NumRef};
        use std::sync::Arc;

        for (ancestor, leaf, full) in [
            ("%1.", "%2.", "1.1"),
            ("%1. ", "%2.", "1.1"),
            ("%1..", "%2.", "1..1"),
            ("%1.", "%2K.", "1.1K"),
            ("%1.", "(%2).", "1(1)"),
            ("%1-", "%2.", "1-1"),
            ("%1", "%2.", "cached"),
        ] {
            let mut doc = Document::from_text("Parent\nDestination\nReferences ");
            let numbering = Arc::make_mut(&mut doc.numbering);
            let num = numbering.add_list(ListKind::Numbered);
            numbering.nums[0].level_overrides =
                vec![(0, Level { text: ancestor.into(), ..Level::default() }), (1, Level { text: leaf.into(), ..Level::default() })];
            for level in 0..=1 {
                doc.para_mut(StoryRef::Body, &Path::top(level)).unwrap().props.numbering = Some(NumRef::new(num, level as u8));
            }
            let mut file = Session::new(doc);
            file.run("select.text", &json!({"text": "Destination"})).unwrap();
            file.run("insert.bookmark", &json!({"name": "SectionRef"})).unwrap();
            file.run("caret.docEnd", &json!({})).unwrap();
            for mode in ['n', 'w', 'r'] {
                file.run("insert.field", &json!({"instr": format!(r"REF SectionRef \{mode}"), "result": "cached"})).unwrap();
                file.run("text.insert", &json!({"text": " "})).unwrap();
            }
            let paragraph = Path::top(2);
            let stored = file.doc.para_mut(StoryRef::Body, &paragraph).unwrap();
            for object in &mut stored.objects {
                if let InlineObject::Field { result, .. } = object {
                    *result = "cached".into();
                }
            }
            stored.touch();
            file.run("references.updateFields", &json!({"all": true})).unwrap();
            let updated = file.doc.para(StoryRef::Body, &paragraph).unwrap();
            let labels = updated
                .objects
                .iter()
                .filter_map(|object| match object {
                    InlineObject::Field { result, .. } => Some(result.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let own = leaf.replace("%2", "1");
            assert_eq!(labels, [own.trim_end_matches('.'), full, full], "{ancestor} and {leaf}");
        }
    }
}
