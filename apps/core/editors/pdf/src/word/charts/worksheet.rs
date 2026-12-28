//! A worksheet belongs to one modal and one exact chart revision. Its draft
//! survives validation and the closing animation, independently of the inspector.
use super::*;

impl Editor {
    pub(crate) fn open_chart_worksheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_none() {
            self.show(Form::ChartData, w, cx);
        }
    }

    pub(crate) fn make_chart_worksheet(
        &self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<data::DataEditor> {
        let tab = self.word()?;
        if !tab.command_enabled("chart.editData") || !tab.session.also_selected.is_empty() {
            return None;
        }
        let (pos, graphic) = chart_selection(&tab.session)?;
        let target = ChartTarget {
            tab: self.words.active,
            pos,
            model: graphic.chart.clone()?,
        };
        Some(data::DataEditor::new(
            target,
            graphic.source.is_some(),
            tab.session.doc.settings.theme_colors.to_vec(),
            w,
            cx,
        ))
    }

    pub(in crate::word) fn chart_preview(&mut self) -> Option<Rc<WordPreview>> {
        let sheet = self.dialog.as_mut()?.chart.as_deref_mut()?;
        let id = self.words.active?;
        let tab = self.words.tabs.get_mut(&id)?;
        if sheet.target.tab != Some(id) || !tab.chart_target(&sheet.target.pos, &sheet.target.model)
        {
            return None;
        }
        sheet.preview(&mut tab.session)
    }

    #[cfg(test)]
    pub(crate) fn chart_preview_model(&mut self) -> Option<Arc<ChartSpec>> {
        let frame = self.chart_preview()?;
        let pos = &self.dialog.as_ref()?.chart.as_ref()?.target.pos;
        let InlineObject::Graphic { graphic, .. } = frame.doc.para_at(pos)?.object_at(pos.off)?
        else {
            return None;
        };
        graphic.chart.clone()
    }
}
