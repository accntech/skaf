//! The comment list and its summary.

use baya_pdf_annot::AnnotError;
use craft_pdf::cos::{Dict, Document, ObjRef, Object};

pub(crate) mod ink;
pub(crate) mod rectangle;
pub(crate) mod underline;

const PRINT: i64 = 1 << 2;
const LOCKED: i64 = 1 << 7;
const NOTE_ICON: &[u8] = b"POXNoteIcon";

fn annotations(doc: &Document, page: usize) -> Option<(ObjRef, std::sync::Arc<Object>)> {
    let page = *baya_pdf_annot::page_refs(doc).ok()?.get(page)?;
    let annots = doc.resolve(doc.get(page).as_dict()?.get(b"Annots")?);
    Some((page, annots))
}

/// The legacy border width used by the renderer when there is no border style dictionary.
pub(crate) fn legacy_border_width(doc: &Document, page: usize, index: usize) -> Option<f64> {
    let (_, annots) = annotations(doc, page)?;
    let annot = doc.resolve(annots.as_array()?.get(index)?);
    let dict = annot.as_dict()?;
    if dict.get(b"BS").is_some_and(|style| doc.resolve(style).as_dict().is_some()) {
        return None;
    }
    let border = doc.resolve(dict.get(b"Border")?);
    doc.resolve(border.as_array()?.get(2)?).as_f64().filter(|width| width.is_finite() && *width >= 0.0)
}

fn note(dict: &Dict) -> bool {
    dict.name(b"Subtype") == Some(b"Text") && !dict.contains(b"IRT")
}

fn note_entry(doc: &Document, page: usize, index: usize) -> Option<std::sync::Arc<Object>> {
    let (_, annots) = annotations(doc, page)?;
    let entry = doc.resolve(annots.as_array()?.get(index)?);
    entry.as_dict().is_some_and(note).then_some(entry)
}

fn owns_icon(dict: &Dict) -> bool {
    matches!(dict.get(NOTE_ICON), Some(Object::Bool(true)))
}

pub(crate) fn note_width(doc: &Document, page: usize, index: usize) -> Option<f64> {
    let entry = note_entry(doc, page, index)?;
    let dict = entry.as_dict()?;
    crate::note_icons::width(doc, dict, owns_icon(dict))
}

fn flags(doc: &Document, dict: &Dict) -> i64 {
    dict.get(b"F").and_then(|value| doc.resolve(value).as_int()).unwrap_or_default()
}

fn note_rect(doc: &Document, dict: &Dict) -> Option<[f64; 4]> {
    let rect = doc.resolve(dict.get(b"Rect")?);
    <[f64; 4]>::try_from(rect.as_array()?.iter().map(|x| doc.resolve(x).as_f64().filter(|v| v.is_finite())).collect::<Option<Vec<_>>>()?).ok()
}

fn put_note_rect(dict: &mut Dict, rect: [f64; 4]) {
    dict.set(b"Rect".to_vec(), Object::Array(rect.into_iter().map(Object::Real).collect()));
    dict.set(NOTE_ICON.to_vec(), Object::Bool(true));
}

fn note_has_appearance(doc: &Document, dict: &Dict) -> bool {
    dict.get(b"AP").and_then(|ap| doc.resolve(ap).as_dict()?.get(b"N").cloned()).is_some_and(|n| {
        let normal = doc.resolve(&n);
        matches!(normal.as_ref(), Object::Stream(_))
            || dict.name(b"AS").is_some_and(|state| {
                normal.as_dict().and_then(|states| states.get(state)).is_some_and(|v| matches!(doc.resolve(v).as_ref(), Object::Stream(_)))
            })
    })
}

/// Let Baya PDF validate and apply the edit, then reapply our scalable appearance on
/// notes created or resized in Baya PDF. Choosing an icon or changing its width also
/// adopts this appearance for imported notes.
pub(crate) fn restyle_note(
    doc: &mut Document,
    page: usize,
    index: usize,
    adopt_icon: bool,
    edit: impl FnOnce(&mut Document) -> Result<(), AnnotError>,
) -> Result<(), AnnotError> {
    let rect = note_entry(doc, page, index).and_then(|entry| {
        let dict = entry.as_dict()?;
        (adopt_icon || owns_icon(dict)).then(|| note_rect(doc, dict)).flatten()
    });
    edit(doc)?;
    if let Some(rect) = rect {
        let missing = || AnnotError::NoSuchAnnotation { page, index };
        let (_, list) = annotations(doc, page).ok_or_else(missing)?;
        // Baya PDF promotes inline annotations before updating their style.
        let r = list.as_array().and_then(|list| list.get(index)).and_then(Object::as_ref).ok_or_else(missing)?;
        doc.update_dict(r, |d| put_note_rect(d, rect))?;
        crate::note_icons::appearance(doc, r)?;
    }
    Ok(())
}

