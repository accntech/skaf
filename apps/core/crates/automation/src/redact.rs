use serde_json::{Value, json};
use skaf_pdf_engine::{
    Edit, HIDDEN, Hidden, NewAnnotation, REDACT_MAX_WORDS, REDACT_VALIDATORS, REDACTION_CODE_SETS, RedactPattern, RedactRegex, RedactValidator,
    RedactionCodeSet, Shape, Style, find_pattern, rect_quad, redact_word_list, redacted_file_name,
};

use crate::comments::parse_color;
use crate::{Args, Automation, Result, ToolError, failed};

use crate::printing::bad;
use std::collections::BTreeSet;
enum Match {
    Box([f64; 4]),
    Page,
    Terms { list: Vec<(String, usize)>, case: bool, whole: bool },
    Pattern(RedactPattern),
    Regex(RedactRegex),
}
fn overlay(a: &Args) -> Result<String> {
    let text = a.opt_str("overlay")?;
    let Some(id) = a.opt_str("code_set")? else {
        if text.is_none() && a.get("codes").is_some() {
            return Err(bad("codes needs code_set"));
        }
        return Ok(text.unwrap_or_default().to_owned());
    };
    if text.is_some() {
        return Err(bad("pass overlay or code_set with codes, not both"));
    }
    let Some(set) = RedactionCodeSet::from_id(id) else {
        let names = REDACTION_CODE_SETS.iter().map(|s| s.id).collect::<Vec<_>>().join(", ");
        return Err(bad(format!("unknown code_set {id:?}; allowed: {names}")));
    };
    let error = |why: &str| bad(format!("{why}; allowed in {}: {}", set.id, set.codes.join(", ")));
    let label = set.overlay(&a.strs("codes")?).map_err(|code| error(&format!("unknown code {code:?}")))?;
    if label.is_empty() {
        return Err(error("codes is empty"));
    }
    Ok(label)
}
impl Match {
    fn parse(a: &Args) -> Result<Self> {
        let page = a.opt_bool("whole_pages")? == Some(true);
        let mut modes = ["find", "words", "rect", "pattern", "regex"].into_iter().filter(|k| a.get(k).is_some());
        let key = modes.next();
        if modes.next().is_some() || page == key.is_some() {
            return Err(bad("pass exactly one of rect (with page), find, words, pattern, regex or whole_pages: true"));
        }
        let case = a.opt_bool("case_sensitive")? == Some(true);
        let whole = a.opt_bool("whole_words")? == Some(true);
        if (case || whole) && !matches!(key, Some("find" | "words")) {
            return Err(bad("case_sensitive and whole_words apply only to find or words"));
        }
        if a.get("validate").is_some() && key != Some("regex") {
            return Err(bad("validate applies only to regex"));
        }
        match key {
            None => Ok(Self::Page),
            Some("rect") => a.nums("rect").ok().flatten().map(Self::Box).ok_or_else(|| bad("rect must be 4 numbers")),
            Some("regex") => {
                let rule = if let Some(name) = a.opt_str("validate")? {
                    Some(RedactValidator::from_id(name).ok_or_else(|| {
                        let known = REDACT_VALIDATORS.iter().map(|v| v.id()).collect::<Vec<_>>().join(", ");
                        bad(format!("unknown validate {name:?}; allowed: {known}"))
                    })?)
                } else {
                    None
                };
                RedactRegex::new(a.str("regex")?, rule).map(Self::Regex).map_err(|e| bad(e.to_string()))
            }
            Some("pattern") => {
                let id = a.str("pattern")?;
                RedactPattern::from_id(id).map(Self::Pattern).ok_or_else(|| bad(format!("unknown pattern {id:?}")))
            }
            Some("find") => Ok(Self::Terms { case, whole, list: vec![(a.str("find")?.into(), 0)] }),
            Some(_) => {
                let words = a.strs("words")?;
                if words.len() > REDACT_MAX_WORDS {
                    return Err(bad(format!("words has {} entries; at most {REDACT_MAX_WORDS} are allowed", words.len())));
                }
                let list = redact_word_list(&words.join("\n"));
                if list.is_empty() {
                    return Err(bad("words must hold at least one non-empty word or phrase"));
                }
                Ok(Self::Terms { case, whole, list: list.into_iter().map(|word| (word, 0)).collect() })
            }
        }
    }
}
impl Automation {
    pub(crate) fn redact_mark(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let id = doc.id;
        if a.get("pages").is_some() {
            if a.get("page").is_some() {
                return Err(bad("pass page or pages, not both"));
            }
            if a.get("rect").is_some() {
                return Err(bad("rect requires page, not pages"));
            }
        }
        let pages = if a.get("page").is_some() || a.get("rect").is_some() { vec![self.page(a)?] } else { self.selection(a, doc.info.pages.len())? };
        let mut query = Match::parse(a)?;
        let label = overlay(a)?;
        let author = a.author()?;
        let mut style = Style::default_for(&Shape::Redact { quads: vec![], overlay: String::new(), look: Default::default() });
        if let Some(color) = a.opt_str("fill")? {
            style.fill = Some(parse_color(color)?)
        }
        let mut batch = vec![];
        let mut touched = BTreeSet::new();
        let mut record = |page: usize, quads: Vec<[f64; 8]>| {
            if quads.is_empty() {
                return false;
            }
            let shape = Shape::Redact { overlay: label.clone(), quads, look: Default::default() };
            let mark = NewAnnotation { page, shape, style: style.clone(), contents: String::new(), author: author.clone() };
            batch.push(Edit::AddAnnotation(mark));
            touched.insert(page + 1);
            true
        };
        // Keep all edits pending until the last page succeeds, and bound the text working set.
        for part in pages.chunks(32) {
            if matches!(query, Match::Page | Match::Box(_)) {
                for &page in part {
                    let info = &self.doc(a)?.info.pages[page];
                    let quad = if let Match::Box(rect) = query {
                        info.view_rect_to_quad(rect.map(|n| n as f32))
                    } else {
                        rect_quad(info.crop.map(f64::from))
                    };
                    record(page, vec![quad]);
                }
                continue;
            }
            let texts = self.page_texts(id, part)?;
            for (&page, text) in part.iter().zip(texts) {
                let info = &self.doc(a)?.info.pages[page];
                let mut add = |range| record(page, text.line_rects(range).into_iter().map(|r| info.view_rect_to_quad(r)).collect());
                match &mut query {
                    Match::Terms { list, case, whole } => {
                        for (word, count) in list {
                            for hit in text.find_opts(word, *case, *whole) {
                                *count += usize::from(add(hit))
                            }
                        }
                    }
                    Match::Pattern(mode) => {
                        for hit in text.find_with(|chars| find_pattern(*mode, chars)) {
                            add(hit);
                        }
                    }
                    Match::Regex(re) => {
                        let overflow = std::cell::Cell::new(false);
                        let matches = text.find_with(|chars| match re.find(chars) {
                            Ok(hits) => hits,
                            Err(_) => {
                                overflow.set(true);
                                vec![]
                            }
                        });
                        if overflow.get() {
                            return Err(bad(format!(
                                "regex has more than 10000 matches on page {}; nothing was marked. Narrow the expression so that every match can be marked",
                                page + 1
                            )));
                        }
                        for hit in matches {
                            add(hit);
                        }
                    }
                    _ => {}
                }
            }
        }
        let total = batch.len();
        let edit = match total {
            0 => return Err(failed("nothing matched, so nothing was marked")),
            1 => batch.swap_remove(0),
            _ => Edit::Batch { label: "Mark for redaction".into(), edits: batch },
        };
        let mut out = self.apply(a, edit)?;
        out["marked"] = json!(total);
        out["pages_marked"] = json!(touched);
        out["marks_pending"] = json!(self.doc(a)?.redaction_marks());
        if let Match::Terms { list, .. } = query
            && a.get("words").is_some()
        {
            out["matched_words"] = Value::Array(list.into_iter().map(|(s, n)| json!({"marked":n,"word":s})).collect())
        }
        Ok(out)
    }

