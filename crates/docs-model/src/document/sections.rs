use super::{Arc, Block, Document, SectionProps, section};

impl Document {
    fn section_breaks(&self) -> impl Iterator<Item = (usize, &SectionProps)> + '_ {
        self.body.iter().enumerate().filter_map(|(index, paragraph)| Some((index, paragraph.as_para()?.section.as_deref()?)))
    }

    pub fn sections(&self) -> Vec<(usize, &SectionProps)> {
        self.section_ends().collect()
    }

    pub(super) fn section_ends(&self) -> impl Iterator<Item = (usize, &SectionProps)> + '_ {
        self.section_breaks().chain(std::iter::once((self.body.len().saturating_sub(1), &self.last_section)))
    }

    pub fn note_options(&self, properties: &SectionProps, endnote: bool) -> section::NoteOptions {
        use section::NotePos::*;
        let settings = &self.settings;
        let (local, defaults, format, placement, valid) = if endnote {
            (&properties.endnote_pr, &settings.endnote_pr, settings.endnote_format, DocEnd, [DocEnd, SectEnd])
        } else {
            (&properties.footnote_pr, &settings.footnote_pr, settings.footnote_format, PageBottom, [PageBottom, BeneathText])
        };
        section::NoteOptions {
            pos: local.pos.or(defaults.pos).filter(|value| valid.contains(value)).unwrap_or(placement),
            num_fmt: local.num_fmt.unwrap_or(format),
            num_start: local.num_start.or(defaults.num_start).unwrap_or(1).clamp(1, section::MAX_NOTE_START),
            num_restart: local.num_restart.or(defaults.num_restart).unwrap_or_default(),
        }
    }

    pub fn section_index_of(&self, block: usize) -> usize {
        if block >= self.body.len() {
            return 0;
        }
        self.body[..block].iter().filter(|entry| has_section(entry)).count()
    }

    pub fn section_mut(&mut self, block: usize) -> &mut SectionProps {
        let offset = self.body.iter().skip(block).position(has_section);
        if let Some(separator) = offset {
            let entry = &mut self.body[block + separator];
            if let Block::Text(para) = Arc::make_mut(entry)
                && let Some(section) = para.section.as_deref_mut()
            {
                return section;
            }
        }
        &mut self.last_section
    }

    pub fn remove_section_break(&mut self, block: usize) -> bool {
        let Some(entry) = self.body.get_mut(block).filter(|entry| has_section(entry)) else { return false };
        let Block::Text(para) = Arc::make_mut(entry) else { return false };
        let Some(removed) = para.section.take() else { return false };
        para.touch();
        self.section_mut(block).absorb(&removed);
        true
    }
}

fn has_section(entry: &Arc<Block>) -> bool {
    entry.as_para().is_some_and(|para| para.section.is_some())
}
