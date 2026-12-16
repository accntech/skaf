//! Document Properties ▸ Initial View and reading options: how the document opens (navigation
//! panel, page layout, magnification, page; window and interface options) and its language and
//! binding (ISO 32000-2 §7.7.2 Table 29, §12.2 viewer preferences).

use craft_pdf::cos::{Dict, Document, ObjRef, Object, PdfString};

use crate::OrganizeError;

/// The navigation panel shown on opening (`/PageMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Navigation {
    #[default]
    PageOnly,
    Bookmarks,
    Pages,
    Attachments,
    Layers,
}

/// `/PageLayout`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Default,
    SinglePage,
    SinglePageContinuous,
    TwoUp,
    TwoUpContinuous,
    TwoUpCoverPage,
    TwoUpContinuousCoverPage,
}

/// The magnification of the opening destination.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Magnification {
    #[default]
    Default,
    ActualSize,
    FitPage,
    FitWidth,
    FitHeight,
    FitVisible,
    /// Percent (100 = actual size).
    Percent(f64),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InitialView {
    pub navigation: Navigation,
    pub layout: Layout,
    pub magnification: Magnification,
    /// 0-based page opened to.
    pub page: usize,
    pub fit_window: bool,
    pub center_window: bool,
    pub full_screen: bool,
    /// Show the document title (not the file name) in the window title.
    pub display_title: bool,
    pub hide_menubar: bool,
    pub hide_toolbar: bool,
    pub hide_window_ui: bool,
    /// `/Lang` (e.g. "en-US").
    pub language: Option<String>,
    /// Right-edge binding (`/Direction /R2L`).
    pub right_to_left: bool,
    /// The navigation panel on leaving full screen (`/ViewerPreferences /NonFullScreenPageMode`,
    /// ISO 32000-2 Table 147), read only when `full_screen` is set. It is read, not written:
    /// [`set_initial_view`] leaves the entry as it is.
    pub non_full_screen: Navigation,
}

const NAVIGATION: [(Navigation, &[u8]); 4] = [
    (Navigation::Bookmarks, b"UseOutlines"),
    (Navigation::Pages, b"UseThumbs"),
    (Navigation::Attachments, b"UseAttachments"),
    (Navigation::Layers, b"UseOC"),
];

const LAYOUTS: [(Layout, &[u8]); 6] = [
    (Layout::SinglePage, b"SinglePage"),
    (Layout::SinglePageContinuous, b"OneColumn"),
    (Layout::TwoUp, b"TwoPageLeft"),
    (Layout::TwoUpContinuous, b"TwoColumnLeft"),
    (Layout::TwoUpCoverPage, b"TwoPageRight"),
    (Layout::TwoUpContinuousCoverPage, b"TwoColumnRight"),
];

fn catalog(doc: &Document) -> Result<(craft_pdf::cos::ObjRef, std::sync::Arc<Object>), OrganizeError> {
    let root = doc.root().ok_or(OrganizeError::NoPageTree)?;
    let object = doc.get(root);
    if object.as_dict().is_none() {
        return Err(OrganizeError::NoPageTree);
    }
    Ok((root, object))
}

fn from_name<T: Default + Copy>(choices: &[(T, &[u8])], object: Option<&Object>) -> T {
    let name = object.and_then(Object::as_name);
    choices.iter().find_map(|(value, key)| (name == Some(*key)).then_some(*value)).unwrap_or_default()
}

