use super::super::sources as source_ops;
use super::*;

fn use_style(s: &mut Session, style: &str) {
    command(s, "references.citationStyle", json!({"style":style}));
}

fn store(s: &mut Session, entry: Value) {
    command(s, "references.sources", json!({"add":entry}));
}

fn cite_tag(s: &mut Session, tag: &str, pages: Option<&str>) -> Value {
    let mut request = json!({"tag":tag});
    if let Some(pages) = pages {
        request["pages"] = json!(pages);
    }
    command(s, "references.citation", request)
}

fn bibliography(s: &mut Session) {
    tail(s, true);
    action(s, "references.bibliography");
}

fn tags(s: &Session) -> Vec<&str> {
    s.doc.sources.iter().map(|source| source.tag.as_str()).collect()
}

#[test]
fn bibliography_round_trip_preserves_metadata_styles_and_live_citations() {
    let mut s = editor("Source ");
    let book = json!({
        "author":"Patel, Ina; Wong, Jia","title":"Coastal Archives","year":"2022",
        "publisher":"Ocean Books","city":"Sydney","editor":"Green, Uma","edition":"3rd",
        "issue":"6","month":"9","day":"18","accessed":"2025-01-15","doi":"10.1000/183"
    });
    command(&mut s, "references.citation", json!({"source": book}));
    assert!(text(&s).contains("(Patel & Wong, 2022)"));
    bibliography(&mut s);
    assert!(text(&s).contains("Patel, I., & Wong, J. (2022). Coastal Archives. Ocean Books."));
    use_style(&mut s, "MLA");
    assert!(text(&s).contains("(Patel and Wong)"));
    use_style(&mut s, "IEEE");
    assert!(text(&s).contains("[1]"));
    use_style(&mut s, "Harvard (Anglia)");
    let mut opened = reopen(&s);
    let [source] = opened.doc.sources.as_slice() else { panic!("a single source expected") };
    for (actual, want) in [
        (&source.author, "Patel, Ina; Wong, Jia"),
        (&source.title, "Coastal Archives"),
        (&source.editor, "Green, Uma"),
        (&source.edition, "3rd"),
        (&source.issue, "6"),
        (&source.month, "9"),
        (&source.day, "18"),
        (&source.accessed, "2025-01-15"),
        (&source.doi, "10.1000/183"),
    ] {
        assert_eq!(actual, want);
    }
    assert_eq!(opened.doc.settings.bib_style.as_deref(), Some("Harvard (Anglia)"));
    assert_eq!(opened.bib_style, "Harvard (Anglia)");
    use_style(&mut opened, "Harvard (Anglia)");
    assert!(text(&opened).contains("(Patel and Wong, 2022)"));
    assert!(text(&opened).contains("Patel, I. and Wong, J., 2022. Coastal Archives. Sydney: Ocean Books."));
    let mut fresh = editor("");
    assert_eq!(fresh.bib_style, "APA");
    fresh.set_document(opened.doc);
    assert_eq!(fresh.bib_style, "Harvard (Anglia)");
}

#[test]
fn corporate_names_keep_their_word_order_and_author_sort_position() {
    let mut s = editor("Sources ");
    let organization = "Solar Standards Council";
    command(
        &mut s,
        "references.citation",
        json!({"source":{
            "kind":"report","corporate":organization,"title":"Solar Access","year":"2023","publisher":"Public Press","city":"Dublin"
        }}),
    );
    typing(&mut s, " and ");
    command(&mut s, "references.citation", json!({"source":{"author":"Adams, Noor","title":"Access Guide","year":"2020"}}));
    bibliography(&mut s);
    let apa = text(&s);
    assert_eq!(s.doc.sources[0].tag, "Sol23");
    assert!(apa.contains(&format!("({organization}, 2023)")));
    assert!(apa.contains(&format!("{organization}. (2023). Solar Access. Public Press.")));
    assert!(apa.find("Adams, N. (2020)").unwrap() < apa.find(&format!("{organization}. (2023)")).unwrap());
    for style in &STYLES {
        use_style(&mut s, style.name);
        let output = text(&s);
        let cited = output.lines().find(|line| line.contains("Solar Access")).unwrap();
        assert!(cited.contains(organization), "{} {cited}", style.name);
        assert!(!cited.to_ascii_lowercase().contains("council, s"));
    }
}

