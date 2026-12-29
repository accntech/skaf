use super::*;
use crate::custom_dict::dict_test_lock;
use crate::tests::czech_test_dict as cs;
use proof::ProofLang;

struct Dictionary {
    locale: &'static str,
    rules: &'static str,
    words: &'static str,
}

impl Dictionary {
    fn dictionary(&self) -> String {
        let entries: Vec<_> = self.words.split_whitespace().collect();
        format!("{}\n{}\n", entries.len(), entries.join("\n"))
    }
    fn install(&self) {
        let dic = self.dictionary();
        let aff = self.rules;
        match self.locale {
            "it_IT" => proof::it::install_dictionary(aff, &dic),
            "pt_BR" => proof::pt::install_dictionary(aff, &dic),
            "pl_PL" => proof::pl::install_dictionary(aff, &dic),
            "id_ID" => proof::id::install_dictionary(aff, &dic),
            "es_ES" => proof::es::install_dictionary(ProofLang::Es, aff, &dic),
            "es_UY" => proof::es::install_dictionary(ProofLang::EsUy, aff, &dic),
            _ => panic!("unknown fixture locale {}", self.locale),
        }
        .unwrap();
    }
}

const ES: &str = "SET UTF-8\nTRY aeiouáéíóúbcdfghjklmnñpqrstvwxyz\nREP 2\nREP b v\nREP v b\nSFX S Y 1\nSFX S 0 s [aeiou]\n";
const LEXICONS: &[Dictionary] = &[
    Dictionary {
        locale: "it_IT", rules: "SET UTF-8\nTRY aeiouèàcfmrs\nREP 1\nREP caffe caffè\n", words: "mare casa oggi caffè roma e per disse"
    },
    Dictionary {
        locale: "pl_PL",
        rules: "SET UTF-8\nTRY aoęółżźbdefghijkmnprstuwyz\nMAP 2\nMAP żz\nMAP óo\nREP 2\nREP rz ż\nREP ż rz\n",
        words: "rzeka płynie w ogóle wiem tak że to a jaźń gęślą zażółć lubię wodę",
    },
    Dictionary {
        locale: "id_ID",
        rules: "SET UTF-8\nTRY iaeouklhsrmn\nSFX M Y 1\nSFX M 0 an .\n",
        words: "di makan/M saya sekolah kami bermain anak rumah buku baca",
    },
    Dictionary {
        locale: "pt_BR",
        rules: "SET UTF-8\nTRY aeioçãurdhstln\nMAP 1\nMAP aáã\nFORBIDDENWORD X\n",
        words: "ele ela coração e muito disse hoje não é saudade seja que frequencia/X",
    },
    Dictionary { locale: "es_UY", rules: ES, words: "venir decir tener del prueba/S es esto una corrector también" },
    Dictionary { locale: "es_ES", rules: ES, words: "habéis venido una prueba/S del es esto corrector decir también" },
];

fn marked(sentence: &str, language: &str) -> Session {
    let mut e = Session::new(Document::from_text(sentence));
    action(&mut e, "select.all");
    run(&mut e, "review.language", json!({"default":true,"lang":language}));
    e
}
fn issues(e: &mut Session) -> Vec<Value> {
    let Value::Array(items) = action(e, "review.issues") else { panic!("expected issues array") };
    items
}
fn spelling(e: &mut Session) -> Vec<Value> {
    issues(e).into_iter().filter(|v| v["kind"] == "spelling").collect()
}
fn has(issue: &Value, word: &str, fix: &str) -> bool {
    issue["text"] == word && issue["suggestions"].as_array().is_some_and(|values| values.iter().any(|v| v == fix))
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn dictionary_location_is_validated_and_searchable() {
    let _serial = dict_test_lock();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            proof::set_dictionaries_folder(None);
        }
    }
    let _restore = Reset;
    for source in LEXICONS {
        for (extension, data) in [("aff", source.rules.to_string()), ("dic", source.dictionary())] {
            std::fs::write(path.join(source.locale).with_extension(extension), data).unwrap();
        }
    }
    std::fs::write(path.join("cs_CZ.dic"), cs::DIC).unwrap();
    std::fs::write(path.join("cs_CZ.aff"), cs::AFF).unwrap();
    let mut e = s();
    for folder in [json!(path.join("absent")), json!(false), json!("folder/relative")] {
        assert!(e.run("file.options", &json!({"dictionariesFolder":folder})).is_err());
        assert!(e.prefs.dictionaries_folder.is_none());
    }
    let response = run(&mut e, "file.options", json!({"dictionariesFolder":path}));
    assert_eq!(response["dictionariesFolder"], json!(path));
    assert_eq!(serde_json::to_value(&e.prefs).unwrap()["dictionariesFolder"], json!(path));
    let list = response["dictionaries"].as_array().unwrap();
    assert_eq!(list.iter().filter(|v| v["language"] == "es").count(), 4);
    for source in LEXICONS {
        let expected = path.join(source.locale).with_extension("dic");
        assert!(list.iter().any(|v| v["file"] == json!(expected)), "{}", source.locale);
        assert_eq!(proof::hunspell::find(&[source.locale]).unwrap().1, expected);
    }
    let mut test = marked("Płynie rzeka żeka", "pl-PL");
    let problems = spelling(&mut test);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0]["text"], "żeka");
}

