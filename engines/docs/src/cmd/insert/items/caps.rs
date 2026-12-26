use crate::{CmdError, CmdResult, Session, p};
use serde_json::Value;
use skaf_docs_model::{
    props::{CharProps, ParaProps},
    resolve::MAX_DROP_CAP_DISTANCE,
};

#[derive(Default)]
struct SelectionInfo {
    reason: Option<&'static str>,
    has_cap: bool,
}

impl SelectionInfo {
    fn get(session: &Session) -> Self {
        let mut state = Self::default();
        for path in crate::cmd::selected_paths(session) {
            let paragraph = session.doc.para(session.sel.drag.end.story, &path);
            state.has_cap |= paragraph.is_some_and(|p| p.props.drop_cap.is_some());
            if state.reason.is_none() {
                state.reason = if path.cell().is_some() {
                    Some("Add the drop cap to a paragraph outside a table.")
                } else {
                    match paragraph.and_then(|p| p.text.chars().next()) {
                        None => Some("the paragraph is empty"),
                        Some(first) if first.is_whitespace() => Some("Remove the initial space before adding a drop cap."),
                        _ => None,
                    }
                };
            }
            if state.has_cap && state.reason.is_some() {
                break;
            }
        }
        state
    }
}

pub(in crate::cmd::insert) fn drop_cap_off(session: &Session) -> Option<&'static str> {
    let info = SelectionInfo::get(session);
    info.reason.filter(|_| !info.has_cap)
}

enum DropCapEdit {
    Reset,
    Set { margin: bool, keep: bool, lines: Option<u8>, gap: Option<f32>, font: Option<Option<String>> },
}

impl DropCapEdit {
    fn decode(args: &Value) -> Self {
        let position = p::str(args, "position");
        let lines = args.get("lines").and_then(Value::as_f64).filter(|lines| lines.is_finite());
        if position == Some("none") || lines == Some(0.) {
            return Self::Reset;
        }
        let font =
            args.get("font").map(|value| value.as_str().map(str::trim).filter(|name| !name.is_empty()).map(|name| name.chars().take(64).collect()));
        Self::Set {
            margin: position == Some("margin"),
            keep: p::bool(args, "keep") == Some(true),
            lines: lines.map(|value| value.round().clamp(1., 10.) as u8),
            gap: p::f32(args, "distance").map(|n| n.clamp(0., MAX_DROP_CAP_DISTANCE)),
            font,
        }
    }

    fn apply(&self, props: &mut ParaProps) {
        let Self::Set { margin, keep, lines, gap, font } = self else {
            (props.drop_cap, props.drop_cap_margin, props.drop_cap_distance, props.drop_cap_font) = (None, None, None, None);
            return;
        };
        let preserve = *keep && props.drop_cap.is_some();
        let count = if preserve { lines.or(props.drop_cap) } else { *lines };
        let distance = if preserve { gap.or(props.drop_cap_distance) } else { *gap };
        props.drop_cap = Some(count.unwrap_or(3));
        props.drop_cap_margin = margin.then_some(true);
        props.drop_cap_distance = distance.filter(|gap| *gap > 0.);
        match font {
            Some(requested) => props.drop_cap_font.clone_from(requested),
            None if !preserve => props.drop_cap_font = None,
            None => {}
        }
    }
}

pub(in crate::cmd::insert) fn drop_cap(session: &mut Session, args: &Value) -> CmdResult {
    let edit = DropCapEdit::decode(args);
    if matches!(edit, DropCapEdit::Set { .. })
        && let Some(reason) = SelectionInfo::get(session).reason
    {
        return Err(CmdError::Failed(reason.into()));
    }
    crate::cmd::para::fmt(session, &|props| edit.apply(props))
}

#[derive(Clone, Debug, PartialEq)]
pub struct DropCapState<Font = String> {
    pub position: &'static str,
    pub lines: u8,
    pub distance: f32,
    pub fonts: ResolvedFonts<Font>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedFonts<Font> {
    pub font: Option<Font>,
    pub text_font: Font,
}

impl<Font> std::ops::Deref for DropCapState<Font> {
    type Target = ResolvedFonts<Font>;

    fn deref(&self) -> &Self::Target {
        &self.fonts
    }
}

impl<Font> DropCapState<Font> {
    fn resolved(position: &'static str, (lines, distance): (u8, f32), font: Option<Font>, text_font: Font) -> Self {
        Self { position, lines, distance, fonts: ResolvedFonts { font, text_font } }
    }
}

pub fn drop_cap_state(session: &Session) -> DropCapState {
    let paragraph = session.doc.para_at(&session.sel.drag.end);
    let default = ParaProps::default();
    let plain = CharProps::default();
    let props = paragraph.map_or(&default, |item| &item.props);
    let first = paragraph.map_or(&plain, |item| item.props_at(0));
    let text_font = session.doc.styles.resolve_char_in(props.style.as_deref(), None, first).font;
    let cap = session.doc.styles.resolve_para(props);
    let (position, lines, distance, font) = match (cap.drop_cap, cap.drop_cap_margin) {
        (0, _) => ("none", 3, 0., None),
        (n, true) => ("margin", n, cap.drop_cap_distance, cap.drop_cap_font),
        (n, false) => ("dropped", n, cap.drop_cap_distance, cap.drop_cap_font),
    };
    DropCapState::resolved(position, (lines, distance), font, text_font)
}
