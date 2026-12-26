//! Read Aloud commands share the session player with the desktop UI.
use crate::{
    CmdError, CmdResult, CommandSpec, Selection, Session, p,
    speech::{self, State},
};
use serde_json::Value;
use skaf_docs_model::{Document, InlineObject, Pos, para::OBJ};

pub fn specs() -> Vec<CommandSpec> {
    let action = |id, title, handler| CommandSpec::new(id, title, "Review › Speech", handler).pure();
    vec![
        action("review.readAloud", "Listen to document", toggle)
            .key("Mod+Alt+Space")
            .params(r#"Use the optional boolean "skipCitations" to omit citations during playback."#),
        action("readAloud.playPause", "Play/Pause", resume),
        action("readAloud.next", "Next Sentence", |s, _| {
            s.read_aloud.skip(1);
            Ok(s.read_aloud.status())
        }),
        action("readAloud.previous", "Previous Sentence", |s, _| {
            s.read_aloud.skip(-1);
            Ok(s.read_aloud.status())
        }),
        action("readAloud.stop", "Stop Reading", |s, _| {
            s.read_aloud.stop();
            Ok(s.read_aloud.status())
        }),
        action("readAloud.speed", "Reading Speed", rate).params(r#"{"value": number (choose a factor from 0.5 to 3. Use 1 for normal speed)}"#),
        action("readAloud.skipCitations", "Skip Reading Citations and the Bibliography", citations).params(r#"{"value"?: bool}"#),
        action("readAloud.status", "Read Aloud Status", |s, _| Ok(s.read_aloud.status())),
        CommandSpec::new("caret.pastCitation", "Move Past Citation", "Citations › Citations", jump).pure(),
    ]
}

fn owns_queue(s: &Session) -> bool {
    s.read_aloud.document == Some(s.document_id())
}

fn resume(s: &mut Session, args: &Value) -> CmdResult {
    if owns_queue(s) && s.read_aloud.progress().1 != 0 {
        s.read_aloud.play_pause();
        Ok(s.read_aloud.status())
    } else {
        toggle(s, args)
    }
}

fn toggle(s: &mut Session, args: &Value) -> CmdResult {
    if let Some(skip) = p::bool(args, "skipCitations") {
        s.read_aloud.skip_citations = skip;
    }
    if owns_queue(s) && s.read_aloud.state() != State::Stopped {
        s.read_aloud.play_pause();
        return Ok(s.read_aloud.status());
    }

    let skip = s.read_aloud.skip_citations;
    let (first, last) = s.sel.ordered();
    let selected = first != last;
    let mut items = speech::sentences(&s.doc, &first, selected.then_some(&last), skip);
    if !selected && items.is_empty() {
        let top = s.doc.start_of(first.story);
        if top != first {
            items = speech::sentences(&s.doc, &top, None, skip);
        }
    }
    if items.is_empty() {
        return Err(CmdError::Failed("Add document text before starting Read Aloud.".into()));
    }
    s.read_aloud.document = Some(s.document_id());
    s.read_aloud.start(items);
    Ok(s.read_aloud.status())
}

fn rate(s: &mut Session, args: &Value) -> CmdResult {
    let speed = ["value", "rate"]
        .into_iter()
        .find_map(|key| p::f32(args, key))
        .ok_or_else(|| CmdError::Params("Supply `value` as a number from 0.5 to 3.".to_owned()))?;
    s.read_aloud.set_rate(speed);
    Ok(s.read_aloud.status())
}

fn citations(s: &mut Session, args: &Value) -> CmdResult {
    let prior = s.read_aloud.skip_citations;
    let skip = p::bool(args, "value").unwrap_or(!prior);
    s.read_aloud.skip_citations = skip;
    if prior != skip
        && owns_queue(s)
        && let Some(item) = s.read_aloud.current()
    {
        let paused = s.read_aloud.state() == State::Paused;
        let tail = speech::sentences(&s.doc, &item.start, None, skip);
        if !tail.is_empty() {
            s.read_aloud.start(tail);
            if paused {
                s.read_aloud.play_pause();
            }
        }
    }
    Ok(s.read_aloud.status())
}

// Complete fields arrive ordered by their opening marker. Visit inline
// fields alongside them without rescanning the text for each object.
fn next_group(doc: &Document, cursor: &Pos) -> Option<Pos> {
    let story = cursor.story;
    let mut pairs = doc.field_ranges(story).into_iter().peekable();
    let mut destination: Option<Pos> = None;
    for path in doc.para_paths(story) {
        let Some(para) = doc.para(story, &path) else { continue };
        if para.objects.is_empty() {
            continue;
        }
        for (off, item) in para.objects_with_offsets() {
            let mut end = match item {
                InlineObject::FieldStart { .. } => {
                    let Some(pair) = pairs.next_if(|pair| pair.start.path == path && pair.start.off == off) else { continue };
                    if !speech::is_citation_code(&pair.instr) {
                        continue;
                    }
                    pair.markers.end
                }
                InlineObject::Field { instr, .. } if speech::is_citation_code(instr) => Pos::new(story, path.clone(), off),
                _ => continue,
            };
            end.off = end.off.checked_add(OBJ.len_utf8())?;
            if &end <= cursor {
                continue;
            }
            if let Some(last) = destination.as_ref() {
                let joined = last.path == path
                    && para
                        .text
                        .get(last.off..off)
                        .is_some_and(|separator| separator.chars().all(|ch| ch.is_whitespace() || matches!(ch, ',' | ';')));
                if !joined {
                    return destination;
                }
            }
            destination = Some(end);
        }
    }
    destination
}

fn jump(s: &mut Session, _: &Value) -> CmdResult {
    let origin = std::cmp::max(&s.sel.drag.start, &s.sel.drag.end);
    let target = next_group(&s.doc, origin).ok_or_else(|| CmdError::Failed("Move the caret before the citation you want to reach.".to_owned()))?;
    s.goal_x.take();
    s.sel = Selection::caret(s.doc.clamp(&target));
    super::sel_result(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use skaf_docs_model::{CharProps, Paragraph, StoryRef, para_block};

    fn field(p: &mut Paragraph, code: &str) {
        p.push_object(InlineObject::FieldStart { instr: code.into(), dirty: false, locked: false }, &CharProps::default());
    }

    fn reference(p: &mut Paragraph, label: &str) {
        field(p, "ADDIN ZOTERO_ITEM CSL_CITATION {}");
        p.push_text(label, &CharProps::default());
        p.push_object(InlineObject::FieldEnd, &CharProps::default());
    }

    fn paper() -> Session {
        let style = CharProps::default();
        let mut main = Paragraph::with_text("Moss grows ", style.clone());
        reference(&mut main, "(Rao 2018)");
        main.push_text(". Seeds travel ", &style);
        reference(&mut main, "(Chen 2022, Fox 2023)");
        main.push_text(".", &style);
        let mut a = Paragraph::new();
        field(&mut a, "ADDIN ZOTERO_BIBL {} CSL_BIBLIOGRAPHY");
        a.push_text("Rao on moss.", &style);
        let mut b = Paragraph::with_text("Chen on seeds.", style.clone());
        b.push_object(InlineObject::FieldEnd, &style);
        let mut doc = Document::new();
        doc.body = [main, Paragraph::with_text("Sources", style), a, b].into_iter().map(para_block).collect();
        Session::new(doc)
    }

    fn command(s: &mut Session, name: &str) -> Value {
        s.run(name, &json!({})).unwrap()
    }

    #[test]
    fn listening_options_do_not_mutate_the_paper() {
        let mut s = paper();
        let content = s.doc.plain_text(StoryRef::Body);
        assert!(content.starts_with("Moss grows (Rao 2018). Seeds travel (Chen 2022, Fox 2023)."));
        let words = |s: &Session| {
            speech::sentences(&s.doc, &Pos::body(0, 0), None, s.read_aloud.skip_citations).into_iter().map(|chunk| chunk.text).collect::<Vec<_>>()
        };
        assert_eq!(words(&s), ["Moss grows.", "Seeds travel.", "Sources"]);
        command(&mut s, "readAloud.skipCitations");
        assert_eq!(words(&s), ["Moss grows (Rao 2018).", "Seeds travel (Chen 2022, Fox 2023).", "Sources", "Rao on moss.", "Chen on seeds."]);
        assert_eq!(s.doc.plain_text(StoryRef::Body), content);
    }

    #[test]
    fn controls_rebuild_from_current_sentence_and_keep_pause_state() {
        let mut s = paper();
        let first = command(&mut s, "review.readAloud");
        assert_eq!(first["state"], "playing");
        assert_eq!(first["count"], 3);
        assert_eq!(first["current"]["text"], "Moss grows.");
        assert_eq!(command(&mut s, "readAloud.next")["current"]["text"], "Seeds travel.");
        assert_eq!(command(&mut s, "readAloud.previous")["index"], 0);
        assert!(s.run("readAloud.speed", &Value::Null).is_err());
        for key in ["rate", "value"] {
            let reply = s.run("readAloud.speed", &json!({(key):1.5})).unwrap();
            assert_eq!(reply["rate"], 1.5);
        }
        assert_eq!(command(&mut s, "review.readAloud")["state"], "paused");
        assert_eq!(command(&mut s, "readAloud.playPause")["state"], "playing");
        command(&mut s, "readAloud.next");
        let all = s.run("readAloud.skipCitations", &json!({"value":false})).unwrap();
        assert_eq!(all["current"]["text"], "Seeds travel (Chen 2022, Fox 2023).");
        assert_eq!(all["count"], 4);
        command(&mut s, "readAloud.playPause");
        assert_eq!(command(&mut s, "readAloud.skipCitations")["state"], "paused");
        let stopped = command(&mut s, "readAloud.stop");
        assert_eq!(stopped["open"], false);
        assert_eq!(stopped["state"], "stopped");
        assert_eq!(s.read_aloud.state(), State::Stopped);
    }

    #[test]
    fn reverse_selection_is_a_hard_boundary_but_end_of_story_wraps() {
        let mut s = Session::new(Document::from_text("Red. Green. Blue."));
        s.sel = Selection::new(Pos::body(0, 11), Pos::body(0, 5));
        let one = command(&mut s, "review.readAloud");
        assert_eq!(one["count"], 1);
        assert_eq!(one["current"]["text"], "Green.");
        command(&mut s, "readAloud.stop");
        s.sel = Selection::caret(Pos::body(0, 17));
        assert_eq!(command(&mut s, "review.readAloud")["current"]["text"], "Red.");
        assert!(Session::new(Document::new()).run("review.readAloud", &Value::Null).is_err());
    }

    #[test]
    fn jump_handles_inside_and_multiline_citations() {
        let mut s = paper();
        s.sel = Selection::caret(Pos::body(0, 2));
        command(&mut s, "caret.pastCitation");
        let para = s.doc.para_at(&s.sel.drag.end).unwrap();
        assert!(para.text[s.sel.drag.end.off..].starts_with(". Seeds travel"));
        s.sel = Selection::caret(Pos::body(0, para.text.find("Fox").unwrap()));
        command(&mut s, "caret.pastCitation");
        assert_eq!(&s.doc.para_at(&s.sel.drag.end).unwrap().text[s.sel.drag.end.off..], ".");
        command(&mut s, "caret.pastCitation");
        assert_eq!(s.sel.drag.end.path, skaf_docs_model::Path::top(3));
        assert!(s.run("caret.pastCitation", &Value::Null).is_err());
    }

    #[test]
    fn runs_of_references_include_inline_and_complex_fields() {
        for separator in [" ", ", ", ";\t", ""] {
            let mut p = Paragraph::new();
            reference(&mut p, "(A)");
            p.push_text(separator, &CharProps::default());
            p.push_object(
                InlineObject::Field {
                    instr: "CITATION B".into(),
                    result: "(B)".into(),
                    locked: false,
                    dirty: false,
                    code: false,
                    form: String::new(),
                },
                &CharProps::default(),
            );
            let end = p.len();
            p.push_text(" after", &CharProps::default());
            let mut doc = Document::new();
            doc.body = vec![para_block(p)];
            assert_eq!(next_group(&doc, &Pos::body(0, 0)), Some(Pos::body(0, end)));
        }
    }
}
