//! Viewer state and print-production actions that share renderer invalidation and preflight reports.
use crate::{Args, Automation, Result, ToolError, failed, json::summary};
use baya_pdf_engine::{Edit, Hairlines};
use baya_pdf_render::ReadingColors;
use serde_json::{Value, json};

impl Automation {
    pub(crate) fn layer_set(&mut self, a: &Args) -> Result<Value> {
        let d = self.doc(a)?;
        let id = d.id;
        let on = a.opt_bool("visible")?.ok_or_else(|| Args::missing("visible"))?;
        let layers = &d.info.layers;
        let mut indices = vec![];
        match a.get("layer") {
            None => return Err(Args::missing("layer")),
            Some(Value::String(s)) => indices.extend(layers.iter().enumerate().filter_map(|(i, l)| (&l.name == s).then_some(i))),
            Some(v) => {
                let n = v
                    .as_u64()
                    .ok_or_else(|| ToolError::InvalidArgs("layer must be a layer name or its 1-based position in doc_info's layers".into()))?;
                indices.extend(n.checked_sub(1).and_then(|v| usize::try_from(v).ok()).filter(|&i| i < layers.len()))
            }
        }
        if indices.is_empty() {
            if layers.is_empty() {
                return Err(ToolError::InvalidArgs("the document has no layers".into()));
            }
            let names = layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ");
            return Err(ToolError::InvalidArgs(format!("no such layer; the document's layers are: {names}")));
        }
        for i in indices {
            if self.session.set_layer_visible(id, i, on) {
                self.renderers.remove(&id);
            }
        }
        let mut out = json!({});
        out["layers"] = self.doc(a)?.info.layers.iter().map(|l| json!({"visible":l.visible,"name":l.name})).collect();
        Ok(out)
    }
    pub(crate) fn view_reading_colors(&mut self, a: &Args) -> Result<Value> {
        let id = self.doc(a)?.id;
        let mode = a.opt_str("mode")?.ok_or_else(|| {
            ToolError::InvalidArgs("mode is required (one of: off, black-on-white, white-on-black, yellow-on-black, green-on-black, custom)".into())
        })?;
        let (text, bg) = (a.opt_str("text")?, a.opt_str("background")?);
        let updated = ReadingColors::parse(mode, text, bg, a.opt_bool("only_black")?, a.opt_bool("line_art")?).map_err(ToolError::InvalidArgs)?;
        if self.session.set_reading_colors(id, updated) {
            self.renderers.remove(&id);
        }
        let (black, line) = updated.params.map(|p| (p.only_black, p.line_art)).unwrap_or_default();
        Ok(json!({"mode":updated.mode_name(),"line_art":line,"only_black":black,"background":updated.background_hex(),"text":updated.text_hex()}))
    }
    pub(crate) fn fix_hairlines(&mut self, a: &Args) -> Result<Value> {
        let d = self.doc(a)?;
        let pages = self.selection(a, d.info.pages.len())?;
        let settings = Hairlines {
            patterns: a.opt_bool("patterns")? == Some(true),
            type3: a.opt_bool("type3")? == Some(true),
            width: a.opt_num("width")?.unwrap_or(0.72),
            narrower_than: a.opt_num("narrower_than")?.unwrap_or(0.216),
        };
        if !settings.in_range() {
            return Err(ToolError::InvalidArgs(format!(
                "narrower_than must be 0 or more and width above 0, both at most {} (points)",
                Hairlines::MAX_POINTS
            )));
        }
        let report = self.session.count_hairlines(d.id, &pages, &settings);
        let mut result = json!({"fixed":report.lines,"elsewhere":0,"pages":0});
        if report.lines != 0 {
            result["pages"] = json!(report.pages);
            result["elsewhere"] = json!(report.elsewhere);
            result["undo"] = self.apply(a, Edit::FixHairlines { settings, pages })?["undo"].take()
        }
        Ok(result)
    }
    pub(crate) fn rename_ink(&mut self, a: &Args) -> Result<Value> {
        let (from, to) = (a.str("from")?, a.str("to")?);
        if let Some(msg) = baya_pdf_engine::ink_rename_refusal(from, to) {
            return Err(ToolError::InvalidArgs(msg));
        }
        let id = self.doc(a)?.id;
        let r = self.session.count_ink_rename(id, from, to).map_err(failed)?;
        if !r.complete {
            return Err(failed(format!(
                "the rename stopped at a limit or an object it couldn't read, so a colour space may still name the ink {from}; the document was not changed"
            )));
        }
        let mut out = if r.spaces == 0 { json!({}) } else { self.apply(a, Edit::RenameInk { from: from.into(), to: to.into() })? };
        out["objects"] = json!(r.objects);
        out["spaces"] = json!(r.spaces);
        out["complete"] = true.into();
        out["refused"] = json!(r.refused);
        out["merged"] = json!(r.merged);
        out["alternates_differ"] = json!(r.alternates_differ);
        Ok(out)
    }
    pub(crate) fn convert_spots(&mut self, a: &Args) -> Result<Value> {
        let inks: Vec<_> = if a.get("inks").is_none() {
            vec![]
        } else {
            a.strs("inks").map_err(|_| ToolError::InvalidArgs("inks must be an array of ink names".into()))?.into_iter().map(str::to_string).collect()
        };
        if let Some(message) = baya_pdf_engine::spot_selection_refusal(&inks) {
            return Err(ToolError::InvalidArgs(message));
        }
        let id = self.doc(a)?.id;
        let r = self.session.count_spots_to_process(id, &inks).map_err(failed)?;
        let mut out = match r.converted() {
            0 => summary(self.doc(a)?),
            _ => self.apply(a, Edit::ConvertSpotsToProcess { inks })?,
        };
        out["converted"] = json!(r.converted());
        out["spaces"] = json!(r.spaces);
        out["paints"] = json!(r.paints);
        out["objects"] = json!(r.objects);
        out["images"] = json!(r.images);
        out["lookups"] = json!(r.lookups);
        out["shadings"] = json!(r.shadings);
        out["notes"] = json!(r.notes);
        out["overprint_changed"] = r.overprint_changed.iter().map(|n| Value::String(n.to_string())).collect();
        out["refused"] = r.refused.iter().map(|v| json!({"reason":v.reason,"ink":v.ink,"object":v.object.map(|id|id.to_string())})).collect();
        Ok(out)
    }
}