#[test]
fn updating_fields_only_installs_entry_styles_when_a_bibliography_exists() {
    let mut s = editor("Simple note");
    action(&mut s, "select.all");
    action(&mut s, "references.updateFields");
    assert!(s.doc.styles.get(ENTRY_STYLE).is_none());
    tail(&mut s, true);
    command(&mut s, "references.citation", json!({"source":{"author":"Young, Lee","title":"Record","year":"2017"}}));
    bibliography(&mut s);
    assert!(s.doc.styles.get(ENTRY_STYLE).is_some());
}

#[test]
fn source_edits_refresh_fields_without_renaming_or_selecting_the_wrong_source() {
    for use_inline in [true, false] {
        let mut s = editor("");
        store(&mut s, json!({"author":"Fern, Ash","title":"Focus","year":"2003"}));
        store(&mut s, json!({"author":"Yu, Bo","title":"Farther","year":"2007"}));
        let update = json!({"tag":"Fer03","author":"Lake, Jules","title":"Focus, updated","year":"2011"});
        if use_inline {
            assert_eq!(command(&mut s, "references.citation", json!({"source":update}))["tag"], "Fer03");
        } else {
            cite_tag(&mut s, "Fer03", None);
            store(&mut s, update);
        }
        assert_eq!(tags(&s), ["Fer03", "Yu07"]);
        assert_eq!(fields(&s), [("CITATION Fer03", "(Lake, 2011)")]);
    }
}

#[test]
fn tag_generation_is_stable_with_collisions_nonascii_names_and_missing_data() {
    let mut s = editor("");
    for (author, year, tag) in [
        ("Doe", "2014", None),
        ("Doe", "2014", None),
        ("Doe", "2014", None),
        ("Wu", "1999", None),
        ("", "", None),
        ("", "", None),
        ("Ünal, Ece", "7", None),
        ("O'Neil", "20x5", None),
        ("James", "2007", Some("Exact")),
    ] {
        let mut source = json!({"author":author,"title":"Sample","year":year});
        if let Some(tag) = tag {
            source["tag"] = json!(tag);
        }
        store(&mut s, source);
    }
    assert_eq!(tags(&s), ["Doe14", "Doe141", "Doe142", "Wu99", "Src", "Src1", "Üna7", "ONe05", "Exact"]);
}

fn two(s: &mut Session) {
    store(
        s,
        json!({"tag":"Book","author":"Patel, Ina; Wong, Jia","title":"Atlas of Shores","year":"2022","publisher":"Ocean Books","city":"Sydney"}),
    );
    store(
        s,
        json!({"tag":"Paper","author":"Adams, Noor","title":"Oceans and Estuaries","year":"2018","journal":"Coastal Review","volume":"7","pages":"13-21"}),
    );
}