pub(crate) fn style_annotation(
    doc: &mut Document,
    page: usize,
    index: usize,
    change: baya_pdf_annot::StyleChange,
    meta: &baya_pdf_annot::Meta,
) -> Result<(), AnnotError> {
    if let Some(width) = change.width
        && let Some(entry) = note_entry(doc, page, index)
        && let Some(dict) = entry.as_dict()
    {
        crate::note_icons::validate_width(dict, width)?;
    }
    restyle_note(doc, page, index, change.width.is_some(), |doc| baya_pdf_annot::set_style(doc, page, index, change, meta))
}

pub(crate) fn resize_annotation(
    doc: &mut Document,
    page: usize,
    index: usize,
    rect: [f64; 4],
    meta: &baya_pdf_annot::Meta,
) -> Result<(), AnnotError> {
    let missing = || AnnotError::NoSuchAnnotation { page, index };
    let (page_ref, annots) = annotations(doc, page).ok_or_else(missing)?;
    let list = annots.as_array().ok_or_else(missing)?;
    let entry = list.get(index).ok_or_else(missing)?;
    let resolved = doc.resolve(entry);
    let Some(dict) = resolved.as_dict().filter(|d| note(d)) else {
        baya_pdf_annot::set_rect(doc, page, index, rect, meta)?;
        return rectangle::apply(doc, page, index);
    };
    let [x, y, r, t] = rect;
    let rect = [x.min(r), y.min(t), x.max(r), y.max(t)];
    if ![x, y, r, t, r - x, t - y].into_iter().all(f64::is_finite) || (r - x).abs() < 1.0 || (t - y).abs() < 1.0 {
        return Err(AnnotError::Invalid("invalid rectangle (too small)".into()));
    }
    if flags(doc, dict) & LOCKED != 0 {
        return Err(AnnotError::Invalid("the comment is locked".into()));
    }
    // Keep the existing native AP, including one supplied by another editor. PDF viewers
    // map a normal appearance into /Rect, so only its destination needs to change.
    let has_normal = note_has_appearance(doc, dict);
    let update = |d: &mut Dict| {
        put_note_rect(d, rect);
        if let Some(date) = &meta.date {
            d.set(b"M".to_vec(), craft_pdf::cos::PdfString::literal(date.as_bytes().to_vec()));
        }
    };
    let reference = if let Some(reference) = entry.as_ref() {
        doc.update_dict(reference, update)?;
        reference
    } else {
        let mut dict = dict.clone();
        let mut list = list.clone();
        update(&mut dict);
        let reference = doc.add(Object::Dict(dict));
        list[index] = Object::Ref(reference);
        baya_pdf_annot::set_annots(doc, page_ref, list)?;
        reference
    };
    if !has_normal {
        crate::note_icons::appearance(doc, reference)?;
        if !doc.get(reference).as_dict().is_some_and(|d| note_has_appearance(doc, d)) {
            baya_pdf_annot::set_appearance(doc, reference)?;
            // Imported icon names outside the picker can still use Baya PDF's native appearance.
            doc.update_dict(reference, |d| put_note_rect(d, rect))?;
        }
    }
    Ok(())
}

// Older Baya PDF releases put a rounded tile behind the symbol. Match both
// our private tag and the exact tile transform, never arbitrary imported art.
fn tiled_icon(doc: &Document, entry: &Object) -> Option<ObjRef> {
    let reference = entry.as_ref()?;
    let object = doc.get(reference);
    let d = object.as_dict()?;
    if !note(d) || !matches!(d.get(NOTE_ICON), Some(Object::Bool(true))) || d.contains(b"POXNoteAngle") || d.get(b"IC")?.as_array()?.is_empty() {
        return None;
    }
    let ap = doc.resolve(d.get(b"AP")?);
    let normal = doc.resolve(ap.as_dict()?.get(b"N")?);
    let Object::Stream(stream) = normal.as_ref() else { return None };
    let source = stream.decoded_within(8192).ok()?;
    let tile = b"4 0 c h f\n0.8 0 0 0.8 2.4 2.4 cm\n";
    source.windows(tile.len()).any(|w| w == tile).then_some(reference)
}

