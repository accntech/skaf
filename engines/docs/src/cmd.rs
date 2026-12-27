//! Command families, public editing helpers and parameter conversions.
use crate::{CmdError, CmdResult, Registry, Session};
use document::{CharProps, Document, Paragraph, Path, Pos, StoryRef};
use serde::Deserialize;
use serde_json::{Value, json};

mod calendar;
mod input;
mod replacement;
#[cfg(test)]
pub use calendar::{TEST_NOW, TEST_ZONE};
pub use calendar::{
    civil_from_days, iso_from_unix_secs, local_civil, local_now, local_offset_secs, now_iso, now_unix, saved_iso, source_date_epoch_problem,
};
pub(crate) use input::{InsertEffect, paste_text_in, paste_text_spaced, type_text_effect};
pub use input::{leave_list, paste_text, split_para, type_page_break, type_text, type_text_with_lang};
pub(crate) use replacement::{
    SelectionDelete, anchored_text_boxes_before_delete, delete_selection_effect, repair_deleted_text_boxes, track_delete, track_delete_as,
};
pub use replacement::{delete_selection, has_next_para, join_next_para, made_revision, new_revision, remove_empty_para};

// Helpers without command registrations.
pub mod accessibility;
pub mod find_pattern;
pub mod fmt_revisions;
pub mod ink_shape;
pub mod moves;
pub mod paste_cells;
pub mod table_formula;

// Use the same ordered labels for command validation and registry help.
macro_rules! choice_parameter {
    ($vis:vis $choices:ident, $params:ident; $first:literal $(, $label:literal)+; $before:literal; $($after:literal),+ $(,)?) => {
        $vis const $choices: [&str; [$first, $($label),+].len()] = [$first, $($label),+];
        const $params: &str = concat!($before, $first, $("|", $label,)+ $($after),+);
    };
}
pub(crate) use choice_parameter;

// Registry order is observable by command browsers. Keep declarations next
// to registration so a new family cannot silently omit its commands.
macro_rules! families {
    ($($group:ident),+ $(,)?)=>{
        $(pub mod $group;)+
        pub fn registry()->Registry{
            let mut entries=Vec::with_capacity(1024);
            $(entries.extend($group::specs());)+
            Registry::new(entries)
        }
    }
}
families! {
    text,caret,column,edit,paste,
    format,font,phonetic,para,lists,inspector,
    view,md_source,outline,insert,equation,page,
    table,table_style,table_draw,table_resize,table_mouse,
    review,file,options,packs,design,defaults,
    references,fields,mailings,citations,index,
    objects,shape_fill,smart_art,chart,draw,canvas,wordart,connectors,
    tools,templates,user_templates,protect,speech,controls,
}

pub const fn mac_or(apple: &'static str, otherwise: &'static str) -> &'static str {
    match cfg!(target_os = "macos") {
        true => apple,
        false => otherwise,
    }
}
pub const fn non_mac(binding: &'static str) -> &'static str {
    mac_or("", binding)
}

pub fn parse_pos(args: &Value) -> Option<Pos> {
    // Deserialize directly from the borrowed value. Unknown parameters can
    // include large arrays that do not belong to the position.
    Pos::deserialize(args).ok().or_else(|| {
        let index = u32::try_from(args.get("block")?.as_u64()?).ok()?;
        let offset = usize::try_from(args.get("off").and_then(Value::as_u64).unwrap_or_default()).ok()?;
        Some(Pos::body(index as usize, offset))
    })
}
pub fn pos_json(point: &Pos) -> Value {
    let story = match point.story.0 {
        None => Value::String("body".into()),
        Some(part) => json!({"part": part}),
    };
    json!({"story": story, "path": point.path.0, "off": point.off})
}
pub fn sel_result(editor: &Session) -> CmdResult {
    let selection = &editor.sel;
    Ok(json!({"focus":pos_json(&selection.drag.end),"anchor":pos_json(&selection.drag.start)}))
}
pub fn selected_paths(editor: &Session) -> Vec<Path> {
    if (editor.cell_range().is_some() || editor.has_style_selection())
        && let Some(parts) = editor.column_segments()
    {
        let mut paths: Vec<_> = parts.iter().map(|pair| pair.0.path.clone()).collect();
        paths.dedup();
        return paths;
    }
    let (first, last) = editor.sel.ordered();
    editor.doc.para_paths_in(&first, &last)
}

pub fn story_param(editor: &Session, values: &Value) -> StoryRef {
    match values.get("story") {
        Some(encoded) => StoryRef::deserialize(encoded).unwrap_or_else(|_| editor.story()),
        None => editor.story(),
    }
}
pub fn para_lang(doc: &Document, line: &Paragraph) -> Option<String> {
    doc.styles.language_of(line.props.style.as_deref(), line.props_of_char(0)).map(str::to_owned)
}
pub fn doc_lang(doc: &Document) -> Option<String> {
    doc.styles.language_of(None, &CharProps::default()).map(str::to_owned)
}
pub fn default_lang(editor: &Session) -> Option<String> {
    let plain = CharProps::default();
    editor.doc.styles.language_of(None, &plain).or(editor.editing_lang.as_deref()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use document::{
        InlineObject,
        connector::ShapeExtra,
        para::{Float, ShapeKind},
    };

    /// Build drawings for tests that exercise anchors and routing without a
    /// dependency on the drawing command's default appearance.
    pub(super) fn fixture_shape(kind: ShapeKind, [w, h]: [f32; 2], float: Float, story: Option<u32>, extra: ShapeExtra) -> InlineObject {
        InlineObject::Shape {
            kind,
            story,
            float,
            w,
            h,
            extra,
            fill: None,
            stroke: None,
            stroke_width: f32::from(story.is_none()),
            effects: Default::default(),
            freeform: None,
        }
    }

    #[test]
    fn position_shorthand_cannot_wrap_to_an_existing_block() {
        assert_eq!(parse_pos(&json!({"block":4294967296u64,"off":0})), None);
        let point = Pos::body(7, 13);
        assert_eq!(parse_pos(&json!({"block":7,"off":13})), Some(point.clone()));
        assert_eq!(parse_pos(&pos_json(&point)), Some(point));
    }
}
