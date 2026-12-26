//! Keep text in logical order. Word needs run boundaries at changes of
//! direction even when the editor stores a single span of uniform formatting.
use super::*;
use unicode_bidi::{BidiInfo, Level};

pub(super) struct Directions<'a> {
    info: BidiInfo<'a>,
    language_set: bool,
}

impl<'a> Directions<'a> {
    pub(super) fn resolve(doc: &Document, para: &'a Paragraph) -> Option<Self> {
        if para.text.is_ascii() || !skaf_docs_model::bidi::has_rtl(&para.text) {
            return None;
        }
        let (base, defaults) = doc.styles.para_style_props(para.props.style.as_deref().unwrap_or("Normal"));
        let rtl = para.props.bidi.or(base.bidi).unwrap_or_default();
        let info = BidiInfo::new(&para.text, Some(if rtl { Level::rtl() } else { Level::ltr() }));
        Some(Self { info, language_set: defaults.lang_bidi.is_some() })
    }

    pub(super) fn emit(&self, body: &mut Body<'_>, xml: &mut Xml, props: &CharProps, range: std::ops::Range<usize>, deleted: bool) -> bool {
        let text = &self.info.text[range.clone()];
        if props.rtl.is_some() || text.is_empty() {
            return body.text(xml, props, text, deleted);
        }
        let inherited = self.language_set
            || props.lang_bidi.is_some()
            || props.style.as_deref().is_some_and(|id| body.document.styles.chain(id).iter().any(|s| s.chr.lang_bidi.is_some()));
        let fallback = language(text, props.lang.as_deref());
        let mut start = range.start;
        let levels = &self.info.levels;
        let mut rtl = levels[start].is_rtl();
        let mut directed = None;
        for end in text.char_indices().skip(1).map(|(at, _)| range.start + at).chain([range.end]) {
            if end != range.end && levels[end].is_rtl() == rtl {
                continue;
            }
            let slice = &self.info.text[start..end];
            let fmt = if rtl {
                // At most one owned style per input run, even if direction
                // changes at every character.
                let directed = directed.get_or_insert_with(|| props.clone());
                directed.rtl = Some(true);
                if !inherited {
                    let tag = language(slice, props.lang.as_deref()).or(fallback);
                    if directed.lang_bidi.as_deref() != tag {
                        directed.lang_bidi = tag.map(str::to_owned);
                    }
                }
                if let Some(change) = &mut directed.fmt_change {
                    change.edit.previous.rtl.get_or_insert(true);
                    if props.fmt_change.as_ref().is_some_and(|original| original.edit.previous.lang_bidi.is_none()) && props.lang_bidi.is_none() {
                        change.edit.previous.lang_bidi.clone_from(&directed.lang_bidi);
                    }
                }
                &*directed
            } else {
                props
            };
            let before = xml.as_str().len();
            if !body.text(xml, fmt, slice, deleted) {
                return false;
            }
            if start != range.start {
                // A single logical span can repeat a large tooltip, URL
                // and character style for each additional visual run.
                let bytes = (xml.as_str().len() - before).saturating_add(props.link.as_deref().map_or(0, str::len));
                body.split_budget = body.split_budget.and_then(|left| left.checked_sub(bytes));
                if body.split_budget.is_none() {
                    return false;
                }
            }
            start = end;
            rtl = !rtl;
        }
        true
    }
}

fn language<'a>(text: &str, general: Option<&'a str>) -> Option<&'a str> {
    let first = text.chars().find(|c| skaf_docs_model::bidi::is_rtl_script(*c) && c.is_alphabetic())?;
    let (languages, default): (&[&str], &str) = match first {
        '\u{0590}'..='\u{05ff}' | '\u{fb1d}'..='\u{fb4f}' => (&["he", "yi"], "he-IL"),
        '\u{0600}'..='\u{06ff}' | '\u{0750}'..='\u{077f}' | '\u{08a0}'..='\u{08ff}' | '\u{fb50}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}' => {
            (&["ar", "fa", "ur", "ps", "sd", "ug", "ckb"], "ar-SA")
        }
        _ => return None,
    };
    Some(general.filter(|tag| languages.iter().any(|l| tag.split('-').next().unwrap_or("").eq_ignore_ascii_case(l))).unwrap_or(default))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_expansion_limit_is_a_hard_error() {
        let doc = Document::new();
        let mut para = Paragraph::default();
        para.push_text("aאbب", &CharProps::default());
        let mut render = Body::new(&doc);
        render.split_budget = Some(1);
        assert!(!render.paragraph_with_id(&mut Xml::new(), &para, 0, None));
        assert!(matches!(render.unsupported(), Err(DocxError::Limit(_))));
    }
}