pub(crate) fn move_annotation(
    doc: &mut Document,
    page: usize,
    index: usize,
    dx: f64,
    dy: f64,
    meta: &baya_pdf_annot::Meta,
) -> Result<(), AnnotError> {
    baya_pdf_annot::move_annotation(doc, page, index, dx, dy, meta)?;
    if let Some(reference) = annotations(doc, page).and_then(|(_, list)| tiled_icon(doc, list.as_array()?.get(index)?)) {
        crate::note_icons::appearance(doc, reference)?;
    }
    Ok(())
}

fn editable_symbol(doc: &Document, page: usize, index: usize) -> Option<[f64; 2]> {
    let (_, list) = annotations(doc, page)?;
    let entry = doc.resolve(list.as_array()?.get(index)?);
    let d = entry.as_dict().filter(|d| note(d) && matches!(d.get(NOTE_ICON), Some(Object::Bool(true))))?;
    let [angle, aspect] = crate::note_icons::orientation(d)?;
    if angle == 0. {
        let [l, b, r, t] = note_rect(doc, d)?;
        let aspect = ((r - l) / (t - b)).abs();
        return (0.0001..=10000.).contains(&aspect).then_some([0., aspect]);
    }
    Some([angle, aspect])
}

pub(crate) fn transform_note(
    doc: &mut Document,
    page: usize,
    index: usize,
    rect: [f64; 4],
    angle: f64,
    aspect: f64,
    meta: &baya_pdf_annot::Meta,
) -> Result<(), AnnotError> {
    if !angle.is_finite() || angle.abs() > 360. || !(0.0001..=10000.).contains(&aspect) || editable_symbol(doc, page, index).is_none() {
        return Err(AnnotError::Invalid("Select a supported Baya PDF note icon.".into()));
    }
    // Use the normal resize path for locks, dates and inline dictionaries.
    resize_annotation(doc, page, index, rect, meta)?;
    let missing = || AnnotError::NoSuchAnnotation { page, index };
    let (_, list) = annotations(doc, page).ok_or_else(missing)?;
    let reference = list.as_array().and_then(|l| l.get(index)).and_then(Object::as_ref).ok_or_else(missing)?;
    doc.update_dict(reference, |d| {
        d.set(b"POXNoteAngle".to_vec(), Object::Real(angle));
        d.set(b"POXNoteAspect".to_vec(), Object::Real(aspect));
    })?;
    crate::note_icons::appearance(doc, reference)
}

impl crate::Document {
    /// Display older Baya PDF tiles with the current symbol without changing the
    /// source document on open. Editing the note persists its new appearance.
    pub(crate) fn tiled_notes(&self, only_page: Option<usize>) -> Vec<ObjRef> {
        let Some(editor) = &self.editor else { return vec![] };
        let doc = &editor.cos;
        let pages = std::cell::OnceCell::new();
        self.info
            .annotations
            .iter()
            .filter(|a| a.subtype == "Text" && a.parent.is_none() && only_page.is_none_or(|p| p == a.page))
            .filter_map(|a| {
                let refs = pages.get_or_init(|| baya_pdf_annot::page_refs(doc).unwrap_or_default());
                let page = doc.get(*refs.get(a.page)?);
                let annots = doc.resolve(page.as_dict()?.get(b"Annots")?);
                tiled_icon(doc, annots.as_array()?.get(a.index)?)
            })
            .collect()
    }

    /// Clockwise angle and original width/height, before the PDF appearance is rotated.
    pub fn note_orientation(&self, page: usize, index: usize) -> Option<[f64; 2]> {
        editable_symbol(&self.editor.as_ref()?.cos, page, index)
    }

    /// An imported icon may have a baked-in background with no editable interior color.
    pub fn note_has_original_background(&self, page: usize, index: usize) -> bool {
        let Some(editor) = &self.editor else { return false };
        let doc = &editor.cos;
        let Some((_, entries)) = annotations(doc, page) else { return false };
        let Some(entry) = entries.as_array().and_then(|items| items.get(index)) else { return false };
        doc.resolve(entry).as_dict().is_some_and(|d| note(d) && !d.contains(b"IC"))
    }