fn name_for<T: PartialEq + Copy>(choices: &[(T, &'static [u8])], value: T) -> Option<Object> {
    choices.iter().find_map(|(choice, key)| (*choice == value).then(|| Object::Name(key.to_vec())))
}

/// The document's initial view as stored.
pub fn initial_view(doc: &Document) -> InitialView {
    let Ok((_, catalog)) = catalog(doc) else { return InitialView::default() };
    let Some(c) = catalog.as_dict() else { return InitialView::default() };
    let resolve = |dict: &Dict, key: &[u8]| dict.get(key).map(|object| doc.resolve(object));
    let mode = resolve(c, b"PageMode");
    let mut v = InitialView {
        navigation: from_name(&NAVIGATION, mode.as_deref()),
        full_screen: mode.as_deref().and_then(Object::as_name) == Some(b"FullScreen"),
        layout: from_name(&LAYOUTS, resolve(c, b"PageLayout").as_deref()),
        language: resolve(c, b"Lang").and_then(|o| o.as_string().map(|s| s.to_text())).filter(|s| !s.is_empty()),
        ..InitialView::default()
    };
    if let Some(preferences) = resolve(c, b"ViewerPreferences")
        && let Some(vp) = preferences.as_dict()
    {
        let flag = |k: &[u8]| matches!(vp.get(k).map(|o| doc.resolve(o)).as_deref(), Some(Object::Bool(true)));
        v.fit_window = flag(b"FitWindow");
        v.center_window = flag(b"CenterWindow");
        v.display_title = flag(b"DisplayDocTitle");
        v.hide_menubar = flag(b"HideMenubar");
        v.hide_toolbar = flag(b"HideToolbar");
        v.hide_window_ui = flag(b"HideWindowUI");
        v.right_to_left = resolve(vp, b"Direction").as_deref().and_then(Object::as_name) == Some(b"R2L");
        // Table 147: meaningful only with `/PageMode /FullScreen`, and only these four values.
        if v.full_screen {
            let navigation = from_name(&NAVIGATION, resolve(vp, b"NonFullScreenPageMode").as_deref());
            v.non_full_screen = if navigation == Navigation::Attachments { Navigation::PageOnly } else { navigation };
        }
    }
    // The opening destination: an explicit array, a GoTo action's `/D`, or a named destination (a
    // name or string, §12.3.2.4) as the explicit one it names, so that the page and magnification
    // read here are where the document opens. A name that names nothing reads as page 1.
    let dest = c.get(b"OpenAction").map(|o| doc.resolve(o)).and_then(|o| match &*o {
        Object::Array(_) | Object::Name(_) | Object::String(_) => crate::outline::resolve_dest(doc, &o),
        Object::Dict(d) if d.name(b"S") == Some(b"GoTo") => d.get(b"D").and_then(|x| crate::outline::resolve_dest(doc, x)),
        _ => None,
    });
    if let Some(d) = dest {
        v.page = d
            .first()
            .and_then(|p| match p {
                Object::Ref(target) => {
                    let mut index = 0;
                    crate::visit_pages(doc, |page, _| {
                        if page == *target {
                            return std::ops::ControlFlow::Break(index);
                        }
                        index += 1;
                        std::ops::ControlFlow::Continue(())
                    })
                    .ok()
                    .flatten()
                }
                Object::Int(i) => usize::try_from(*i).ok(),
                _ => None,
            })
            .unwrap_or(0);
        let kind = d.get(1).and_then(Object::as_name);
        v.magnification = match kind {
            Some(b"Fit") => Magnification::FitPage,
            Some(b"FitH") => Magnification::FitWidth,
            Some(b"FitV") => Magnification::FitHeight,
            Some(b"FitB" | b"FitBH" | b"FitBV") => Magnification::FitVisible,
            Some(b"XYZ") => match d.get(4).and_then(|z| z.as_f64()) {
                Some(z) if z > 0.0 && unit_zoom(z) => Magnification::ActualSize,
                Some(z) if z > 0.0 => Magnification::Percent(z * 100.0),
                _ => Magnification::Default,
            },
            _ => Magnification::Default,
        };
    }
    v
}

/// Whether viewers should show the document title rather than the file name
/// (`/ViewerPreferences /DisplayDocTitle`), without reading the rest of the initial view.
pub fn displays_doc_title(doc: &Document) -> bool {
    let Ok((_, object)) = catalog(doc) else { return false };
    object
        .as_dict()
        .and_then(|c| c.get(b"ViewerPreferences"))
        .map(|o| doc.resolve(o))
        .and_then(|o| o.as_dict().map(|vp| matches!(vp.get(b"DisplayDocTitle").map(|x| doc.resolve(x)).as_deref(), Some(Object::Bool(true)))))
        .unwrap_or(false)
}

/// Whether `a` and `b` open at the same magnification. 100% writes the zoom Actual Size writes,
/// which [`initial_view`] reads back as Actual Size.
fn same_magnification(a: Magnification, b: Magnification) -> bool {
    if a == b {
        return true;
    }
    let writes_unit_zoom = |zoom| match zoom {
        Magnification::ActualSize => true,
        Magnification::Percent(percent) => unit_zoom(percent / 100.0),
        _ => false,
    };
    writes_unit_zoom(a) && writes_unit_zoom(b)
}

fn unit_zoom(ratio: f64) -> bool {
    (ratio - 1.0).abs() < 1e-6
}

/// Write the initial view. An opening action that isn't a plain destination (a script, say) is
/// kept unless the page or magnification asks for a destination, and an opening action whose page
/// and magnification `v` leaves as [`initial_view`] reads them is kept as it is.
pub fn set_initial_view(doc: &mut Document, v: &InitialView) -> Result<(), OrganizeError> {
    let same_destination = {
        let now = initial_view(doc);
        now.page == v.page && same_magnification(now.magnification, v.magnification)
    };
    let (root, object) = catalog(doc)?;
    let c = object.as_dict().ok_or(OrganizeError::NoPageTree)?;
    let mut remaining = v.page;
    let page_ref = crate::visit_pages(doc, |reference, _| {
        if remaining == 0 {
            return std::ops::ControlFlow::Break(reference);
        }
        remaining -= 1;
        std::ops::ControlFlow::Continue(())
    })?
    .ok_or(OrganizeError::NoSuchPage(v.page))?;
    let original_prefs = c.get(b"ViewerPreferences").map(|entry| doc.resolve(entry));
    let preferences = updated_preferences(original_prefs.as_deref().and_then(Object::as_dict), v);
    let apply_destination = if same_destination {
        None
    } else if let Some(destination) = opening_destination(v, page_ref) {
        Some(Some(destination))
    } else {
        let action = c.get(b"OpenAction").map(|entry| doc.resolve(entry));
        let may_remove = match action.as_deref() {
            None | Some(Object::Array(_) | Object::Name(_) | Object::String(_)) => true,
            Some(other) => other.as_dict().is_some_and(|dict| dict.name(b"S") == Some(b"GoTo")),
        };
        may_remove.then_some(None)
    };
    let changes = [
        (b"PageMode".as_slice(), if v.full_screen { Some(Object::name("FullScreen")) } else { name_for(&NAVIGATION, v.navigation) }),
        (b"PageLayout", name_for(&LAYOUTS, v.layout)),
        (b"ViewerPreferences", (!preferences.is_empty()).then_some(Object::Dict(preferences))),
        (b"Lang", v.language.as_deref().map(str::trim).filter(|language| !language.is_empty()).map(|lang| Object::String(PdfString::text(lang)))),
    ];
    doc.update_dict(root, |catalog| {
        for (key, entry) in changes.into_iter().chain(apply_destination.map(|destination| (b"OpenAction".as_slice(), destination))) {
            if let Some(value) = entry {
                catalog.set(key.to_vec(), value);
            } else {
                catalog.remove(key);
            }
        }
    })?;
    Ok(())
}

fn updated_preferences(current: Option<&Dict>, view: &InitialView) -> Dict {
    let toggles = [
        (b"FitWindow".as_slice(), view.fit_window),
        (b"CenterWindow", view.center_window),
        (b"DisplayDocTitle", view.display_title),
        (b"HideMenubar", view.hide_menubar),
        (b"HideToolbar", view.hide_toolbar),
        (b"HideWindowUI", view.hide_window_ui),
    ];
    let mut preferences: Dict = current
        .into_iter()
        .flat_map(Dict::iter)
        .filter_map(|(key, value)| {
            if key == b"Direction" {
                return view.right_to_left.then(|| (key.clone(), Object::name("R2L")));
            }
            if let Some((_, enabled)) = toggles.iter().find(|(named, _)| key.as_slice() == *named) {
                return enabled.then(|| (key.clone(), Object::Bool(true)));
            }
            Some((key.clone(), value.clone()))
        })
        .collect();
    for (key, enabled) in toggles {
        if enabled && !preferences.contains(key) {
            preferences.set(key.to_vec(), Object::Bool(true));
        }
    }
    if view.right_to_left && !preferences.contains(b"Direction") {
        preferences.set(b"Direction".to_vec(), Object::name("R2L"));
    }
    preferences
}

fn opening_destination(view: &InitialView, page: ObjRef) -> Option<Object> {
    let xyz = |zoom| (Object::name("XYZ"), vec![Object::Null, Object::Null, zoom]);
    let fit = |name, coordinate| (Object::name(name), if coordinate { vec![Object::Null] } else { Vec::new() });
    let (mode, trailing) = match view.magnification {
        Magnification::Default if view.page == 0 => return None,
        Magnification::Default => xyz(Object::Null),
        Magnification::ActualSize => xyz(Object::Real(1.0)),
        Magnification::Percent(value) => xyz(Object::Real((value / 100.0).clamp(0.01, 64.0))),
        Magnification::FitPage => fit("Fit", false),
        Magnification::FitWidth => fit("FitH", true),
        Magnification::FitHeight => fit("FitV", true),
        Magnification::FitVisible => fit("FitB", false),
    };
    Some(Object::Array([Object::Ref(page), mode].into_iter().chain(trailing).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_pdf::cos::{SaveOptions, write_full};
    use std::sync::Arc;

    fn flags(view: InitialView) -> [bool; 6] {
        [view.fit_window, view.center_window, view.display_title, view.hide_menubar, view.hide_toolbar, view.hide_window_ui]
    }

    #[test]
    fn initial_view_resolves_indirect_boolean_preferences() {
        let keys: [&[u8]; 6] = [b"FitWindow", b"CenterWindow", b"DisplayDocTitle", b"HideMenubar", b"HideToolbar", b"HideWindowUI"];
        for enabled in [true, false] {
            for indirect_dictionary in [false, true] {
                let mut doc = Document::new_empty();
                let boolean = doc.add(Object::Bool(enabled));
                let mut preferences = Dict::new();
                for key in keys {
                    preferences.set(key.to_vec(), Object::Ref(boolean));
                }
                let preferences = if indirect_dictionary { Object::Ref(doc.add(preferences)) } else { Object::Dict(preferences) };
                let root = doc.root().unwrap();
                doc.update_dict(root, |c| c.set(b"ViewerPreferences".to_vec(), preferences)).unwrap();
                assert_eq!(flags(initial_view(&doc)), [enabled; 6]);
                let saved = write_full(&doc, &SaveOptions::default()).unwrap();
                let reopened = Document::open(Arc::new(saved)).unwrap();
                assert_eq!(flags(initial_view(&reopened)), [enabled; 6]);
                assert_eq!(displays_doc_title(&reopened), enabled);
            }
        }
    }

    #[test]
    fn initial_view_malformed_boolean_preferences_keep_false_defaults() {
        for value in [Object::Null, Object::Int(1), Object::name("true"), Object::Ref(craft_pdf::cos::ObjRef::new(999_999, 0))] {
            let mut doc = Document::new_empty();
            let value = doc.add(value);
            let mut preferences = Dict::new();
            preferences.set(b"FitWindow".to_vec(), Object::Ref(value));
            let root = doc.root().unwrap();
            doc.update_dict(root, |c| c.set(b"ViewerPreferences".to_vec(), Object::Dict(preferences))).unwrap();
            assert_eq!(flags(initial_view(&doc)), [false; 6]);
        }
    }

    /// A catalog with `/PageMode page_mode` and `/ViewerPreferences << /NonFullScreenPageMode mode >>`.
    fn with_modes(page_mode: &str, mode: Object) -> Document {
        let mut doc = Document::new_empty();
        let mode = doc.add(mode);
        let mut preferences = Dict::new();
        preferences.set(b"NonFullScreenPageMode".to_vec(), Object::Ref(mode));
        let root = doc.root().unwrap();
        doc.update_dict(root, |c| {
            c.set(b"PageMode".to_vec(), Object::name(page_mode));
            c.set(b"ViewerPreferences".to_vec(), Object::Dict(preferences));
        })
        .unwrap();
        doc
    }

    #[test]
    fn non_full_screen_page_mode_is_read_with_full_screen_only() {
        for (mode, want) in [
            ("UseOutlines", Navigation::Bookmarks),
            ("UseThumbs", Navigation::Pages),
            ("UseOC", Navigation::Layers),
            ("UseNone", Navigation::PageOnly),
            // Not a value Table 147 lists.
            ("UseAttachments", Navigation::PageOnly),
            ("FullScreen", Navigation::PageOnly),
        ] {
            let v = initial_view(&with_modes("FullScreen", Object::name(mode)));
            assert!(v.full_screen);
            assert_eq!(v.non_full_screen, want, "{mode}");
            // Ignored unless the document opens in full screen.
            let v = initial_view(&with_modes("UseThumbs", Object::name(mode)));
            assert_eq!((v.navigation, v.non_full_screen), (Navigation::Pages, Navigation::PageOnly), "{mode}");
        }
        assert_eq!(initial_view(&with_modes("FullScreen", Object::Int(1))).non_full_screen, Navigation::PageOnly);
    }
}