    pub(crate) fn redact_apply(&mut self, a: &Args) -> Result<Value> {
        use skaf_pdf_engine::RedactionClaim::*;
        let pages = a.get("pages").map(|_| self.pages(a, "pages")).transpose()?;
        let initial = self.doc(a)?.redaction_marks();
        if initial == 0 {
            return Err(failed("there are no redaction marks to apply (see redact_mark)"));
        }
        let mut report = self.apply(a, Edit::ApplyRedactions { pages })?;
        let updated = self.doc(a)?;
        let count = updated.redaction_marks();
        let remains = updated.redaction_elsewhere().unwrap_or_default();
        let flags = updated.redaction_identification().unwrap_or_default();
        let label = |status| match status {
            Lost => "lost",
            Kept => "kept",
            None => "none",
        };
        report["identification"] = json!({"pdfua":label(flags.pdfua),"pdfa":label(flags.pdfa)});
        report["save_as"] = json!(redacted_file_name(&updated.name));
        report["still_holding"] = json!({"total":remains.total(),"unsearched":remains.unsearched,"comments":remains.comments,"bookmarks":remains.bookmarks,"xmp":remains.xmp,"attachments":remains.attachments});
        report["marks_pending"] = json!(count);
        report["applied"] = json!(initial.saturating_sub(count));
        Ok(report)
    }
    pub(crate) fn redact_clear(&mut self, a: &Args) -> Result<Value> {
        match self.doc(a)?.redaction_marks() {
            0 => Err(failed("there are no redaction marks")),
            _ => self.apply(a, Edit::ClearRedactions),
        }
    }
    pub(crate) fn doc_hidden_info(&self, a: &Args) -> Result<Value> {
        let mut total = 0usize;
        let mut rows = vec![];
        for (key, n) in self.doc(a)?.hidden_info() {
            total = total.saturating_add(n);
            rows.push(json!({"count":n,"category":key.id(),"label":key.label()}))
        }
        Ok(json!({"categories":rows,"total":total}))
    }
    pub(crate) fn doc_audit_redactions(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let mut rows = vec![];
        for hit in doc.audit_redactions().map_err(ToolError::Failed)? {
            let bounds = crate::view_rect(&doc.info, hit.page, hit.rect.map(|n| n as f32));
            rows.push(json!({"kind":hit.kind.id(),"covered_text":hit.covered_text,"rect":bounds,"page":hit.page+1}))
        }
        let mut report = json!({"count":rows.len()});
        report["findings"] = Value::Array(rows);
        Ok(report)
    }
    pub(crate) fn doc_remove_hidden(&mut self, a: &Args) -> Result<Value> {
        let custom = a.get("categories").is_some();
        let kinds = if custom {
            let mut kinds = vec![];
            for name in a.strs("categories")? {
                let kind = Hidden::from_id(name).ok_or_else(|| bad(format!("unknown category {name:?} (see doc_hidden_info)")))?;
                if !kinds.contains(&kind) {
                    kinds.push(kind)
                }
            }
            if kinds.is_empty() {
                return Err(bad("categories is empty"));
            }
            kinds
        } else {
            HIDDEN.to_vec()
        };
        let before = self.doc(a)?.hidden_info_of(&kinds);
        let sum = |data: &[(Hidden, usize)]| data.iter().map(|row| row.1).sum::<usize>();
        let previous = sum(&before);
        if custom && !before.is_empty() && previous == 0 {
            return Err(failed("nothing to remove: the listed categories hold nothing (see doc_hidden_info)"));
        }
        let edit = if custom { Edit::RemoveHidden { which: kinds.clone() } } else { Edit::Sanitize };
        let mut out = self.apply(a, edit)?;
        out["removed"] = json!(previous.saturating_sub(sum(&self.doc(a)?.hidden_info_of(&kinds))));
        Ok(out)
    }
}
