//! Report formatting at the leading edge of a selection and reset one
//! level at a time. The pane and the command API use the same snapshot.
use super::{format, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};
use serde::{
    Serialize,
    de::{DeserializeOwned, value::MapDeserializer},
};
use serde_json::{Value, json};
use skaf_docs_model::props::{CharProps, ParaProps};

pub const LEVELS: [&str; 4] = ["paragraphStyle", "paragraphFormatting", "characterStyle", "characterFormatting"];
const PANE: &str = "Home › Styles › Style Inspector";

fn toggle(session: &mut Session, params: &Value) -> CmdResult {
    let show = p::bool(params, "value").unwrap_or(!session.view.style_inspector);
    session.view.style_inspector = show;
    let mut state = inspect(session);
    state["pane"] = Value::Bool(show);
    Ok(state)
}

pub fn specs() -> Vec<CommandSpec> {
    let open = CommandSpec::new("styles.inspector", "Inspect text styles", "Home › Styles", toggle)
        .key("Shift+F1")
        .params(r#"{"value"?: bool (control pane visibility)}"#)
        .pure();
    let snapshot = CommandSpec::new("styles.inspect", "Inspect Styles in the Selection", PANE, |session, _| Ok(inspect(session))).pure();
    let reset = CommandSpec::new("styles.inspectorClear", "Clear Formatting Level", PANE, clear)
        .params(r#"Choose the "level" to clear. Use paragraphStyle or paragraphFormatting for paragraphs and characterStyle or characterFormatting for text."#);
    vec![open, snapshot, reset]
}

// Evaluate each explicit property in isolation against the same inherited
// style. Compare the resolved types directly. Only the reported properties
// need a JSON representation, even when a style has many inherited fields.
fn overrides<T, R>(props: &T, resolve: impl Fn(T) -> R, excluded: &[&str]) -> Vec<Value>
where
    T: Default + Serialize + DeserializeOwned,
    R: PartialEq,
{
    let Ok(Value::Object(entries)) = serde_json::to_value(props) else { return vec![] };
    let mut base = None;
    entries
        .into_iter()
        .filter_map(|(name, value)| {
            if value.is_null() || excluded.contains(&name.as_str()) {
                return None;
            }
            let field = std::iter::once((name.as_str(), &value));
            let patch = T::deserialize(MapDeserializer::<_, serde_json::Error>::new(field)).ok()?;
            let inherited = base.get_or_insert_with(|| resolve(T::default()));
            if resolve(patch) == *inherited {
                return None;
            }
            Some(Value::Object([("prop".to_owned(), Value::String(name)), ("value".to_owned(), value)].into_iter().collect()))
        })
        .collect()
}

pub fn inspect(session: &Session) -> Value {
    let (start, end) = session.sel.ordered();
    let paragraph = session.doc.para_at(&start);
    let empty = ParaProps::default();
    let block = paragraph.map_or(&empty, |p| &p.props);
    let fallback;
    let character = match paragraph {
        Some(p) if start != end && start.off < p.len() => p.props_of_char(start.off),
        _ => {
            fallback = session.caret_props();
            &fallback
        }
    };
    let sheet = &session.doc.styles;
    let id = block.style.as_deref().unwrap_or("Normal");
    let name = |key: &str| sheet.get(key).map_or_else(|| key.to_owned(), |style| style.name.clone());
    let paragraph_changes = overrides(
        block,
        |mut fields| {
            fields.style = Some(id.into());
            sheet.resolve_para(&fields)
        },
        &["numbering", "fmtChange", "style", "numChange"],
    );
    let run_changes = overrides(
        character,
        |mut fields| {
            fields.style.clone_from(&character.style);
            sheet.resolve_char(Some(id), &fields)
        },
        &["link", "style", "lang", "rtl", "noProof", "ins", "del", "fmtChange"],
    );
    json!({
        "paragraph":{"style":id,"styleName":name(id),"direct":paragraph_changes},
        "character":{"style":character.style,"styleName":character.style.as_deref().map(name),"direct":run_changes}
    })
}

fn reset_run(props: &mut CharProps) {
    let previous = std::mem::take(props);
    // Preserve the editing history and the link target when clearing
    // visual overrides. Move owned strings and history without cloning.
    props.ins = previous.ins;
    props.del = previous.del;
    props.fmt_change = previous.fmt_change;
    props.rtl = previous.rtl;
    props.no_proof = previous.no_proof;
    props.lang = previous.lang;
    props.style = previous.style;
    props.link = previous.link;
    props.link_tooltip = previous.link_tooltip;
    props.link_location = previous.link_location;
    props.link_history = previous.link_history;
    props.link_target_frame = previous.link_target_frame;
}

fn reset_block(props: &mut ParaProps) {
    let previous = std::mem::take(props);
    props.style = previous.style;
    props.numbering = previous.numbering;
    props.num_change = previous.num_change;
    props.fmt_change = previous.fmt_change;
}

fn clear(session: &mut Session, params: &Value) -> CmdResult {
    let key = p::req_str(params, "level")?;
    let change: fn(&mut ParaProps) = match key {
        "characterFormatting" => return format::apply(session, &reset_run),
        "characterStyle" => return format::apply(session, &|run| run.style = None),
        "paragraphFormatting" => reset_block,
        "paragraphStyle" => |block| block.style = None,
        _ => return Err(CmdError::Params(format!("unknown level `{key}`; expected one of {}", LEVELS.join(", ")))),
    };
    let (from, to) = session.sel.ordered();
    session.doc.format_paragraphs(&from, &to, &change)?;
    sel_result(session)
}