#[test]
fn author_date_styles_render_name_pages_and_article_publication_details() {
    let mut s = editor("");
    two(&mut s);
    cite_tag(&mut s, "Book", Some("12"));
    cite_tag(&mut s, "Paper", None);
    bibliography(&mut s);
    for (style, lead, article, book) in [
        (
            "Harvard (Anglia)",
            "(Patel and Wong, 2022, p. 12)(Adams, 2018)",
            "Adams, N., 2018. Oceans and Estuaries. Coastal Review, 7, pp. 13-21.",
            "Patel, I. and Wong, J., 2022. Atlas of Shores. Sydney: Ocean Books.",
        ),
        (
            "ISO 690 - First Element and Date",
            "(Patel and Wong 2022, p. 12)(Adams 2018)",
            "ADAMS, Noor, 2018. Oceans and Estuaries. Coastal Review, 7, 13-21.",
            "PATEL, Ina and WONG, Jia, 2022. Atlas of Shores. Sydney: Ocean Books.",
        ),
        (
            "turabian",
            "(Patel and Wong 2022, 12)(Adams 2018)",
            "Adams, Noor. “Oceans and Estuaries.” Coastal Review 7 (2018): 13-21.",
            "Patel, Ina, and Jia Wong. Atlas of Shores. Sydney: Ocean Books, 2022.",
        ),
    ] {
        use_style(&mut s, style);
        let output = text(&s);
        assert!(output.starts_with(lead), "{output}");
        assert!(output.contains(&format!("{article}\n{book}")), "{output}");
    }
    let unknown = s.run("references.citationStyle", &json!({"style":"Vancouver"})).unwrap_err();
    assert!(unknown.to_string().contains("Turabian"));
    assert_eq!(s.bib_style, "Turabian");
}

#[test]
fn citation_order_numbering_updates_after_inserting_an_earlier_reference() {
    let mut s = editor("Later ");
    two(&mut s);
    use_style(&mut s, "ISO 690 (numerical)");
    tail(&mut s, false);
    cite_tag(&mut s, "Book", Some("12"));
    assert_eq!(fields(&s)[0].1, "(1, p. 12)");
    action(&mut s, "caret.docStart");
    cite_tag(&mut s, "Paper", None);
    bibliography(&mut s);
    for (style, line, entry, book) in [
        (
            "ISO 690 (numerical)",
            "(1)Later (2, p. 12)",
            "1. ADAMS, Noor. Oceans and Estuaries. Coastal Review. 2018, 7, 13-21.",
            "2. PATEL, Ina and WONG, Jia. Atlas of Shores. Sydney: Ocean Books, 2022.",
        ),
        (
            "GB/T 7714",
            "[1]Later [2, 12]",
            "[1] ADAMS N. Oceans and Estuaries[J]. Coastal Review, 2018, 7: 13-21.",
            "[2] PATEL I, WONG J. Atlas of Shores[M]. Sydney: Ocean Books, 2022.",
        ),
        (
            "SIST02",
            "(1)Later (2, p. 12)",
            "1) Adams, Noor. Oceans and Estuaries. Coastal Review. 2018, vol. 7, p. 13-21.",
            "2) Patel, Ina; Wong, Jia. Atlas of Shores. Sydney, Ocean Books, 2022.",
        ),
        (
            "IEEE",
            "[1]Later [2]",
            "[1] N. Adams, “Oceans and Estuaries,” Coastal Review, 7, 13-21, 2018.",
            "[2] I. Patel, J. Wong, “Atlas of Shores,” Sydney: Ocean Books, 2022.",
        ),
    ] {
        use_style(&mut s, style);
        let output = text(&s);
        assert!(output.starts_with(line), "{output}");
        assert!(output.contains(&format!("{entry}\n{book}")), "{output}");
    }
}

