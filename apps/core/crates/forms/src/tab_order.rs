use std::collections::{HashMap, HashSet};

use super::read::fields;
use super::{Document, Field, FormError, ObjRef, Object, invalid};

/// A page's tab order (`/Tabs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabOrder {
    /// Rows, top to bottom, left to right within a row (`/R`; right to left in a document bound
    /// on the right).
    Row,
    /// Columns, left to right, top to bottom within a column (`/C`; columns right to left in a
    /// document bound on the right).
    Column,
    /// The document structure (`/S`; annotation order when the file has none).
    Structure,
    /// Unspecified: annotation order.
    Annotations,
}

impl TabOrder {
    const WRITTEN: [(TabOrder, &str); 3] = [(TabOrder::Row, "R"), (TabOrder::Column, "C"), (TabOrder::Structure, "S")];

    fn of(name: Option<&[u8]>) -> TabOrder {
        Self::WRITTEN.iter().find_map(|&(order, code)| (name == Some(code.as_bytes())).then_some(order)).unwrap_or(TabOrder::Annotations)
    }

    /// The tab order of the page at `r`, with an indirect `/Tabs` resolved.
    fn of_page(doc: &Document, r: ObjRef) -> TabOrder {
        let tabs = doc.get(r).as_dict().and_then(|d| d.get(b"Tabs")).map(|o| doc.resolve(o));
        TabOrder::of(tabs.as_deref().and_then(Object::as_name))
    }
}

/// Sort keys and destination slots of a widget in the page's tab order.
struct TabItem {
    field: usize,
    widget: usize,
    rect: [f64; 4],
    annotation: usize,
}

fn geometry(items: &mut [TabItem], rows: bool) {
    let primary = |item: &TabItem| if rows { -item.rect[3] } else { item.rect[0] };
    let secondary = |item: &TabItem| if rows { item.rect[0] } else { -item.rect[3] };
    // The PDF stores y up, while row order starts at the top.
    items.sort_by(|left, right| primary(left).total_cmp(&primary(right)));
    let mut next = 0;
    while let Some(first) = items.get(next) {
        let start = next;
        let anchor = primary(first);
        let [x0, y0, x1, y1] = first.rect;
        let tolerance = (if rows { y1 - y0 } else { x1 - x0 } / 2.0).max(2.0);
        next += 1;
        while items.get(next).is_some_and(|candidate| (primary(candidate) - anchor).abs() < tolerance) {
            next += 1;
        }
        items[start..next].sort_by(|left, right| secondary(left).total_cmp(&secondary(right)));
    }
}

/// Every widget's place in the tab order.
pub(crate) fn rank_tabs(doc: &Document, pages: &[ObjRef], annot_index: &HashMap<ObjRef, usize>, out: &mut [Field]) {
    let mut by_page: Vec<Vec<TabItem>> = (0..pages.len()).map(|_| Vec::new()).collect();
    let rtl = right_to_left(doc);
    for (field, entry) in out.iter_mut().enumerate() {
        for (widget, control) in entry.widgets.iter_mut().enumerate() {
            control.tab = usize::MAX;
            if let Some(page) = control.page.and_then(|index| by_page.get_mut(index)) {
                let [x0, y0, x1, y1] = control.rect;
                let rect = if rtl { [-x1, y0, -x0, y1] } else { control.rect };
                page.push(TabItem { field, widget, rect, annotation: annot_index.get(&control.obj).copied().unwrap_or(usize::MAX) });
            }
        }
    }

    let mut rank = 0;
    for (&page, mut widgets) in pages.iter().zip(by_page).filter(|(_, widgets)| !widgets.is_empty()) {
        match TabOrder::of_page(doc, page) {
            TabOrder::Row => geometry(&mut widgets, true),
            TabOrder::Column => geometry(&mut widgets, false),
            TabOrder::Structure | TabOrder::Annotations => widgets.sort_by_key(|item| item.annotation),
        }
        for TabItem { field, widget, .. } in widgets {
            out[field].widgets[widget].tab = rank;
            rank += 1;
        }
    }
}

/// Whether the document is bound on the right (`/ViewerPreferences /Direction /R2L`).
fn right_to_left(doc: &Document) -> bool {
    let direction = (|| {
        let catalog = doc.get(doc.root()?);
        let raw = catalog.as_dict()?.get(b"ViewerPreferences")?;
        let prefs = raw.as_ref().map(|_| doc.resolve(raw));
        let direction = prefs.as_deref().unwrap_or(raw).as_dict()?.get(b"Direction")?;
        Some(doc.resolve(direction))
    })();
    direction.as_deref().and_then(Object::as_name) == Some(b"R2L")
}

