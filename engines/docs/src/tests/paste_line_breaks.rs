use crate::Session;
use serde_json::{Value, json};
use skaf_docs_formats::html::keep_text_breaks;
use skaf_docs_model::{Document, StoryRef};

struct Example<'a> {
    html: &'a str,
    plain: &'a str,
    expected: &'a str,
}

#[derive(Clone, Copy)]
enum Paste {
    Original,
    Merge,
    Nested,
    Special,
}

impl Paste {
    const ALL: [Self; 4] = [Self::Original, Self::Merge, Self::Nested, Self::Special];

    fn apply(self, input: Option<&str>, plain: &str) -> Session {
        let mut editor = Session::new(Document::new());
        let command = match self {
            Self::Original => "edit.paste",
            Self::Merge => "edit.pasteMerge",
            Self::Nested => "edit.pasteNestedTable",
            Self::Special => "edit.pasteSpecial",
        };
        let mut params = json!({"text": plain, "privateClipboard": false});
        if let Some(html) = input {
            params["html"] = Value::from(html);
        }
        if matches!(self, Self::Special) {
            params["as"] = Value::from("html");
        }
        editor.run(command, &params).unwrap_or_else(|err| panic!("{command} failed on {input:?}: {err}"));
        editor
    }

    fn verify(self, case: Example<'_>) {
        let editor = self.apply(Some(case.html), case.plain);
        let actual = editor.doc.plain_text(StoryRef::Body);
        assert_eq!(actual, case.expected, "HTML inputs use the clipboard's break positions for {:?}", case.html);
    }
}

#[test]
fn reconcile_line_breaks_with_the_plain_representation() {
    for (html, plain, expected) in [
        ("<p>Tickets\n  sold</p>\n<p class='venue'>Oak Hall\nBalcony</p>", "Tickets sold\n\nOak Hall\nBalcony", "Tickets sold\nOak Hall\nBalcony"),
        (
            "<p>Tickets\n  sold</p><p class='venue'>Oak Hall\nBalcony</p>",
            "Tickets sold\r\n\r\nOak Hall\r\nBalcony",
            "Tickets sold\nOak Hall\nBalcony",
        ),
        ("<em class='stop'>Observatory</em>  <em class='stop'>Planetarium</em>", "Observatory\nPlanetarium", "Observatory\nPlanetarium"),
        (
            "<a class='ref' href='#moon'>Moon show</a>\n\n\n  <a class='ref' href='#earth'>Earth show</a>",
            "Moon show\nEarth show",
            "Moon show\nEarth show",
        ),
        ("<p style='white-space:pre-wrap'>Iron\r\nframe</p>", "Iron\r\nframe", "Iron\nframe"),
        ("<p class='label'>Iron\r\nframe</p>", "Iron\r\nframe", "Iron\nframe"),
    ] {
        Paste::Original.verify(Example { html, plain, expected });
    }
    for first in ["<p>Mine shaft</p>", "<pre>Mine shaft</pre>"] {
        Paste::Original.verify(Example {
            html: &format!("{first}<p class='subhead'>Mine\nshaft</p>"),
            plain: "Mine shaft\n\nMine\nshaft",
            expected: "Mine shaft\nMine\nshaft",
        });
    }
    let editor = Paste::Original.apply(Some("<pre>Mine\nshaft</pre><p>Mine\nshaft</p>"), "Mine\nshaft\n\nMine shaft");
    let text = editor.doc.plain_text(StoryRef::Body);
    assert!(text.starts_with("Mine\nshaft") && text.ends_with("\nMine shaft"), "{text:?}");
}

#[test]
fn adjacent_html_elements_across_all_four_command_paths() {
    for paste in Paste::ALL {
        for (html, text) in [
            (
                "<p class='menu'>Opening <strong>at noon</strong>\n<em>Bread</em> &amp; butter\n\nDessert</p>",
                "Opening at noon\nBread & butter\n\nDessert",
            ),
            ("<a class='row' href='#pier'>North Pier</a><em class='row'>South Pier</em>", "North Pier\nSouth Pier"),
            ("<b style='display:block'>North Pier</b><b style='display:block'>South Pier</b>", "North Pier\nSouth Pier"),
            ("<em class='row'>North <b>Pier</b></em><em class='row'><b>So</b>uth Pier</em>", "North Pier\nSouth Pier"),
            ("<a class='row' href='#pier'>Nor<b>th</b> Pier</a><a class='row' href='#pier'>South Pier</a>", "North Pier\nSouth Pier"),
            ("<em class='row'>North Pier</em><em class='row'><b>Board</b><i>walk</i></em>", "North Pier\nBoardwalk"),
        ] {
            paste.verify(Example { html, plain: text, expected: text });
        }
    }
}

#[test]
fn join_inline_elements_and_keep_block_edges() {
    for (html, text) in [
        ("<b>Sun</b><i>rise</i> trail", "Sunrise trail"),
        ("<span>Sun</span><b>rise</b>", "Sunrise"),
        ("<span class='track'>North</span><span class='track'>bound</span>", "Northbound"),
        ("<span class='track'>North</span>\n   <span class='track'>bound</span>", "North bound"),
        ("<p><span>Sun</span><b>rise</b></p><p>trail</p>", "Sunrise\ntrail"),
        ("<em class='stop'>Cedar</em>\n <em class='stop'>Beech</em>\n <em class='stop'>Pine</em>", "Cedar\nBeech\nPine"),
        ("<i style='display: block'>Cedar</i>\n <i style='display: block'>Beech</i>", "Cedar\nBeech"),
        ("Loch <a class='stop'>Lagoon</a>", "Loch\nLagoon"),
        ("<em class='stop'>Loch</em> <a class='stop'>Lagoon</a>", "Loch\nLagoon"),
    ] {
        Paste::Original.verify(Example { html, plain: text, expected: text });
    }
}

#[test]
fn accept_html_only_and_ignore_an_oversized_plain_hint() {
    let oversized = format!("Roof\nterrace{}", " ".repeat(crate::cmd::paste::MAX_PASTE_BYTES));
    Paste::Original.verify(Example { html: "<p>Roof\nterrace</p>", plain: &oversized, expected: "Roof terrace" });
    let editor = Paste::Special.apply(None, "<p>\nDepart at\nsunrise\n</p>");
    assert_eq!(editor.doc.plain_text(StoryRef::Body), "Depart at sunrise");
}

#[test]
fn rewrite_only_confirmed_html_gaps_and_leave_whitespace_blocks_alone() {
    const A: &str = "<em class='stop'>West</em>";
    const B: &str = "<em class='stop'>East</em>";
    const C: &str = "<em class='stop'>Center</em>";
    let stops = format!("{A}{B}");
    let preformatted = format!("<pre>{stops}</pre>");
    for (source, text, expected) in [
        (stops.as_str(), "West\nEast", format!("{A}<br>{B}")),
        (&preformatted, "West\nEast", preformatted.clone()),
        (&stops, "South\nNorth", stops.clone()),
        (&stops, "West\nSouth", stops.clone()),
        (&format!("{A}{B}{C}"), "West\nEast Center", format!("{A}<br>{B}{C}")),
    ] {
        assert_eq!(keep_text_breaks(source, text), expected);
    }
}