#[test]
fn gost_uses_selected_sort_key_and_recognizes_office_style_aliases() {
    let mut s = editor("");
    two(&mut s);
    cite_tag(&mut s, "Book", None);
    cite_tag(&mut s, "Paper", Some("15"));
    bibliography(&mut s);
    let paper = "Adams N. Oceans and Estuaries // Coastal Review. – 2018. – Vol. 7. – P. 13-21.";
    let book = "Patel I., Wong J. Atlas of Shores. – Sydney : Ocean Books, 2022.";
    for (style, expect, first, second) in [("\\GostName.XSL", "[2][1, p. 15]", paper, book), ("GOST - Title Sort", "[1][2, p. 15]", book, paper)] {
        use_style(&mut s, style);
        let output = text(&s);
        assert!(output.starts_with(expect));
        assert!(output.contains(&format!("1. {first}\n2. {second}")), "{output}");
    }
    assert_eq!(find_style("ISO 690 - Numerical Reference").map(|x| x.name), Some("ISO 690 (numerical)"));
    assert_eq!(find_style("Harvard - Anglia 2008").map(|x| x.name), Some("Harvard (Anglia)"));
    assert!(find_style("").is_none() && find_style("Vancouver").is_none());
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn importing_word_sources_skips_empty_entries_and_is_undoable_and_idempotent() {
    fn entry(tag: Option<&str>, kind: &str, title: &str, who: Option<(&str, &str)>) -> String {
        let mut xml = format!("<b:Source><b:SourceType>{kind}</b:SourceType><b:Title>{title}</b:Title>");
        if let Some(tag) = tag {
            xml += &format!("<b:Tag>{tag}</b:Tag>");
        }
        if let Some((family, given)) = who {
            xml += &format!(
                "<b:Year>2022</b:Year><b:Author><b:Author><b:NameList><b:Person><b:Last>{family}</b:Last><b:First>{given}</b:First></b:Person></b:NameList></b:Author></b:Author>"
            );
        }
        xml + "</b:Source>"
    }

    let directory = tempfile::tempdir().unwrap();
    let source_file = directory.path().join("Sources.xml");
    let header =
        r#"<b:Sources xmlns:b="http://schemas.openxmlformats.org/officeDocument/2006/bibliography" SelectedStyle="\APA.XSL" StyleName="APA">"#;
    let raw = format!(
        "{header}{}{}{}{}{}{}",
        entry(Some("Primary"), "Book", "Main Title", Some(("Smith", "Lee"))),
        entry(None, "Book", "", None),
        entry(None, "JournalArticle", "Secondary Title", Some(("Patel", "Ina"))),
        entry(None, "Book", "Third Title", Some(("Patel", "Ina"))),
        entry(None, "Book", "Unknown Author", None),
        "</b:Sources>"
    );
    std::fs::write(&source_file, raw).unwrap();
    let mut s = editor("");
    let request = json!({"import":source_file});
    command(&mut s, "references.sources", request.clone());
    assert!(s.dirty);
    assert_eq!(tags(&s), ["Primary", "Pat22", "Pat221", "Src"]);
    assert_eq!(s.doc.sources[0].author, "Smith, Lee");
    assert_eq!(s.doc.sources[0].title, "Main Title");
    assert_eq!(s.doc.sources[1].kind, "article");
    action(&mut s, "edit.undo");
    assert!(s.doc.sources.is_empty());
    command(&mut s, "references.sources", request.clone());
    s.doc.sources[0].title = "Locally edited".into();
    command(&mut s, "references.sources", request);
    assert_eq!(tags(&s), ["Primary", "Pat22", "Pat221", "Src"]);
    assert_eq!(s.doc.sources[0].title, "Locally edited");

    let bad = directory.path().join("unrelated.xml");
    std::fs::write(&bad, "<html><body>Unrelated</body></html>").unwrap();
    assert!(s.run("references.sources", &json!({"import":bad})).unwrap_err().to_string().contains("not a Word document"));
}

fn cached_fields(codes: impl IntoIterator<Item = String>, cache: &str) -> Paragraph {
    let mut para = Paragraph::new();
    for code in codes {
        let stored = if cache.is_empty() { ImportedField::NoResult } else { ImportedField::NeedsRefresh(cache) };
        append_imported_field(&mut para, code, stored);
    }
    para
}

#[test]
fn field_refresh_is_case_sensitive_keeps_first_duplicate_and_preserves_missing_caches() {
    let mut doc = Document::new();
    doc.body[0] = skaf_docs_model::para_block(cached_fields(["T", "P", "missing", "t", "P"].map(|tag| format!("CITATION {tag}")), "Cache"));
    doc.sources = [
        ("P", "Zulu, Jo", "Zoo"),
        ("T", "Alpha, Mei", "Alps"),
        ("P", "Bravo, Ty", "Bee"),
        ("t", "Middle, Lea", "Map"),
        ("unused", "Other, Lee", "Unused"),
    ]
    .map(|(tag, author, title)| Source { tag: tag.into(), author: author.into(), title: title.into(), year: "2024".into(), ..Default::default() })
    .into();
    let mut s = Session::new(doc.clone());
    let original = doc.body[0].as_para().unwrap();
    for style in &STYLES {
        s.bib_style = style.name.into();
        let order = source_ops::bib_order(&s.doc, style, None);
        let expected = if style.order == Order::Cited { vec![1, 0, 3] } else { vec![1, 2, 3, 0] };
        assert_eq!(order, expected);
        update_citations(&mut s).unwrap();
        let p = s.doc.body[0].as_para().unwrap();
        for (i, (source, ordinal)) in [(Some(1), 1), (Some(0), 2), (None, 0), (Some(3), 3), (Some(0), 2)].into_iter().enumerate() {
            let want = source.map_or("Cache".into(), |source| cite(&doc.sources[source], style.name, ordinal, ""));
            let InlineObject::Field { instr, result, locked, dirty, code, form } = &p.objects[i] else { panic!("citation") };
            assert!(matches!(&original.objects[i],InlineObject::Field{instr:old,..} if old==instr));
            assert_eq!(result, &want, "{}", style.name);
            assert!(!locked && *dirty && !*code && form.is_empty());
        }
        assert_eq!(s.doc.sources, doc.sources);
    }
    s.doc.body.clear();
    assert_eq!(source_ops::bib_order(&s.doc, style("IEEE"), None), [0, 1, 2, 3, 4]);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(coverage, ignore = "coverage instrumentation skews the measured time")]
fn citation_refresh_scales_with_sources_and_fields() {
    use std::time::Instant;
    fn big(count: usize) -> Session {
        let mut doc = Document::new();
        let p = cached_fields((0..count).rev().map(|n| format!("CITATION Ref{n}")), "");
        doc.body[0] = skaf_docs_model::para_block(p);
        doc.sources = (0..count).map(|n| Source { tag: format!("Ref{n}"), ..Default::default() }).collect();
        let mut s = Session::new(doc);
        s.bib_style = "IEEE".into();
        s
    }
    fn speed(s: &mut Session, batch: usize) -> f64 {
        update_citations(s).unwrap();
        (0..5)
            .map(|_| {
                let now = Instant::now();
                for _ in 0..batch {
                    update_citations(s).unwrap();
                }
                now.elapsed().as_secs_f64() / batch as f64
            })
            .fold(f64::INFINITY, f64::min)
    }
    let mut small = big(2000);
    let mut large = big(16_000);
    let ratio = speed(&mut large, 1) / speed(&mut small, 8);
    assert!(ratio < 32., "Citation update took {ratio:.2} times as long for eight times the data");
    assert!(fields(&large).iter().enumerate().all(|(i, (_, result))| *result == format!("[{}]", i + 1)));
}

#[test]
fn removing_a_source_changes_the_session_only_when_present() {
    let mut s = editor("");
    store(&mut s, json!({"tag":"field-guide", "title":"Birds at dawn"}));
    assert_eq!(tags(&s), ["field-guide"]);
    s.dirty = false;
    let request = json!({"remove":"field-guide"});
    let reply = source_ops::sources(&mut s, &request).unwrap();
    assert_eq!(reply, json!([]));
    assert!(s.dirty);
    s.dirty = false;
    assert_eq!(source_ops::sources(&mut s, &request).unwrap(), reply);
    assert!(!s.dirty);
    let combined = json!({"remove":"notes", "add":{"tag":"notes","title":"Notes"}});
    assert_eq!(source_ops::sources(&mut s, &combined).unwrap(), json!([]));
}
