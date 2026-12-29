//! A worksheet belongs to one modal and one exact chart revision. Its draft
//! survives validation and the closing animation, independently of the inspector.
use super::*;

pub trait WordChartsWorksheetExt: crate::Host {
    fn open_chart_worksheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.has_dialog() {
            self.show(Form::ChartData, w, cx);
        }
    }

    fn make_chart_worksheet(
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
            tab: self.active_word(),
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

    #[cfg(feature = "test-support")]
    fn chart_preview_model(&mut self) -> Option<Arc<ChartSpec>> {
        let frame = self.chart_preview()?;
        let pos = &self.dialog()?.chart()?.target.pos;
        let InlineObject::Graphic { graphic, .. } = frame.doc.para_at(pos)?.object_at(pos.off)?
        else {
            return None;
        };
        graphic.chart.clone()
    }
}
impl<T: crate::Host> WordChartsWorksheetExt for T {}

pub(in crate::word) trait WordChartsWorksheetOps: crate::Host {
    fn chart_preview(&mut self) -> Option<Rc<WordPreview>> {
        let id = self.active_word()?;
        let (sheet, words) = self.chart_and_words()?;
        let tab = words.tabs.get_mut(&id)?;
        if sheet.target.tab != Some(id) || !tab.chart_target(&sheet.target.pos, &sheet.target.model)
        {
            return None;
        }
        sheet.preview(&mut tab.session)
    }
}
impl<T: crate::Host> WordChartsWorksheetOps for T {}
