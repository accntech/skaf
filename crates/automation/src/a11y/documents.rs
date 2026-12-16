use super::{Args, Automation, Result, Value, child, failed, json, with_warnings, write_atomic};
use crate::printing::bad;
use baya_pdf_engine::{
    DocId,
    actions::{self, Action, Step},
    compare::{Kind, MAX_FORM_DEPTH, MAX_FORM_VISITS, OfficeFormat, Side},
    pdfa::Level,
};
fn level(a: &Args) -> Result<Level> {
    let key = a.opt_str("level")?.unwrap_or("2b");
    Level::from_id(key).ok_or_else(|| bad(format!("unknown PDF/A level {key:?} (2b or 3b)")))
}
fn action_for(a: &Args) -> Result<Action> {
    if let Some(title) = a.opt_str("action")? {
        return actions::builtin()
            .into_iter()
            .find(|action| action.name.eq_ignore_ascii_case(title))
            .ok_or_else(|| bad(format!("no built-in action {title:?}")));
    }
    let list = a.0["steps"].as_array().ok_or_else(|| bad("give action or steps"))?;
    let mut steps = Vec::with_capacity(list.len());
    for row in list {
        let name = row["step"].as_str().unwrap_or_default();
        let arg = row["arg"].as_str().unwrap_or_default();
        steps.push(Step::from_id(name, arg).ok_or_else(|| bad(format!("unknown step {name:?}")))?)
    }
    Ok(Action { name: "Custom".into(), builtin: false, steps, description: String::new() })
}
struct Comparison {
    old: DocId,
    new: DocId,
    limit: usize,
    pages: Vec<usize>,
}
fn rounded(rect: &[f64; 4]) -> [f64; 4] {
    rect.map(|coord| (100. * coord).round() / 100.)
}
fn side(data: &Side) -> Value {
    let rects: Vec<_> = data.rects.iter().map(rounded).collect();
    json!({"page":data.page+1,"rects":rects,"text":data.text})
}
impl Automation {
    pub(crate) fn doc_export_office(&self, a: &Args) -> Result<Value> {
        let file = self.resolve(a.str("path")?, true)?;
        let suffix = file.extension().unwrap_or_default().to_string_lossy();
        let kind =
            OfficeFormat::from_extension(&suffix).ok_or_else(|| bad(format!("unsupported extension {suffix:?} (docx, pptx, html, rtf or md)")))?;
        let requested = match a.opt_str("html_mode")? {
            Some("rich") | None => kind,
            Some("simple") if matches!(kind, OfficeFormat::Html) => OfficeFormat::HtmlSimple,
            _ => return Err(bad("html_mode is only available for HTML exports (rich or simple)")),
        };
        let result = self.doc_to_copy(a)?.export_office_checked(requested);
        write_atomic(&file, &result.bytes)?;
        let missing: Vec<_> = result.truncated_pages.iter().map(|n| n.saturating_add(1)).collect();
        let mut report = json!({"format":requested.extension(),"path":file.to_string_lossy(),"truncated_pages":missing,"bytes":result.bytes.len(),"truncated":!missing.is_empty()});
        if !missing.is_empty() {
            report["warnings"] = json!([format!(
                "pictures past what one export may hold or decode, or forms nested more than {MAX_FORM_DEPTH} deep, or past the first {MAX_FORM_VISITS} forms of a page (forms the page draws itself count too), were left out on the pages in truncated_pages: their text and images are missing from the export, although the viewer may still show them"
            )]);
        }
        Ok(report)
    }
    pub(crate) fn pdfa_verify(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let profile = level(a)?;
        let metadata = doc.standards();
        let declaration = metadata.pdfa.map(|(part, quality)| format!("PDF/A-{part}{}", quality.to_lowercase()));
        let mut issues = vec![];
        for item in doc.pdfa_verify(profile).iter() {
            issues.push(json!({"fixable":item.fixable,"clause":item.clause,"page":item.page.map(|n|n+1),"message":item.message}))
        }
        Ok(
            json!({"level":profile.label(),"declared":{"pdfa":declaration,"pdfua":metadata.pdfua,"output_intents":metadata.output_intents},"issues":issues,"compliant":issues.is_empty()}),
        )
    }
    pub(crate) fn pdfa_convert(&mut self, a: &Args) -> Result<Value> {
        let edit = baya_pdf_engine::Edit::ConvertPdfA { level: level(a)? };
        let messages = self.apply_with_warnings(self.doc(a)?.id, edit)?;
        self.pdfa_verify(a).map(|result| with_warnings(result, messages))
    }
    pub(crate) fn print_readiness(&self, a: &Args) -> Result<Value> {
        let data = self.doc(a)?.print_readiness();
        let op = &data.overprint;
        let mut report = json!({"text":data.text(),"overprint":{"page":op.page,"unwalked":op.unwalked,"object":op.object,"asks":op.asks(),"proven":op.proven()},"resolution_unknown":data.resolution_unknown,"fonts_not_embedded":data.fonts_not_embedded,"output_intents":data.output_intents});
        report["pages"]=Value::Array(data.pages.iter().map(|p|json!({"page":p.page,"crop_mm":p.crop_mm,"media_mm":p.media_mm,"bleed_mm":p.bleed_mm,"trim_mm":p.trim_mm,"bleed_set":p.bleed_set,"trim_set":p.trim_set,"bleed_margin_mm":p.bleed_margin_mm})).collect());
        report["images"] = Value::Array(
            data.images.iter().map(|im| json!({"name":im.name,"pixels":im.pixels,"page":im.page,"size_mm":im.size_mm,"ppi":im.ppi})).collect(),
        );
        report["findings"] =
            Value::Array(data.findings.iter().map(|f| json!({"severity":f.severity,"message":f.message,"page":f.page,"id":f.id})).collect());
        report["pdfa_issues"] =
            Value::Array(data.pdfa_issues.iter().map(|i| json!({"page":i.page.map(|p|p+1),"message":i.message,"clause":i.clause})).collect());
        Ok(report)
    }
    pub(crate) fn print_inks(&self, a: &Args) -> Result<Value> {
        let catalog = self.doc(a)?.inks().ok_or_else(|| failed("the document has no object graph to read inks from"))?;
        let mut report = json!({"complete":catalog.complete,"dropped":catalog.dropped});
        let mut rows = vec![];
        for color in &catalog.inks {
            let pages: Vec<_> = color.pages.iter().map(|n| n + 1).collect();
            rows.push(json!({"process":color.process,"name":color.name,"pages":pages,"alternates":color.alternates}))
        }
        report["inks"] = Value::Array(rows);
        Ok(report)
    }
    pub(crate) fn action_list(&self) -> Result<Value> {
        let mut rows = vec![];
        for job in actions::builtin() {
            let sequence: Vec<_> = job.steps.iter().map(|step| json!({"arg":step.arg(),"step":step.id()})).collect();
            rows.push(json!({"description":job.description,"steps":sequence,"name":job.name}))
        }
        let kinds: Vec<_> = Step::all().iter().map(|step| json!({"label":step.label(),"step":step.id(),"takes_arg":step.arg().is_some()})).collect();
        Ok(json!({"steps":kinds,"actions":rows}))
    }
    pub(crate) fn action_run(&mut self, a: &Args) -> Result<Value> {
        let action = action_for(a)?;
        let paths = a.strs("paths")?;
        let folder = self.resolve(a.str("folder")?, true)?;
        std::fs::create_dir_all(&folder).map_err(failed)?;
        let mut rows = Vec::with_capacity(paths.len());
        for source in paths {
            let run = || -> Result<Value> {
                let input = self.resolve(source, false)?;
                let filename = std::path::Path::new(source).file_name().and_then(|s| s.to_str()).unwrap_or("document.pdf");
                let payload = crate::read_input(&input)?;
                let result = actions::run_on(&action, filename, payload.into(), self.session.javascript(), |_, _| {}).map_err(failed)?;
                let target = child(&folder, filename);
                let file = crate::batch::publish(&target, &result.bytes)?;
                Ok(json!({"output":file.to_string_lossy(),"log":result.log,"path":source}))
            };
            rows.push(run().unwrap_or_else(|e| json!({"error":e.to_string(),"path":source})))
        }
        Ok(json!({"files":rows,"action":action.name}))
    }

