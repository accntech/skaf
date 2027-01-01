use super::create::{
    CALLOUT_SLACK, append_to, base_dict, bounds, callout_attach, callout_knee, callout_side, ending_draws, ending_pair, finite, grow, normalize,
    num_array, on_side, polygon_rect, popup_dict, rect_for, rgb,
};
use super::draw::{Built, build_listed_by, redraw_or_restore, replace_built};
use super::info::{is_comment_subtype, is_group_subordinate, line_endings_of, own_popup, popup_info, text_value};
use super::lookup::{
    annot_dict, annot_ref, annotation_flags, annots, change_annots, is_comment_dict, is_fill_sign, page_ref, read_value, set_annots, with_annotation,
    with_annots,
};
use super::text_style::{self, TextStyle};
use super::types::{
    BorderShape, FLAG_HIDDEN, FLAG_LOCKED, FLAG_NO_ROTATE, FLAG_NO_ZOOM, FLAG_PRINT, LineEnding, Markup, Meta, NewAnnotation, ReviewState, Rgb,
    Shape, Style, StyleChange, TextReplacement,
};
use super::{AnnotError, Dict, Document, HashMap, HashSet, ObjRef, Object, PdfString, appearance};
use fonts::Std14;
use std::fmt::Write;

/// A comment another program drew, whose text the standard fonts can't draw. Redrawing it would
/// replace those characters with `?`, so the edit is refused before the dictionary changes.
pub(crate) fn refuse_foreign_text(doc: &Document, d: &Dict) -> Result<(), AnnotError> {
    if fonts::undrawn_mark(d).is_some() {
        return Ok(());
    }
    let Some(appearance) = d.get(b"AP") else { return Ok(()) };
    let has_paint = read_value(doc, appearance, |value| value.as_dict().is_some_and(|ap| ap.contains(b"N")));
    if !has_paint {
        return Ok(());
    }
    match appearance::undrawable_text(d) {
        Some((field, character)) => Err(AnnotError::Undrawable(format!(
            "Skaf can't redraw this comment: the standard fonts can't draw \"{}\" (U+{:04X}) in {field}, which would then show as ? (the comment was left as it is)",
            character.escape_debug(),
            u32::from(character)
        ))),
        None => Ok(()),
    }
}

/// Thai typed into a text box (`free_text`) that this build can't draw (it has no Thai face): refused
/// with what to do, rather than drawn as `?`.
pub(crate) fn refuse_undrawable_thai(free_text: bool, text: &str) -> Result<(), AnnotError> {
    if free_text && let Some(reason) = fonts::shaped_text::thai_refusal(text) {
        return Err(AnnotError::Undrawable(reason));
    }
    Ok(())
}

/// Format a number for content streams and DA strings.
pub(crate) fn n(value: f64) -> String {
    coordinate(value).to_string()
}

pub(crate) fn coordinate(value: f64) -> impl std::fmt::Display {
    PdfCoordinate(value)
}

struct PdfCoordinate(f64);

impl std::fmt::Display for PdfCoordinate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use std::fmt::Write;
        // An f64 has at most 309 decimal integer digits. The buffer accommodates
        // the sign, decimal point and the three fractional digits without allocation.
        struct Digits {
            bytes: [u8; 320],
            length: usize,
        }
        impl Write for Digits {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                let end = self.length + text.len();
                self.bytes.get_mut(self.length..end).ok_or(std::fmt::Error)?.copy_from_slice(text.as_bytes());
                self.length = end;
                Ok(())
            }
        }
        let value = self.0;
        if value.abs() < 5e-4 {
            return formatter.write_str("0");
        }
        let mut digits = Digits { bytes: [0; 320], length: 0 };
        write!(digits, "{value:.3}")?;
        let text = std::str::from_utf8(&digits.bytes[..digits.length]).map_err(|_| std::fmt::Error)?;
        formatter.write_str(text.trim_end_matches('0').trim_end_matches('.'))
    }
}

// ── edits ───────────────────────────────────────────────────────────────────────────────────

/// [`rich_text_in`] for a text box whose `/DA` was just written (in Helvetica, as Skaf writes it).
pub(crate) fn rich_text(d: &mut Dict) {
    let (color, size) = appearance::parse_da(d);
    rich_text_in(d, TextStyle { face: Std14::Helvetica, size, color });
}

/// Give a text box the text `style`: `/DA` keeps the font resource it names (`/Helv` when it names
/// none) and the border colour it gives (`RG`, [`appearance::da_border`]) with the new colour and
/// size, and `/DS` and `/RC` carry the face, so the text keeps the face it is drawn in (ISO
/// 32000-2 Table 177).
fn restyle_text(d: &mut Dict, style: TextStyle) {
    let border = appearance::da_border(d);
    restyle_text_bordered(d, style, border);
}

/// [`restyle_text`] with the border colour `border` (`None`: the text's).
fn restyle_text_bordered(d: &mut Dict, style: TextStyle, border: Option<crate::Rgb>) {
    let font = text_style::da_font_name(d);
    d.set(b"DA".to_vec(), default_appearance(style.color, border, style.size, font.as_deref().unwrap_or("Helv")));
    rich_text_in(d, style);
}

fn default_appearance(text: Rgb, border: Option<Rgb>, size: f64, font: &str) -> PdfString {
    let [r, g, b] = text.map(|x| coordinate(x.clamp(0.0, 1.0)));
    let mut program = format!("{r} {g} {b} rg ");
    if let Some(border) = border {
        let [r, g, b] = border.map(|x| coordinate(x.clamp(0.0, 1.0)));
        let _ = write!(program, "{r} {g} {b} RG ");
    }
    let _ = write!(program, "/{font} {} Tf", coordinate(size));
    PdfString::literal(program.into_bytes())
}

