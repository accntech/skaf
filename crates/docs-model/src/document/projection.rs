use super::{Blocks, Document, Paragraph, StoryRef};
use crate::text_walk::text_of;

impl Document {
    pub fn plain_text(&self, story: StoryRef) -> String {
        let contents = self.story(story);
        project(contents, Paragraph::plain_text)
    }

    pub fn shown_text(&self, story: StoryRef) -> String {
        let contents = self.story(story);
        project(contents, Paragraph::shown_text)
    }

    pub fn final_text(&self, story: StoryRef) -> String {
        let contents = self.story(story);
        project(contents, Paragraph::final_text)
    }
}

fn project(contents: Option<&Blocks>, render: fn(&Paragraph) -> String) -> String {
    let Some(blocks) = contents else { return String::new() };
    if let [single] = blocks.as_slice()
        && let Some(paragraph) = single.as_para()
    {
        // Its text is already the result. The general walk would append
        // a final separator that we'd then remove.
        return render(paragraph);
    }
    let mut output = String::new();
    text_of(blocks, &mut output, 0, render);
    if output.as_bytes().last() == Some(&b'\n') {
        output.pop();
    }
    output
}