    fn comparison(&self, a: &Args) -> Result<Comparison> {
        let current = self.doc(a)?;
        let other = a.int("other")?;
        let prev = u64::try_from(other).ok().and_then(|n| self.session.get(DocId(n))).ok_or_else(|| bad(format!("no open document {other}")))?;
        let limit = current.info.pages.len().max(prev.info.pages.len());
        let pages = if let Some(numbers) = a.opt_ints("pages")? {
            if numbers.is_empty() {
                return Err(bad("pages must list at least one page"));
            }
            let selected = crate::json::one_based(&numbers)?;
            if let Some(p) = selected.iter().find(|&&p| p >= limit) {
                return Err(bad(format!("page {} is out of range: the document has {limit} pages", p + 1)));
            }
            selected
        } else {
            vec![]
        };
        Ok(Comparison { old: prev.id, new: current.id, pages, limit })
    }
    pub(crate) fn doc_compare(&self, a: &Args) -> Result<Value> {
        let Comparison { old, new, pages, .. } = self.comparison(a)?;
        let max = a.opt_int("limit")?.unwrap_or(500).max(1) as usize;
        let visual = a.opt_bool("visual")? == Some(true);
        let delta = self.session.compare_pages(old, new, &pages).map_err(failed)?;
        let mut counts = [0usize; 3];
        let mut list = Vec::with_capacity(delta.changes.len().min(max));
        for change in &delta.changes {
            let i = match change.kind {
                Kind::Inserted => 0,
                Kind::Deleted => 1,
                Kind::Replaced => 2,
            };
            counts[i] += 1;
            if list.len() < max {
                let mut row = json!({"kind":change.kind.label().to_lowercase()});
                row["old"] = side(&change.old);
                row["new"] = side(&change.new);
                list.push(row)
            }
        }
        let (mut areas, mut scores) = (vec![], vec![]);
        if visual {
            for sheet in self.session.compare_visual_pages(old, new, 72., &pages).map_err(failed)? {
                let page = sheet.page + 1;
                for area in &sheet.regions {
                    areas.push(json!({"rect":rounded(area),"page":page}))
                }
                let score = sheet.similarity.map(|n| (10000. * n).round() / 10000.);
                scores.push(json!({"ssim":score,"page":page}))
            }
        }
        let [inserted, deleted, replaced] = counts;
        let mut report = json!({"identical":delta.identical(),"new_words":delta.new_words,"old_words":delta.old_words,"inserted":inserted,"deleted":deleted,"replaced":replaced});
        report["visual"] = Value::Array(areas);
        report["similarity"] = Value::Array(scores);
        report["changes"] = Value::Array(list);
        Ok(report)
    }
    pub(crate) fn doc_compare_report(&self, a: &Args) -> Result<Value> {
        let pair = self.comparison(a)?;
        let file = self.resolve(a.str("path")?, true)?;
        let pdf = self.session.compare_report_of(pair.old, pair.new, &pair.pages).map_err(failed)?;
        write_atomic(&file, &pdf)?;
        Ok(json!({"bytes":pdf.len(),"path":file.to_string_lossy()}))
    }
    pub(crate) fn doc_compare_mark(&mut self, a: &Args) -> Result<Value> {
        let Comparison { old, new, limit, mut pages } = self.comparison(a)?;
        if pages.is_empty() {
            pages.extend(0..limit)
        }
        let mut comments = 0;
        let mut warnings = vec![];
        for n in pages {
            let (added, scripts) = self.session.with_own_js_output(new, |api| api.mark_differences_of(old, new, &[n])).map_err(failed)?;
            comments += added;
            warnings.extend(scripts.errors)
        }
        Ok(with_warnings(json!({"comments":comments}), warnings))
    }
}