#[test]
fn localized_spelling_corrections_keep_the_grammar_finding() {
    let _serial = cs::install();
    for lexicon in LEXICONS {
        lexicon.install();
    }
    for (tag, normalized, sentence, bad, good, extra) in [
        ("pt_br", "pt-BR", "Hoje coraçao, ele ele disse.", "coraçao", "coração", None),
        ("id_id", "id-ID", "Kami di sekolha, anak anak bermain.", "sekolha", "sekolah", None),
        ("it_it", "it-IT", "Oggi caffe, roma roma disse.", "caffe", "caffè", None),
        ("cs_cz", "cs-CZ", "Město pocitac. Škola škola.", "pocitac", "počítač", None),
        ("es_es", "es-ES", "Una prueva del corector. Habéis venido?", "prueva", "prueba", Some(("corector", "corrector"))),
        ("pl_pl", "pl-PL", "Płynie żeka, wogóle wiem że tak.", "żeka", "rzeka", Some(("wogóle", "w ogóle"))),
    ] {
        let mut e = marked(sentence, tag);
        assert_eq!(e.doc.styles.default_chr.lang.as_deref(), Some(normalized));
        assert_eq!(action(&mut e, "format.state")["lang"], normalized);
        let original = issues(&mut e);
        assert_eq!(original.len(), 2 + usize::from(extra.is_some()), "{original:?}");
        assert!(original.iter().all(|i| i["lang"] == tag[..2]));
        assert!(original.iter().any(|issue| has(issue, bad, good)), "{original:?}");
        action(&mut e, "caret.docStart");
        assert_eq!(action(&mut e, "review.spelling")["text"], bad);
        run(&mut e, "review.applySuggestion", json!({"text":good}));
        assert!(text(&e).contains(good));
        if let Some((other, suggestion)) = extra {
            assert!(original.iter().any(|issue| has(issue, other, suggestion)));
            run(&mut e, "review.addToDictionary", json!({"word":other}));
        } else {
            select(&mut e, good);
            let token = format!("zz{}novel", &tag[..2]);
            run(&mut e, "text.insert", json!({"text":token}));
            assert_eq!(spelling(&mut e).len(), 1);
            run(&mut e, "review.addToDictionary", json!({"word":token}));
        }
        let remaining = issues(&mut e);
        assert_eq!(remaining.len(), 1, "{remaining:?}");
        assert_eq!(remaining[0]["kind"], "grammar");
    }
}

#[test]
fn dialect_changes_recheck_words_and_docx_keeps_run_overrides() {
    let _serial = dict_test_lock();
    for (tag, bad, good) in
        [("en-US", "colour", "color"), ("en_GB", "center", "centre"), ("en-CA", "organise", "organize"), ("en-AU", "analyze", "analyse")]
    {
        let mut e = marked(&format!("The {bad}."), tag);
        let flags = spelling(&mut e);
        assert_eq!(flags.len(), 1, "{tag}");
        assert_eq!(flags[0]["suggestions"][0], good);
        action(&mut e, "caret.docStart");
        assert_eq!(action(&mut e, "review.spelling")["text"], bad);
        run(&mut e, "review.applySuggestion", json!({"text":good}));
        assert_eq!(text(&e), format!("The {good}."));
    }
    LEXICONS[1].install();
    for (lang, first, second, other, wrong) in
        [("en-GB", "The color.", "The centre.", "en-US", "color"), ("pl-PL", "Płynie żeka.", "Hello wrold.", "en-GB", "żeka")]
    {
        let mut e = marked(&format!("{first} {second}"), lang);
        select(&mut e, second);
        run(&mut e, "review.language", json!({"lang":other}));
        let mut back = Session::new(roundtrip(&e.doc));
        assert_eq!(back.doc.styles.default_chr.lang.as_deref(), Some(lang));
        let before = spelling(&mut e);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0]["text"], wrong);
        assert_eq!(before, spelling(&mut back));
    }
}

#[test]
fn normalization_keeps_byte_offsets_and_personal_exceptions() {
    let _serial = dict_test_lock();
    for dict in LEXICONS.iter().filter(|d| d.locale.starts_with("es")) {
        dict.install();
    }
    let a = "zqsole\u{301}ado";
    let b = "zqma\u{301}gica";
    let input = format!("esto {a} y {b}");
    let mut e = marked(&input, "es-ES");
    let flags = spelling(&mut e);
    assert_eq!(flags.len(), 2);
    for ((id, token), flag) in [("review.addToDictionary", a), ("review.ignoreAll", b)].into_iter().zip(flags) {
        assert_eq!(flag["text"], token);
        assert_eq!(flag["start"]["off"], input.find(token).unwrap());
        run(&mut e, id, json!({"word":token}));
    }
    assert!(issues(&mut e).is_empty());
    run(&mut e, "document.setText", json!({"text":"esto zqsoléado y zqmágica"}));
    action(&mut e, "select.all");
    run(&mut e, "review.language", json!({"lang":"es-ES"}));
    assert!(issues(&mut e).is_empty());
    for (tag, n) in [("es-UY", 1), ("es-ES", 4)] {
        let mut session = marked("Vení, decime qué tenés.", tag);
        assert_eq!(spelling(&mut session).len(), n);
    }
}

#[test]
fn turkish_suggestions_work_without_system_dictionaries() {
    let _serial = dict_test_lock();
    proof::tr::install_dictionary("SET UTF-8\nTRY aeinorstuz\nREP 1\nREP rn nr\n", "4\nsana\nsonra\nönce\nbana\n").unwrap();
    let mut tr = marked("Sana sonra sorna", "tr-TR");
    assert!(spelling(&mut tr).iter().any(|v| has(v, "sorna", "sonra")));
    run(&mut tr, "review.addToDictionary", json!({"word":"sorna"}));
    assert!(spelling(&mut tr).iter().all(|v| v["text"] != "sorna"));
}