    /// Look up note symbols for the comments list with a single traversal of the page tree.
    pub fn note_icons(&self) -> std::collections::HashMap<(usize, usize), crate::NoteIcon> {
        let mut icons = std::collections::HashMap::new();
        let Some(editor) = &self.editor else { return icons };
        let cos = &editor.cos;
        let pages = std::cell::OnceCell::new();
        for a in self.info.annotations.iter().filter(|a| a.subtype == "Text" && a.parent.is_none()) {
            let refs = pages.get_or_init(|| baya_pdf_annot::page_refs(cos).unwrap_or_default());
            let Some(page) = refs.get(a.page) else { continue };
            let Some(annots) = cos.get(*page).as_dict().and_then(|d| d.get(b"Annots")).map(|v| cos.resolve(v)) else { continue };
            let Some(entry) = annots.as_array().and_then(|items| items.get(a.index)) else { continue };
            let obj = cos.resolve(entry);
            let Some(name) = obj.as_dict().and_then(|d| d.name(b"Name")) else { continue };
            if let Some(icon) = std::str::from_utf8(name).ok().and_then(crate::NoteIcon::from_name) {
                icons.insert((a.page, a.index), icon);
            }
        }
        icons
    }
}

pub(crate) fn note_printable(doc: &Document, page: usize, index: usize) -> Option<bool> {
    let (_, annots) = annotations(doc, page)?;
    let annot = doc.resolve(annots.as_array()?.get(index)?);
    let dict = annot.as_dict().filter(|dict| note(dict))?;
    Some(flags(doc, dict) & PRINT != 0)
}

pub(crate) fn add_annotation(doc: &mut Document, new: &crate::NewAnnotation, meta: &baya_pdf_annot::Meta, printable: bool) -> Result<(), AnnotError> {
    let is_note = matches!(new.shape, crate::Shape::Note { .. });
    if printable && !is_note {
        return Err(AnnotError::Invalid("only sticky notes have this print setting".into()));
    }
    let index = baya_pdf_annot::add_annotation(doc, new, meta)?;
    if matches!(new.shape, crate::Shape::TextMarkup { kind: crate::Markup::Underline, .. }) {
        underline::apply(doc, new.page, index, Some(new.style.width))?;
    }
    if let crate::Shape::Note { icon, .. } = new.shape {
        let missing = || AnnotError::NoSuchAnnotation { page: new.page, index };
        let (_, annots) = annotations(doc, new.page).ok_or_else(missing)?;
        let note = annots.as_array().and_then(|list| list.get(index)).and_then(Object::as_ref);
        let note = note.ok_or_else(missing)?;
        // The note and popup were created above. Clear only Print, leaving the viewer's icon
        // positioning flags and the popup relationship intact.
        let popup = doc.get(note).as_dict().and_then(|d| d.reference(b"Popup"));
        for reference in (!printable).then_some(note).into_iter().chain(popup) {
            let f = doc.get(reference).as_dict().map_or(0, |dict| flags(doc, dict));
            doc.update_dict(reference, |dict| dict.set(b"F".to_vec(), Object::Int(f & !PRINT)))?;
        }
        let entry = doc.get(note);
        let dict = entry.as_dict().ok_or_else(missing)?;
        let fill = new.style.fill.map(|rgb| crate::note_icons::background(dict, Some(rgb))).transpose()?;
        let border = if crate::note_symbol(icon, fill.is_some()).is_some() {
            crate::note_icons::validate_width(dict, new.style.width)?;
            let mut border = Dict::new();
            border.set(b"W".to_vec(), Object::Real(new.style.width));
            Some(border)
        } else {
            None
        };
        doc.update_dict(note, |d| {
            d.set(NOTE_ICON.to_vec(), Object::Bool(true));
            if let Some(border) = border {
                d.set(b"BS".to_vec(), Object::Dict(border));
            }
            if let Some(fill) = fill {
                d.set(b"IC".to_vec(), fill);
            }
        })?;
        crate::note_icons::appearance(doc, note)?;
    }
    Ok(())
}

