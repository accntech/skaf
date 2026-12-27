//! Review commands use the same selection and command state as the desktop editor.
use super::{fmt_revisions, pos_json, sel_result};
use crate::{CmdError, CmdResult, CommandSpec, Selection, Session, p};
use document::{Pos, StoryRef};
use serde_json::{Value, json};
mod changes;
mod comments;
pub mod proofing;

pub(crate) use changes::ReviewTarget;
pub use changes::{
    ChangeSummary, DELETION_TEXT_CHARS, DeletionBalloon, change_summary, deletion_balloons, format_changes, has_deletions, has_format_changes,
    inline_change_at, local_display_date, move_changes, tracking_json,
};
pub(super) use comments::remove_anchors;
pub use comments::{comment_anchor_ranges, comment_list, comment_range_at_caret, discussion_root, resolve_comment_target};
pub use proofing::thesaurus_word;

type Action = fn(&mut Session, &Value) -> CmdResult;
const DISCUSS: &str = "Review › Comments";
const TRACK: &str = "Review › Tracking";
const DECIDE: &str = "Review › Changes";
const PROOF: &str = "Review › Proofing";
const TOGGLE: &str = r#"{"value"?: bool (toggle when absent)}"#;
const STOP: &str = r#"{"stopTracking"?: bool (disable tracking when finished)}"#;
const ADVANCE: &str = r#"{"next"?: bool (advance to the following revision)}"#;
const TRACKING_OPTIONS: &str = r#"{"comments"?: bool, "ink"?: bool, "insertionsDeletions"?: bool, "formatting"?: bool, "balloons"?: "revisions|inline|commentsAndFormatting", "commentDisplay"?: "margin|selected", "insertMark"?: "underline|doubleUnderline|bold|italic|strikethrough|colorOnly|none", "insertColor"?: "byAuthor" | "RRGGBB", "deleteMark"?: "strikethrough|doubleStrikethrough|hidden|caret|hash|underline|doubleUnderline|bold|italic|colorOnly|none", "deleteColor"?: "byAuthor" | "RRGGBB", "changedLines"?: "outside|left|right|none", "changedLinesColor"?: "auto" | "RRGGBB", "trackFormatting"?: bool, "moveFromMark"?: (choose a deleteMark option. Set none for uncolored plain text), "moveFromColor"?: "byAuthor" | "RRGGBB", "moveToMark"?: (choose an insertMark option. Set none for uncolored plain text), "moveToColor"?: "byAuthor" | "RRGGBB", "trackMoves"?: bool (turn off to record a cut followed by a paste as separate deletion and insertion revisions)} → the options (send an empty object to inspect the settings)"#;

fn toggle(args: &Value, flag: &mut bool) -> Value {
    *flag = p::bool(args, "value").unwrap_or(!*flag);
    json!({"value":*flag})
}

fn display(s: &mut Session, args: &Value) -> CmdResult {
    let visible = match p::str(args, "value") {
        Some("original" | "noMarkup") => false,
        Some(_) => true,
        None => !s.view.show_markup,
    };
    s.view.show_markup = visible;
    s.relayout();
    Ok(json!({"showMarkup":visible}))
}

fn word_action<const SAVE: bool>(s: &mut Session, args: &Value) -> CmdResult {
    let word = match p::str(args, "word") {
        Some(word) => word,
        None => {
            proofing::issue_at(s, &s.sel.drag.end).and_then(|(start, end, _)| s.doc.para_at(&start)?.text.get(start.off..end.off)).unwrap_or_default()
        }
    };
    if word.is_empty() {
        return Err(CmdError::Params("no word".into()));
    }
    if SAVE {
        if proof::custom_word(word).is_none() {
            let max = proof::MAX_CUSTOM_WORD_CHARS;
            return Err(CmdError::Params(format!("a single word of at most {max} characters")));
        }
        proof::add_word(word);
        s.persist_user_dictionary(&[]);
    } else if !word.trim().is_empty() {
        proof::ignore_word(word);
    }
    let result = json!({"added":word});
    s.relayout();
    Ok(result)
}

fn replace_issue(s: &mut Session, args: &Value) -> CmdResult {
    if args["displayedFinding"] == true {
        // A replay has no live sidebar finding whose identity can be validated.
        return Err(CmdError::Disabled("Select a current finding to apply this correction.".into()));
    }
    let replacement = p::req_str(args, "text")?;
    if let Some((anchor, focus, _)) = proofing::issue_at(s, &s.sel.drag.end) {
        s.sel = Selection::new(anchor, focus);
    }
    super::type_text(s, replacement)?;
    sel_result(s)
}

