//! Edit the model behind an editable diagram and regenerate its drawing.
use std::{
    io::{self, Write},
    sync::Arc,
};

use serde_json::{Value, json};
use skaf_docs_model::{
    graphic::{Graphic, GraphicKind},
    para::{Float, InlineObject},
    props::Rgb,
    smart_art::{MAX_ITEMS, MAX_LEVEL, MAX_TEXT, SmartArtColors, SmartArtItem, SmartArtLayout, SmartArtSpec, clean_text},
};

use super::{delete_selection, objects::selected};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};

pub const DEFAULT_W: f32 = 432.;
pub const DEFAULT_H: f32 = 252.;

const LAYOUTS: &str = "basicList|process|cycle|hierarchy|pyramid|radial|matrix|venn";
const COLORS: &str = "accent1|accent2|accent3|accent4|accent5|accent6|colorful";
const ITEMS: &str = r#"[string | {"text": string, "level"?: 0-7, "color"?: RRGGBB}] (leading tabs set the level on strings)"#;
const NO_DIAGRAM: &str = "select a diagram first";

pub fn specs() -> Vec<CommandSpec> {
    [
        CommandSpec::new("insert.smartArt", "Diagram", "Insert › Illustrations", insert)
            .params(r#"{"layout"?: layout ID, "items"?: [string | {"text": string, "level"?: 0-7, "color"?: RRGGBB}], "colors"?: "accent1…accent6|colorful", "width"?: pt, "height"?: pt} (omitting items uses the layout’s example)"#),
        CommandSpec::new("smartArt.items", "Edit Items", "SmartArt Design › Create Graphic", replace_items)
            .params(r#"{"items": [string | {"text": string, "level"?: 0-7, "color"?: RRGGBB}]} (sets the entire outline)"#).when(has_smart_art),
        CommandSpec::new("smartArt.textPane", "Edit diagram text", "SmartArt Design › Create Graphic", text_pane)
            .params(r#"{"value"?: bool} (omit the value to toggle the pane)"#).pure(),
        CommandSpec::new("smartArt.addShape", "Add diagram node", "SmartArt Design › Create Graphic", add_item)
            .params(r#"{"after"?: item index, "text"?: string, "below"?: bool} (by default adds a sibling after the last item; below adds a child)"#).when(has_smart_art),
        CommandSpec::new("smartArt.promote", "Lift diagram node", "SmartArt Design › Create Graphic", promote)
            .params(r#"{"index"?: item index} (moves the selected branch one level up; defaults to the final item)"#).when(has_smart_art),
        CommandSpec::new("smartArt.demote", "Nest diagram node", "SmartArt Design › Create Graphic", demote)
            .params(r#"{"index"?: item index} (moves the selected branch one level down; defaults to the final item)"#).when(has_smart_art),
        CommandSpec::new("smartArt.layout", "Change Layout", "SmartArt Design › Layouts", change_layout)
            .params(r#"Choose the diagram "layout" from basicList, process, cycle, hierarchy, pyramid, radial, matrix and venn."#).when(has_smart_art),
        CommandSpec::new("smartArt.colors", "Change diagram palette", "SmartArt Design › Diagram Styles", change_colors)
            .params(r#"{"variant": "accent1|accent2|accent3|accent4|accent5|accent6|colorful"} (applies the palette to every item)"#).when(has_smart_art),
        CommandSpec::new("smartArt.itemColor", "Item Color", "SmartArt Design › Diagram Styles", change_item_color)
            .params(r#"{"index"?: item index, "color"?: RRGGBB | null} (omitting color restores the palette color)"#).when(has_smart_art),
        CommandSpec::new("smartArt.reset", "Restore diagram layout", "SmartArt Design › Reset", |editor, _| set_colors(editor, SmartArtColors::default()))
            .params("{} (restores default colors and keeps the layout and outline)").when(has_smart_art),
    ].into()
}

fn current_diagram(editor: &Session) -> Option<(skaf_docs_model::Pos, f32, f32, Arc<Graphic>)> {
    let (position, InlineObject::Graphic { w, h, graphic, .. }) = selected(editor)? else { return None };
    Some((position, w, h, graphic))
}

pub fn selected_smart_art(editor: &Session) -> Option<Arc<SmartArtSpec>> {
    current_diagram(editor)?.3.smart_art.clone()
}

fn has_smart_art(editor: &Session) -> Option<&'static str> {
    let Some((_, _, _, drawing)) = current_diagram(editor) else { return Some(NO_DIAGRAM) };
    if drawing.smart_art.is_some() {
        None
    } else if drawing.kind == GraphicKind::Diagram {
        Some("this diagram was made in another program: Skaf Docs shows it but can't edit it")
    } else {
        Some(NO_DIAGRAM)
    }
}

/// Render the bounded model at the object's current dimensions.
pub fn smart_art_graphic(mut spec: SmartArtSpec, theme: &[Rgb], w: f32, h: f32) -> Graphic {
    spec.sanitize();
    render_smart_art(Arc::new(spec), theme, w, h)
}

fn render_smart_art(spec: Arc<SmartArtSpec>, theme: &[Rgb], w: f32, h: f32) -> Graphic {
    Graphic {
        items: skaf_docs_docx::smart_art_items(&spec, theme, w, h),
        kind: GraphicKind::Diagram,
        w,
        h,
        source: None,
        chart: None,
        smart_art: Some(spec),
    }
}

pub fn redraw(object: &mut InlineObject, theme: &[Rgb]) {
    let InlineObject::Graphic { w, h, graphic, .. } = object else { return };
    if let Some(owned) = Arc::get_mut(graphic) {
        let Some(mut model) = owned.smart_art.take() else { return };
        Arc::make_mut(&mut model).sanitize();
        *owned = render_smart_art(model, theme, *w, *h);
    } else if let Some(model) = &graphic.smart_art {
        *graphic = Arc::new(smart_art_graphic((**model).clone(), theme, *w, *h));
    }
}

fn option<T>(value: Option<&Value>, key: &str, allowed: &str, parse: impl FnOnce(&str) -> Option<T>, kind: &str) -> Result<Option<T>, CmdError> {
    let Some(value) = value.filter(|value| !value.is_null()) else { return Ok(None) };
    let id = value.as_str().ok_or_else(|| CmdError::Params(format!("`{key}`: {allowed}")))?;
    parse(id).map(Some).ok_or_else(|| CmdError::Params(format!("unknown {kind} `{}`: {allowed}", clean_text(id))))
}

fn layout(args: &Value) -> Result<Option<SmartArtLayout>, CmdError> {
    option(args.get("layout"), "layout", LAYOUTS, SmartArtLayout::from_id, "layout")
}

fn colors(args: &Value) -> Result<Option<SmartArtColors>, CmdError> {
    option(args.get("variant").or_else(|| args.get("colors")), "variant", COLORS, SmartArtColors::from_id, "colours")
}

fn index(args: &Value, key: &str) -> Result<Option<usize>, CmdError> {
    let Some(value) = args.get(key).filter(|value| !value.is_null()) else { return Ok(None) };
    value
        .as_u64()
        .map(|index| Some(usize::try_from(index).unwrap_or(usize::MAX)))
        .ok_or_else(|| CmdError::Params(format!("`{key}`: an item index (0 is the first)")))
}

fn chosen_item(spec: &SmartArtSpec, index: Option<usize>) -> Result<usize, CmdError> {
    let count = spec.items.len();
    let Some(last) = count.checked_sub(1) else { return Err(CmdError::Failed("Add at least one entry to the graphic.".into())) };
    let index = index.unwrap_or(last);
    (index < count).then_some(index).ok_or_else(|| CmdError::Params(format!("no item {index}: the graphic has {count} items")))
}

fn item_color(value: Option<&Value>) -> Result<Option<Rgb>, CmdError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Rgb::parse(value).map(Some).ok_or_else(|| CmdError::Params("Give `color` in RRGGBB form.".into())),
        Some(_) => Err(CmdError::Params("Set `color` to an RRGGBB value or null.".into())),
    }
}

/// Keep the historical JSON-to-label conversion bounded even for large values.
fn item_json_text(value: &Value) -> String {
    struct Prefix(Vec<u8>);
    impl Write for Prefix {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let room = MAX_TEXT * 4 - self.0.len();
            let amount = room.min(bytes.len());
            if amount == 0 && !bytes.is_empty() {
                return Err(io::Error::other("diagram label is full"));
            }
            self.0.extend_from_slice(&bytes[..amount]);
            Ok(amount)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut output = Prefix(Vec::new());
    let _ = serde_json::to_writer(&mut output, value);
    let valid =
        std::str::from_utf8(&output.0).map_or_else(|error| std::str::from_utf8(&output.0[..error.valid_up_to()]).unwrap_or_default(), |text| text);
    clean_text(valid)
}

fn parse_items(input: &Value) -> Result<Vec<SmartArtItem>, CmdError> {
    let invalid = || CmdError::Params(format!("Supply the diagram entries using {ITEMS}."));
    let entries = input.as_array().ok_or_else(invalid)?;
    if entries.is_empty() {
        return Err(CmdError::Params("Put one or more entries in `items`.".into()));
    }
    entries
        .iter()
        .take(MAX_ITEMS)
        .map(|entry| {
            if let Some(text) = entry.as_str() {
                let tabs = text.as_bytes().iter().take(usize::from(MAX_LEVEL)).take_while(|&&byte| byte == b'\t').count();
                return Ok(SmartArtItem::new(clean_text(text), tabs as u8));
            }
            if !entry.is_object() {
                return Err(invalid());
            }
            let text = match entry.get("text") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(text)) => clean_text(text),
                Some(other) => item_json_text(other),
            };
            let depth = p::u64(entry, "level").unwrap_or(0).min(u64::from(MAX_LEVEL));
            let mut item = SmartArtItem::new(text, depth as u8);
            item.color = item_color(entry.get("color"))?;
            Ok(item)
        })
        .collect()
}

fn insert(editor: &mut Session, args: &Value) -> CmdResult {
    let chosen = layout(args)?.unwrap_or_default();
    let mut model = match args.get("items").filter(|items| !items.is_null()) {
        Some(items) => SmartArtSpec { design: From::from((chosen, SmartArtColors::default())), items: parse_items(items)? },
        None => SmartArtSpec::sample(chosen),
    };
    if let Some(palette) = colors(args)? {
        model.design.colors = palette;
    }
    let section = editor.doc.body.iter().find_map(|block| block.as_para()?.section.as_deref()).unwrap_or(&editor.doc.last_section);
    let width = p::f32(args, "width").unwrap_or(DEFAULT_W).clamp(36., 2000.).min(section.text_width().max(36.));
    let height = p::f32(args, "height").unwrap_or(DEFAULT_H).clamp(36., 2000.);
    let diagram = smart_art_graphic(model, &editor.doc.settings.theme_colors, width, height);
    let reply = json!({"smartArt": diagram.smart_art.as_deref(), "width": width, "height": height});
    let format = editor.typing_props();
    let anchor = delete_selection(editor)?;
    let drawing = InlineObject::Graphic { w: width, h: height, float: Float::default(), alt: String::new(), graphic: Arc::new(diagram) };
    let focus = editor.doc.insert_object(&anchor, drawing, &format)?;
    editor.sel = Selection::new(anchor, focus);
    Ok(reply)
}

fn edit(editor: &mut Session, action: impl FnOnce(&mut SmartArtSpec) -> Result<(), CmdError>) -> CmdResult {
    let Some((pos, w, h, drawing)) = current_diagram(editor) else { return Err(CmdError::Disabled(NO_DIAGRAM.into())) };
    let Some(mut model) = drawing.smart_art.clone() else { return Err(CmdError::Disabled("Select an editable diagram.".into())) };
    drop(drawing);
    let spec = Arc::make_mut(&mut model);
    action(spec)?;
    spec.sanitize();
    let result = json!({"smartArt":spec});
    let graphic = render_smart_art(model, &editor.doc.settings.theme_colors, w, h);
    let line = editor.doc.para_mut(pos.story, &pos.path)?;
    let Some(InlineObject::Graphic { graphic: slot, .. }) = line.object_at_mut(pos.off) else { return Err(CmdError::Disabled(NO_DIAGRAM.into())) };
    *slot = Arc::new(graphic);
    line.touch();
    Ok(result)
}

fn replace_items(editor: &mut Session, args: &Value) -> CmdResult {
    let items = parse_items(args.get("items").ok_or_else(|| CmdError::Params(format!("Supply `items` using {ITEMS}.")))?)?;
    edit(editor, |spec| {
        spec.items = items;
        Ok(())
    })
}

fn text_pane(editor: &mut Session, args: &Value) -> CmdResult {
    editor.view.smart_art_pane = p::bool(args, "value").unwrap_or(!editor.view.smart_art_pane);
    Ok(json!({"value": editor.view.smart_art_pane}))
}

fn add_item(editor: &mut Session, args: &Value) -> CmdResult {
    let after = index(args, "after")?;
    let text = p::str(args, "text").map(clean_text).unwrap_or_default();
    let child = p::bool(args, "below").unwrap_or(false);
    edit(editor, |spec| {
        if spec.items.len() >= MAX_ITEMS {
            return Err(CmdError::Failed(format!("Limit the diagram to {MAX_ITEMS} entries.")));
        }
        let (offset, depth) = match spec.items.len().checked_sub(1) {
            Some(last) => {
                let base = after.unwrap_or(last).min(last);
                let level = spec.items[base].level;
                if child { (base + 1, level.saturating_add(1).min(MAX_LEVEL)) } else { (spec.descendants(base).end, level) }
            }
            None => (0, 0),
        };
        spec.items.insert(offset, SmartArtItem::new(text, depth));
        Ok(())
    })
}

fn promote(editor: &mut Session, args: &Value) -> CmdResult {
    let index = index(args, "index")?;
    edit(editor, |spec| {
        let start = chosen_item(spec, index)?;
        if spec.items[start].level == 0 {
            return Err(CmdError::Failed("Select an item below the top level.".into()));
        }
        let end = spec.descendants(start).end;
        for item in &mut spec.items[start..end] {
            item.level = item.level.saturating_sub(1);
        }
        Ok(())
    })
}

fn demote(editor: &mut Session, args: &Value) -> CmdResult {
    let index = index(args, "index")?;
    edit(editor, |spec| {
        let start = chosen_item(spec, index)?;
        let end = spec.descendants(start).end;
        let level = spec.items[start].level;
        let has_sibling = start > 0 && spec.items[start - 1].level >= level;
        if !has_sibling || spec.items[start..end].iter().any(|item| item.level >= MAX_LEVEL) {
            return Err(CmdError::Failed("To lower this item, place a peer before it at the same level.".into()));
        }
        for item in &mut spec.items[start..end] {
            item.level += 1;
        }
        Ok(())
    })
}

fn change_layout(editor: &mut Session, args: &Value) -> CmdResult {
    let layout = layout(args)?.ok_or_else(|| CmdError::Params(format!("Provide a `layout` from {LAYOUTS}.")))?;
    edit(editor, |spec| {
        spec.design.layout = layout;
        Ok(())
    })
}

fn set_colors(editor: &mut Session, palette: SmartArtColors) -> CmdResult {
    edit(editor, |spec| {
        spec.design.colors = palette;
        spec.clear_custom_colors();
        Ok(())
    })
}

fn change_colors(editor: &mut Session, args: &Value) -> CmdResult {
    let palette = colors(args)?.ok_or_else(|| CmdError::Params(format!("Provide a `variant` from {COLORS}.")))?;
    set_colors(editor, palette)
}

fn change_item_color(editor: &mut Session, args: &Value) -> CmdResult {
    let index = index(args, "index")?;
    let color = item_color(args.get("color"))?;
    edit(editor, |spec| {
        let index = chosen_item(spec, index)?;
        if spec.style_accent(index).is_none() {
            return Err(CmdError::Failed("Format the parent shape. This item appears as text inside it.".into()));
        }
        spec.items[index].color = color;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_from_json_keep_the_same_prefix_across_utf8_boundaries() {
        let input = json!({"label": "𐐀é好".repeat(500)});
        let expected = clean_text(&input.to_string());
        assert_eq!(item_json_text(&input), expected);
        assert_eq!(expected.chars().count(), MAX_TEXT);
    }
}
