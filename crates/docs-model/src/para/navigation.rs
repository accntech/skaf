use super::{NBSP, Paragraph};

impl Paragraph {
    pub fn prev_boundary(&self, offset: usize) -> usize {
        let at = self.clamp(offset);
        crate::cluster::prev_cluster(&self.text, at)
    }

    pub fn next_boundary(&self, offset: usize) -> usize {
        let at = self.clamp(offset);
        crate::cluster::next_cluster(&self.text, at)
    }

    pub fn backspace_from(&self, offset: usize) -> usize {
        let at = self.clamp(offset);
        if let Some((start, last)) = self.text[..at].char_indices().next_back()
            && crate::cluster::backspaces_by_char(last)
        {
            return start;
        }
        crate::cluster::prev_cluster(&self.text, at)
    }

    pub fn word_start(&self, offset: usize) -> usize {
        let caret = Caret::new(self, offset);
        let ending_word = caret.left.trim_end_matches(|ch| !crate::bidi::is_word_char(ch));
        let width = ending_word.chars().rev().take_while(|&ch| crate::bidi::is_word_char(ch)).map(char::len_utf8).sum::<usize>();
        ending_word.len() - width
    }

    pub fn word_end(&self, offset: usize) -> usize {
        let caret = Caret::new(self, offset);
        let Some(head) = caret.right.chars().next() else { return caret.at };
        let spacing = |ch| matches!(ch, ' ' | NBSP);
        let remainder = if spacing(head) {
            caret.right
        } else {
            let tail = &caret.right[head.len_utf8()..];
            if head != '\'' && crate::bidi::is_word_char(head) { tail.trim_start_matches(crate::bidi::is_word_char) } else { tail }
        };
        self.len() - remainder.trim_start_matches(spacing).len()
    }

    pub fn word_at(&self, offset: usize) -> (usize, usize) {
        let caret = Caret::new(self, offset);
        let is_word = |ch| ch == '’' || crate::bidi::is_word_char(ch);
        let left = caret.left.trim_end_matches(is_word).len();
        let suffix = caret.right.trim_start_matches(is_word);
        let suffix = if left == caret.at && suffix.len() == caret.right.len() {
            suffix.chars().next().map_or(suffix, |ch| &suffix[ch.len_utf8()..])
        } else {
            suffix
        };
        (left, self.len() - suffix.trim_start_matches(' ').len())
    }

    pub fn sentence_at(&self, offset: usize) -> (usize, usize) {
        let Caret { left, right, at, .. } = Caret::new(self, offset);
        let stops = ['.', '!', '?'];
        // Ignore a candidate start after the caret. This also keeps a caret
        // in trailing spaces associated with the sentence before those spaces.
        let start = left
            .rmatch_indices(stops)
            .filter_map(|(offset, mark)| {
                let after = self.text[offset + mark.len()..].trim_start_matches(' ');
                (!after.is_empty()).then(|| self.len() - after.len())
            })
            .find(|&start| start <= at)
            .unwrap_or(0);
        let tail = if left.ends_with(stops) && right.starts_with(' ') {
            right
        } else if let Some((offset, mark)) = right.match_indices(stops).next() {
            &right[offset + mark.len()..]
        } else {
            ""
        };
        (start, self.len() - tail.trim_start_matches(' ').len())
    }
}

struct Caret<'a> {
    at: usize,
    left: &'a str,
    right: &'a str,
}

impl<'a> Caret<'a> {
    fn new(paragraph: &'a Paragraph, offset: usize) -> Self {
        let at = paragraph.clamp(offset);
        let (left, right) = paragraph.text.split_at(at);
        Self { at, left, right }
    }
}