fn spelling_toggle(s: &mut Session, args: &Value) -> CmdResult {
    let result = toggle(args, &mut s.view.proofing);
    s.prefs.check_spelling = s.view.proofing;
    Ok(result)
}

fn decide<const ACCEPT: bool, const ALL: bool, const NEXT: bool>(s: &mut Session, args: &Value) -> CmdResult {
    if ALL {
        changes::resolve_all_then(s, args, ACCEPT)
    } else if NEXT {
        changes::resolve_sel_then(s, &json!({"next":true}), ACCEPT)
    } else {
        changes::resolve_sel_then(s, args, ACCEPT)
    }
}

pub fn specs() -> Vec<CommandSpec> {
    let group = |location: &'static str| move |id, label, run: Action| CommandSpec::new(id, label, location, run);
    let comment = group(DISCUSS);
    let tracking = group(TRACK);
    let change = group(DECIDE);
    let spelling = group(PROOF);
    vec![
        comment("review.newComment","Add comment",comments::new_comment)
            .params(r#"{"text": string}"#).key(super::mac_or("Mod+Alt+A / Mod+Alt+M","Mod+Alt+M")),
        comment("review.reply","Reply to comment",comments::reply).when(comments::comments_change)
            .params(r#"Give the parent comment "id" as a non-negative 32-bit JSON integer and put the reply in "text"."#),
        comment("review.editComment","Edit Comment",comments::edit_comment).when(comments::comments_change)
            .params(r#"{"id": non-negative 32-bit JSON integer, "text": string (limit of 10,000 paragraphs)}"#),
        comment("review.deleteComment","Remove comment",comments::delete_comment)
            .params(r#"{"id"?: non-negative 32-bit JSON integer (default to the insertion point), "all"?: bool (apply to all comments), "resolved"?: bool (override all and remove resolved discussions including replies)}"#),
        comment("review.resolveComment","Mark discussion resolved",comments::resolve_comment)
            .params(r#"{"id"?: non-negative 32-bit JSON integer (default to the insertion point), "value"?: bool (omit to toggle the whole thread)}"#),
        comment("review.nextComment","Next discussion",|s,_|comments::nav_comment(s,1)).pure(),
        comment("review.previousComment","Previous discussion",|s,_|comments::nav_comment(s,-1)).pure(),
        comment("review.comments","Browse comments",comments::list_comments).pure(),
        tracking("review.trackChanges","Record changes",|s,args|Ok(toggle(args,&mut s.doc.settings.track_changes))).key("Mod+Shift+E").params(TOGGLE),
        change("review.acceptAll","Accept All Changes",decide::<true,true,false>).params(STOP),
        change("review.rejectAll","Reject All Changes",decide::<false,true,false>).params(STOP),
        change("review.accept","Accept edit",decide::<true,false,false>).params(ADVANCE),
        change("review.reject","Reject edit",decide::<false,false,false>).params(ADVANCE),
        change("review.acceptAndNext","Accept and Move to Next",decide::<true,false,true>),
        change("review.rejectAndNext","Reject and Move to Next",decide::<false,false,true>),
        change("review.nextChange","Next revision",|s,_|changes::nav_change(s,1)).pure(),
        change("review.previousChange","Previous revision",|s,_|changes::nav_change(s,-1)).pure(),
        tracking("review.markup","Choose revision view",display).pure(),
        tracking("review.trackingOptions","Configure change tracking",changes::tracking_options).pure().params(TRACKING_OPTIONS),
        spelling("review.wordCount","Count words and characters",proofing::word_count).pure().key(super::non_mac("Mod+Shift+G")).params(r#"Set "includeTextBoxes" to true to count text inside boxes as well."#),
        tracking("review.changes","Browse edits",changes::list_changes).pure(),
        spelling("review.spelling","Check spelling",proofing::next_issue).pure().key("F7 / Alt+F7 / Mod+Alt+L").params(r#"{"wrap"?: bool (wrap by default. Set false to stop at this story’s end)}"#),
        spelling("review.issues","Proofing Issues",proofing::all_issues).pure(),
        spelling("review.suggestions","Suggestions",proofing::suggestions).pure().params(r#"{"pos"?: Pos}"#),
        spelling("review.addToDictionary","Add to Dictionary",word_action::<true>).pure(),
        spelling("review.ignoreAll","Ignore All",word_action::<false>).pure(),
        spelling("review.applySuggestion","Change",replace_issue).params(r#"{"text": string}"#),
        group("File › Options › Proofing")("review.proofing","Check Spelling While Typing",spelling_toggle).pure(),
        spelling("review.thesaurus","Find synonyms",proofing::thesaurus).pure().key("Shift+F7"),
    ]
}

#[cfg(test)]
mod tests;