/// Set the tab order of pages (0-based).
pub fn set_tab_order(doc: &mut Document, pages: &[usize], order: TabOrder) -> Result<(), FormError> {
    let Some(&last) = pages.iter().max() else { return Ok(()) };
    let references: Vec<_> = crate::read::walk_pages(doc).take(last.saturating_add(1)).collect();
    if let Some(&missing) = pages.iter().find(|&&page| page >= references.len()) {
        return Err(FormError::Invalid(format!("page {} does not exist", missing.saturating_add(1))));
    }
    let setting = TabOrder::WRITTEN.iter().find_map(|&(kind, code)| (kind == order).then(|| Object::name(code)));
    for &page in pages {
        let reference = references[page];
        doc.update_dict(reference, |dict| {
            if let Some(value) = &setting {
                dict.set(b"Tabs".to_vec(), value.clone());
            } else {
                dict.remove(b"Tabs");
            }
        })?;
    }
    Ok(())
}

/// The tab order of each page, in page order (`/Tabs`; a page without one is unspecified).
pub fn tab_orders(doc: &Document) -> Vec<TabOrder> {
    crate::read::walk_pages(doc).map(|r| TabOrder::of_page(doc, r)).collect()
}

/// Order tabs manually (Acrobat: Fields ▸ Tab Order ▸ Order Tabs Manually, then drag a field):
/// move field `name` one place earlier or later in its page's tab order. The page switches to
/// annotation order (`/Tabs` removed) and its widgets are reordered in `/Annots`; other
/// annotations keep their places.
pub fn move_in_tab_order(doc: &mut Document, name: &str, earlier: bool) -> Result<(), FormError> {
    let fields = fields(doc);
    let mut had_name = false;
    let mut target = None;
    for (index, field) in fields.iter().enumerate().filter(|(_, field)| field.name == name) {
        had_name = true;
        if let Some(page) = field.widgets.iter().filter_map(|widget| widget.page).min() {
            target = Some((index, page));
            break;
        }
    }
    let (target, page) =
        target.ok_or_else(|| if had_name { FormError::Invalid(format!("{name} is not on a page")) } else { FormError::NoSuchField(name.into()) })?;
    let mut placements: Vec<_> = fields
        .iter()
        .enumerate()
        .filter_map(|(index, field)| {
            field.widgets.iter().filter(|widget| widget.page == Some(page)).map(|widget| widget.tab).min().map(|rank| (rank, index))
        })
        .collect();
    placements.sort_unstable();
    let Some(index) = placements.iter().position(|&(_, field)| field == target) else { return invalid(format!("{name} is not on a page")) };
    let successor = if earlier { index.checked_sub(1) } else { (index + 1 < placements.len()).then_some(index + 1) };
    let Some(neighbor) = successor else { return Ok(()) };
    placements.swap(index, neighbor);
    let mut queued = HashSet::new();
    let mut widgets = Vec::new();
    for (_, field) in placements {
        let mut on_page: Vec<_> = fields[field].widgets.iter().filter(|widget| widget.page == Some(page)).collect();
        on_page.sort_by_key(|widget| widget.tab);
        widgets.extend(on_page.into_iter().map(|widget| widget.obj).filter(|reference| queued.insert(*reference)));
    }

    let page = crate::read::walk_pages(doc).nth(page).ok_or_else(|| FormError::Invalid("no such page".into()))?;
    let object = doc.get(page);
    let stored = object.as_dict().and_then(|dict| dict.get(b"Annots")).ok_or_else(|| FormError::Invalid("the page has no annotations".into()))?;
    let mut reordered = doc.resolve(stored).as_array().cloned().unwrap_or_default();
    let mut replacements = widgets.into_iter();
    for slot in &mut reordered {
        if let Some(reference) = slot.as_ref()
            && queued.remove(&reference)
            && let Some(next) = replacements.next()
        {
            *slot = Object::Ref(next);
        }
    }
    if let Some(reference) = stored.as_ref() {
        doc.set(reference, Object::Array(reordered));
        doc.update_dict(page, |dict| {
            dict.remove(b"Tabs");
        })?;
    } else {
        doc.update_dict(page, |dict| {
            dict.set(b"Annots".to_vec(), Object::Array(reordered));
            dict.remove(b"Tabs");
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_pdf::cos::{Dict, PdfString};

    #[test]
    fn impossible_page_index_returns_an_error() {
        let mut document = Document::new_empty();
        let error = set_tab_order(&mut document, &[usize::MAX], TabOrder::Row);
        assert_eq!(error, Err(FormError::Invalid(format!("page {} does not exist", usize::MAX))));
    }

    #[test]
    fn move_in_tab_order_preserves_multi_widget_relative_tab_order() {
        let mut doc = Document::new_empty();
        let pages_ref = doc.add(Object::Null);
        let page_ref = doc.add(Object::Null);

        let mut w1 = Dict::new();
        w1.set(b"Subtype".to_vec(), Object::name("Widget"));
        w1.set(b"Rect".to_vec(), Object::Array(vec![Object::Int(200), Object::Int(700), Object::Int(220), Object::Int(720)]));
        let w1_ref = doc.add(Object::Dict(w1));

        let mut w2 = Dict::new();
        w2.set(b"Subtype".to_vec(), Object::name("Widget"));
        w2.set(b"Rect".to_vec(), Object::Array(vec![Object::Int(50), Object::Int(700), Object::Int(70), Object::Int(720)]));
        let w2_ref = doc.add(Object::Dict(w2));

        let mut radio = Dict::new();
        radio.set(b"FT".to_vec(), Object::name("Btn"));
        radio.set(b"Ff".to_vec(), Object::Int(1 << 15));
        radio.set(b"T".to_vec(), PdfString::text("choice"));
        // /Kids order is [w1 (right), w2 (left)], opposite to /R (Row) left-to-right order.
        radio.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(w1_ref), Object::Ref(w2_ref)]));
        let radio_ref = doc.add(Object::Dict(radio));
        doc.update_dict(w1_ref, |d| d.set(b"Parent".to_vec(), Object::Ref(radio_ref))).unwrap();
        doc.update_dict(w2_ref, |d| d.set(b"Parent".to_vec(), Object::Ref(radio_ref))).unwrap();

        let mut text = Dict::new();
        text.set(b"FT".to_vec(), Object::name("Tx"));
        text.set(b"Subtype".to_vec(), Object::name("Widget"));
        text.set(b"T".to_vec(), PdfString::text("note"));
        text.set(b"Rect".to_vec(), Object::Array(vec![Object::Int(50), Object::Int(600), Object::Int(150), Object::Int(620)]));
        let text_ref = doc.add(Object::Dict(text));

        let mut page = Dict::new();
        page.set(b"Type".to_vec(), Object::name("Page"));
        page.set(b"Parent".to_vec(), Object::Ref(pages_ref));
        page.set(b"Tabs".to_vec(), Object::name("R"));
        page.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(w1_ref), Object::Ref(w2_ref), Object::Ref(text_ref)]));
        doc.set(page_ref, Object::Dict(page));

        let mut pages = Dict::new();
        pages.set(b"Type".to_vec(), Object::name("Pages"));
        pages.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page_ref)]));
        pages.set(b"Count".to_vec(), Object::Int(1));
        doc.set(pages_ref, Object::Dict(pages));

        let mut af = Dict::new();
        af.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(radio_ref), Object::Ref(text_ref)]));
        let af_ref = doc.add(Object::Dict(af));

        let mut catalog = Dict::new();
        catalog.set(b"Type".to_vec(), Object::name("Catalog"));
        catalog.set(b"Pages".to_vec(), Object::Ref(pages_ref));
        catalog.set(b"AcroForm".to_vec(), Object::Ref(af_ref));
        let root_ref = doc.root().unwrap();
        doc.set(root_ref, Object::Dict(catalog));

        // Move "note" earlier (before "choice"): "choice"'s own buttons should stay in their
        // /R tab order (w2 then w1), not revert to /Kids order (w1 then w2).
        move_in_tab_order(&mut doc, "note", true).unwrap();
        let annots = doc.get(page_ref).as_dict().and_then(|d| d.get(b"Annots")).and_then(Object::as_array).cloned().unwrap();
        assert_eq!(annots, vec![Object::Ref(text_ref), Object::Ref(w2_ref), Object::Ref(w1_ref)]);

        // Missing page and unplaced field return errors cleanly.
        assert!(set_tab_order(&mut doc, &[99], TabOrder::Row).is_err());
        let mut unplaced = Dict::new();
        unplaced.set(b"FT".to_vec(), Object::name("Tx"));
        unplaced.set(b"T".to_vec(), PdfString::text("orphan"));
        let unplaced_ref = doc.add(Object::Dict(unplaced));
        doc.update_dict(af_ref, |d| {
            d.set(b"Fields".to_vec(), Object::Array(vec![Object::Ref(radio_ref), Object::Ref(text_ref), Object::Ref(unplaced_ref)]));
        })
        .unwrap();
        assert!(move_in_tab_order(&mut doc, "orphan", true).is_err());
    }
}
