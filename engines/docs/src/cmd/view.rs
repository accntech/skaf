//! Editor presentation and window actions.

use std::fmt::Write;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skaf_docs_layout::{NumeralMode, ViewMode};
use skaf_docs_model::{Zoom, ZoomFit, props::Rgb};

use crate::{CmdError, CmdResult, CommandSpec, Session, p};

const VIEWS: &str = "View › Views";
const SHOW: &str = "View › Show";
const ZOOM: &str = "View › Zoom";
const WINDOW: &str = "View › Window";
const DISPLAY: &str = "View › Display";
const IMMERSIVE: &str = "View › Immersive";
const DARK_MODE: &str = "View › Dark Mode";
const READ: &str = "Reading › Layout";
const ACCESSIBILITY: &str = "Review › Accessibility";
const STYLES: &str = "Home › Styles";
const OPTIONAL_BOOL: &str = r#"{"value"?: bool}"#;

fn update_flag(flag: &mut bool, args: &Value) -> bool {
    let value = p::bool(args, "value").unwrap_or(!*flag);
    *flag = value;
    value
}

fn state(value: bool) -> CmdResult {
    Ok(json!({"value": value}))
}

pub fn specs() -> Vec<CommandSpec> {
    macro_rules! action {
        ($id:literal, $label:literal, $group:expr, $execute:expr) => {
            CommandSpec::new($id, $label, $group, $execute).pure()
        };
    }
    macro_rules! flag {
        ($id:literal, $label:literal, $group:expr, $field:ident) => {
            action!($id, $label, $group, |s, request| state(update_flag(&mut s.view.$field, request)))
        };
    }
    macro_rules! layout {
        ($id:literal, $label:literal, $mode:ident, $read:expr) => {
            action!($id, $label, VIEWS, |s, _| open_layout(s, ViewMode::$mode, $read))
        };
    }
    macro_rules! fit {
        ($id:literal, $label:literal, $placement:ident) => {
            action!($id, $label, ZOOM, |s, _| apply_fit(s, Fit::$placement))
        };
    }
    vec![
        action!("view.marks", "Show/Hide ¶", "Home › Paragraph", set_marks).key("Mod+Shift+8 / Mod+8"),
        layout!("view.printLayout", "Show printed pages", Print, false).key("Mod+Alt+P"),
        layout!("view.webLayout", "Show web view", Web, false),
        layout!("view.draft", "Show draft view", Draft, false).key("Mod+Alt+N"),
        layout!("view.outline", "Show heading outline", Outline, false).key("Mod+Alt+O"),
        layout!("view.readMode", "Read without editing", Print, true),
        action!("view.readColumnWidth", "Reading Column Width", READ, reading_width)
            .params(r#"Choose a reading column width for "value" from auto, narrow, medium, wide and page."#),
        action!("view.readTextSize", "Reading Text Size", READ, reading_scale)
            .params(r#"Set reading text "value" to a percentage between 75 and 150 inclusive."#),
        action!("view.readLineSpacing", "Reading Line Spacing", READ, reading_spacing)
            .params(r#"For "value", use document to retain the source spacing or a multiplier of 1.0, 1.25, 1.5 or 2.0."#),
        action!("view.readPageColor", "Reading Page Color", READ, reading_color)
            .params(r#"Choose none, sepia or inverse for the reading background "value"."#),
        action!("view.paperColor", "Screen Paper Color", DISPLAY, paper_color)
            .params(r#"Set the paper color "value" to document, green, cream or gray."#),
        action!("view.textSmoothing", "Screen Text Smoothing", DISPLAY, text_smoothing)
            .params(r#"Choose a smoothing "value" of system, grayscale or subpixel."#),
        flag!("view.hideWhiteSpace", "Hide White Space", SHOW, hide_white_space).params(OPTIONAL_BOOL),
        action!("view.focus", "Hide distractions", IMMERSIVE, |s, args| set_immersive(s, args, Immersive::Focus)).params(OPTIONAL_BOOL),
        action!("view.fullScreenView", "Use full screen", IMMERSIVE, |s, args| set_immersive(s, args, Immersive::FullScreen)).params(OPTIONAL_BOOL),
        flag!("view.ruler", "Show measurement ruler", SHOW, ruler),
        flag!("view.gridlines", "Show alignment grid", SHOW, gridlines).params(OPTIONAL_BOOL),
        flag!("table.viewGridlines", "Show cell guides", "Table Layout › Table", table_gridlines).params(OPTIONAL_BOOL),
        flag!("view.navigationPane", "Navigate document", SHOW, nav_pane),
        action!("view.zoom", "Set magnification", ZOOM, zoom)
            .params(r#"{"value": percent (10–500) | "pageWidth" | "onePage" | "multiplePages" | "textWidth"}"#),
        action!("view.zoom100", "Show actual size", ZOOM, |s, _| apply_percent(s, 100.0)),
        action!("view.zoomIn", "Increase magnification", ZOOM, |s, _| step_scale(s, 0.1)),
        action!("view.zoomOut", "Decrease magnification", ZOOM, |s, _| step_scale(s, -0.1)),
        fit!("view.onePage", "Fit a single page", Page),
        fit!("view.multiplePages", "Fit several pages", Grid),
        fit!("view.pageWidth", "Fit to page width", Paper),
        flag!("view.darkMode", "Use dark colors", DARK_MODE, dark_mode),
        action!("view.interfaceTheme", "Interface Theme", DARK_MODE, interface_theme)
            .params(r#"{"value"?: "light" | "dark" | "system" (omitted, toggles light and dark)}"#),
        flag!("view.stylesPane", "Styles Pane", STYLES, styles_pane),
        action!("view.stylesPaneDock", "Styles Pane Position", STYLES, styles_dock)
            .params(r#"Set "dock" to left or right to attach the pane, or float to detach it."#),
        flag!("view.commentsPane", "Comments Pane", "Review › Comments", comments_pane),
        flag!("view.accessibilityPane", "Accessibility Pane", ACCESSIBILITY, accessibility_pane).params(OPTIONAL_BOOL),
        flag!("view.altTextPane", "Alt Text Pane", ACCESSIBILITY, alt_text_pane).params(OPTIONAL_BOOL),
        flag!("view.formatShapePane", "Open shape settings", "Shape Format › Shape Styles", format_shape_pane).params(OPTIONAL_BOOL),
        action!("view.newWindow", "Open another view", WINDOW, |s, _| host_selection(s, "open", "newWindow")),
        action!("view.switchWindows", "Choose document window", WINDOW, switch_windows)
            .params(r#"{"id"?: n (activate a document), "window"?: n (activate a window)} → open documents in opening order"#),
        action!("view.split", "Divide document view", WINDOW, |s, _| host_selection(s, "toggle", "split")).key("Mod+Alt+S"),
        action!("view.arrangeAll", "Tile document windows", WINDOW, arrange).when(desktop),
        action!("view.sideBySide", "Compare windows side by side", WINDOW, pair)
            .params(r#"{"value"?: bool, "window"?: n (the other window, optional if unique)}"#)
            .when(pair_available),
        action!("view.syncScroll", "Link window scrolling", WINDOW, sync_scroll).params(OPTIONAL_BOOL).when(paired),
        flag!("view.fullScreen", "Full Screen", WINDOW, full_screen)
            .params(OPTIONAL_BOOL)
            .key(super::mac_or("Mod+Ctrl+F / F11", "F11"))
            .when(|_| cfg!(target_arch = "wasm32").then_some("Press F11 to make the browser full screen.")),
        action!("view.state", "View State", "View", |s, _| serde_json::to_value(&s.view).map_err(|error| CmdError::Failed(error.to_string()))),
        action!("view.numeral", "Choose digit style", "File › Options › Advanced", numeral)
            .params(r#"Choose an optional numeral "value" of arabic, hindi, context or system."#),
    ]
}

fn set_marks(session: &mut Session, args: &Value) -> CmdResult {
    let before = session.view.marks;
    let after = update_flag(&mut session.view.marks, args);
    if before != after {
        session.relayout();
    }
    state(after)
}

fn open_layout(session: &mut Session, mode: ViewMode, read: bool) -> CmdResult {
    let old = (session.view.mode, session.view.read_mode);
    if old != (mode, read) {
        if read && !old.1 {
            session.view.read_zoom = 1.0;
            session.view.read_column_width = None;
            session.view.read_line_spacing = None;
            session.view.read_page_color = session.prefs.read_page_color;
        }
        session.view.read_mode = read;
        session.view.mode = mode;
        session.relayout();
    }
    Ok(json!({"mode": mode, "readMode": read}))
}

fn value(args: &Value) -> &Value {
    &args["value"]
}

fn reading_width(session: &mut Session, args: &Value) -> CmdResult {
    const WIDTHS: [(&str, Option<f32>); 5] =
        [("auto", None), ("narrow", Some(180.0)), ("medium", Some(240.0)), ("wide", Some(350.0)), ("page", Some(612.0))];
    let requested = value(args).as_str();
    let Some((_, width)) = WIDTHS.into_iter().find(|(tag, _)| Some(*tag) == requested) else {
        return Err(CmdError::Params("Choose auto, narrow, medium, wide or page for the column width.".into()));
    };
    session.view.read_column_width = width;
    Ok(json!({"width": width}))
}

fn reading_scale(session: &mut Session, args: &Value) -> CmdResult {
    let percentage = value(args).as_f64().ok_or_else(|| CmdError::Params("Enter the reading text size as a percentage.".into()))?;
    if (75.0..=150.0).contains(&percentage) {
        session.view.read_zoom = percentage as f32 / 100.0;
        Ok(json!({"percent": percentage}))
    } else {
        Err(CmdError::Params("Choose a reading text size from 75% to 150%.".into()))
    }
}

fn reading_spacing(session: &mut Session, args: &Value) -> CmdResult {
    let setting = value(args);
    let spacing = if setting == "document" {
        None
    } else {
        let Some(spacing @ (1.0 | 1.25 | 1.5 | 2.0)) = setting.as_f64() else {
            return Err(CmdError::Params("Choose document, 1, 1.25, 1.5 or 2 for the reading line spacing.".into()));
        };
        Some(spacing as f32)
    };
    session.view.read_line_spacing = spacing;
    Ok(json!({"spacing": spacing}))
}

// Keep command argument labels and serialized values in one declaration.
macro_rules! choices {
    ($name:ident { default $default:ident => $first:literal $(, $item:ident => $wire:literal)* $(,)? }) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            #[default]
            #[serde(rename = $first)]
            $default,
            $(#[serde(rename = $wire)]
            $item,)*
        }

        impl $name {
            pub const ALL: [Self; [stringify!($default), $(stringify!($item),)*].len()] = [Self::$default, $(Self::$item,)*];

            fn read(name: Option<&str>) -> Option<Self> {
                match name? {
                    $first => Some(Self::$default),
                    $($wire => Some(Self::$item),)*
                    _ => None,
                }
            }
        }
    };
}

choices!(TextSmoothing {
    default System => "system", Grayscale => "grayscale", Subpixel => "subpixel",
});
choices!(PaperColor {
    default Document => "document", Green => "green", Cream => "cream", Gray => "gray",
});
choices!(ReadPageColor {
    default None => "none", Sepia => "sepia", Inverse => "inverse",
});

impl TextSmoothing {
    pub fn label(self) -> &'static str {
        ["Use system setting", "Grayscale", "Subpixel (LCD)"][self as usize]
    }
}

impl PaperColor {
    const SWATCHES: [(&str, Rgb); 4] = [
        ("Document background", Rgb::WHITE),
        ("Soft green", Rgb(204, 232, 207)),
        ("Warm cream", Rgb(250, 240, 220)),
        ("Soft gray", Rgb(232, 234, 237)),
    ];

    pub fn label(self) -> &'static str {
        Self::SWATCHES[self as usize].0
    }

    pub fn color(self) -> Rgb {
        Self::SWATCHES[self as usize].1
    }
}

fn paper_color(session: &mut Session, args: &Value) -> CmdResult {
    let color = PaperColor::read(value(args).as_str())
        .ok_or_else(|| CmdError::Params("Choose document, green, cream or gray for the screen paper color.".into()))?;
    session.prefs.paper_color = color;
    session.view.dark_mode &= color == PaperColor::Document;
    Ok(json!({"paperColor": color}))
}

fn reading_color(session: &mut Session, args: &Value) -> CmdResult {
    let color = ReadPageColor::read(value(args).as_str())
        .ok_or_else(|| CmdError::Params("Choose none, sepia or inverse for the reading page color.".into()))?;
    session.prefs.read_page_color = color;
    session.view.read_page_color = color;
    Ok(json!({"pageColor": color}))
}

fn text_smoothing(session: &mut Session, args: &Value) -> CmdResult {
    let antialiasing =
        TextSmoothing::read(value(args).as_str()).ok_or_else(|| CmdError::Params("Choose system, grayscale or subpixel text smoothing.".into()))?;
    session.prefs.text_smoothing = antialiasing;
    Ok(json!({"textSmoothing": antialiasing}))
}

fn numeral(session: &mut Session, args: &Value) -> CmdResult {
    if let Some(input) = args.get("value") {
        let choice = input
            .as_str()
            .and_then(NumeralMode::parse)
            .ok_or_else(|| CmdError::Params("Choose arabic, hindi, context or system for the numeral mode.".into()))?;
        if choice != session.view.numeral {
            session.view.numeral = choice;
            session.relayout();
        }
    }
    Ok(json!({"value": session.view.numeral}))
}

enum Immersive {
    Focus,
    FullScreen,
}

fn set_immersive(session: &mut Session, args: &Value, mode: Immersive) -> CmdResult {
    let view = &mut session.view;
    let (selected, other) = match mode {
        Immersive::Focus => (&mut view.focus_mode, &mut view.full_screen_view),
        Immersive::FullScreen => (&mut view.full_screen_view, &mut view.focus_mode),
    };
    let enabled = update_flag(selected, args);
    if enabled {
        *other = false;
    }
    state(enabled)
}

fn interface_theme(session: &mut Session, args: &Value) -> CmdResult {
    let name = match args.get("value") {
        None => {
            session.push_ui_request(json!({"toggle": "interfaceTheme"}));
            "toggle"
        }
        Some(request) => {
            let Some(name @ ("light" | "dark" | "system")) = request.as_str() else {
                return Err(CmdError::Params("Choose light, dark or system for the interface theme.".into()));
            };
            session.push_ui_request(json!({"interfaceTheme": name}));
            name
        }
    };
    Ok(json!({"value": name}))
}

fn styles_dock(session: &mut Session, args: &Value) -> CmdResult {
    if let Some(raw) = args.get("dock") {
        session.view.styles_pane_dock = raw
            .as_str()
            .and_then(crate::StylesPaneDock::parse)
            .ok_or_else(|| CmdError::Params("Choose left, right or float for the dock.".into()))?;
    }
    Ok(json!({"dock": session.view.styles_pane_dock.name()}))
}

#[derive(Clone, Copy)]
enum Fit {
    Page,
    Paper,
    Grid,
    Text,
}

impl Fit {
    const CHOICES: [(Self, &str, Option<ZoomFit>); 4] = [
        (Self::Page, "onePage", Some(ZoomFit::OnePage)),
        (Self::Paper, "pageWidth", Some(ZoomFit::PageWidth)),
        (Self::Grid, "multiplePages", None),
        (Self::Text, "textWidth", Some(ZoomFit::TextWidth)),
    ];

    fn named(tag: &str) -> Option<Self> {
        Self::CHOICES.iter().find_map(|&(choice, name, _)| (name == tag).then_some(choice))
    }

    fn configure(self, view: &mut crate::ViewState) {
        view.fit.clear();
        view.fit.push_str(Self::CHOICES[self as usize].1);
        view.multi_page = matches!(self, Self::Grid);
        view.single_column = matches!(self, Self::Page | Self::Paper);
    }
}

pub(crate) fn saved_zoom(view: &crate::ViewState) -> Option<Zoom> {
    let fit = Fit::named(&view.fit).and_then(|choice| Fit::CHOICES[choice as usize].2);
    let percent = if view.zoom.is_finite() { (view.zoom * 100.0).round().clamp(10.0, 500.0) as u32 } else { 100 };
    (percent != 100 || fit.is_some()).then_some(Zoom::new(percent, fit))
}

pub(crate) fn restore_zoom(session: &mut Session, zoom: Zoom) {
    session.view.zoom = zoom.percent().clamp(10, 500) as f32 / 100.0;
    if let Some((choice, _, _)) = Fit::CHOICES.iter().find(|(_, _, stored)| stored.is_some() && *stored == zoom.fit()) {
        choice.configure(&mut session.view);
    } else {
        session.view.fit.clear();
        session.view.multi_page = false;
        session.view.single_column = false;
    }
}

fn zoom_state(session: &Session) -> CmdResult {
    Ok(json!({"zoom": session.view.zoom, "fit": session.view.fit}))
}

fn apply_fit(session: &mut Session, fit: Fit) -> CmdResult {
    fit.configure(&mut session.view);
    zoom_state(session)
}

fn apply_percent(session: &mut Session, percent: f32) -> CmdResult {
    if !(10.0..=500.0).contains(&percent) {
        return Err(CmdError::Params("Choose a zoom level from 10% to 500%.".into()));
    }
    session.view.zoom = percent / 100.0;
    session.view.fit.clear();
    session.view.multi_page = false;
    zoom_state(session)
}

fn step_scale(session: &mut Session, delta: f32) -> CmdResult {
    let current = (session.view.zoom * 10.0).round() / 10.0;
    let next = if delta > 0.0 { (current + delta).min(5.0) } else { (current + delta).max(0.1) };
    apply_percent(session, next * 100.0)
}

fn zoom(session: &mut Session, args: &Value) -> CmdResult {
    match args.get("value") {
        None => {
            session.push_ui_request(json!({"open": "zoom"}));
            zoom_state(session)
        }
        Some(raw) => {
            if let Some(fit) = raw.as_str().and_then(Fit::named) {
                apply_fit(session, fit)
            } else {
                let percent = raw.as_f64().ok_or_else(|| CmdError::Params("Supply a zoom percentage or a fit mode.".into()))?;
                apply_percent(session, percent as f32)
            }
        }
    }
}

/// Window state supplied by the desktop host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Windows<Entries = Vec<OtherWindow>> {
    pub available: bool,
    pub current: Option<u64>,
    pub others: Entries,
    #[serde(flatten)]
    pub pairing: WindowPairing,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WindowPairing {
    pub side_by_side: Option<u64>,
    pub sync_scroll: bool,
}

impl<Entries> std::ops::Deref for Windows<Entries> {
    type Target = WindowPairing;

    fn deref(&self) -> &Self::Target {
        &self.pairing
    }
}

impl<Entries> std::ops::DerefMut for Windows<Entries> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.pairing
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OtherWindow<Text = String> {
    #[serde(rename = "id")]
    handle: u64,
    pub title: Text,
}

impl<Text> OtherWindow<Text> {
    pub fn new(id: u64, title: Text) -> Self {
        Self { handle: id, title }
    }

    pub fn id(&self) -> u64 {
        self.handle
    }
}

const DESKTOP_ONLY: &str = "Use the desktop editor to manage multiple windows.";
const NO_PARTNER: &str = "no other Skaf Docs window is open";
const PAIR_FIRST: &str = "Enable View Side by Side before using this command.";

fn desktop(session: &Session) -> Option<&'static str> {
    (!session.windows.available).then_some(DESKTOP_ONLY)
}

fn pair_available(session: &Session) -> Option<&'static str> {
    desktop(session).or_else(|| (!session.windows.has_partner()).then_some(NO_PARTNER))
}

fn paired(session: &Session) -> Option<&'static str> {
    session.windows.side_by_side.is_none().then_some(PAIR_FIRST)
}

fn host_selection(session: &mut Session, operation: &str, action: &str) -> CmdResult {
    session.push_ui_request(json!({operation: action}));
    super::sel_result(session)
}

fn arrange(session: &mut Session, _: &Value) -> CmdResult {
    session.push_ui_request(json!({"windows": "arrange"}));
    Ok(json!({"windows": session.windows.others.len() + 1}))
}

impl<Entries: AsRef<[OtherWindow]>> Windows<Entries> {
    fn has_partner(&self) -> bool {
        self.side_by_side.is_some() || !self.others.as_ref().is_empty()
    }
}

fn partner(windows: &Windows<impl AsRef<[OtherWindow]>>, requested: Option<&Value>) -> Result<u64, CmdError> {
    if let Some(value) = requested {
        let id = value.as_u64().ok_or_else(|| CmdError::Params("Identify an open window in `window`.".into()))?;
        return windows
            .others
            .as_ref()
            .iter()
            .any(|entry| entry.id() == id)
            .then_some(id)
            .ok_or_else(|| CmdError::Params(format!("Window {id} is not open.")));
    }
    if let Some(id) = windows.side_by_side {
        return Ok(id);
    }
    match windows.others.as_ref() {
        [single] => Ok(single.id()),
        [] => Err(CmdError::Disabled(NO_PARTNER.into())),
        choices => {
            const SHOWN: usize = 16;
            let mut hint = String::from("pass `window`: one of ");
            for (index, entry) in choices.iter().take(SHOWN).enumerate() {
                if index != 0 {
                    hint.push_str(", ");
                }
                let _ = write!(hint, "{} ({:.120})", entry.id(), entry.title);
            }
            if choices.len() > SHOWN {
                let _ = write!(hint, " and {} more", choices.len() - SHOWN);
            }
            Err(CmdError::Params(hint))
        }
    }
}

fn pair(session: &mut Session, args: &Value) -> CmdResult {
    let requested = args.get("window");
    let previous = session.windows.side_by_side;
    let enabled = p::bool(args, "value").unwrap_or(requested.is_some() || previous.is_none());
    let next = if enabled { Some(partner(&session.windows, requested)?) } else { None };
    if previous != next {
        if let Some(id) = previous {
            session.push_ui_request(json!({"windows": "sideBySide", "off": id}));
        }
        session.windows.side_by_side = next;
        session.windows.sync_scroll = next.is_some();
        if let Some(id) = next {
            session.push_ui_request(json!({"windows": "sideBySide", "with": id}));
        }
    }
    if let Some(id) = next {
        Ok(json!({"value": true, "window": id, "syncScroll": session.windows.sync_scroll}))
    } else {
        session.windows.sync_scroll = false;
        state(false)
    }
}

fn sync_scroll(session: &mut Session, args: &Value) -> CmdResult {
    let id = session.windows.side_by_side.ok_or_else(|| CmdError::Disabled(PAIR_FIRST.into()))?;
    let on = update_flag(&mut session.windows.sync_scroll, args);
    session.push_ui_request(json!({"windows": "syncScroll", "with": id, "value": on}));
    state(on)
}

fn nonnull<'a>(args: &'a Value, key: &str) -> Option<&'a Value> {
    args.get(key).filter(|value| !value.is_null())
}

fn switch_windows(session: &mut Session, args: &Value) -> CmdResult {
    match nonnull(args, "window") {
        Some(raw) => request_window(session, raw)?,
        None => {
            if let Some(raw) = nonnull(args, "id") {
                let Some(id) = raw.as_u64() else { return Err(CmdError::Params("Supply the `id` of an open document.".into())) };
                session.activate(id)?;
            }
        }
    }
    Ok(json!({"documents":session.documents()}))
}

fn request_window(session: &mut Session, raw: &Value) -> Result<(), CmdError> {
    let Some(id) = raw.as_u64() else { return Err(CmdError::Params("Identify an open window in `window`.".into())) };
    let state = &session.windows;
    if state.available && !state.current.into_iter().chain(state.others.iter().map(|w| w.id())).any(|n| n == id) {
        return Err(CmdError::Params(format!("Window {id} is not open.")));
    }
    session.push_ui_request(json!({"windows":"switchWindow","window":id}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::Document;

    #[test]
    fn undrained_window_requests_stay_bounded() {
        let mut editor = Session::new(Document::new());
        editor.windows.available = true;
        for _ in 0..4096 {
            arrange(&mut editor, &Value::Null).unwrap();
        }
        assert!(editor.ui_requests.len() < 4096);
        assert_eq!(editor.ui_requests.last(), Some(&json!({"windows": "arrange"})));
    }
}