/// A text box's rich text (§12.7.4.3): `/DS` (default style) and `/RC` (XHTML) written from its
/// plain `/Contents`, its text `style` and `/Q`, so viewers that edit rich text show the same thing.
fn rich_text_in(d: &mut Dict, style: TextStyle) {
    let text = d.get(b"Contents").and_then(|c| c.as_string()).map(PdfString::to_text).unwrap_or_default();
    let TextStyle { face, size, color: col } = style;
    let (family, weight, slant) = text_style::css(face);
    let hex = format!(
        "#{:02X}{:02X}{:02X}",
        (col[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (col[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (col[2].clamp(0.0, 1.0) * 255.0).round() as u8
    );
    let align = match d.get(b"Q").and_then(Object::as_int) {
        Some(1) => "center",
        Some(2) => "right",
        _ => "left",
    };
    let mut rc = format!(
        "<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:spec=\"2.0.2\" style=\"font-size:{}pt;text-align:{align};color:{hex};font-weight:{weight};font-style:{slant};font-family:{family};font-stretch:normal\">",
        coordinate(size)
    );
    for line in text.split('\n') {
        rc.push_str("<p dir=\"ltr\">");
        for character in line.trim_end_matches('\r').chars() {
            match character {
                '&' => rc.push_str("&amp;"),
                '<' => rc.push_str("&lt;"),
                '>' => rc.push_str("&gt;"),
                '"' => rc.push_str("&quot;"),
                ch => rc.push(ch),
            }
        }
        rc.push_str("</p>");
    }
    rc.push_str("</body>");
    // "font: Helvetica 12pt" for Skaf's own boxes; other faces add their slant and weight.
    let keywords = format!("{}{}", if slant == "normal" { "" } else { "italic " }, if weight == "normal" { "" } else { "bold " });
    d.set(b"DS".to_vec(), PdfString::text(&format!("font: {keywords}{family} {}pt; text-align:{align}; color:{hex}", n(size))));
    d.set(b"RC".to_vec(), PdfString::text(&rc));
}

pub(crate) fn touch(d: &mut Dict, meta: &Meta) {
    if let Some(date) = &meta.date {
        d.set(b"M".to_vec(), PdfString::literal(date.as_bytes().to_vec()));
    }
}

/// Delete a comment together with its pop-up and its replies (and theirs), as Acrobat does.
/// Refused while it, or a reply that would go with it, is locked. A member of a group (`/RT
/// /Group`), its primary included, goes alone, as Acrobat deletes the member clicked and keeps the
/// rest of its group, although ISO 32000-2 §12.5.6.2 lists deletion among the operations that act
/// on the entire group; a subordinate left without its primary is a comment of its own and
/// loses its `/IRT` ([`release_members`]). Replace Text's strikeout and caret are one comment and
/// go together from either ([`own_deletion`]).
pub fn delete_annotation(doc: &mut Document, page: usize, index: usize) -> Result<(), AnnotError> {
    delete_annotations(doc, page, &[index])
}

/// Delete annotations identified by their positions in the original page array.
pub fn delete_annotations(doc: &mut Document, page: usize, indexes: &[usize]) -> Result<(), AnnotError> {
    if indexes.is_empty() {
        return Ok(());
    }
    let p = page_ref(doc, page)?;
    let (kept, doomed) = with_annots(doc, p, |list| {
        let mut removed = HashSet::new();
        let mut doomed = HashSet::new();
        for &index in indexes {
            let (root, branch) = deletion(doc, list, page, index)?;
            removed.insert(root);
            doomed.extend(branch);
        }
        let kept = list
            .iter()
            .enumerate()
            .filter(|(index, entry)| !removed.contains(index) && !goes_with(doc, entry, &doomed))
            .map(|(_, entry)| entry.clone())
            .collect();
        Ok::<_, AnnotError>((kept, doomed))
    })?;
    let kept = release_members(doc, kept, &doomed)?;
    change_annots(doc, p, kept)
}

/// Whether [`delete_annotation`] deletes the annotation at `(page, index)`, or why not, without
/// changing anything: what a Delete command asks before it is offered.
pub fn deletable(doc: &Document, page: usize, index: usize) -> Result<(), AnnotError> {
    let p = page_ref(doc, page)?;
    with_annots(doc, p, |list| deletion(doc, list, page, index)).map(|_| ())
}

fn deletion(doc: &Document, list: &[Object], page: usize, index: usize) -> Result<(usize, HashSet<ObjRef>), AnnotError> {
    let target = list.get(index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    let valid = match target.as_ref() {
        Some(r) => doc.get(super::info::final_ref(doc, r)).as_dict().is_some_and(super::lookup::is_comment_dict),
        None => target.as_dict().is_some_and(super::lookup::is_comment_dict),
    };
    if !valid {
        return Err(AnnotError::NoSuchAnnotation { page, index });
    }
    if let Some(r) = target.as_ref() {
        unlocked(doc, r)?;
    }
    let primary = read_value(doc, target, |value| {
        let dict = value.as_dict()?;
        let parent = dict.reference(b"IRT").filter(|_| is_group_subordinate(dict) && !own_deletion(doc, dict))?;
        list.iter().position(|entry| entry.as_ref() == Some(parent))
    });
    let index = primary.unwrap_or(index);
    let doomed = with_replies_and_popups(doc, list, seed(doc, &list[index]));
    for (i, entry) in list.iter().enumerate() {
        if (i == index && primary.is_none()) || !goes_with(doc, entry, &doomed) {
            continue;
        }
        let lock = read_value(doc, entry, |value| {
            let dict = value.as_dict().filter(|d| d.name(b"Subtype") != Some(b"Popup"))?;
            (annotation_flags(doc, dict) & FLAG_LOCKED != 0).then(|| {
                if is_group_subordinate(dict) || primary == Some(i) { "a comment in its group is locked" } else { "a reply to it is locked" }
            })
        });
        if let Some(lock) = lock {
            return Err(AnnotError::Invalid(lock.into()));
        }
    }
    Ok((index, doomed))
}

/// Take the annotation out of its page with its pop-up and replies for a drag preview.
pub fn lift_annotation(doc: &mut Document, page: usize, index: usize) -> Result<(), AnnotError> {
    let p = page_ref(doc, page)?;
    let doomed = with_annots(doc, p, |list| {
        let target = list.get(index).ok_or(AnnotError::NoSuchAnnotation { page, index })?;
        Ok::<_, AnnotError>(with_replies_and_popups(doc, list, seed(doc, target)))
    })?;
    let kept = remaining_annotations(doc, p, index, &doomed)?;
    Ok(set_annots(doc, p, kept)?)
}

fn remaining_annotations(doc: &mut Document, page: ObjRef, index: usize, doomed: &HashSet<ObjRef>) -> Result<Vec<Object>, AnnotError> {
    let kept = with_annots(doc, page, |list| {
        list.iter().enumerate().filter(|(i, e)| *i != index && !goes_with(doc, e, doomed)).map(|(_, e)| e.clone()).collect()
    });
    Ok(release_members(doc, kept, doomed)?)
}

/// The `/Annots` entries `kept` after deleting `going`, with every group subordinate that stays
/// ([`own_deletion`]) but whose `/IRT` names an annotation going made a comment of its own: its
/// `/IRT` is removed and its `/RT /Group` kept, as Acrobat does when a group's primary is deleted.
/// A deleted primary then stays reachable from nothing, so a full save leaves its text out. An
/// inline entry is rewritten in the list; a referenced one is updated in place. Each entry is
/// read once, following no chain.
pub fn release_members(doc: &mut Document, kept: Vec<Object>, going: &HashSet<ObjRef>) -> Result<Vec<Object>, craft_pdf::cos::CosError> {
    let orphaned = |d: &Dict| is_group_subordinate(d) && d.reference(b"IRT").is_some_and(|r| going.contains(&r));
    let mut kept = kept;
    for entry in &mut kept {
        match entry {
            Object::Ref(r) if doc.get(*r).as_dict().is_some_and(orphaned) => {
                doc.update_dict(*r, |d| {
                    d.remove(b"IRT");
                })?;
            }
            Object::Dict(d) if orphaned(d) => {
                d.remove(b"IRT");
            }
            _ => {}
        }
    }
    Ok(kept)
}

/// What deleting the `/Annots` entry `target` starts from: its reference, or for an inline
/// comment (which has none to collect) the pop-up it names, which still goes. The strikeout of a
/// Replace Text proposal also takes the caret it is grouped under, so the two go together
/// whichever is deleted.
fn seed(doc: &Document, target: &Object) -> Vec<ObjRef> {
    let mut roots = Vec::with_capacity(2);
    match target {
        Object::Ref(id) => roots.push(*id),
        Object::Dict(d) => roots.extend(d.reference(b"Popup")),
        _ => {}
    }
    roots.extend(replaced_by(doc, target));
    roots
}

/// The caret a Replace Text strikeout is grouped under (`/IT /StrikeOutTextEdit`, `/RT /Group`,
/// `/IRT` to a caret): the proposal's primary, which holds the replacement.
fn replaced_by(doc: &Document, strike: &Object) -> Option<ObjRef> {
    read_value(doc, strike, |value| {
        let dict = value.as_dict()?;
        match (dict.name(b"Subtype"), dict.name(b"IT"), dict.name(b"RT")) {
            (Some(b"StrikeOut"), Some(b"StrikeOutTextEdit"), Some(b"Group")) => {
                let primary = dict.reference(b"IRT")?;
                let object = doc.get(primary);
                (object.as_dict()?.name(b"Subtype") == Some(b"Caret")).then_some(primary)
            }
            _ => None,
        }
    })
}

/// Whether the `/Annots` entry `entry` goes with `going` (from [`with_replies_and_popups`]): it is
/// one of them, or it is written inline (a file can, though the standard asks for references) and
/// replies to (`/IRT`) or pops up for (`/Parent`) one of them. An inline entry has no reference
/// for the walk to collect, so it is matched here.
pub fn goes_with(doc: &Document, entry: &Object, going: &HashSet<ObjRef>) -> bool {
    if let Object::Ref(id) = entry {
        return going.contains(id);
    }
    let Some(dict) = entry.as_dict() else { return false };
    hangs_off(doc, dict).iter().flatten().any(|id| going.contains(id))
}

/// What the annotation `d` goes with when it is deleted: what it replies to (`/IRT`) and what it
/// pops up for (`/Parent`). A group subordinate (`/RT /Group`) is deleted on its own
/// ([`own_deletion`]), so its `/IRT` doesn't count.
fn hangs_off(doc: &Document, d: &Dict) -> [Option<ObjRef>; 2] {
    [d.reference(b"IRT").filter(|_| !own_deletion(doc, d)), d.reference(b"Parent")]
}

/// Whether the annotation `d` stays when its group's primary is deleted: a group subordinate
/// (`/RT /Group`) does, as Acrobat deletes only the member clicked, unless it is half of Replace
/// Text, which Acrobat deletes as one comment: the strikeout (`/IT /StrikeOutTextEdit`) under its
/// caret, or a caret under such a strikeout, as earlier Skaf builds wrote the pair.
fn own_deletion(doc: &Document, d: &Dict) -> bool {
    if !is_group_subordinate(d) {
        return false;
    }
    match (d.name(b"IT"), d.name(b"Subtype"), d.reference(b"IRT")) {
        (Some(b"StrikeOutTextEdit"), _, _) => false,
        (_, Some(b"Caret"), Some(parent)) => !doc.get(parent).as_dict().is_some_and(|d| d.name(b"IT") == Some(b"StrikeOutTextEdit")),
        _ => true,
    }
}

/// `doomed` and what goes with it, as Acrobat deletes a comment: the entries of `list` (one or
/// more pages' `/Annots`) that reply to (`/IRT`) or pop up for (`/Parent`) anything going, their
/// own replies, and the pop-ups going annotations name (`/Popup`). A group subordinate stays
/// ([`own_deletion`]). An inline reply has no
/// reference to collect, but the pop-up it names is. Each annotation is visited once, so a long or
/// cyclic chain costs no more than its length. Filter a list with [`goes_with`], which also
/// matches inline entries.
pub fn with_replies_and_popups(doc: &Document, list: &[Object], doomed: impl IntoIterator<Item = ObjRef>) -> HashSet<ObjRef> {
    let mut closure: HashSet<_> = doomed.into_iter().collect();
    if closure.is_empty() {
        return closure;
    }
    let mut edges = HashMap::<_, Vec<_>>::new();
    let mut listed = HashSet::new();
    for entry in list {
        let own = entry.as_ref();
        if own.is_some_and(|r| !listed.insert(r)) {
            continue;
        }
        read_value(doc, entry, |value| {
            let Some(dict) = value.as_dict() else { return };
            let Some(child) = own.or_else(|| dict.reference(b"Popup")) else { return };
            for parent in hangs_off(doc, dict).into_iter().flatten() {
                edges.entry(parent).or_default().push(child);
            }
        });
    }
    let mut pending: Vec<_> = closure.iter().copied().collect();
    while let Some(reference) = pending.pop() {
        let popup = doc.get(reference).as_dict().and_then(|dict| dict.reference(b"Popup"));
        let children = edges.remove(&reference).into_iter().flatten().chain(popup);
        pending.extend(children.filter(|child| closure.insert(*child)));
    }
    closure
}

/// Change a comment's text. Text boxes are redrawn to show it, and their rectangle follows the
/// new text: the wrap width and top edge stay, the height fits the wrapped lines. A circle snug
/// around its text stays snug around the new text, centred where it was.
pub fn set_contents(doc: &mut Document, page: usize, index: usize, text: &str, meta: &Meta) -> Result<(), AnnotError> {
    let (page, reference) = annot_ref(doc, page, index)?;
    let mut dict = annot_dict(doc, reference);
    let free_text = dict.name(b"Subtype") == Some(b"FreeText");
    refuse_undrawable_thai(free_text, text)?;
    let snug = free_text && is_snug(&dict);
    if text.is_empty() {
        dict.remove(b"Contents");
    } else {
        dict.set(b"Contents".to_vec(), PdfString::text(text));
    }
    if !free_text {
        dict.remove(b"RC");
        touch(&mut dict, meta);
        doc.set(reference, Object::Dict(dict));
        return Ok(());
    }
    let style = text_style::text_style(&dict, text_style::dr_face(doc, &dict));
    rich_text_in(&mut dict, style);
    let fitted = if snug {
        snug_refit(&dict)
    } else {
        fitted_box(doc, &dict, text).map(|fit| {
            if BorderShape::of(&dict) == BorderShape::Circle
                && let Some(old) = text_box_of(&dict)
            {
                return [fit[0], fit[1].min(old[1]), fit[2], fit[3]];
            }
            fit
        })
    };
    if let Some(rect) = fitted {
        update_box_geometry(doc, &mut dict, rect, None)?;
    }
    touch(&mut dict, meta);
    install_drawing(doc, page, reference, dict)
}

/// The rectangle a FreeText annotation's text box needs for `text`: the current wrap width and
/// top edge stay and the height fits the wrapped lines, as at creation. `None` keeps the old
/// rectangle (the box can't be measured, so only the appearance is redrawn).
fn fitted_box(doc: &Document, d: &Dict, text: &str) -> Option<[f64; 4]> {
    let TextStyle { face, size, .. } = text_style::text_style(d, text_style::dr_face(doc, d));
    let measure = |line: &str, size| appearance::text_width_in(face, line, size);
    let pad = 2.0 + border_width_of(d);
    let rect = rectangle_entry(doc, d, b"Rect")?;
    let box_ = if d.contains(b"CL") { callout_text_box(doc, d)? } else { text_box_of(d).unwrap_or(rect) };
    let x = box_[0].min(box_[2]);
    let top = box_[1].max(box_[3]);
    let given = box_[2] - box_[0];
    let width = if given.is_finite() && given >= 1.0 {
        given
    } else {
        let longest = text.lines().map(|line| measure(line, size)).fold(0.0, f64::max);
        (longest + 2.0 * pad + 4.0).clamp(40.0, 300.0)
    };
    let lines = fonts::wrap_with(text, size, (width - 2.0 * pad).max(1.0), measure);
    let height = appearance::text_lines_height(&lines, size) + 2.0 * pad + 2.0;
    Some([x, top - height, x + width, top])
}

/// Reply to a comment; returns the reply's index in the page's `/Annots`.
///
/// A reply is a text annotation with `/IRT` pointing at its parent (§12.5.6.2). It gets the
/// parent's rectangle and an empty appearance, so it shows in comment lists but never paints a
/// second icon on the page.
pub fn add_reply(doc: &mut Document, page: usize, index: usize, text: &str, author: &str, meta: &Meta) -> Result<usize, AnnotError> {
    reply(doc, page, index, text, author, meta, ReplyKind::Message)
}

/// Set a comment's review status ("Set status ▸ Accepted"…). This adds a hidden state reply
/// (`/State`, `/StateModel /Review`) by `author`, in reply to `author`'s previous one when there is
/// one; each reviewer's latest is their status.
pub fn set_review_state(doc: &mut Document, page: usize, index: usize, state: ReviewState, author: &str, meta: &Meta) -> Result<usize, AnnotError> {
    let text = format!("{} set by {}", state.name(), if author.is_empty() { "unknown" } else { author });
    reply(doc, page, index, &text, author, meta, ReplyKind::Review(state))
}

enum ReplyKind {
    Message,
    Review(ReviewState),
    Marked(bool),
}

impl ReplyKind {
    fn status(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Message => None,
            Self::Review(state) => Some(("Review", state.name())),
            Self::Marked(marked) => Some(("Marked", if *marked { "Marked" } else { "Unmarked" })),
        }
    }
}

fn reply(doc: &mut Document, page: usize, index: usize, text: &str, author: &str, meta: &Meta, kind: ReplyKind) -> Result<usize, AnnotError> {
    let (p, parent) = annot_ref(doc, page, index)?;
    let object = doc.get(parent);
    let original = object.as_dict().ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    let mark = matches!(kind, ReplyKind::Marked(_));
    let mut d = base_dict("Text", [0.0; 4], p, text, author, meta);
    if let Some(rect) = original.get(b"Rect") {
        d.set(b"Rect".to_vec(), rect.clone());
    }
    let mut flags = FLAG_PRINT | FLAG_NO_ZOOM | FLAG_NO_ROTATE;
    let mut target = parent;
    if let Some((model, value)) = kind.status() {
        flags |= FLAG_HIDDEN;
        d.set(b"StateModel".to_vec(), PdfString::text(model));
        d.set(b"State".to_vec(), PdfString::text(value));
        target = last_state_reply(doc, p, parent, author, model).unwrap_or(parent);
    }
    d.set(b"F".to_vec(), Object::Int(flags));
    d.set(b"IRT".to_vec(), Object::Ref(target));
    if !mark {
        d.set(b"Name".to_vec(), Object::name("Comment"));
        if let Some(color) = original.get(b"C") {
            d.set(b"C".to_vec(), color.clone());
        }
        if matches!(kind, ReplyKind::Review(_)) {
            d.set(b"Subj".to_vec(), PdfString::text("Status"));
        }
        let mut form = Dict::new();
        form.set(b"Type".to_vec(), Object::name("XObject"));
        form.set(b"Subtype".to_vec(), Object::name("Form"));
        form.set(b"BBox".to_vec(), num_array(&[0.0; 4]));
        let stream = craft_pdf::cos::Stream::from_raw(form, Vec::new());
        let ap = [(b"N".to_vec(), Object::Ref(doc.add(Object::Stream(stream))))].into_iter().collect::<Dict>();
        d.set(b"AP".to_vec(), Object::Dict(ap));
    }
    let mut entries = annots(doc, p);
    let index = entries.len();
    entries.push(Object::Ref(doc.add(Object::Dict(d))));
    change_annots(doc, p, entries)?;
    Ok(index)
}

fn flags(doc: &Document, r: ObjRef) -> i64 {
    doc.get(r).as_dict().map(|d| annotation_flags(doc, d)).unwrap_or(0)
}

/// Refuse to change a locked comment (Acrobat: Properties ▸ Locked).
pub(crate) fn unlocked(doc: &Document, r: ObjRef) -> Result<(), AnnotError> {
    if flags(doc, r) & FLAG_LOCKED != 0 { Err(AnnotError::Invalid("the comment is locked".into())) } else { Ok(()) }
}

enum PopupTransition {
    Update { popup: ObjRef, rect: Option<[f64; 4]> },
    Create { rect: [f64; 4] },
}

/// Open, close or move a comment's pop-up window (Acrobat: double-click a comment to open it,
/// drag its title bar to move it). `rect` is the pop-up's new `/Rect` in user space; `open` its
/// `/Open`. A comment without a `/Popup` gets one, placed to the right of the comment as new
/// notes get theirs. A text box, a Fill & Sign mark or a reply has no pop-up of its own (a reply
/// shows in its parent's). The lock does not apply: the window's place and state are not the
/// comment. The modification date is left alone: nothing of the comment changed.
pub fn set_popup(doc: &mut Document, page: usize, index: usize, rect: Option<[f64; 4]>, open: Option<bool>, meta: &Meta) -> Result<(), AnnotError> {
    let _ = meta;
    let p = page_ref(doc, page)?;
    let rect = rect
        .map(|rect| {
            if !finite(&rect) {
                return Err(AnnotError::Invalid("invalid pop-up rectangle".into()));
            }
            let rect = normalize(rect);
            if rect[2] - rect[0] < 1.0 || rect[3] - rect[1] < 1.0 {
                return Err(AnnotError::Invalid("invalid pop-up rectangle".into()));
            }
            Ok(rect)
        })
        .transpose()?;
    with_annotation(doc, page, index, |entry| {
        read_value(doc, entry, |value| {
            let dict = value.as_dict().ok_or(AnnotError::NoSuchAnnotation { page, index })?;
            let subtype = String::from_utf8_lossy(dict.name(b"Subtype").unwrap_or_default());
            if !is_comment_subtype(&subtype) || subtype == "FreeText" || is_fill_sign(doc, dict) || dict.contains(b"IRT") {
                return Err(AnnotError::Invalid(format!("{subtype} comments have no pop-up of their own")));
            }
            Ok(())
        })
    })??;
    let (_, r) = annot_ref(doc, page, index)?;
    let mut parent = annot_dict(doc, r);
    let beside = || rectangle_entry(doc, &parent, b"Rect").map_or([0.0, 0.0, 200.0, 120.0], |[_, _, x, y]| [x + 10.0, y - 120.0, x + 210.0, y]);
    let transition = match own_popup(doc, Some(r), &parent) {
        Some(popup) => PopupTransition::Update { popup, rect: rect.or_else(|| popup_info(doc, Some(r), &parent).is_none().then(beside)) },
        None => PopupTransition::Create { rect: rect.unwrap_or_else(beside) },
    };
    match transition {
        PopupTransition::Update { popup, rect } => {
            doc.update_dict(popup, |dict| {
                if let Some(rect) = rect {
                    dict.set(b"Rect".to_vec(), num_array(&rect));
                }
                if let Some(open) = open {
                    dict.set(b"Open".to_vec(), Object::Bool(open));
                }
            })?;
        }
        PopupTransition::Create { rect } => {
            let popup = doc.add(Object::Dict(popup_dict(r, rect, open.unwrap_or(false))));
            parent.set(b"Popup".to_vec(), Object::Ref(popup));
            let mut list = annots(doc, p);
            list.push(Object::Ref(popup));
            set_annots(doc, p, list)?;
        }
    }
    if let Some(open) = open
        && (parent.name(b"Subtype") == Some(b"Text") || parent.contains(b"Open"))
    {
        parent.set(b"Open".to_vec(), Object::Bool(open));
    }
    doc.set(r, Object::Dict(parent));
    Ok(())
}

/// Lock or unlock a comment (the Locked flag). A locked comment can't be moved, resized,
/// restyled or deleted; its text and replies stay editable, as in Acrobat.
pub fn set_locked(doc: &mut Document, page: usize, index: usize, locked: bool) -> Result<(), AnnotError> {
    let unchanged = with_annotation(doc, page, index, |entry| {
        read_value(doc, entry, |value| {
            value.as_dict().filter(|dict| is_comment_dict(dict)).is_some_and(|dict| (annotation_flags(doc, dict) & FLAG_LOCKED != 0) == locked)
        })
    })?;
    if unchanged {
        return Ok(());
    }
    let (_, reference) = annot_ref(doc, page, index)?;
    let current = flags(doc, reference);
    let target = (current & !FLAG_LOCKED) | if locked { FLAG_LOCKED } else { 0 };
    doc.update_dict(reference, |dict| dict.set(b"F".to_vec(), Object::Int(target)))?;
    Ok(())
}

/// Mark or unmark a comment with a checkmark. This adds a hidden state reply with `/StateModel
/// /Marked` by `author`, in reply to `author`'s previous one when there is one; their latest one
/// wins. It's each reviewer's private bookkeeping, not a status.
pub fn set_marked(doc: &mut Document, page: usize, index: usize, marked: bool, author: &str, meta: &Meta) -> Result<usize, AnnotError> {
    let kind = ReplyKind::Marked(marked);
    let state = kind.status().map_or("Unmarked", |(_, state)| state);
    let text = format!("{state} set by {}", if author.is_empty() { "unknown" } else { author });
    reply(doc, page, index, &text, author, meta, kind)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReplyTarget {
    Visiting,
    Root(ObjRef),
    Detached,
}

/// `author`'s latest `model` state reply about `target` on page `p`, for the next change to reply
/// to: ISO 32000-2 §12.5.6.3, "Additional state changes shall be made by adding text annotations
/// in reply to the previous reply for a given user". A state reply is about the
/// annotation its `/IRT` chain reaches past other state replies; a loop reaches nothing. Each
/// reply's answer is kept, so a long history is walked once.
fn last_state_reply(doc: &Document, p: ObjRef, target: ObjRef, author: &str, model: &str) -> Option<ObjRef> {
    let mut targets = HashMap::new();
    let mut history = Vec::new();
    let mut answered = HashSet::new();
    let parent_of = |reference| doc.get(reference).as_dict().and_then(|dict| dict.reference(b"IRT"));
    let author = author.trim();
    with_annots(doc, p, |entries| {
        for r in entries.iter().filter_map(Object::as_ref).filter(|&r| r != target) {
            let value = doc.get(r);
            let Some(dict) = value.as_dict() else { continue };
            if text_value(doc, dict, b"StateModel").as_deref() != Some(model) || text_value(doc, dict, b"T").unwrap_or_default() != author {
                continue;
            }

            let mut cursor = Some(r);
            let mut trace = Vec::new();
            let about = loop {
                let Some(current) = cursor else { break ReplyTarget::Detached };
                if let Some(&cached) = targets.get(&current) {
                    break match cached {
                        ReplyTarget::Visiting => ReplyTarget::Detached,
                        resolved => resolved,
                    };
                }
                let node = doc.get(current);
                let Some(dict) = node.as_dict() else { break ReplyTarget::Root(current) };
                let state =
                    text_value(doc, dict, b"State").is_some() || matches!(text_value(doc, dict, b"StateModel").as_deref(), Some("Marked" | "Review"));
                if !state {
                    break ReplyTarget::Root(current);
                }
                // Revisiting an entry on the current trace identifies a cycle.
                targets.insert(current, ReplyTarget::Visiting);
                trace.push(current);
                cursor = dict.reference(b"IRT");
            };
            for r in trace {
                targets.insert(r, about);
            }
            if about == ReplyTarget::Root(target) {
                history.push(r);
                answered.extend(parent_of(r));
            }
        }
    });
    history.into_iter().rev().find(|r| !answered.contains(r))
}

/// Move a comment (and its pop-up) by `(dx, dy)` points. The appearance moves with `/Rect`.
pub fn move_annotation(doc: &mut Document, page: usize, index: usize, dx: f64, dy: f64, meta: &Meta) -> Result<(), AnnotError> {
    if !finite(&[dx, dy]) {
        return Err(AnnotError::Invalid("invalid offset".into()));
    }
    let (_, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let origin = annot_dict(doc, r);
    let mut moved = origin.clone();
    let shift = |value: &Object, limit: usize| {
        read_value(doc, value, |value| {
            let values = value.as_array()?;
            Some(Object::Array(
                values
                    .iter()
                    .enumerate()
                    .map(|(i, entry)| {
                        let offset = if i % 2 == 0 { dx } else { dy };
                        if i < limit
                            && let Some(number) = read_value(doc, entry, Object::as_f64).filter(|number| number.is_finite())
                            && (number + offset).is_finite()
                        {
                            return Object::Real(number + offset);
                        }
                        entry.clone()
                    })
                    .collect(),
            ))
        })
    };
    let dict = &mut moved;
    for (key, limit) in [(b"Rect".as_slice(), 4), (b"L", 4), (b"QuadPoints", usize::MAX), (b"CL", usize::MAX), (b"Vertices", usize::MAX)] {
        if let Some(value) = origin.get(key).and_then(|value| shift(value, limit)) {
            dict.set(key.to_vec(), value);
        }
    }
    if let Some(list) = origin.get(b"InkList").and_then(|list| {
        read_value(doc, list, |list| {
            Some(Object::Array(list.as_array()?.iter().map(|stroke| shift(stroke, usize::MAX).unwrap_or_else(|| stroke.clone())).collect()))
        })
    }) {
        dict.set(b"InkList".to_vec(), list);
    }
    let popup = own_popup(doc, Some(r), &origin).and_then(|popup| {
        let object = doc.get(popup);
        let dict = object.as_dict()?;
        let rect = shift(dict.get(b"Rect")?, 4)?;
        Some((popup, rect))
    });
    touch(dict, meta);
    doc.set(r, Object::Dict(moved));
    if let Some((popup, rect)) = popup {
        doc.update_dict(popup, |dict| dict.set(b"Rect".to_vec(), rect))?;
    }
    Ok(())
}

/// Resize a rectangle, oval, text box, stamp or drawing to `rect`. Stamps keep their appearance,
/// which PDF viewers scale from its bounding box into the new rectangle; drawings scale their
/// strokes and get a new one.
pub fn set_rect(doc: &mut Document, page: usize, index: usize, rect: [f64; 4], meta: &Meta) -> Result<(), AnnotError> {
    let (p, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let d = annot_dict(doc, r);
    let subtype = String::from_utf8_lossy(d.name(b"Subtype").unwrap_or_default()).into_owned();
    if subtype == "Stamp" {
        let rect = normalize(rect);
        if !finite(&rect) || rect[2] <= rect[0] || rect[3] <= rect[1] {
            return Err(AnnotError::Invalid("invalid rectangle (too small)".into()));
        }
        doc.update_dict(r, |d| {
            d.set(b"Rect".to_vec(), num_array(&rect));
            touch(d, meta);
        })?;
        return Ok(());
    }
    if subtype == "Ink" {
        return resize_ink(doc, p, r, normalize(rect), meta);
    }
    if !matches!(subtype.as_str(), "Square" | "Circle" | "FreeText") {
        return Err(AnnotError::Invalid(format!("{subtype} comments can't be resized")));
    }
    // An oval's or a circle's frame is resized: its text box follows inside.
    let shape = if subtype == "FreeText" { BorderShape::of(&d) } else { BorderShape::Rectangle };
    let rect = match (shape, text_box_of(&d)) {
        (BorderShape::Rectangle, _) | (_, None) => rect,
        // A circle's text box keeps its proportions and reaches the circle with its longer sides;
        // the circle then goes around it again, never closer than its text allows.
        (BorderShape::Circle, Some(was)) => {
            let (o, w) = (normalize(rect), normalize(was));
            let (cx, cy, r) = ((o[0] + o[2]) / 2.0, (o[1] + o[3]) / 2.0, (o[2] - o[0]).min(o[3] - o[1]) / 2.0);
            let (wx, wy) = ((w[2] - w[0]) / 2.0, (w[3] - w[1]) / 2.0);
            let k = r / wx.max(wy).max(1e-6);
            let (ix, iy) = ((wx * k).max(0.5), (wy * k).max(0.5));
            [cx - ix, cy - iy, cx + ix, cy + iy]
        }
        (shape, Some(was)) => shape.inside(rect, border_width_of(&d), was),
    };
    place_text_box(doc, p, r, rect, None, meta)
}

/// A FreeText's text box: `/Rect` inset by `/RD` for a callout or a text box inside an oval or a
/// circle, else `/Rect`. `None` when they can't be read.
pub(crate) fn text_box_of(d: &Dict) -> Option<[f64; 4]> {
    let [x, y, right, top] = normalize(appearance::numbers(d, b"Rect")?);
    let inset = if d.contains(b"CL") || BorderShape::of(d) != BorderShape::Rectangle {
        appearance::inset(d)?
    } else {
        return Some([x, y, right, top]);
    };
    let [left, bottom, right_inset, top_inset] = inset;
    let inner = [x + left, y + bottom, right - right_inset, top - top_inset];
    (inner[2] - inner[0] >= 1.0 && inner[3] - inner[1] >= 1.0).then_some(inner)
}

/// Give text box or typewriter text `d`, whose text box is `tb`, the border `shape` (`width`
/// wide): `/Rect` around it, `/RD` and `/PCBorderShape`, or for a rectangle `/Rect` the text
/// box itself again.
pub(crate) fn shape_text_box(d: &mut Dict, tb: [f64; 4], shape: BorderShape, width: f64) {
    let tb = normalize(tb);
    let outer = match shape {
        BorderShape::Rectangle => {
            d.remove(b"PCBorderShape");
            d.remove(b"RD");
            tb
        }
        BorderShape::Oval | BorderShape::Circle => {
            let content = if shape == BorderShape::Circle {
                let available = displayed_sides(d, tb).0 - 2.0 * (2.0 + width.max(0.0));
                Some(text_extent(d, available))
            } else {
                None
            };
            let outer = shape.around(tb, width, content);
            let inward = std::array::from_fn::<_, 4, _>(|i| {
                let difference = tb[i] - outer[i];
                if i < 2 { difference.max(0.0) } else { (-difference).max(0.0) }
            });
            d.set(b"PCBorderShape".to_vec(), Object::name(shape.name()));
            d.set(b"RD".to_vec(), num_array(&inward));
            outer
        }
    };
    d.set(b"Rect".to_vec(), num_array(&outer));
}

/// The width of the widest line and the height of the lines of FreeText `d`'s text, as its
/// appearance lays the text out `wrap` wide.
fn text_extent(d: &Dict, wrap: f64) -> [f64; 2] {
    let text = d.get(b"Contents").and_then(Object::as_string).map(PdfString::to_text).unwrap_or_default();
    let style = text_style::text_style(d, None);
    let measure = |text: &str, size| appearance::text_width_in(style.face, text, size);
    let lines = fonts::wrap_with(&text, style.size, wrap.max(1.0), measure);
    let height = appearance::text_lines_height(&lines, style.size);
    let width = lines.iter().fold(0.0_f64, |width, line| width.max(measure(line, style.size)));
    [width, height]
}

/// The width and height of FreeText `d`'s text box `tb` as displayed: swapped on a page turned by
/// a quarter, where its text is laid out upright.
fn displayed_sides(d: &Dict, tb: [f64; 4]) -> (f64, f64) {
    let [l, b, r, t] = normalize(tb);
    let dimensions = (r - l, t - b);
    match appearance::text_turn(d) {
        90 | 270 => (dimensions.1, dimensions.0),
        _ => dimensions,
    }
}

/// FreeText `d`'s text box `tb`, with a border `width` wide, made as large as its text wrapped
/// `wrap` wide needs (its widest line and its lines, inside the padding a box sized to its text
/// has) and centred where it was: a circle goes around this, not around a box wider than its text.
fn snug_text_box(d: &Dict, tb: [f64; 4], width: f64, wrap: f64) -> [f64; 4] {
    let [x, y, right, top] = normalize(tb);
    let [text_width, text_height] = text_extent(d, wrap);
    let padding = 2.0 + width.max(0.0);
    let mut half = [text_width * 0.5 + padding + 2.0, text_height * 0.5 + padding + 1.0];
    if matches!(appearance::text_turn(d), 90 | 270) {
        half.swap(0, 1);
    }
    let center = [x.midpoint(right), y.midpoint(top)];
    [center[0] - half[0], center[1] - half[1], center[0] + half[0], center[1] + half[1]]
}

/// Whether FreeText `d` is a circle whose text box is snug around its text ([`snug_text_box`]):
/// it then follows its text as that changes, where one made larger by hand keeps its size.
fn is_snug(d: &Dict) -> bool {
    if BorderShape::of(d) != BorderShape::Circle {
        return false;
    }
    text_box_of(d).is_some_and(|rect| {
        let border = border_width_of(d);
        let room = displayed_sides(d, rect).0 - 2.0 * (2.0 + border);
        let target = snug_text_box(d, rect, border, room);
        (0..2).all(|axis| {
            let delta = target[axis + 2] - target[axis] - (rect[axis + 2] - rect[axis]);
            delta.abs() < 0.5
        })
    })
}

/// The text box of a circle snug around its text for the text and size it has now: its lines up to
/// 300 pt wide, centred where it was.
fn snug_refit(d: &Dict) -> Option<[f64; 4]> {
    let width = border_width_of(d);
    Some(snug_text_box(d, text_box_of(d)?, width, 300.0 - 2.0 * (2.0 + width)))
}

/// Give a text box or typewriter text an oval, a circle or a rectangle for its border, and redraw
/// it. Its text box keeps its place; the oval or circle goes around it. For a circle the text box
/// first shrinks to its text, its lines wrapped as they are.
pub fn set_border_shape(doc: &mut Document, page: usize, index: usize, shape: BorderShape, meta: &Meta) -> Result<(), AnnotError> {
    let (p, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let mut d = annot_dict(doc, r);
    if d.name(b"Subtype") != Some(b"FreeText") || d.contains(b"CL") {
        return Err(AnnotError::Invalid("only text boxes and typewriter text have a border shape".into()));
    }
    let tb = text_box_of(&d).ok_or_else(|| AnnotError::Invalid("the text box can't be read".into()))?;
    let tb = match shape {
        BorderShape::Circle => {
            let width = border_width_of(&d);
            snug_text_box(&d, tb, width, displayed_sides(&d, tb).0 - 2.0 * (2.0 + width))
        }
        _ => tb,
    };
    refuse_foreign_text(doc, &d)?;
    refuse_foreign_text(doc, &d)?;
    let width = border_width_of(&d);
    shape_text_box(&mut d, tb, shape, width);
    touch(&mut d, meta);
    install_drawing(doc, p, r, d)
}

/// At most this many points reshape a comment (a drawn polygon has a handful).
const MAX_POINTS: usize = 100_000;

/// Reshape a line, connected lines, a polygon, a cloud or a callout: its points in user space (a
/// line's two ends, the others' corners; a callout's arrow point and, if it has one, its knee), as
/// dragging the comment's handles sets them. `/Rect` follows the points with room for the line's
/// width and endings, as when the comment was drawn, and the appearance is redrawn. A callout's
/// text box stays where it is and its leader line re-attaches. A measurement keeps the points it
/// measured.
pub fn set_points(doc: &mut Document, page: usize, index: usize, points: &[[f64; 2]], meta: &Meta) -> Result<(), AnnotError> {
    let (p, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let mut d = annot_dict(doc, r);
    // A measurement kind saved without a scale (an angle) is recognised by `/PCMeasureKind`.
    if d.contains(b"Measure") || d.contains(b"PCMeasureKind") {
        return Err(AnnotError::Invalid("a measurement's points are where it measured".into()));
    }
    if points.len() > MAX_POINTS {
        return Err(AnnotError::Invalid(format!("at most {MAX_POINTS} points")));
    }
    if d.name(b"Subtype") == Some(b"FreeText") && callout_line(doc, &d).is_some() {
        // A callout's points: its arrow point, then optionally its knee (a four-number `/CL`
        // gains one; ISO 32000-2 Table 177 allows both forms). The arrow point alone keeps a knee.
        if !matches!(points.len(), 1 | 2) || !finite(&points.concat()) {
            return Err(AnnotError::Invalid("a callout has an arrow point and, optionally, a knee".into()));
        }
        let text_box = callout_text_box(doc, &d).ok_or_else(|| AnnotError::Invalid("the callout's text box (/RD) can't be read".into()))?;
        return place_text_box(doc, p, r, text_box, Some(points), meta);
    }
    // The width the appearance draws with (`/BS`, else `/Border`), so the room is the drawn stroke's.
    let style = Style { width: appearance::border_width(&d), ..Style::default() };
    let ends = line_endings_of(&d).unwrap_or_default();
    let (start, end) = (ends.first().copied().unwrap_or(LineEnding::None), ends.get(1).copied().unwrap_or(LineEnding::None));
    let subtype = String::from_utf8_lossy(d.name(b"Subtype").unwrap_or_default()).into_owned();
    // Each checks the points too: finite, and far enough apart to draw.
    let (rect, key): ([f64; 4], &[u8]) = match (subtype.as_str(), points) {
        ("Line", [from, to]) => (rect_for(&Shape::Line { from: *from, to: *to, start, end }, &style)?, b"L"),
        ("Line", _) => return Err(AnnotError::Invalid("a line has two ends".into())),
        ("PolyLine", _) => (rect_for(&Shape::PolyLine { vertices: points.to_vec(), start, end }, &style)?, b"Vertices"),
        // Room for the cloud as the appearance draws it: `/BE /S /C` at its own intensity
        // (Table 169), which may reach further than a new cloud's intensity 1.
        ("Polygon", _) => (polygon_rect(points, style.width, appearance::cloud_intensity(&d))?, b"Vertices"),
        (other, _) => return Err(AnnotError::Invalid(format!("{other} comments have no points to move"))),
    };
    refuse_foreign_text(doc, &d)?;
    d.set(key.to_vec(), num_array(&points.concat()));
    d.set(b"Rect".to_vec(), num_array(&rect));
    touch(&mut d, meta);
    install_drawing(doc, p, r, d)
}

const MAX_QUADS: usize = 50_000;

/// Give a highlight, underline, strikethrough or squiggly underline new text area `quads` (user
/// space, a `/QuadPoints` quadrilateral each): the range it covers is extended or reduced, as
/// Acrobat lets one select the markup and change the text it marks. `/Rect` follows the
/// quadrilaterals and the appearance is redrawn; the colour, opacity, contents, replies and every
/// other entry are kept. A locked markup, another kind of comment, a redaction (its area is what
/// is removed) or an empty or non-finite area is refused, and nothing changes.
///
/// Each quad's corners may come in the order Acrobat writes and the appearance draws (top left,
/// top right, bottom left, bottom right), or around the area as ISO 32000-2 §12.5.6.10 (Table
/// 182) describes it, the text running from the first corner to the second; the latter are stored
/// in the former order. A quad whose first two corners are opposite each other is refused.
pub fn set_quads(doc: &mut Document, page: usize, index: usize, quads: &[[f64; 8]], meta: &Meta) -> Result<(), AnnotError> {
    if quads.len() > MAX_QUADS {
        return Err(AnnotError::Invalid(format!("at most {MAX_QUADS} text areas")));
    }
    let bad_area = || AnnotError::Invalid("text areas need quadrilaterals with nonzero finite area".into());
    if quads.is_empty() {
        return Err(bad_area());
    }
    // Non-collinear corners span an area in either Z-order or perimeter order. Validate every
    // quad before annot_ref can promote an inline annotation to a reference.
    let mut stored = Vec::with_capacity(quads.len());
    for quad in quads {
        let [x0, y0, x1, y1, x2, y2, x3, y3] = *quad;
        let (a, b, c) = ([x1 - x0, y1 - y0], [x2 - x0, y2 - y0], [x3 - x0, y3 - y0]);
        let cross = |[ax, ay]: [f64; 2], [bx, by]: [f64; 2]| ax * by - ay * bx;
        let areas = [cross(a, b), cross(a, c), cross(b, c)];
        if !areas.iter().all(|area| area.is_finite()) || areas.iter().all(|area| *area == 0.0) {
            return Err(bad_area());
        }
        stored.push(z_order(*quad).ok_or_else(|| AnnotError::Invalid("a text area's first two corners must be adjacent".into()))?);
    }
    let quads = stored.as_slice();
    // Read without promotion: even valid geometry must leave an inline entry untouched when
    // its lock or subtype refuses the edit.
    let mut d = with_annotation(doc, page, index, |entry| read_value(doc, entry, |value| value.as_dict().cloned()))?
        .ok_or(AnnotError::NoSuchAnnotation { page, index })?;
    if annotation_flags(doc, &d) & FLAG_LOCKED != 0 {
        return Err(AnnotError::Invalid("the comment is locked".into()));
    }
    let subtype = String::from_utf8_lossy(d.name(b"Subtype").unwrap_or_default()).into_owned();
    let kind = match subtype.as_str() {
        "Highlight" => Markup::Highlight,
        "Underline" => Markup::Underline,
        "StrikeOut" => Markup::StrikeOut,
        "Squiggly" => Markup::Squiggly,
        other => return Err(AnnotError::Invalid(format!("{other} comments have no text range to change"))),
    };
    // Derive the bounds from the validated quadrilaterals.
    let rect = rect_for(&Shape::TextMarkup { kind, quads: quads.to_vec() }, &Style::default())?;
    d.set(b"QuadPoints".to_vec(), num_array(&quads.concat()));
    d.set(b"Rect".to_vec(), num_array(&rect));
    touch(&mut d, meta);
    // Build before promotion: a redraw refusal must not add an object or rewrite /Annots.
    refuse_foreign_text(doc, &d)?;
    let built = build_listed_by(doc, &d, page_ref(doc, page)?).ok_or(AnnotError::Unsupported(subtype))?;
    let (_, r) = annot_ref(doc, page, index)?;
    replace_built(doc, r, d, built);
    Ok(())
}

/// `quad` with its corners in the order the appearance draws them (top left, top right, bottom
/// left, bottom right): kept when already so, reordered from a perimeter order (see
/// [`set_quads`]), `None` when its first two corners are opposite each other.
fn z_order(quad: [f64; 8]) -> Option<[f64; 8]> {
    fn order(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }
    fn same_half_plane(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
        let (c, d) = (order(a, b, c), order(a, b, d));
        c == 0.0 || d == 0.0 || c.is_sign_positive() == d.is_sign_positive()
    }
    fn perimeter([a, b, c, d]: [[f64; 2]; 4]) -> bool {
        let separated = |a, b, c, d| same_half_plane(a, b, c, d) || same_half_plane(c, d, a, b);
        separated(a, b, c, d) && separated(b, c, d, a)
    }
    let [a, b, c, d] = std::array::from_fn(|i| [quad[2 * i], quad[2 * i + 1]]);
    if perimeter([a, b, d, c]) {
        return Some(quad);
    }
    if !perimeter([a, b, c, d]) {
        return None;
    }
    let points = if order(a, b, c) > 0.0 { [d, c, a, b] } else { [a, b, d, c] };
    Some(std::array::from_fn(|i| points[i / 2][i % 2]))
}

/// Scale a drawing's strokes into `rect`. The margin between the strokes and the old `/Rect` (half
/// the line width and a little more) stays the same on each side, so the line isn't clipped.
/// Most stroke points a stored drawing may have for resizing or erasing it. Counted as each
/// stroke is resolved, so one stroke array referenced again and again can't expand past it.
const MAX_STORED_INK_POINTS: usize = 1_000_000;
/// Most points the eraser densifies a drawing into before testing them against its path.
const MAX_ERASE_SAMPLES: usize = 4_000_000;

/// The strokes of an ink annotation's `/InkList`, at most [`MAX_STORED_INK_POINTS`] points.
fn ink_strokes(doc: &Document, d: &Dict) -> Result<Vec<Vec<[f64; 2]>>, AnnotError> {
    let mut remaining = MAX_STORED_INK_POINTS;
    let Some(list) = d.get(b"InkList") else { return Ok(Vec::new()) };
    read_value(doc, list, |list| {
        let Some(list) = list.as_array() else { return Ok(Vec::new()) };
        let mut strokes = Vec::new();
        for stroke in list {
            read_value(doc, stroke, |stroke| {
                let Some(entries) = stroke.as_array() else { return Ok(()) };
                remaining = remaining
                    .checked_sub(entries.len() / 2)
                    .ok_or_else(|| AnnotError::Invalid(format!("the drawing has more than {MAX_STORED_INK_POINTS} points")))?;
                let mut points = Vec::new();
                let mut numbers = entries.iter().filter_map(|entry| read_value(doc, entry, Object::as_f64));
                while let (Some(x), Some(y)) = (numbers.next(), numbers.next()) {
                    if !(x.is_finite() && y.is_finite()) {
                        return Err(AnnotError::Invalid("the drawing has non-finite points".into()));
                    }
                    points.push([x, y]);
                }
                if !points.is_empty() {
                    strokes.push(points);
                }
                Ok(())
            })?;
        }
        Ok(strokes)
    })
}

fn resize_ink(doc: &mut Document, page: ObjRef, r: ObjRef, rect: [f64; 4], meta: &Meta) -> Result<(), AnnotError> {
    let d = annot_dict(doc, r);
    let strokes = ink_strokes(doc, &d)?;
    let Some(inner) = bounds(strokes.iter().flatten().copied()) else {
        return Err(AnnotError::Invalid("the drawing has no strokes".into()));
    };
    let old = d
        .get(b"Rect")
        .and_then(|value| {
            read_value(doc, value, |value| {
                let mut entries = value.as_array()?.iter().filter_map(|coordinate| read_value(doc, coordinate, Object::as_f64));
                let rect = [entries.next()?, entries.next()?, entries.next()?, entries.next()?];
                entries.next().is_none().then(|| normalize(rect))
            })
        })
        .unwrap_or(inner);
    let margin = [inner[0] - old[0], inner[1] - old[1], old[2] - inner[2], old[3] - inner[3]].map(|m| m.max(0.0));
    let target = [rect[0] + margin[0], rect[1] + margin[1], rect[2] - margin[2], rect[3] - margin[3]];
    if !finite(&rect) || target[2] < target[0] || target[3] < target[1] || rect[2] - rect[0] < 1.0 || rect[3] - rect[1] < 1.0 {
        return Err(AnnotError::Invalid("invalid rectangle (too small)".into()));
    }
    // An axis with no extent (a straight stroke) is centred rather than scaled.
    let axis = |v: f64, a0: f64, a1: f64, b0: f64, b1: f64| if a1 > a0 { b0 + (v - a0) / (a1 - a0) * (b1 - b0) } else { (b0 + b1) / 2.0 };
    let scaled = strokes
        .into_iter()
        .map(|stroke| {
            Object::Array(
                stroke
                    .into_iter()
                    .flat_map(|[x, y]| {
                        [
                            Object::Real(axis(x, inner[0], inner[2], target[0], target[2])),
                            Object::Real(axis(y, inner[1], inner[3], target[1], target[3])),
                        ]
                    })
                    .collect(),
            )
        })
        .collect();
    let mut updated = d;
    updated.set(b"InkList".to_vec(), Object::Array(scaled));
    updated.set(b"Rect".to_vec(), num_array(&rect));
    touch(&mut updated, meta);
    let built = build_listed_by(doc, &updated, page).ok_or_else(|| AnnotError::Unsupported("Ink".into()))?;
    replace_built(doc, r, updated, built);
    Ok(())
}

fn place_text_box(
    doc: &mut Document,
    page: ObjRef,
    reference: ObjRef,
    rect: [f64; 4],
    lead: Option<&[[f64; 2]]>,
    meta: &Meta,
) -> Result<(), AnnotError> {
    let mut dict = annot_dict(doc, reference);
    refuse_foreign_text(doc, &dict)?;
    update_box_geometry(doc, &mut dict, rect, lead)?;
    touch(&mut dict, meta);
    install_drawing(doc, page, reference, dict)
}

fn install_drawing(doc: &mut Document, page: ObjRef, reference: ObjRef, dict: Dict) -> Result<(), AnnotError> {
    let built = build_listed_by(doc, &dict, page)
        .ok_or_else(|| AnnotError::Unsupported(String::from_utf8_lossy(dict.name(b"Subtype").unwrap_or_default()).into_owned()))?;
    replace_built(doc, reference, dict, built);
    Ok(())
}

/// A callout's leader line (`/CL`, ISO 32000-2 Table 177): four numbers (start, end) or six
/// (start, knee, end), as points in user space. `None` when the annotation has no usable `/CL`.
pub(crate) fn callout_line(doc: &Document, d: &Dict) -> Option<Vec<[f64; 2]>> {
    read_value(doc, d.get(b"CL")?, |value| {
        let entries = value.as_array()?.as_slice();
        if !matches!(entries.len(), 4 | 6) {
            return None;
        }
        entries
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                let point = [read_value(doc, &pair[0], Object::as_f64)?, read_value(doc, &pair[1], Object::as_f64)?];
                finite(&point).then_some(point)
            })
            .collect()
    })
}

fn rectangle_entry(doc: &Document, d: &Dict, key: &[u8]) -> Option<[f64; 4]> {
    read_value(doc, d.get(key)?, |value| {
        let [x, y, u, v]: &[Object; 4] = value.as_array()?.as_slice().try_into().ok()?;
        let rect = [
            read_value(doc, x, Object::as_f64)?,
            read_value(doc, y, Object::as_f64)?,
            read_value(doc, u, Object::as_f64)?,
            read_value(doc, v, Object::as_f64)?,
        ];
        finite(&rect).then_some(rect)
    })
}

/// A callout's text box: `/Rect` inset by `/RD` (ISO 32000-2 Table 177).
pub(crate) fn callout_text_box(doc: &Document, d: &Dict) -> Option<[f64; 4]> {
    let [x, y, u, v] = normalize(rectangle_entry(doc, d, b"Rect")?);
    let [left, bottom, right, top] = rectangle_entry(doc, d, b"RD").filter(|sides| sides.iter().all(|side| *side >= 0.0))?;
    let inner = [x + left, y + bottom, u - right, v - top];
    (inner[2] - inner[0] >= 1.0 && inner[3] - inner[1] >= 1.0).then_some(inner)
}

/// Set the rectangle. For a callout, `lead` (its arrow point and optional knee, dragged by
/// their handles) replaces the leader line's own points. The arrow point never moves with the box
/// ("The text box moves around a stationary anchor point—the arrow on the end-point line",
/// Acrobat DC Help, 11/28/2019, p. 357), and the line follows the box as Acrobat Pro DC (a 2021
/// Continuous release) was seen to:
/// - the box moved without changing size: the knee and the end move with it (also seen in
///   Acrobat Pro 2026.002.22031);
/// - the box resized with the side the line meets left where it was (the end still on it): the
///   line doesn't change;
/// - otherwise (that side moved): the line meets the middle of that side, the knee
///   [`CALLOUT_KNEE_LINE`] out from it ([`callout_knee_on`]). Acrobat also moves the box next to
///   the arrow point then; Skaf leaves the box where it was put.
///
/// With `lead`, the end stays where it is while it is on the side facing the knee (dragging the
/// knee or the arrow point leaves it in Acrobat), and otherwise meets the middle of that side.
fn update_box_geometry(doc: &Document, d: &mut Dict, rect: [f64; 4], lead: Option<&[[f64; 2]]>) -> Result<(), AnnotError> {
    if !finite(&rect) {
        return Err(AnnotError::Invalid("invalid rectangle (too small)".into()));
    }
    let rect = normalize(rect);
    if rect[2] - rect[0] < 1.0 || rect[3] - rect[1] < 1.0 {
        return Err(AnnotError::Invalid("invalid rectangle (too small)".into()));
    }
    let previous = callout_line(doc, d);
    let previous_box = callout_text_box(doc, d);
    let line = if let Some(points) = lead {
        let mut leader = points.to_vec();
        if let ([_], Some([_, knee, _])) = (points, previous.as_deref()) {
            leader.push(*knee);
        }
        leader.last().copied().map(|toward| {
            let attachment = previous
                .as_ref()
                .and_then(|line| line.last())
                .copied()
                .filter(|end| on_side(rect, callout_side(rect, toward), *end))
                .unwrap_or_else(|| callout_attach(rect, toward));
            leader.push(attachment);
            leader
        })
    } else {
        previous.and_then(|points| reposition_callout(points, previous_box, rect))
    };
    let (outer, cl) = match line.as_deref() {
        Some(line @ [lead @ .., _]) => {
            // The end is on the box, so only the arrow point and the knee need room around them.
            let pad = border_width_of(d) / 2.0 + appearance::arrow_size(border_width_of(d)) + 1.0;
            let lead_box = grow(bounds(lead.iter().copied()).unwrap_or_default(), pad);
            ([rect[0].min(lead_box[0]), rect[1].min(lead_box[1]), rect[2].max(lead_box[2]), rect[3].max(lead_box[3])], Some(line.concat()))
        }
        _ => (rect, None),
    };
    let (shape, width) = (BorderShape::of(d), border_width_of(d));
    let free_text = d.name(b"Subtype") == Some(b"FreeText");
    d.set(b"Rect".to_vec(), num_array(&outer));
    match &cl {
        Some(l) => {
            d.set(b"CL".to_vec(), num_array(l));
            d.set(b"RD".to_vec(), num_array(&[rect[0] - outer[0], rect[1] - outer[1], outer[2] - rect[2], outer[3] - rect[3]]));
        }
        // An oval or a circle goes around the text box again.
        None if free_text => shape_text_box(d, rect, shape, width),
        None => {
            d.remove(b"RD");
        }
    }
    Ok(())
}

fn reposition_callout(mut points: Vec<[f64; 2]>, previous: Option<[f64; 4]>, next: [f64; 4]) -> Option<Vec<[f64; 2]>> {
    let start = *points.first()?;
    let end = *points.last()?;
    let toward = points[points.len().saturating_sub(2)];
    let Some(previous) = previous else {
        *points.last_mut()? = callout_attach(next, toward);
        return Some(points);
    };
    let same_size = (0..2).all(|axis| ((next[axis + 2] - next[axis]) - (previous[axis + 2] - previous[axis])).abs() < CALLOUT_SLACK);
    if same_size {
        let offset = [next[0] - previous[0], next[1] - previous[1]];
        for point in points.iter_mut().skip(1) {
            point[0] += offset[0];
            point[1] += offset[1];
        }
    } else if !on_side(next, callout_side(previous, toward), end) {
        let bend = callout_knee(next, start);
        if points.len() == 3 {
            points[1] = bend;
        }
        *points.last_mut()? = callout_attach(next, bend);
    }
    Some(points)
}

/// The width a comment's border is drawn with ([`appearance::border_width`]: `/BS /W`, else
/// `/Border`'s third number, 1 when neither gives a usable one), so what is sized around it
/// leaves room for what is drawn.
fn border_width_of(d: &Dict) -> f64 {
    appearance::border_width(d)
}

/// Recompute `/Rect` for an `Ink` annotation when its stroke width changes from `old_w` to `w`.
/// Preserves any baseline margin beyond `old_w / 2.0` (at least `1.0` pt) without accumulating
/// padding across repeated width increases and decreases.
fn ink_rect_for_width(d: &Dict, old_w: f64, w: f64) -> Option<[f64; 4]> {
    let strokes = d.get(b"InkList")?.as_array()?;
    let mut drawn: Option<[f64; 4]> = None;
    for stroke in strokes {
        let points = appearance::ink_points(stroke)?;
        let controls = appearance::spline(points.len(), |i| points[i]).filter(|_| points.len() > 2).flat_map(|[a, b, _]| [a, b]);
        if let Some(stroke) = bounds(points.iter().copied().chain(controls)) {
            drawn = Some(drawn.map_or(stroke, |rect| unite(rect, stroke)));
        }
    }
    let inner = drawn?;
    let old = appearance::numbers::<4>(d, b"Rect").map(normalize);
    let [x, y, u, v] = inner;
    let room = old.map_or([1.0; 4], |[a, b, c, e]| [x - a, y - b, c - u, e - v].map(|gap| (gap - old_w / 2.0).max(1.0)));
    let room = room.map(|gap| gap + w / 2.0);
    Some([x - room[0], y - room[1], u + room[2], v + room[3]])
}

fn unite(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

/// Change a comment's colour, opacity (of the whole comment), line width and/or line endings, and
/// redraw it.
///
/// A Replace Text proposal is one look: colour and opacity are the group's (`/C` is read from
/// the primary, ISO 32000-2 §12.5.6.2), so restyling either the caret or its strikeout restyles
/// and redraws the other too, in the same edit. The strikeout takes no line width (a text markup
/// annotation has no border) and neither part has line endings. All or nothing: if one member
/// can't be restyled, none is.
pub fn set_style(doc: &mut Document, page: usize, index: usize, change: StyleChange, meta: &Meta) -> Result<(), AnnotError> {
    let p = page_ref(doc, page)?;
    let (target, others) = with_annots(doc, p, |entries| {
        let invalid = || AnnotError::NoSuchAnnotation { page, index };
        let entry = entries.get(index).ok_or_else(invalid)?;
        let target = read_value(doc, entry, |value| value.as_dict().filter(|d| crate::lookup::is_comment_dict(d)).cloned()).ok_or_else(invalid)?;
        Ok::<_, AnnotError>((target, replace_text_partners(doc, entries, entry)))
    })?;
    let (target, target_ap) = prepared_style(doc, p, target, change.clone(), meta)?;
    let mut partners = Vec::new();
    for reference in others {
        unlocked(doc, reference)?;
        let part = partner_change(doc, reference, &change);
        if !part_unchanged(&part) {
            let (dict, built) = prepared_style(doc, p, annot_dict(doc, reference), part, meta)?;
            partners.push((reference, dict, built));
        }
    }
    let (_, r) = annot_ref(doc, page, index)?;
    replace_built(doc, r, target, target_ap);
    for (reference, dict, built) in partners {
        replace_built(doc, reference, dict, built);
    }
    Ok(())
}

fn replace_text_partners(doc: &Document, entries: &[Object], entry: &Object) -> Vec<ObjRef> {
    let own = entry.as_ref();
    let caret = match (replaced_by(doc, entry), own) {
        (Some(c), _) => c,
        (None, Some(r)) if doc.get(r).as_dict().is_some_and(|d| d.name(b"Subtype") == Some(b"Caret")) => r,
        _ => return Vec::new(),
    };
    let strikes = entries.iter().filter(|e| replaced_by(doc, e) == Some(caret)).filter_map(Object::as_ref);
    let mut seen: HashSet<ObjRef> = own.into_iter().collect();
    std::iter::once(caret).chain(strikes).filter(|&reference| seen.insert(reference)).collect()
}

/// What a Replace Text partner `o` takes of `change`: colour and opacity, and line width for
/// its caret only.
fn partner_change(doc: &Document, o: ObjRef, change: &StyleChange) -> StyleChange {
    let width = if change.width.is_some() && annot_dict(doc, o).name(b"Subtype") == Some(b"Caret") { change.width } else { None };
    StyleChange { color: change.color, opacity: change.opacity, endings: None, width }
}

fn part_unchanged(part: &StyleChange) -> bool {
    part.color.is_none() && part.opacity.is_none() && part.width.is_none()
}

/// Check the current appearance and the style options before editing either group member.
fn check_style(doc: &Document, d: &Dict, change: &StyleChange) -> Result<(), AnnotError> {
    if annotation_flags(doc, d) & FLAG_LOCKED != 0 {
        return Err(AnnotError::Invalid("the comment is locked".into()));
    }
    let subtype = d.name(b"Subtype").unwrap_or_default();
    if !crate::draw::can_draw(doc, d) {
        return Err(AnnotError::Unsupported(String::from_utf8_lossy(subtype).into_owned()));
    }
    if !change.color.as_ref().is_none_or(|color| finite(color)) || !change.opacity.into_iter().chain(change.width).all(f64::is_finite) {
        return Err(AnnotError::Invalid("invalid style".into()));
    }
    let allowed = match subtype {
        b"Line" | b"PolyLine" => Some(2),
        b"FreeText" if d.contains(b"CL") => Some(1),
        _ => None,
    };
    if change.endings.as_ref().is_some_and(|ends| Some(ends.len()) != allowed) {
        return Err(AnnotError::Invalid("this comment has no line endings to change".into()));
    }
    refuse_foreign_text(doc, d)
}

fn prepared_style(doc: &Document, page: ObjRef, mut d: Dict, change: StyleChange, meta: &Meta) -> Result<(Dict, Built), AnnotError> {
    check_style(doc, &d, &change)?;
    let StyleChange { color, opacity, width, endings } = change;
    let subtype = String::from_utf8_lossy(d.name(b"Subtype").unwrap_or_default()).into_owned();
    let free_text = subtype == "FreeText";
    // The face and size the text is drawn in, which the new colour keeps.
    let drawn = text_style::text_style(&d, text_style::dr_face(doc, &d));
    // Typewriter text has no box of its own: a border goes around its text, so the box grows
    // (or shrinks) by the change on every side and the text keeps its place and its lines.
    // So does a text box inside an oval or a circle, which goes around it again.
    let shape = if free_text { BorderShape::of(&d) } else { BorderShape::Rectangle };
    let typewriter = free_text && (d.name(b"IT") == Some(b"FreeTextTypeWriter") || shape != BorderShape::Rectangle) && !d.contains(b"CL");
    // A border style given by reference (`/BS 5 0 R`, ISO 32000-2 §7.3.10): its width and other
    // entries, which a new width keeps.
    let direct = crate::draw::with_direct_values(doc, &d);
    let (old_width, old_bs) = (border_width_of(&direct), direct.get(b"BS").and_then(Object::as_dict).cloned());
    let regrow = width.filter(|_| typewriter).and_then(|w| {
        let by = w.max(0.0) - if d.contains(b"BS") || d.contains(b"Border") { old_width } else { 0.0 };
        let rect = grow(text_box_of(&d)?, by);
        (by != 0.0 && finite(&rect) && rect[2] - rect[0] >= 1.0 && rect[3] - rect[1] >= 1.0).then_some((rect, w.max(0.0)))
    });
    if let Some((rect, w)) = regrow {
        shape_text_box(&mut d, rect, shape, w);
    }
    if let Some(c) = color {
        if free_text {
            restyle_text(&mut d, TextStyle { color: c, ..drawn });
        } else {
            d.set(b"C".to_vec(), rgb(c));
        }
    }
    // The whole comment: its fill and text drop opacities of their own.
    if let Some(o) = opacity {
        let o = o.clamp(0.0, 1.0);
        set_part_keys(&mut d, appearance::PartOpacity { line: o, fill: o, text: o });
    }
    if let Some(w) = width {
        let old_w = old_width;
        let w = w.max(0.0);
        let mut bs = old_bs.unwrap_or_default();
        bs.set(b"W".to_vec(), Object::Real(w));
        d.set(b"BS".to_vec(), Object::Dict(bs));
        d.remove(b"Border");
        if d.name(b"Subtype") == Some(b"Ink")
            && let Some(rect) = ink_rect_for_width(&d, old_w, w)
        {
            d.set(b"Rect".to_vec(), num_array(&rect));
        }
    }
    if let Some(ends) = endings {
        if ends.len() == 1 {
            if let Some(ending) = ends.first() {
                d.set(b"LE".to_vec(), Object::name(ending.name()));
            }
        } else if let (Some(start), Some(end)) = (ends.first(), ends.get(1)) {
            d.set(b"LE".to_vec(), ending_pair(*start, *end));
        }
    }
    ensure_ending_room(&mut d);
    touch(&mut d, meta);
    let built = build_listed_by(doc, &d, page).ok_or(AnnotError::Unsupported(subtype))?;
    Ok((d, built))
}

/// A FreeText's `/DA`: the text colour, the border's own colour when it has one (the stroking
/// colour, `RG`), Helvetica at `size`.
pub(crate) fn free_text_da(text: Rgb, border: Option<Rgb>, size: f64) -> PdfString {
    default_appearance(text, border, size, "Helv")
}

/// Give a text box, typewriter text or callout a border colour of its own (`None`: the text's
/// again), and redraw it.
pub fn set_border_color(doc: &mut Document, page: usize, index: usize, color: Option<Rgb>, meta: &Meta) -> Result<(), AnnotError> {
    let (p, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let mut d = annot_dict(doc, r);
    if d.name(b"Subtype") != Some(b"FreeText") {
        return Err(AnnotError::Invalid("only text boxes, typewriter text and callouts have a border colour".into()));
    }
    if color.is_some_and(|c| !finite(&c)) {
        return Err(AnnotError::Invalid("invalid colour".into()));
    }
    refuse_foreign_text(doc, &d)?;
    // The face, size and colour the text is drawn in, which the border colour keeps.
    let drawn = text_style::text_style(&d, text_style::dr_face(doc, &d));
    restyle_text_bordered(&mut d, drawn, color);
    touch(&mut d, meta);
    install_drawing(doc, p, r, d)
}

/// Change the font size of a text box, typewriter text or callout (`/DA` keeps its colour; the
/// rich-text strings follow) and redraw it. The box grows to hold the wrapped text at the new
/// size and never shrinks, so a box the user drew large stays large. Sizes are 1 to 400 pt.
pub fn set_font_size(doc: &mut Document, page: usize, index: usize, size: f64, meta: &Meta) -> Result<(), AnnotError> {
    let (page, reference) = annot_ref(doc, page, index)?;
    unlocked(doc, reference)?;
    let mut dict = annot_dict(doc, reference);
    if dict.name(b"Subtype") != Some(b"FreeText") {
        return Err(AnnotError::Invalid("only text boxes, typewriter text and callouts have a font size".into()));
    }
    if !(1.0..=400.0).contains(&size) {
        return Err(AnnotError::Invalid("font size must be 1–400 pt".into()));
    }
    refuse_foreign_text(doc, &dict)?;
    let snug = is_snug(&dict);
    let style = text_style::text_style(&dict, text_style::dr_face(doc, &dict));
    restyle_text(&mut dict, TextStyle { size, ..style });
    let fit = if snug {
        snug_refit(&dict)
    } else {
        let text = text_value(doc, &dict, b"Contents").unwrap_or_default();
        fitted_box(doc, &dict, &text).map(|mut fit| {
            if !dict.contains(b"CL")
                && let Some(old) = text_box_of(&dict)
            {
                fit[1] = fit[1].min(old[1]);
            }
            fit
        })
    };
    if let Some(rect) = fit {
        update_box_geometry(doc, &mut dict, rect, None)?;
    }
    touch(&mut dict, meta);
    install_drawing(doc, page, reference, dict)
}

/// Whether a comment has a fill: `/IC` for shapes, `/C` for FreeText (§12.5.6).
pub fn fillable(subtype: &str) -> bool {
    matches!(subtype, "Square" | "Circle" | "Polygon" | "FreeText")
}

/// Fill a shape or FreeText comment with `fill`, or remove its fill (`None`), and
/// redraw its appearance (Acrobat: Properties ▸ Fill Color).
pub fn set_fill(doc: &mut Document, page: usize, index: usize, fill: Option<Rgb>, meta: &Meta) -> Result<(), AnnotError> {
    let (p, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let mut d = annot_dict(doc, r);
    let subtype = String::from_utf8_lossy(d.name(b"Subtype").unwrap_or_default()).into_owned();
    if !fillable(&subtype) {
        return Err(AnnotError::Invalid("only rectangles, ovals, polygons and text boxes can be filled".into()));
    }
    // Check before changing anything: a stale appearance would contradict the new fill.
    if !crate::draw::can_draw(doc, &d) {
        return Err(AnnotError::Unsupported(subtype));
    }
    if fill.is_some_and(|c| !finite(&c)) {
        return Err(AnnotError::Invalid("invalid fill colour".into()));
    }
    refuse_foreign_text(doc, &d)?;
    let key: &[u8] = if subtype == "FreeText" { b"C" } else { b"IC" };
    match fill {
        Some(c) => d.set(key.to_vec(), rgb(c)),
        None => {
            d.remove(key);
        }
    }
    touch(&mut d, meta);
    install_drawing(doc, p, r, d)
}

/// Draw a rectangle's, oval's, polygon's or text box's fill, or a text box's text, at an
/// opacity of its own (0–1), its line or border keeping the comment's (`/CA`), and redraw it.
/// `None` leaves that part as it is drawn now. The fill goes in `/ca` (PDF 2.0's opacity for
/// what is filled), the text in `/PCTextOpacity`, each only where it differs from the one it
/// would otherwise follow.
pub fn set_part_opacity(doc: &mut Document, page: usize, index: usize, fill: Option<f64>, text: Option<f64>, meta: &Meta) -> Result<(), AnnotError> {
    let (p, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let mut d = annot_dict(doc, r);
    let subtype = String::from_utf8_lossy(d.name(b"Subtype").unwrap_or_default()).into_owned();
    if fill.is_some() && !fillable(&subtype) {
        return Err(AnnotError::Invalid("only rectangles, ovals, polygons and text boxes have a fill of their own".into()));
    }
    if text.is_some() && subtype != "FreeText" {
        return Err(AnnotError::Invalid("only text boxes, typewriter text and callouts have text of their own".into()));
    }
    if fill.into_iter().chain(text).any(|o| !o.is_finite()) {
        return Err(AnnotError::Invalid("invalid opacity".into()));
    }
    // Check before changing anything: a stale appearance would contradict the new opacity.
    if !crate::draw::can_draw(doc, &d) {
        return Err(AnnotError::Unsupported(subtype));
    }
    refuse_foreign_text(doc, &d)?;
    let mut parts = appearance::part_opacity(&d);
    if let Some(f) = fill {
        parts.fill = f.clamp(0.0, 1.0);
    }
    if let Some(t) = text {
        parts.text = t.clamp(0.0, 1.0);
    }
    set_part_keys(&mut d, parts);
    touch(&mut d, meta);
    install_drawing(doc, p, r, d)
}

/// Write a comment's parts' opacities (see [`appearance::PartOpacity`]): the line's as `/CA`, the
/// fill's as `/ca` and the text's as `/PCTextOpacity`, each only where it differs from the one
/// it would otherwise follow (the fill the line, the text the fill), so a comment drawn at one
/// opacity keeps just `/CA`.
pub(crate) fn set_part_keys(d: &mut Dict, parts: appearance::PartOpacity) {
    for (key, value, inherited) in [(b"CA".as_slice(), parts.line, 1.0), (b"ca", parts.fill, parts.line), (b"PCTextOpacity", parts.text, parts.fill)]
    {
        if value != inherited {
            d.set(key.to_vec(), Object::Real(value));
        } else {
            d.remove(key);
        }
    }
}

/// Grow a line or polyline's rectangle so a non-`None` ending is not clipped. Idempotent.
fn ensure_ending_room(d: &mut Dict) {
    let source: &[u8] = match d.name(b"Subtype") {
        Some(b"Line") => b"L",
        Some(b"PolyLine") => b"Vertices",
        _ => return,
    };
    let Some(ends) = line_endings_of(d) else { return };
    if !ends.into_iter().any(ending_draws) {
        return;
    }
    let Some(rect) = appearance::numbers(d, b"Rect") else { return };
    let Some(extent) = pair_points(d, source).and_then(|points| bounds(points.into_iter())) else { return };
    let width = border_width_of(d);
    let outer = unite(rect, grow(extent, width / 2.0 + appearance::arrow_size(width) + 1.0));
    if outer != rect {
        d.set(b"Rect".to_vec(), num_array(&outer));
    }
}

fn pair_points(d: &Dict, key: &[u8]) -> Option<Vec<[f64; 2]>> {
    let entries = d.get(key)?.as_array()?;
    let mut numbers = entries.iter().filter_map(Object::as_f64);
    let mut points = Vec::new();
    while let Some(x) = numbers.next() {
        let y = numbers.next()?;
        if !(x.is_finite() && y.is_finite()) {
            return None;
        }
        points.push([x, y]);
    }
    (points.len() >= 2).then_some(points)
}

/// Replace Text (Acrobat's proposal): strike out `quads` and add a caret at the end of the
/// struck text holding `replacement`, grouped (ISO 32000-2 §12.5.6.2) so they list, select and
/// delete as one. Returns the caret's index, the group's comment.
///
/// The caret is the group's primary: it holds `replacement` in `/Contents` and has `/IT
/// /Replace`. The strikeout is its subordinate (`/IRT` to the caret, `/RT /Group`, `/IT
/// /StrikeOutTextEdit`) with no `/Contents`, since a reader ignores a subordinate's text.
/// Groups written before this the other way round (the strikeout primary, the text only on
/// the caret) still list their text: see `render::fill_group_text`.
///
/// The two annotations need their own `/NM`: XFDF names a reply by the `/NM` of what it replies
/// to, so one id for both writes `inreplyto` equal to the strikeout's own `name`, and a reader that
/// resolves names (Acrobat, and our own importer) loses the pair. `caret_meta` is a second id
/// from the caller, so the edit stays deterministic.
pub fn add_text_replacement(doc: &mut Document, replacement: TextReplacement<'_>) -> Result<usize, AnnotError> {
    let mut staged = doc.clone();
    let result = insert_replacement(&mut staged, replacement)?;
    *doc = staged;
    Ok(result)
}

fn insert_replacement(doc: &mut Document, replacement: TextReplacement<'_>) -> Result<usize, AnnotError> {
    let TextReplacement { page, quads, replacement, author, strike, caret, strike_meta, caret_meta } = replacement;
    let last = quads.last().ok_or_else(|| AnnotError::Invalid("select the text to replace first".into()))?;
    let [_, baseline, right, top] =
        bounds(last.as_chunks::<2>().0.iter().copied()).ok_or_else(|| AnnotError::Invalid("select the text to replace first".into()))?;
    let height = ((top - baseline) * 0.6).clamp(4.0, 24.0);
    let rect = [right - height * 0.5, baseline - height * 0.6, right + height * 0.5, baseline + height * 0.4];

    // Resolve the page and copy its annotation array once. Only publish it when
    // the two appearances and both ends of the group link are ready.
    let target = page_ref(doc, page)?;
    let mut entries = annots(doc, target);
    let mut append = |shape, style: &Style, contents: &str, meta| {
        let mark = NewAnnotation { page, shape, style: style.clone(), contents: contents.to_owned(), author: author.to_owned() };
        append_to(doc, target, &mut entries, &mark, meta)
    };
    let line = append(Shape::TextMarkup { kind: Markup::StrikeOut, quads: quads.to_vec() }, strike, "", strike_meta)?;
    let primary = append(Shape::Caret { rect }, caret, replacement, caret_meta)?;
    doc.update_dict(primary, |data| {
        data.set(b"Subj".to_vec(), PdfString::text("Replace Text"));
        data.set(b"IT".to_vec(), Object::name("Replace"));
    })?;
    doc.update_dict(line, |data| {
        data.remove(b"Contents");
        data.set(b"IRT".to_vec(), Object::Ref(primary));
        data.set(b"RT".to_vec(), Object::name("Group"));
        data.set(b"IT".to_vec(), Object::name("StrikeOutTextEdit"));
    })?;
    let index = entries.len() - 1;
    change_annots(doc, target, entries)?;
    Ok(index)
}

/// The Eraser (Draw tools): remove the parts of drawing `(page, index)` within `radius` points
/// of `path`, splitting strokes where they are cut. A drawing with nothing left is deleted.
/// Returns whether anything was erased.
pub fn erase_ink(doc: &mut Document, page: usize, index: usize, path: &[[f64; 2]], radius: f64, meta: &Meta) -> Result<bool, AnnotError> {
    let (_, r) = annot_ref(doc, page, index)?;
    unlocked(doc, r)?;
    let d = annot_dict(doc, r);
    if d.name(b"Subtype") != Some(b"Ink") {
        return Err(AnnotError::Invalid("only drawings can be erased".into()));
    }
    if path.is_empty() || !path.iter().all(|p| finite(p)) || !radius.is_finite() || radius <= 0.0 {
        return Err(AnnotError::Invalid("invalid eraser path".into()));
    }
    let strokes = ink_strokes(doc, &d)?;
    let mut segments: Vec<_> = path.windows(2).map(|pair| EraseSegment::new(pair[0], pair[1])).collect();
    if let [point] = path {
        segments.push(EraseSegment::new(*point, *point));
    }
    let index_path = EraseNode::build(&mut segments);
    let mut kept = Vec::new();
    let mut erased = false;
    let mut samples = 0usize;
    for stroke in &strokes {
        let mut run = Vec::new();
        let mut sample = |point| {
            samples += 1;
            if samples > MAX_ERASE_SAMPLES {
                return Err(AnnotError::Invalid("the drawing is too large to erase at this eraser size".into()));
            }
            if index_path.contains(point, radius) {
                erased = true;
                if run.len() >= 2 {
                    kept.push(std::mem::take(&mut run));
                }
                run.clear();
            } else {
                run.push(point);
            }
            Ok(())
        };
        for pair in stroke.windows(2) {
            let [x, y] = pair[0];
            let (dx, dy) = (pair[1][0] - x, pair[1][1] - y);
            let subdivisions = (dx.hypot(dy) / (radius / 2.0)).ceil().clamp(1.0, 2000.0) as usize;
            for step in 0..subdivisions {
                let t = step as f64 / subdivisions as f64;
                sample([x + dx * t, y + dy * t])?;
            }
        }
        if let Some(last) = stroke.last() {
            sample(*last)?;
        }
        if run.len() >= 2 {
            kept.push(run);
        }
    }
    if !erased {
        return Ok(false);
    }
    if kept.is_empty() {
        delete_annotation(doc, page, index)?;
        return Ok(true);
    }
    // The retained runs are stored as the new `/InkList`: past the cap, writing them would leave a
    // drawing that later `resize_ink` and `erase_ink` refuse to read.
    let points: usize = kept.iter().map(Vec::len).sum();
    if points > MAX_STORED_INK_POINTS {
        return Err(AnnotError::Invalid(format!("erasing would leave a drawing with more than {MAX_STORED_INK_POINTS} points")));
    }
    let width = d.get(b"BS").and_then(|b| b.as_dict()).and_then(|b| b.get(b"W")).and_then(|w| w.as_f64()).unwrap_or(1.0);
    let rect = grow(bounds(kept.iter().flatten().copied()).unwrap_or_default(), width / 2.0 + 1.0);
    doc.update_dict(r, |d| {
        d.set(b"InkList".to_vec(), Object::Array(kept.iter().map(|s| num_array(&s.concat())).collect()));
        d.set(b"Rect".to_vec(), num_array(&rect));
        touch(d, meta);
    })?;
    redraw_or_restore(doc, r, d)?;
    Ok(true)
}

struct EraseSegment {
    start: [f64; 2],
    delta: [f64; 2],
    length_squared: f64,
    bounds: [f64; 4],
}

impl EraseSegment {
    fn new([x, y]: [f64; 2], [u, v]: [f64; 2]) -> Self {
        let (dx, dy) = (u - x, v - y);
        Self { start: [x, y], delta: [dx, dy], length_squared: dx * dx + dy * dy, bounds: normalize([x, y, u, v]) }
    }

    fn contains(&self, [x, y]: [f64; 2], radius: f64) -> bool {
        let [a, b] = self.start;
        let [dx, dy] = self.delta;
        let fraction = if self.length_squared > 0.0 { (((x - a) * dx + (y - b) * dy) / self.length_squared).clamp(0.0, 1.0) } else { 0.0 };
        (x - (a + dx * fraction)).hypot(y - (b + dy * fraction)) <= radius
    }
}

struct EraseNode<'a> {
    bounds: [f64; 4],
    contents: EraseNodeContents<'a>,
}

enum EraseNodeContents<'a> {
    Segments(&'a [EraseSegment]),
    Children(Box<[EraseNode<'a>; 2]>),
}

impl<'a> EraseNode<'a> {
    fn build(segments: &'a mut [EraseSegment]) -> Self {
        let bounds = segments
            .iter()
            .map(|segment| segment.bounds)
            .reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
            .unwrap_or([0.0; 4]);
        let contents = if segments.len() <= 8 {
            EraseNodeContents::Segments(segments)
        } else {
            let axis = usize::from(bounds[3] - bounds[1] > bounds[2] - bounds[0]);
            let middle = segments.len() / 2;
            let center = |s: &EraseSegment| s.bounds[axis] + s.bounds[axis + 2];
            segments.select_nth_unstable_by(middle, |a, b| center(a).total_cmp(&center(b)));
            let (left, right) = segments.split_at_mut(middle);
            EraseNodeContents::Children(Box::new([Self::build(left), Self::build(right)]))
        };
        Self { bounds, contents }
    }

    fn contains(&self, point: [f64; 2], radius: f64) -> bool {
        let [x, y] = point;
        let [left, bottom, right, top] = self.bounds;
        // These subtractions also work when the positive radius is near f64::MAX.
        if left - x > radius || x - right > radius || bottom - y > radius || y - top > radius {
            return false;
        }
        match &self.contents {
            EraseNodeContents::Segments(segments) => segments.iter().any(|segment| segment.contains(point, radius)),
            EraseNodeContents::Children(children) => children.iter().any(|child| child.contains(point, radius)),
        }
    }
}