pub(crate) fn set_fill(doc: &mut Document, page: usize, index: usize, fill: Option<[f64; 3]>, meta: &baya_pdf_annot::Meta) -> Result<(), AnnotError> {
    let missing = || AnnotError::NoSuchAnnotation { page, index };
    let (_, entries) = annotations(doc, page).ok_or_else(missing)?;
    let entry = doc.resolve(entries.as_array().and_then(|a| a.get(index)).ok_or_else(missing)?);
    let Some(dict) = entry.as_dict().filter(|d| note(d)) else {
        baya_pdf_annot::set_fill(doc, page, index, fill, meta)?;
        return rectangle::apply(doc, page, index);
    };
    let background = crate::note_icons::background(dict, fill)?;
    // Baya PDF's fill setter excludes Text notes. Its metadata setter still checks
    // the lock, promotes inline annotations and stamps the modification date.
    baya_pdf_annot::set_info(doc, page, index, None, None, None, meta)?;
    let (_, entries) = annotations(doc, page).ok_or_else(missing)?;
    let reference = entries.as_array().and_then(|a| a.get(index)).and_then(Object::as_ref).ok_or_else(missing)?;
    doc.update_dict(reference, |d| {
        d.set(NOTE_ICON.to_vec(), Object::Bool(true));
        d.set(b"IC".to_vec(), background);
    })?;
    crate::note_icons::appearance(doc, reference)
}

