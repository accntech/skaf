//! Text used by the status bar, clipboard, and selection statistics.
use super::super::Session;
use skaf_docs_model::{Pos, StoryRef};

impl Session {
    pub fn word_count(&self) -> usize {
        if !self.prefs.count_notes {
            return self.doc.story_word_count(StoryRef::Body);
        }
        self.doc.word_count_including_notes()
    }

    pub fn counted_stories(&self) -> Vec<StoryRef> {
        if !self.prefs.count_notes {
            return vec![StoryRef::Body];
        }
        self.doc.counted_stories()
    }

    pub fn counted_text(&self) -> String {
        if !self.prefs.count_notes {
            return self.doc.plain_text(StoryRef::Body);
        }
        let mut stories = self.doc.counted_stories().into_iter();
        let Some(first) = stories.next() else { return String::new() };
        let mut result = self.doc.plain_text(first);
        for story in stories {
            result.push('\n');
            result += &self.doc.plain_text(story);
        }
        result
    }

    fn selection_text(&self, shown: bool) -> String {
        let mut output = String::new();
        let append = |output: &mut String, start: &Pos, end: &Pos| {
            let (start, end) = (start.min(end), start.max(end));
            if start.story == end.story
                && start.path == end.path
                && let Some(para) = self.doc.para_at(start)
                && let Some(text) = para.text.get(start.off..end.off)
                && !text.contains(skaf_docs_model::para::OBJ)
                && (!shown
                    || !para
                        .run_ranges()
                        .skip_while(|(range, _)| range.end <= start.off)
                        .take_while(|(range, _)| range.start < end.off)
                        .any(|(_, props)| props.shown_font().is_some()))
            {
                output.push_str(text);
                return;
            }
            let fragment = self.doc.copy_range(start, end);
            output.push_str(&if shown { fragment.clipboard_text() } else { fragment.plain_text() });
        };
        match self.column_segments() {
            Some(ranges) => {
                // Borrow slice metadata, and preserve even its empty lines.
                for (position, (a, b)) in ranges.iter().enumerate() {
                    if position != 0 {
                        output.push('\n');
                    }
                    append(&mut output, a, b);
                }
            }
            None => append(&mut output, &self.sel.drag.start, &self.sel.drag.end),
        }
        output
    }

    pub fn selected_text(&self) -> String {
        self.selection_text(false)
    }

    pub fn selected_clipboard_text(&self) -> String {
        self.selection_text(true)
    }
}
