//! Viewer preferences are catalog entries. Keep unrelated entries intact on undo.
use crate::pdf::Summary;
use lopdf::{Dictionary, Document, Object, text_string};
use serde_json::{Value, json};

const LAYOUTS: &[(&str, &str, &str)] = &[
    ("default", "", "Default"),
    ("single", "SinglePage", "SinglePage"),
    ("continuous", "OneColumn", "SinglePageContinuous"),
    ("two_up", "TwoPageLeft", "TwoUp"),
    ("two_up_continuous", "TwoColumnLeft", "TwoUpContinuous"),
    ("two_up_cover", "TwoPageRight", "TwoUpCoverPage"),
    (
        "two_up_continuous_cover",
        "TwoColumnRight",
        "TwoUpContinuousCoverPage",
    ),
];
const PANELS: &[(&str, &str, &str)] = &[
    ("page", "UseNone", "PageOnly"),
    ("bookmarks", "UseOutlines", "Bookmarks"),
    ("pages", "UseThumbs", "Pages"),
    ("attachments", "UseAttachments", "Attachments"),
    ("layers", "UseOC", "Layers"),
];
const FLAGS: &[(&str, &str)] = &[
    ("center_window", "CenterWindow"),
    ("display_title", "DisplayDocTitle"),
    ("fit_window", "FitWindow"),
    ("hide_menubar", "HideMenubar"),
    ("hide_toolbar", "HideToolbar"),
    ("hide_window_ui", "HideWindowUI"),
];

pub(crate) fn schema() -> Value {
    let mut props = json!({
        "doc":{"type":"integer","minimum":1},"page":{"type":"integer","minimum":1},
        "layout":{"type":"string","enum":LAYOUTS.iter().map(|r|r.0).collect::<Vec<_>>()},
        "navigation":{"type":"string","enum":PANELS.iter().map(|r|r.0).collect::<Vec<_>>()},
        "binding":{"type":"string","enum":["left","right"]},"language":{"type":"string"},
        "full_screen":{"type":"boolean"},"magnification":{}
    });
    for (key, _) in FLAGS {
        props[*key] = json!({"type":"boolean"});
    }
    props
}

pub(crate) struct Change(Vec<(&'static str, Option<Object>, Option<Object>)>);
impl Change {
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        let catalog = pdf.catalog_mut().map_err(|e| e.to_string())?;
        for (key, before, after) in &self.0 {
            if let Some(value) = if forward { after } else { before } {
                catalog.set(*key, value.clone());
            } else {
                catalog.remove(key.as_bytes());
            }
        }
        Ok(())
    }
}

fn name<'a>(dictionary: &'a Dictionary, key: &[u8]) -> &'a [u8] {
    dictionary
        .get(key)
        .and_then(Object::as_name)
        .unwrap_or_default()
}
fn current(options: &[(&str, &str, &str)], pdf_key: &[u8]) -> usize {
    options
        .iter()
        .position(|entry| entry.1.as_bytes() == pdf_key)
        .unwrap_or_default()
}

fn magnification(value: &Value) -> Result<(String, Vec<Object>), String> {
    let xyz = |zoom| vec!["XYZ".into(), Object::Null, Object::Null, zoom];
    if let Some(percent) = value.as_f64() {
        let pct = (percent as f32).clamp(1., 6400.);
        return Ok((format!("Percent({pct:?})"), xyz((pct / 100.).into())));
    }
    let (label, fit) = match value.as_str() {
        Some("default") => ("Default", xyz(Object::Null)),
        Some("actual") => ("ActualSize", xyz(1.0f32.into())),
        Some("fit_page") => ("FitPage", vec!["Fit".into()]),
        Some("fit_width") => ("FitWidth", vec!["FitH".into(), Object::Null]),
        Some("fit_height") => ("FitHeight", vec!["FitV".into(), Object::Null]),
        Some("fit_visible") => ("FitVisible", vec!["FitB".into()]),
        _ => return Err(format!("unknown magnification {value}")),
    };
    Ok((label.to_owned(), fit))
}