pub(crate) fn set_note_printable(doc: &mut Document, page: usize, index: usize, printable: bool) -> Result<(), AnnotError> {
    let missing = || AnnotError::NoSuchAnnotation { page, index };
    let (page_ref, annots) = annotations(doc, page).ok_or_else(missing)?;
    let list = annots.as_array().ok_or_else(missing)?;
    let entry = list.get(index).ok_or_else(missing)?;
    let annot = doc.resolve(entry);
    let dict = annot.as_dict().filter(|dict| note(dict)).ok_or_else(|| AnnotError::Invalid("only sticky notes have this print setting".into()))?;
    let old = flags(doc, dict);
    if old & LOCKED != 0 {
        return Err(AnnotError::Invalid("the comment is locked".into()));
    }
    let set_flags = |dict: &mut Dict| dict.set(b"F".to_vec(), Object::Int(if printable { old | PRINT } else { old & !PRINT }));
    match entry.as_ref() {
        Some(reference) => doc.update_dict(reference, set_flags)?,
        None => {
            let mut list = list.clone();
            let mut dict = dict.clone();
            set_flags(&mut dict);
            list[index] = Object::Dict(dict);
            baya_pdf_annot::set_annots(doc, page_ref, list)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod resize_tests {
    use super::{Document, Object, annotations};
    use crate::{Edit, NewAnnotation, NoteIcon, Session, Shape, Style};

    #[test]
    fn moving_and_printing_an_imported_note_keep_its_original_appearance() {
        let mut session = Session::new();
        let bytes = session.create_blank(220., 240., 1).unwrap();
        let mut cos = Document::open(bytes).unwrap();
        let shape = Shape::Note { at: [20., 100.], icon: NoteIcon::Help };
        let index = baya_pdf_annot::add_annotation(
            &mut cos,
            &NewAnnotation { page: 0, style: Style::default_for(&shape), shape, contents: "Imported".into(), author: "Ada".into() },
            &baya_pdf_annot::Meta::default(),
        )
        .unwrap();
        let (_, annots) = annotations(&cos, 0).unwrap();
        let reference = annots.as_array().unwrap()[index].as_ref().unwrap();
        let normal = |cos: &Document| {
            let note = cos.get(reference);
            let ap = cos.resolve(note.as_dict().unwrap().get(b"AP").unwrap());
            ap.as_dict().unwrap().get(b"N").and_then(Object::as_ref).unwrap()
        };
        let original = normal(&cos);
        let bytes = craft_pdf::cos::write_incremental(&cos, &craft_pdf::cos::SaveOptions::default()).unwrap();
        let id = session.open("imported.pdf", None, std::sync::Arc::new(bytes), None).unwrap();
        session.apply(id, Edit::MoveAnnotation { page: 0, index, dx: 30., dy: 12. }).unwrap();
        session.apply(id, Edit::ResizeAnnotation { page: 0, index, rect: [50., 70., 92., 112.] }).unwrap();
        session.apply(id, Edit::SetNotePrintable { page: 0, index, printable: false }).unwrap();
        let cos = Document::open(session.save_bytes(id).unwrap()).unwrap();
        assert_eq!(normal(&cos), original);
        assert_eq!(super::note_printable(&cos, 0, index), Some(false));
        session.apply(id, Edit::StyleAnnotation { page: 0, index, color: None, opacity: None, width: Some(3.), endings: None }).unwrap();
        let doc = session.get(id).unwrap();
        assert_eq!(doc.comment_props(0, index).unwrap().width, Some(3.));
        assert_eq!(doc.info.annotations[0].rect, [50., 70., 92., 112.]);
        let cos = Document::open(session.save_bytes(id).unwrap()).unwrap();
        assert_ne!(normal(&cos), original);
    }

    #[test]
    fn resized_sticky_note_keeps_size_popup_and_flags_when_restyled_and_saved() {
        let mut session = Session::new();
        let bytes = session.create_blank(300., 320., 1).unwrap();
        let id = session.open_new("resize notes.pdf", bytes).unwrap();
        let shape = Shape::Note { at: [30., 85.], icon: NoteIcon::Comment };
        let original = [30., 65., 50., 85.];
        let larger = [30., 25., 90., 85.];
        session
            .apply(
                id,
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    style: Style::default_for(&shape),
                    shape,
                    contents: "Inspect this.".into(),
                    author: "Ada".into(),
                }),
            )
            .unwrap();
        let popup = session.get(id).unwrap().info.annotations[0].popup.as_ref().unwrap().rect;
        session.apply(id, Edit::ResizeAnnotation { page: 0, index: 0, rect: larger }).unwrap();
        assert_eq!(session.get(id).unwrap().info.annotations[0].rect, larger.map(|v| v as f32));
        session.undo(id).unwrap();
        assert_eq!(session.get(id).unwrap().info.annotations[0].rect, original.map(|v| v as f32));
        session.redo(id).unwrap();
        session.apply(id, Edit::SetAnnotationInfo { page: 0, index: 0, author: None, subject: None, icon: Some(NoteIcon::Star) }).unwrap();
        session
            .apply(id, Edit::StyleAnnotation { page: 0, index: 0, color: Some([0., 0., 1.]), opacity: Some(0.5), width: None, endings: None })
            .unwrap();
        let mut reopened = Session::new();
        let id = reopened.open("saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
        let doc = reopened.get(id).unwrap();
        let note = &doc.info.annotations[0];
        let props = doc.comment_props(0, note.index).unwrap();
        assert_eq!(note.rect, larger.map(|v| v as f32));
        assert_eq!(note.popup.as_ref().unwrap().rect, popup);
        assert!(note.no_rotate);
        assert_eq!(note.contents.as_deref(), Some("Inspect this."));
        assert_eq!(doc.note_printable(0, note.index), Some(false));
        assert_eq!((props.icon, props.color, props.opacity), (Some(NoteIcon::Star), Some([0., 0., 1.]), 0.5));
        reopened.apply(id, Edit::LockAnnotation { page: 0, index: 0, locked: true }).unwrap();
        assert!(reopened.apply(id, Edit::ResizeAnnotation { page: 0, index: 0, rect: original }).is_err());
        assert_eq!(reopened.get(id).unwrap().info.annotations[0].rect, larger.map(|v| v as f32));
    }

    #[test]
    fn resizing_keeps_border_width_and_changes_real_ink_points() {
        for shape in [
            Shape::Rectangle { rect: [20., 30., 60., 50.] },
            Shape::Ink { strokes: vec![vec![[25., 35.], [35., 45.], [55., 35.]]] },
            Shape::Signature { strokes: vec![vec![[25., 35.], [35., 45.], [55., 35.]]] },
        ] {
            let ink = !matches!(shape, Shape::Rectangle { .. });
            let mut session = Session::new();
            let bytes = session.create_blank(300., 320., 1).unwrap();
            let id = session.open_new("resize marks.pdf", bytes).unwrap();
            let style = Style { width: 4., ..Style::default_for(&shape) };
            session.apply(id, Edit::AddAnnotation(NewAnnotation { page: 0, style, shape, contents: String::new(), author: String::new() })).unwrap();
            let doc = session.get(id).unwrap();
            let [w, h] = doc.annotation_resize_minimum(0, 0).unwrap();
            assert!(w >= 5. && h >= 5.);
            let rect = [100., 120., 230., 200.];
            session.apply(id, Edit::ResizeAnnotation { page: 0, index: 0, rect }).unwrap();
            let mut reopened = Session::new();
            let id = reopened.open("saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
            let doc = reopened.get(id).unwrap();
            assert_eq!(doc.info.annotations[0].rect, rect.map(|v| v as f32));
            assert_eq!(doc.comment_props(0, 0).unwrap().width, Some(4.));
            if ink {
                let cos = &doc.editor.as_ref().unwrap().cos;
                let (_, annots) = super::annotations(cos, 0).unwrap();
                let ink = cos.resolve(&annots.as_array().unwrap()[0]);
                let ink = cos.resolve(ink.as_dict().unwrap().get(b"InkList").unwrap());
                let stroke = cos.resolve(&ink.as_array().unwrap()[0]);
                let points = stroke.as_array().unwrap().iter().map(|number| cos.resolve(number).as_f64().unwrap()).collect::<Vec<_>>();
                assert_eq!(points.len(), 6);
                assert!(points[0] > 100. && points[4] < 230. && points[4] - points[0] > 115., "{points:?}");
                assert!(points[1] > 120. && points[3] < 200. && points[3] - points[1] > 65., "{points:?}");
            }
        }
    }
}

/// The comment list, read from the object graph (as `inspect` lists comments).
pub(crate) fn comment_list(doc: &craft_pdf::cos::Document) -> Vec<baya_pdf_render::Annotation> {
    let mut list: Vec<baya_pdf_render::Annotation> = baya_pdf_annot::summaries(doc)
        .into_iter()
        .map(|s| baya_pdf_render::Annotation {
            page: s.page,
            subtype: s.subtype,
            author: s.author,
            contents: s.contents,
            modified: s.modified.as_deref().map(baya_pdf_render::pretty_date),
            modified_pdf: s.modified,
            name: s.name,
            in_reply_to: s.in_reply_to,
            parent: s.parent,
            grouped: s.grouped,
            rect: s.rect,
            color: s.color,
            index: s.index,
            state: s.state,
            quads: s.quads,
            locked: s.locked,
            intent: s.intent,
            fill_sign: s.fill_sign,
            no_rotate: s.no_rotate,
            points: s.points,
            text_box: s.text_box,
            popup: s.popup.map(|p| baya_pdf_render::Popup { rect: p.rect, open: p.open }),
        })
        .collect();
    baya_pdf_render::link_replies(&mut list);
    baya_pdf_render::fill_group_text(&mut list);
    list
}

/// Order of Summarize Comments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SummarySort {
    #[default]
    Page,
    Author,
    Date,
    Type,
}

impl SummarySort {
    pub const ALL: [SummarySort; 4] = [SummarySort::Page, SummarySort::Author, SummarySort::Date, SummarySort::Type];
    pub fn name(self) -> &'static str {
        match self {
            SummarySort::Page => "Page",
            SummarySort::Author => "Author",
            SummarySort::Date => "Date",
            SummarySort::Type => "Type",
        }
    }
    pub fn parse(s: &str) -> Option<SummarySort> {
        Self::ALL.into_iter().find(|k| k.name().eq_ignore_ascii_case(s))
    }
}

/// Acrobat's name for a comment type, as comment lists show it.
pub fn comment_type_name(subtype: &str) -> &str {
    match subtype {
        "Text" => "Sticky Note",
        "FreeText" => "Text Box",
        "Highlight" => "Highlight",
        "Underline" => "Underline",
        "StrikeOut" => "Strikethrough",
        "Squiggly" => "Squiggly",
        "Square" => "Rectangle",
        "Circle" => "Oval",
        "Line" => "Line",
        "Ink" => "Pencil",
        "Polygon" => "Polygon",
        "PolyLine" => "Polygonal Line",
        "Stamp" => "Stamp",
        "Caret" => "Inserted Text",
        "FileAttachment" => "File Attachment",
        "Sound" => "Sound",
        "Redact" => "Redaction",
        other => other,
    }
}

/// [`comment_type_name`], telling replaced text, callouts, clouds and typewriter text apart by `/IT`.
pub fn comment_kind(a: &baya_pdf_render::Annotation) -> &str {
    match a.intent.as_deref() {
        Some("StrikeOutTextEdit" | "Replace") => "Replace Text",
        Some("FreehandHighlight") if a.subtype == "Ink" => "Freehand Highlight",
        Some("FreeTextCallout") => "Callout",
        Some("PolygonCloud") => "Cloud",
        Some("FreeTextTypeWriter") => "Typewriter",
        _ => comment_type_name(&a.subtype),
    }
}

/// The text of a comment summary: one block per comment (replies indented under it), with a
/// "Page N" heading when sorted by page. Checkmarks and status replies are left out, as are
/// pop-ups; the number is the comment's position on its page.
pub fn comment_summary(name: &str, all: &[baya_pdf_render::Annotation], sort: SummarySort) -> String {
    use std::fmt::Write;
    let top: Vec<&baya_pdf_render::Annotation> = all.iter().filter(|a| a.is_comment()).collect();
    // Each reply under the annotation its `/IRT` points at, in document order, gathered once.
    type Children<'a> = std::collections::HashMap<(usize, usize), Vec<&'a baya_pdf_render::Annotation>>;
    let mut children = Children::new();
    for r in all.iter().filter(|r| r.state.is_none()) {
        if let Some(parent) = r.parent {
            children.entry(parent).or_default().push(r);
        }
    }
    // Write a comment's replies, indenting each level. A reply to a reply keeps its `/IRT` on the
    // direct parent, so following one level would leave the deeper replies out of the summary.
    // A group subordinate (`/RT /Group`, ISO 32000-2 §12.5.6.2) is part of the comment, not a
    // reply: it is not written, and replies to it are written at its level, as the comment's.
    // `depth` bounds the walk; `level` is the indent.
    fn write_replies(out: &mut String, children: &Children<'_>, parent: &baya_pdf_render::Annotation, depth: usize, level: usize) {
        use std::fmt::Write;
        if depth > 64 {
            return;
        }
        for r in children.get(&(parent.page, parent.index)).into_iter().flatten() {
            if r.is_group_member() {
                write_replies(out, children, r, depth + 1, level);
                continue;
            }
            let indent = "    ".repeat(level + 1);
            let _ =
                writeln!(out, "{indent}Author: {}  Subject: Reply  Date: {}", r.author.as_deref().unwrap_or(""), r.modified.as_deref().unwrap_or(""));
            for line in r.contents.as_deref().unwrap_or("").lines() {
                let _ = writeln!(out, "{indent}{line}");
            }
            write_replies(out, children, r, depth + 1, level + 1);
        }
    }
    let mut numbered: Vec<(usize, &baya_pdf_render::Annotation)> = Vec::new();
    let mut last = usize::MAX;
    let mut n = 0;
    for a in &top {
        if a.page != last {
            last = a.page;
            n = 0;
        }
        n += 1;
        numbered.push((n, a));
    }
    match sort {
        SummarySort::Page => {}
        SummarySort::Author => numbered.sort_by(|x, y| x.1.author.cmp(&y.1.author)),
        SummarySort::Date => numbered.sort_by(|x, y| x.1.modified.cmp(&y.1.modified)),
        SummarySort::Type => numbered.sort_by(|x, y| comment_kind(x.1).cmp(comment_kind(y.1))),
    }
    let mut out = format!("Summary of Comments on {name}\n\n");
    if numbered.is_empty() {
        out.push_str("This document has no comments.\n");
        return out;
    }
    let mut heading = usize::MAX;
    for (n, a) in numbered {
        if sort == SummarySort::Page && a.page != heading {
            heading = a.page;
            let _ = writeln!(out, "Page: {}", a.page + 1);
        }
        let _ = write!(out, "Number: {n}  Author: {}  Subject: {}", a.author.as_deref().unwrap_or(""), comment_kind(a));
        if sort != SummarySort::Page {
            let _ = write!(out, "  Page: {}", a.page + 1);
        }
        let _ = writeln!(out, "  Date: {}", a.modified.as_deref().unwrap_or(""));
        if let Some(c) = a.contents.as_deref().filter(|c| !c.is_empty()) {
            let _ = writeln!(out, "{c}");
        }
        write_replies(&mut out, &children, a, 0, 0);
        out.push('\n');
    }
    out
}
