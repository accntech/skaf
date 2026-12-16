//! Picture clauses that list alternatives (`date{YYYYMMDD}|date{YYMMDD}`): a date may be typed
//! by any of them, and is shown, and kept in the field, by the first.

use crate::data::{date_letters, iso_to_pattern, pattern_to_iso, template_field};
use crate::layout::date_pattern;
use crate::model::{Template, Ui};

/// The alternatives of a picture clause: its parts between `|`s that aren't inside braces or
/// quotes.
pub(crate) fn alternatives(picture: &str) -> impl Iterator<Item = &str> {
    let mut braces = 0usize;
    let mut literal = false;
    picture.split(move |ch| {
        if ch == '\'' {
            literal = !literal;
        } else if !literal {
            match ch {
                '{' => braces += 1,
                '}' => braces = braces.saturating_sub(1),
                '|' => return braces == 0,
                _ => {}
            }
        }
        false
    })
}

/// `text` typed into the date field at `som` by one of its edit picture's alternatives after the
/// first, written in the first, which the field shows and checks typed dates against (`261018`
/// becomes `20261018` for `date{YYYYMMDD}|date{YYMMDD}`). A pattern reads the text only when the
/// date it gives, written in that pattern, is the text again, and only date clauses count. `None`
/// when the field isn't a date field with alternatives, the first pattern reads the text, no
/// other does, or the first pattern can't hold the date (a two-digit year for 1901).
pub fn typed_date(tpl: &Template, som: &str, text: &str) -> Option<String> {
    let field = template_field(tpl, som).filter(|field| field.ui == Ui::DateTimeEdit)?;
    let mut rest = alternatives(field.picture.as_deref()?).peekable();
    let display = rest.next()?;
    if rest.peek().is_none() || !is_date_clause(display) {
        return None;
    }
    date_letters(display)?;
    let display = date_pattern(Some(display));
    let round_trip = |pattern: &str| {
        let date = pattern_to_iso(text, pattern)?;
        iso_to_pattern(&date, pattern).eq_ignore_ascii_case(text.trim()).then_some(date)
    };
    if round_trip(&display).is_some() {
        return None;
    }
    for clause in rest {
        if !is_date_clause(clause) {
            continue;
        }
        let Some(date) = date_letters(clause).and_then(|p| round_trip(&p)) else { continue };
        let formatted = iso_to_pattern(&date, &display);
        if pattern_to_iso(&formatted, &display).as_ref() == Some(&date) {
            return Some(formatted);
        }
    }
    None
}

fn is_date_clause(clause: &str) -> bool {
    clause.split_once(['(', '{']).is_none_or(|(kind, _)| kind.trim().eq_ignore_ascii_case("date"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tpl_with_pictures(fields: &[(&str, &str)]) -> Template {
        let mut body = String::new();
        for (name, pic) in fields {
            body.push_str(&format!(
                "<field name=\"{name}\" w=\"2in\" h=\"0.3in\"><ui><dateTimeEdit/><picture>{pic}</picture></ui><value><date/></value></field>"
            ));
        }
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">\
             <template xmlns=\"http://www.xfa.org/schema/xfa-template/3.3/\">\
             <subform name=\"form\" layout=\"tb\">\
             <pageSet><pageArea name=\"front\"><contentArea x=\"0.5in\" y=\"0.5in\" w=\"7.5in\" h=\"10in\"/><medium short=\"8.5in\" long=\"11in\"/></pageArea></pageSet>\
             {body}\
             </subform></template></xdp:xdp>"
        );
        crate::parse(&xml).expect("valid template").0
    }

    #[test]
    fn typed_date_reads_bare_first_alternative_instead_of_whole_picture_or_later_braces() {
        let tpl = tpl_with_pictures(&[("bare", "YYYYMMDD|YYMMDD"), ("mixed", "YYYYMMDD|date{YYMMDD}")]);
        assert_eq!(typed_date(&tpl, "form[0].bare[0]", "261018").as_deref(), Some("20261018"));
        assert_eq!(typed_date(&tpl, "form[0].bare[0]", "20261018"), None);
        assert_eq!(typed_date(&tpl, "form[0].mixed[0]", "261018").as_deref(), Some("20261018"));
        assert_eq!(typed_date(&tpl, "form[0].mixed[0]", "20261018"), None);
    }

    #[test]
    fn typed_date_rejects_non_date_or_unreadable_first_alternative() {
        let tpl = tpl_with_pictures(&[
            ("text_first", "text{YYYYMMDD}|date{YYMMDD}"),
            ("num_first", "num{99999999}|date{YYMMDD}"),
            ("datetime_first", "date{YYYY-MM-DD HH:MM}|date{YYMMDD}"),
        ]);
        assert_eq!(typed_date(&tpl, "form[0].text_first[0]", "261018"), None);
        assert_eq!(typed_date(&tpl, "form[0].num_first[0]", "261018"), None);
        assert_eq!(typed_date(&tpl, "form[0].datetime_first[0]", "261018"), None);
    }
}