pub(crate) fn view(pdf: &Document, args: Value) -> Result<(Value, Option<Change>), String> {
    let input = args.as_object().ok_or("expected viewer settings")?;
    let properties = schema();
    for (key, value) in input {
        let field = properties
            .get(key)
            .ok_or_else(|| format!("unknown viewer setting {key}"))?;
        let valid = match field["type"].as_str() {
            Some("string") => value.is_string(),
            Some("integer") => value.as_u64().is_some_and(|n| n > 0),
            Some("boolean") => value.is_boolean(),
            _ => true,
        };
        if !valid
            || field["enum"]
                .as_array()
                .is_some_and(|choices| !choices.contains(value))
        {
            return Err(format!("invalid viewer setting {key}"));
        }
    }
    let catalog = pdf.catalog().map_err(|e| e.to_string())?;
    let inspect = Summary { document: pdf };
    let mut prefs = inspect
        .dictionary(catalog, b"ViewerPreferences")
        .cloned()
        .unwrap_or_default();
    let full = name(catalog, b"PageMode") == b"FullScreen";
    let mode = if full {
        name(&prefs, b"NonFullScreenPageMode")
    } else {
        name(catalog, b"PageMode")
    };
    let mut layout = current(LAYOUTS, name(catalog, b"PageLayout"));
    let mut panel = current(PANELS, mode);
    let mut page = 1u64;
    let mut zoom = json!("default");
    let pages = pdf.get_pages();
    if let Some(destination) = inspect
        .value(catalog, b"OpenAction")
        .and_then(|v| v.as_array().ok())
    {
        if let Some(target) = destination.first().and_then(|o| o.as_reference().ok()) {
            page = pages
                .iter()
                .find(|(_, id)| **id == target)
                .map_or(1, |(n, _)| u64::from(*n));
        }
        zoom = match destination.get(1).and_then(|v| v.as_name().ok()) {
            Some(b"Fit") => json!("fit_page"),
            Some(b"FitH") => json!("fit_width"),
            Some(b"FitV") => json!("fit_height"),
            Some(b"FitB") => json!("fit_visible"),
            Some(b"XYZ") => match destination.get(4).and_then(|v| v.as_float().ok()) {
                Some(1.) => json!("actual"),
                Some(n) if n > 0. => json!(n * 100.),
                _ => zoom,
            },
            _ => zoom,
        };
    }
    let mut settings = json!({"full_screen":full,"language":inspect.string(catalog,b"Lang"),
        "binding":if name(&prefs,b"Direction")==b"R2L"{"right"}else{"left"}});
    for (key, pdf_key) in FLAGS {
        settings[*key] = json!(
            prefs
                .get(pdf_key.as_bytes())
                .and_then(Object::as_bool)
                .unwrap_or(false)
        );
    }
    for (key, value) in input {
        match key.as_str() {
            "doc" => (),
            "layout" => {
                layout = LAYOUTS
                    .iter()
                    .position(|r| value == r.0)
                    .ok_or("invalid layout")?
            }
            "navigation" => {
                panel = PANELS
                    .iter()
                    .position(|r| value == r.0)
                    .ok_or("invalid navigation")?
            }
            "page" => page = value.as_u64().ok_or("invalid page")?,
            "magnification" => zoom = value.clone(),
            "language" if value == "" => settings["language"] = Value::Null,
            _ => settings[key] = value.clone(),
        }
    }
    let (label, fit) = magnification(&zoom)?;
    settings["layout"] = json!(LAYOUTS[layout].2);
    settings["navigation"] = json!(PANELS[panel].2);
    settings["page"] = json!(page);
    settings["magnification"] = json!(label);
    let mut modifications = Vec::new();
    let mut set = |key: &'static str, after: Option<Object>| {
        modifications.push((key, catalog.get(key.as_bytes()).ok().cloned(), after))
    };
    if input.contains_key("layout") {
        set(
            "PageLayout",
            (layout != 0).then(|| LAYOUTS[layout].1.into()),
        );
    }
    if input.contains_key("language") {
        set("Lang", settings["language"].as_str().map(text_string));
    }
    if input.contains_key("page") || input.contains_key("magnification") {
        let target = pages
            .get(&u32::try_from(page).map_err(|_| "invalid page")?)
            .ok_or("page is out of range")?;
        if catalog.has(b"OpenAction")
            && !matches!(
                inspect.value(catalog, b"OpenAction"),
                Some(Object::Array(_))
            )
        {
            return Err("cannot replace a document action with an initial page".into());
        }
        let mut dest = vec![Object::Reference(*target)];
        dest.extend(fit);
        set(
            "OpenAction",
            (page != 1 || zoom != "default").then_some(Object::Array(dest)),
        );
    }
    let mut write_prefs = false;
    if input.contains_key("navigation") || input.contains_key("full_screen") {
        let mode = PANELS[panel].1;
        if settings["full_screen"] == true {
            prefs.set("NonFullScreenPageMode", mode);
            set("PageMode", Some("FullScreen".into()));
        } else {
            prefs.remove(b"NonFullScreenPageMode");
            set("PageMode", Some(mode.into()));
        }
        write_prefs = true;
    }
    for (key, pdf_key) in FLAGS {
        if let Some(flag) = args[*key].as_bool() {
            prefs.set(*pdf_key, flag);
            write_prefs = true;
        }
    }
    if input.contains_key("binding") {
        prefs.set(
            "Direction",
            if settings["binding"] == "right" {
                "R2L"
            } else {
                "L2R"
            },
        );
        write_prefs = true;
    }
    if write_prefs {
        set("ViewerPreferences", Some(Object::Dictionary(prefs)));
    }
    Ok((
        json!({"initial_view":settings}),
        (!modifications.is_empty()).then_some(Change(modifications)),
    ))
}
