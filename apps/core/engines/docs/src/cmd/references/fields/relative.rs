//! Relative reference labels used by an explicit field update. A section
//! may restart numbering, so compare physical page indices before formatting.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Wording {
    pub(super) above: &'static str,
    pub(super) below: &'static str,
    page: &'static str,
}

impl Wording {
    pub(super) fn for_locale(locale: Option<&str>) -> Option<Self> {
        let code = locale.unwrap_or("en").split(['-', '_']).next()?.to_ascii_lowercase();
        let (above, below, page) = match code.as_str() {
            "" | "en" => ("above", "below", "on page"),
            "fr" => ("ci-dessus", "ci-dessous", "à la page"),
            "de" => ("oben", "unten", "auf Seite"),
            "es" => ("arriba", "abajo", "en la página"),
            "it" => ("sopra", "sotto", "a pagina"),
            "pt" => ("acima", "abaixo", "na página"),
            "nl" => ("hierboven", "hieronder", "op pagina"),
            "fil" | "tl" => ("sa itaas", "sa ibaba", "sa pahina"),
            _ => return None,
        };
        Some(Self { above, below, page })
    }
}

impl Context {
    pub(super) fn location(&mut self, doc: &Document, key: &str, story: StoryRef, path: &Path, byte: usize, code: &str) -> Option<String> {
        if story != StoryRef::Body {
            return None;
        }
        let words = self.wording?;
        let (target, n, style) = *self.pages.get(key)?;
        let here = self.relative_layout.as_ref()?.caret(&Pos::new(story, path.clone(), byte))?.page;
        let value = if target? == here {
            self.direction(doc, key, story, path, byte)?.to_string()
        } else {
            let number = field_number(code, format_switch(code).unwrap_or(style), n);
            format!("{} {number}", words.page)
        };
        Some(properties::text_result(code, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn evaluate(start: bool, split: bool, locale: &str) -> String {
        let mut app = Session::new(Document::from_text("First\nStation\nLast"));
        app.run("select.text", &json!({"text":"Station"})).unwrap();
        app.run("insert.bookmark", &json!({"name":"Stop"})).unwrap();
        app.run(if start { "caret.docStart" } else { "caret.docEnd" }, &json!({})).unwrap();
        if split {
            app.run("layout.break", &json!({"kind":"nextPage"})).unwrap();
            app.run("layout.pageNumberFormat", &json!({"format":"decimal","start":1})).unwrap();
            assert_eq!(app.layout().pages.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 1]);
        }
        app.run("insert.field", &json!({"instr":r#"PAGEREF "Stop"\p\h \* ROMAN"#,"result":"old"})).unwrap();
        let mut context = Context::default();
        let jobs = context.prepare(&mut app, std::iter::once(StoryRef::Body), None);
        context.wording = Wording::for_locale(Some(locale));
        for (story, route) in jobs {
            let p = app.doc.para(story, &route).unwrap();
            for (byte, obj) in p.objects_with_offsets() {
                if let InlineObject::Field { instr, .. } = obj {
                    let update = context.reference(&app.doc, story, &route, byte, instr, true);
                    if locale == "und" {
                        assert!(update.is_none());
                    }
                    return update.unwrap_or_default();
                }
            }
        }
        panic!("field missing")
    }
    #[test]
    fn page_and_document_order_are_independent() {
        assert_eq!(evaluate(true, false, "en"), "below");
        assert_eq!(evaluate(false, false, "en"), "above");
        assert_eq!(evaluate(false, true, "en"), "on page I");
    }
    #[test]
    fn regional_tags_and_unknown_locales() {
        assert_eq!(evaluate(true, false, "fr_CA"), "ci-dessous");
        assert_eq!(evaluate(false, true, "de-AT"), "auf Seite I");
        assert_eq!(evaluate(false, true, "und"), "");
    }
}
