//! Estimate clipboard payloads without cloning objects or walking the call stack.
use super::{InlineObject, serialized_len};
use crate::para::GroupChild;
use std::num::Saturating as Bytes;

pub(super) fn object_cost(root: &InlineObject) -> usize {
    // A slice describes all remaining siblings. Flat groups and single-child
    // chains need no stack allocation, regardless of the number of nodes.
    let mut later = Vec::new();
    let mut siblings: &[GroupChild] = &[];
    let mut node = root;
    let mut used = Bytes(0usize);
    loop {
        used += payload(node);
        if let InlineObject::Group { children, .. } = node
            && !children.is_empty()
        {
            if !siblings.is_empty() {
                later.push(siblings);
            }
            siblings = children;
        }
        if siblings.is_empty() {
            let Some(rest) = later.pop() else { return used.0 };
            siblings = rest;
        }
        let [next, rest @ ..] = siblings else { return used.0 };
        siblings = rest;
        node = &next.obj;
    }
}

fn payload(node: &InlineObject) -> Bytes<usize> {
    use InlineObject::*;
    let text = |s: &str| Bytes(s.len());
    let description = node.frame().map_or(Bytes(0), |(_, _, anchor)| text(&anchor.alt.title) + text(&anchor.alt.text));
    let body = match node {
        BookmarkStart { name } | BookmarkEnd { name } => text(name),
        NoteRef { custom, .. } => text(custom),
        PermStart { group, editor, .. } => text(group) + text(editor),
        FieldStart { instr, .. } => text(instr),
        Field { instr, result, form, .. } => text(instr) + text(form) + text(result),
        ControlStart { control } => Bytes(size_of::<crate::control::ContentControl>()) + Bytes(serialized_len(control)),
        Ruby { base, ruby, lang, props, .. } => {
            text(lang) + text(base) + text(ruby) + Bytes(size_of::<crate::CharProps>()) + Bytes(serialized_len(props))
        }
        Equation { linear, math, .. } => Bytes(math.heap_bytes()) + text(linear),
        Opaque { xml, format, text: preview } => text(xml) + text(format) + text(preview),
        Group { children, .. } => Bytes(size_of_val(children.as_slice())),
        Graphic { alt, .. } => text(alt),
        Image { alt, media, .. } => text(alt) + text(media),
        Shape { extra, .. } => extra.warp.as_ref().map_or(Bytes(0), |warp| {
            let entries = Bytes(warp.guides.len()) * Bytes(size_of::<(String, i64)>());
            warp.guides.iter().fold(entries + text(&warp.preset), |sum, (key, _)| sum + text(key))
        }),
        PositionalTab { .. } | PermEnd { .. } | CommentEnd { .. } | CommentStart { .. } | FieldEnd | ControlEnd => Bytes(0),
    };
    description + body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(items: Vec<InlineObject>) -> InlineObject {
        let children = items
            .into_iter()
            .map(|obj| GroupChild {
                obj,
                x: 0.,
                y: 0.,
                #[cfg(feature = "reader-schema")]
                link: None,
            })
            .collect();
        let mut float = crate::para::Float::default();
        float.alt.title = "图".into();
        InlineObject::Group { children, float, w: 1., h: 1., ch_w: 1., ch_h: 1., canvas: None }
    }

    #[test]
    fn pending_siblings_are_billed_once_at_every_level() {
        let mark = |name: &str| InlineObject::BookmarkStart { name: name.into() };
        let row = group(vec![group(vec![group(vec![mark("X")]), mark("yz")]), group(vec![]), mark("end")]);
        assert_eq!(object_cost(&row), (3 + 2 + 1) * size_of::<GroupChild>() + 4 * "图".len() + "Xyzend".len());
    }
}
