use crate::{CmdError, CmdResult, Session, p};
use serde_json::{Value, json};
use skaf_docs_layout::display::{BalloonMode, ChangeBar, CommentDisplay, DeleteMark, InsertMark, MarkupOptions};
use skaf_docs_model::Rgb;

fn decode<T>(args: &Value, name: &str, convert: impl FnOnce(&str) -> Option<T>, error: &'static str) -> Result<Option<T>, CmdError> {
    p::str(args, name).map(|raw| convert(raw).ok_or_else(|| CmdError::Params(error.into()))).transpose()
}

fn color(args: &Value, name: &str, automatic: &str, current: Option<Rgb>) -> Result<Option<Rgb>, CmdError> {
    match p::str(args, name) {
        Some(value) if value == automatic => Ok(None),
        Some(value) => Rgb::parse(value).map(Some).ok_or_else(|| CmdError::Params(format!("`{name}`: \"{automatic}\" or RRGGBB"))),
        None => Ok(current),
    }
}

macro_rules! preference_fields {
    ($action:ident, $options:ident) => {
        $action!($options,
            flags {
                "comments" => comments, "ink" => ink, "insertionsDeletions" => insertions_deletions,
                "formatting" => formatting, "trackFormatting" => track_formatting,
            }
            choices {
                "balloons" => balloons: BalloonMode, "`balloons`: revisions|inline|commentsAndFormatting";
                "commentDisplay" => comment_display: CommentDisplay, "`commentDisplay`: margin|selected";
                "insertMark" => addition.mark: InsertMark, "unknown `insertMark`";
                "deleteMark" => deletion.mark: DeleteMark, "unknown `deleteMark`";
                "moveFromMark" => departure.mark: DeleteMark, "unknown `moveFromMark`";
                "moveToMark" => arrival.mark: InsertMark, "unknown `moveToMark`";
                "changedLines" => changed_lines: ChangeBar, "unknown `changedLines`";
            }
            colors {
                "insertColor" => addition.color, "byAuthor";
                "deleteColor" => deletion.color, "byAuthor";
                "changedLinesColor" => changed_lines_color, "auto";
                "moveFromColor" => departure.color, "byAuthor";
                "moveToColor" => arrival.color, "byAuthor";
            }
        )
    };
}

fn parse(args: &Value, options: &mut MarkupOptions) -> Result<(), CmdError> {
    macro_rules! read {
        ($dst:ident,
            flags { $($flag:literal => $toggle:ident,)* }
            choices { $($key:literal => $field:ident $(.$member:ident)?: $kind:ident, $error:literal;)* }
            colors { $($rgb:literal => $slot:ident $(.$component:ident)?, $fallback:literal;)* }
        ) => {
            $(if let Some(setting) = p::bool(args, $flag) { $dst.$toggle = setting; })*
            $(if let Some(setting) = decode(args, $key, $kind::parse, $error)? { $dst.$field $(.$member)? = setting; })*
            $($dst.$slot $(.$component)? = color(args, $rgb, $fallback, $dst.$slot $(.$component)?)?;)*
        };
    }
    preference_fields!(read, options);
    Ok(())
}

pub fn tracking_json(options: &MarkupOptions) -> Value {
    fn hex(color: Option<Rgb>, fallback: &'static str) -> String {
        color.map_or_else(|| fallback.into(), |rgb| rgb.hex())
    }
    macro_rules! write {
        ($src:ident,
            flags { $($flag:literal => $toggle:ident,)* }
            choices { $($key:literal => $field:ident $(.$member:ident)?: $kind:ident, $error:literal;)* }
            colors { $($rgb:literal => $slot:ident $(.$component:ident)?, $fallback:literal;)* }
        ) => {
            json!({
                $($flag: $src.$toggle,)*
                $($key: $src.$field $(.$member)?.name(),)*
                $($rgb: hex($src.$slot $(.$component)?, $fallback),)*
            })
        };
    }
    preference_fields!(write, options)
}

pub(super) fn update(editor: &mut Session, args: &Value) -> CmdResult {
    let mut display = editor.prefs.markup.clone();
    parse(args, &mut display)?;

    // Document-wide move tracking has a history entry. Presentation options
    // do not and may still be read or set while a document is restricted.
    if let Some(track_moves) = p::bool(args, "trackMoves").filter(|&value| value != editor.doc.settings.track_moves) {
        if crate::cmd::protect::check_before(editor, "review.trackingOptions", &json!({}))? {
            return Err(CmdError::Disabled("To change move tracking, first stop protection for the document.".into()));
        }
        editor.checkpoint("Track Changes Options");
        editor.doc.settings.track_moves = track_moves;
        editor.touch();
    }
    if editor.prefs.markup != display {
        editor.prefs.markup = display;
        editor.relayout();
    }
    let mut response = tracking_json(&editor.prefs.markup);
    response["trackMoves"] = Value::Bool(editor.doc.settings.track_moves);
    Ok(response)
}
