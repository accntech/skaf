//! Command surface for the language manager. Network consent is a separate
//! user preference and cannot be granted by a command.

use crate::{CmdError, CmdResult, CommandSpec, Session, p, packs};
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn specs() -> Vec<CommandSpec> {
    const MENU: &str = "File › Options › Language";
    let browse = CommandSpec::new("proof.packs", "Language Packs", MENU, list)
        .params(r#"{"refresh"?: bool} — List languages, installed packs and downloads. Set refresh to request the index when downloads are enabled. Check refreshing and errors for background results."#)
        .pure();
    let add = CommandSpec::new("proof.installPack", "Install Language Pack", MENU, install)
        .params(r#"{"locale": string} — Verify and install a language from proof.packs. Requires download permission. Check installing and errors when started is true."#)
        .when(available)
        .pure();
    let delete = CommandSpec::new("proof.removePack", "Remove Language Pack", MENU, remove)
        .params(r#"{"locale": string} — Uninstall the specified language pack from this profile."#)
        .when(available)
        .pure();
    vec![browse, add, delete]
}

fn available(_: &Session) -> Option<&'static str> {
    cfg!(target_arch = "wasm32").then_some("Install language packs using the desktop editor.")
}

fn locale_param(args: &Value) -> Result<String, CmdError> {
    match p::str(args, "locale") {
        None => Err(CmdError::Params("Supply a language tag in `locale`".into())),
        Some(text) => packs::parse_locale(text),
    }
}

fn list(session: &mut Session, args: &Value) -> CmdResult {
    if p::bool(args, "refresh").unwrap_or(false) {
        packs::start_refresh().map_err(CmdError::Failed)?;
        if let Some(reason) = packs::error("") {
            return Err(CmdError::Failed(reason));
        }
    }

    let service = packs::backend();
    let local = packs::installed();
    let mut present = HashSet::with_capacity(local.len());
    let mut installed = Vec::with_capacity(local.len());
    for entry in &local {
        present.insert(entry.locale.as_str());
        installed.push(json!({"name": entry.name, "licence": entry.licence, "locale": entry.locale}));
    }
    let catalog = packs::catalog();
    let mut rows = Vec::with_capacity(catalog.len());
    for entry in catalog.iter() {
        rows.push(json!({
            "name": entry.name, "locale": entry.locale, "class": entry.class,
            "spelling": entry.spelling, "hyphenation": entry.hyphenation,
            "size": entry.size, "source": entry.source_link(), "archive": entry.url,
            "licence": entry.licence, "installed": present.contains(entry.locale.as_str())
        }));
    }
    let failures = packs::errors().into_iter().map(|(key, msg)| (key, Value::String(msg))).collect();
    let mut result = json!({
        "available": service.is_some(),
        "network": service.as_ref().is_some_and(|s| s.network_on()),
        "index_override": service.and_then(|s| s.index_override()),
        "refreshing": packs::fetching(), "installing": packs::installing(),
        "languages": packs::your_languages(session),
    });
    result["errors"] = Value::Object(failures);
    result["installed"] = Value::Array(installed);
    result["packs"] = Value::Array(rows);
    Ok(result)
}

fn install(session: &mut Session, args: &Value) -> CmdResult {
    let id = locale_param(args)?;
    if packs::is_installed(&id) {
        return Ok(json!({"already": true, "installed": true, "locale": id}));
    }
    match packs::start_install(&id).map_err(CmdError::Failed)? {
        true => Ok(json!({"started": true, "locale": id})),
        false => {
            let Some(entry) = packs::installed().into_iter().find(|item| item.locale == id) else {
                return Err(CmdError::Failed(format!("Could not verify installation of {id}")));
            };
            session.relayout();
            Ok(json!({"installed": true, "locale": id, "licence": entry.licence, "name": entry.name}))
        }
    }
}

fn remove(session: &mut Session, args: &Value) -> CmdResult {
    let locale = locale_param(args)?;
    packs::remove(&locale).map_err(CmdError::Failed).map(|()| {
        session.relayout();
        json!({"installed":false,"locale":locale})
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        custom_dict::DICT_TEST_LOCK as LOCK,
        packs::{Backend, FixedBackend, Pack},
    };
    use std::sync::{Arc, Mutex, PoisonError, mpsc};
    use std::time::{Duration, Instant};

    /// The backend and notification callback are process-global. Own the
    /// shared test lock until both settings have been cleared.
    struct ProofTestScope {
        prior_backend: Option<Arc<dyn packs::Backend>>,
        prior_callback: Option<packs::Notify>,
        prior_directory: Option<std::path::PathBuf>,
        _exclusive: std::sync::MutexGuard<'static, ()>,
    }

    impl ProofTestScope {
        fn claim() -> Self {
            let lock = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            let prior_callback = packs::exchange_background(None);
            let prior_directory = skaf_docs_proof::packs::packs_dir();
            let prior_backend = packs::backend();
            Self { prior_backend, prior_callback, prior_directory, _exclusive: lock }
        }
    }

    impl Drop for ProofTestScope {
        fn drop(&mut self) {
            drop(packs::exchange_background(None));
            packs::set_backend(self.prior_backend.take());
            skaf_docs_proof::packs::set_packs_dir(self.prior_directory.take());
            drop(packs::exchange_background(self.prior_callback.take()));
        }
    }

    fn with_backend<T>(store: FixedBackend, test: impl FnOnce(&mut Session, &FixedBackend) -> T) -> T {
        let _scope = ProofTestScope::claim();
        let data = Arc::new(store);
        packs::set_backend(Some(data.clone()));
        test(&mut Session::new(crate::sample::sample_document()), &data)
    }

    // Simulate a cold catalog or control exactly when an install may commit.
    // Blocking is bounded so a failure cannot leave a test worker behind.
    struct TestStore {
        data: FixedBackend,
        release: Option<Mutex<mpsc::Receiver<()>>>,
    }
    const DEADLINE: Duration = Duration::from_secs(8);

    impl Backend for TestStore {
        fn installed(&self) -> Vec<packs::Installed> {
            self.data.installed()
        }
        fn remove(&self, id: &str) -> Result<(), String> {
            self.data.remove(id)
        }
        fn enable_network(&self) -> Result<(), String> {
            self.data.enable_network()
        }
        fn network_on(&self) -> bool {
            self.data.network_on()
        }
        fn index(&self) -> Result<Vec<Pack>, String> {
            if self.release.is_some() { self.data.index() } else { Ok(vec![]) }
        }
        fn packs_dir(&self) -> Option<std::path::PathBuf> {
            None
        }
        fn fetch_index(&self, token: &packs::Cancel) -> Result<Vec<Pack>, String> {
            self.data.fetch_index(token)
        }
        fn install(&self, item: &Pack, token: &packs::Cancel, report: &mut dyn FnMut(u64, u64)) -> Result<(), String> {
            if let Some(wait) = &self.release {
                report(1, item.size);
                wait.lock().unwrap().recv_timeout(DEADLINE).map_err(|e| e.to_string())?;
            }
            self.data.install(item, token, report)
        }
    }

    fn with_uncached<T>(data: FixedBackend, test: impl FnOnce(&mut Session, &FixedBackend) -> T) -> T {
        let _scope = ProofTestScope::claim();
        let remote = Arc::new(TestStore { data, release: None });
        packs::set_backend(Some(remote.clone()));
        test(&mut Session::new(skaf_docs_model::Document::new()), &remote.data)
    }

    fn wait_for_finish(before: u64) {
        let limit = Instant::now() + DEADLINE;
        while packs::finished() == before {
            assert!(Instant::now() < limit, "language worker did not finish");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn get(session: &mut Session) -> Value {
        session.run("proof.packs", &json!({})).unwrap()
    }

    #[test]
    fn manage_dutch_in_a_headless_session() {
        with_backend(FixedBackend::sample(), |session, store| {
            let initial = get(session);
            let rows = initial["packs"].as_array().unwrap();
            assert_eq!(rows.len(), 6);
            assert_eq!(initial["network"], false);
            assert!(initial["index_override"].is_null());
            let dutch = rows.iter().find(|row| row["locale"] == "nl").unwrap();
            assert_eq!(dutch["installed"], false);
            assert_eq!(dutch["licence"], "BSD-3-Clause");
            let id = json!({"locale":"nl"});
            let install = "proof.installPack";
            let remove = "proof.removePack";
            let refusal = session.run(install, &id).unwrap_err();
            assert!(refusal.to_string().contains("Downloads are disabled."));
            assert!(packs::installed().is_empty());
            store.enable_network().unwrap();
            let receipt = session.run(install, &json!({"locale":"NL"})).unwrap();
            assert_eq!(receipt["locale"], "nl");
            assert!(packs::is_installed("nl"));
            assert_eq!(session.run(install, &id).unwrap()["already"], true);
            let current = get(session);
            assert_eq!(current["installed"][0]["locale"], "nl");
            assert_eq!(current["installed"].as_array().unwrap().len(), 1);
            assert_eq!(session.run(remove, &id).unwrap()["installed"], false);
            assert!(!packs::is_installed("nl"));
            assert!(session.run(remove, &id).is_err());
            assert!(session.ui_requests.is_empty());
        });
    }

    #[test]
    fn dormant_document_reflows_after_each_dictionary_change() {
        with_backend(FixedBackend::sample(), |editor, store| {
            store.enable_network().unwrap();
            let mut background = Session::new(crate::sample::sample_document());
            for action in ["proof.installPack", "proof.removePack"] {
                let prior = background.layout();
                assert!(Arc::ptr_eq(&background.layout(), &prior));
                editor.run(action, &json!({"locale":"pl"})).unwrap();
                assert!(!Arc::ptr_eq(&background.layout(), &prior));
            }
        });
    }

    enum Scenario {
        Complete,
        Cancel,
        Restart,
        SwitchProfile,
    }

    fn exercise_job(mode: Scenario) {
        let _scope = ProofTestScope::claim();
        let (resume, waits) = mpsc::channel();
        let (wake, notified) = mpsc::channel();
        let source = Arc::new(TestStore { data: FixedBackend::sample(), release: Some(Mutex::new(waits)) });
        source.enable_network().unwrap();
        packs::set_backend(Some(source.clone()));
        packs::set_background(Some(Arc::new(move || {
            let _ = wake.send(());
        })));
        let mut editor = Session::new(skaf_docs_model::Document::new());
        let data = json!({"locale":"pl"});
        let baseline = packs::finished();
        assert_eq!(editor.run("proof.installPack", &data).unwrap()["started"], true);
        // Wait for the actual progress callback before testing concurrent commands.
        notified.recv_timeout(DEADLINE).unwrap();
        let running = get(&mut editor);
        assert_eq!(running["installing"][0]["locale"], "pl");
        assert_eq!(running["installing"][0]["done"], 1);
        assert_eq!(packs::installing().len(), 1);
        let err = editor.run("proof.removePack", &data).unwrap_err();
        assert!(err.to_string().contains("being installed"));

        if matches!(mode, Scenario::SwitchProfile) {
            packs::set_backend(Some(Arc::new(FixedBackend::sample())));
            resume.send(()).unwrap();
            let limit = Instant::now() + DEADLINE;
            while Arc::strong_count(&source) > 1 {
                assert!(Instant::now() < limit);
                std::thread::yield_now();
            }
            assert_eq!(baseline, packs::finished());
            assert!(source.installed().is_empty() && packs::installed().is_empty());
            assert!(packs::installing().is_empty() && packs::errors().is_empty());
            return;
        }

        if matches!(mode, Scenario::Cancel | Scenario::Restart) {
            packs::cancel("pl");
            assert!(packs::installing().is_empty());
            assert!(packs::remove("pl").unwrap_err().contains("still stopping"));
        }
        if matches!(mode, Scenario::Restart) {
            assert!(packs::start_install("pl").unwrap());
            let status = packs::installing();
            assert_eq!(status.len(), 1);
            assert_eq!(status[0].locale, "pl");
            resume.send(()).unwrap();
            notified.recv_timeout(DEADLINE).unwrap();
        }
        resume.send(()).unwrap();
        wait_for_finish(baseline);
        let listed = get(&mut editor);
        assert!(packs::installing().is_empty());
        assert_eq!(listed["installing"], json!([]));
        assert!(packs::errors().is_empty());
        assert!(packs::error("pl").is_none());
        if matches!(mode, Scenario::Cancel) {
            assert!(!packs::is_installed("pl"));
        } else {
            assert!(packs::is_installed("pl"));
            assert_eq!(listed["installed"][0]["locale"], "pl");
        }
        assert!(editor.ui_requests.is_empty());
    }

    #[test]
    fn progress_blocks_removal_until_publication() {
        exercise_job(Scenario::Complete)
    }
    #[test]
    fn cancellation_hides_progress_and_suppresses_errors() {
        exercise_job(Scenario::Cancel)
    }
    #[test]
    fn queued_retry_waits_for_the_cancelled_worker() {
        exercise_job(Scenario::Restart)
    }
    #[test]
    fn switching_profiles_retires_the_old_worker() {
        exercise_job(Scenario::SwitchProfile)
    }
    #[test]
    fn refreshing_equal_catalogs_still_invalidates_locale_lookups() {
        with_backend(FixedBackend::sample(), |session, backend| {
            let before = session.run("proof.packs", &json!({})).unwrap();
            let generation = packs::index_generation();
            backend.enable_network().unwrap();
            let after = session.run("proof.packs", &json!({"refresh": true})).unwrap();
            assert_eq!(after["packs"], before["packs"], "the fixture published the same catalog");
            assert_ne!(packs::index_generation(), generation);
        });
    }

    mod language_options {
        use super::*;
        use crate::packs::{LanguageRow, Proofing};

        fn tagged_document(passages: &[(&str, &str)]) -> Session {
            use skaf_docs_model::{CharProps, Document, Paragraph, para_block};
            let mut document = Document::new();
            document.body = passages
                .iter()
                .map(|&(text, language)| {
                    let format = CharProps { lang: Some(language.into()), ..CharProps::default() };
                    para_block(Paragraph::with_text(text, format))
                })
                .collect();
            Session::new(document)
        }

        fn rows_without_dictionaries(session: &Session) -> Vec<LanguageRow> {
            packs::your_languages_with(session, None, &|_| None)
        }

        fn find<'a>(rows: &'a [LanguageRow], tag: &str) -> &'a LanguageRow {
            rows.iter().find(|row| row.is_tag(tag) || row.pack.as_deref() == Some(tag)).unwrap_or_else(|| panic!("{tag} missing in {rows:?}"))
        }

        #[test]
        fn installed_languages_appear_in_options_and_the_command_response() {
            with_backend(FixedBackend::sample(), |session, backend| {
                let before = rows_without_dictionaries(session);
                let [english] = before.as_slice() else { panic!("expected only English: {before:?}") };
                assert!(english.default);
                assert_eq!(english.proofing, Proofing::BuiltIn);
                assert_eq!(english.pack, None);

                backend.enable_network().unwrap();
                assert_eq!(session.run("proof.installPack", &json!({"locale": "nl"})).unwrap()["installed"], true);
                let after = rows_without_dictionaries(session);
                assert_eq!(after.len(), before.len() + 1);
                let dutch = find(&after, "nl");
                assert_eq!(dutch.proofing, Proofing::Installed);
                assert!(dutch.installed && dutch.tags.is_empty() && !dutch.default);

                let state = session.run("proof.packs", &json!({})).unwrap();
                assert_eq!(state["languages"].as_array().unwrap().len(), after.len());
                assert!(state["languages"].as_array().unwrap().iter().any(|row| row["pack"] == "nl" && row["proofing"] == "installed"));
            });
        }

        #[test]
        fn options_rows_follow_document_languages_across_an_install_cycle() {
            with_backend(FixedBackend::sample(), |_, backend| {
                let mut session = tagged_document(&[
                    ("Bonjour", "fr-FR"),
                    ("ภาษาไทย", "th-TH"),
                    ("Cześć", "pl-PL"),
                    ("Merhaba", "tr-TR"),
                    ("Goedemorgen", "nl-NL"),
                ]);
                let before = rows_without_dictionaries(&session);
                let verify = |rows: &[LanguageRow], tag, offer, bytes, installed, proofing| {
                    let actual = find(rows, tag);
                    assert_eq!(actual.pack.as_deref(), offer, "{tag}");
                    assert_eq!(actual.size, bytes, "{tag}");
                    assert_eq!(actual.installed, installed, "{tag}");
                    assert_eq!(actual.proofing, proofing, "{tag}");
                };
                verify(&before, "nl-NL", Some("nl"), 1_950_000, false, Proofing::Install);
                verify(&before, "pl-PL", Some("pl"), 4_620_000, false, Proofing::GrammarBuiltIn);
                for tag in ["tr-TR", "th-TH"] {
                    verify(&before, tag, None, 0, false, Proofing::NotAvailable);
                }
                backend.enable_network().unwrap();
                session.run("proof.installPack", &json!({"locale": "nl"})).unwrap();
                verify(&rows_without_dictionaries(&session), "nl-NL", Some("nl"), 1_950_000, true, Proofing::Installed);
                session.run("proof.removePack", &json!({"locale": "nl"})).unwrap();
                assert_eq!(rows_without_dictionaries(&session), before);
            });
        }

        #[test]
        fn installed_catalan_does_not_claim_valencian_document_text() {
            let mut backend = FixedBackend::sample();
            let mut valencian = backend.packs.iter().find(|pack| pack.locale == "ca").unwrap().clone();
            valencian.locale = "ca-valencia".into();
            valencian.size = 321;
            backend.packs.insert(0, valencian);
            with_backend(backend, |_, backend| {
                let mut session = tagged_document(&[("Bon dia a tots", "ca-ES-valencia")]);
                assert_eq!(packs::missing(&session).iter().map(|p| p.locale.as_str()).collect::<Vec<_>>(), ["ca-valencia"]);
                let prior = find(&rows_without_dictionaries(&session), "ca-ES-valencia").clone();
                assert_eq!(prior.pack.as_deref(), Some("ca-valencia"));
                backend.enable_network().unwrap();
                session.run("proof.installPack", &json!({"locale": "ca"})).unwrap();
                let after = rows_without_dictionaries(&session);
                assert_eq!(find(&after, "ca-ES-valencia"), &prior);
                assert_eq!(find(&after, "ca").proofing, Proofing::Installed);
                assert_eq!(prior.proofing, Proofing::Install);
                assert!(!prior.installed);
            });
        }

        #[test]
        fn options_distinguish_own_and_system_dictionaries_and_english_defaults() {
            with_backend(FixedBackend::sample(), |_, _| {
                use std::path::PathBuf;
                let mut session = tagged_document(&[("Hello", "en-US"), ("Dzień dobry", "pl-PL"), ("Günaydın", "tr-TR")]);
                let dictionary = |tag: &str| match tag {
                    "pl-PL" => Some(PathBuf::from("/proofing/user/pl_PL.dic")),
                    "tr-TR" => Some(PathBuf::from("/proofing/system/tr_TR.dic")),
                    _ => None,
                };
                let discovered = packs::your_languages_with(&session, Some("/proofing/user"), &dictionary);
                assert_eq!(find(&discovered, "pl-PL").proofing, Proofing::OwnDictionary);
                assert_eq!(find(&discovered, "tr-TR").proofing, Proofing::SystemDictionary);

                session.run("review.language", &json!({"lang": "en-GB", "default": true})).unwrap();
                let rows = rows_without_dictionaries(&session);
                assert_eq!(rows.iter().filter(|row| row.default).flat_map(|row| &row.tags).collect::<Vec<_>>(), ["en-GB"]);
                for tag in ["en-GB", "en-US"] {
                    assert_eq!(find(&rows, tag).proofing, Proofing::BuiltIn);
                }
            });
        }

        #[test]
        fn changing_the_preferred_language_leaves_redo_and_document_content_intact() {
            with_backend(FixedBackend::sample(), |_, _| {
                let mut session = tagged_document(&[("Language test", "en-US")]);
                session.run("select.all", &json!({})).unwrap();
                session.run("text.insert", &json!({"text": "replacement"})).unwrap();
                session.run("edit.undo", &json!({})).unwrap();
                assert!(session.can_redo());

                let before = (session.rev(), session.undo_depth(), session.dirty, session.sel.clone(), session.doc.clone());
                session.run("review.language.preferred", &json!({"lang": "nl-NL"})).unwrap();
                assert_eq!(session.prefs.default_language.as_deref(), Some("nl-NL"));
                assert_eq!((session.rev(), session.undo_depth(), session.dirty, &session.sel), (before.0, before.1, before.2, &before.3));
                assert!(session.can_redo());
                assert!(session.doc.same_content(&before.4));
                assert_eq!(packs::document_languages(&session), ["en-US"]);
                for malformed in [json!({}), json!({"lang": "not a tag!!"})] {
                    assert!(session.run("review.language.preferred", &malformed).is_err());
                }
            });
        }

        #[test]
        fn malformed_preference_values_leave_a_usable_english_row() {
            with_backend(FixedBackend::sample(), |_, _| {
                let mut session = tagged_document(&[("Readable", "en-US")]);
                for (tag, folder) in [("x".repeat(10_000), Some("")), ("\u{0}-\u{202e}".into(), None)] {
                    session.prefs.default_language = Some(tag);
                    let rows = packs::your_languages_with(&session, folder, &|_| None);
                    assert_eq!(find(&rows, "en-US").proofing, Proofing::BuiltIn);
                }
            });
        }

        #[test]
        fn document_pack_offers_are_deduplicated_and_shrink_after_installing() {
            with_backend(FixedBackend::sample(), |plain, backend| {
                assert!(packs::missing(plain).is_empty(), "the English fixture does not need a pack");
                let mut session = tagged_document(&[
                    ("Nederlands", "nl-NL"),
                    ("Dzień dobry", "pl-PL"),
                    ("Deutsch", "de-DE"),
                    ("English", "en-US"),
                    ("Witam", "pl"),
                ]);
                assert!(packs::document_languages(&session).iter().any(|tag| tag == "nl-NL"));
                let offered = |s: &Session| packs::missing(s).into_iter().map(|pack| pack.locale).collect::<Vec<_>>();
                assert_eq!(offered(&session), ["nl", "pl"]);
                backend.enable_network().unwrap();
                session.run("proof.installPack", &json!({"locale": "pl"})).unwrap();
                assert_eq!(offered(&session), ["nl"]);
                assert!(!packs::proofable("zxx"));
            });
        }
    }

    #[test]
    fn invalid_locale_inputs_are_rejected_without_an_install_or_removal() {
        with_backend(FixedBackend::sample(), |session, backend| {
            backend.enable_network().unwrap();
            let arguments =
                [json!({}), json!({"locale": 5}), json!({"locale": "../../etc"}), json!({"locale": "x".repeat(10_000)}), json!({"locale": ""})];
            for command in ["proof.installPack", "proof.removePack"] {
                for params in &arguments {
                    assert!(session.run(command, params).is_err(), "{command} accepted {params}");
                }
            }
            assert!(session.run("proof.installPack", &json!({"locale": "tlh"})).unwrap_err().to_string().contains("no language pack for tlh"));
            assert!(packs::installed().is_empty());
        });
    }

    #[test]
    fn a_pack_backend_in_agent_mode_preserves_the_download_setting() {
        let mut enabled_by_agent = FixedBackend::sample();
        enabled_by_agent.require_user_consent();
        assert!(!enabled_by_agent.network_on());
        let outcome = enabled_by_agent.enable_network();
        assert!(outcome.is_err());
        assert!(!enabled_by_agent.network_on());
    }

    #[test]
    fn a_session_without_pack_storage_lists_nothing_and_refuses_pack_jobs() {
        let _scope = ProofTestScope::claim();
        packs::set_backend(None);
        let mut session = Session::new(skaf_docs_model::Document::new());
        let response = session.run("proof.packs", &json!({})).unwrap();
        assert_eq!((response["available"].as_bool(), response["packs"].as_array().map(Vec::len)), (Some(false), Some(0)));
        for (cmd, args) in [("proof.packs", json!({"refresh": true})), ("proof.installPack", json!({"locale": "nl"}))] {
            assert!(session.run(cmd, &args).is_err(), "{cmd}");
        }
    }

    #[test]
    fn pack_selection_prefers_regions_scripts_and_variants_before_the_base_language() {
        let mut catalog = FixedBackend::sample().packs;
        let fixture = catalog.first().unwrap().clone();
        catalog.extend(["ca-valencia", "pt", "pt-pt", "sr", "sr-latn"].map(|locale| Pack { locale: locale.into(), ..fixture.clone() }));
        let cases = [
            ("pt-PT", Some("pt-pt")),
            ("pt_BR", Some("pt")),
            ("nl-BE", Some("nl")),
            ("sr-Latn-RS", Some("sr-latn")),
            ("sr-Cyrl-RS", Some("sr")),
            ("sr-latn", Some("sr-latn")),
            ("ca-ES-valencia", Some("ca-valencia")),
            ("ca_es_VALENCIA", Some("ca-valencia")),
            ("ca-ES", Some("ca")),
            ("ca", Some("ca")),
            ("nl--", Some("nl")),
            ("-", None),
            ("en-GB", None),
            ("", None),
        ];
        for (tag, expected) in cases {
            assert_eq!(packs::pack_for_tag(tag, &catalog).map(|pack| pack.locale.as_str()), expected, "{tag:?}");
        }
        assert!(packs::valid_locale("sr-latn"));
        for tag in ["sr--latn", "-x", "x/y"] {
            assert!(!packs::valid_locale(tag), "an installed locale cannot be {tag:?}");
        }
    }
    #[test]
    fn downloaded_dictionary_and_patterns_affect_only_the_tagged_text() {
        let temp = crate::custom_dict::TestDir::new("proof-fixture");
        // Reset proofing before deleting the files opened by the test.
        let _scope = ProofTestScope::claim();
        let locale_dir = temp.path().join("lt");
        std::fs::create_dir(&locale_dir).unwrap();
        for (name, content) in [
            ("pack.toml", "locale = \"lt\"\nname = \"Lithuanian fixture\"\nlicence = \"MIT\"\nclass = \"Embeddable\"\n"),
            ("spelling.aff", "SET UTF-8\n"),
            ("spelling.dic", "3\ntiltas\nrytas\ntiltasrytas\n"),
            ("hyphenation.pat", "s1r t i l a y z\n"),
        ] {
            std::fs::write(locale_dir.join(name), content).unwrap();
        }
        skaf_docs_proof::packs::set_packs_dir(Some(temp.path().to_owned()));

        let first_run = "tiltas rytaz tiltasrytas ";
        let text = format!("{first_run}typography beautifull");
        let position = |byte| skaf_docs_model::Pos::body(0, byte);
        let mut doc = skaf_docs_model::Document::from_text(&text);
        for (start, end, tag) in [(0, first_run.len(), "lt-LT"), (first_run.len(), text.len(), "en-US")] {
            doc.format_range(&position(start), &position(end), &|props| props.lang = Some(tag.into())).unwrap();
        }
        doc.settings.auto_hyphenation = true;
        let mut session = Session::new(doc);
        session.relayout();

        let report = session.run("review.issues", &json!({})).unwrap();
        let spelling = |word: &str| report.as_array().unwrap().iter().any(|issue| issue["kind"] == "spelling" && issue["text"] == word);
        for word in ["rytaz", "beautifull"] {
            assert!(spelling(word), "{word} should appear in {report}");
        }
        for word in ["tiltas", "tiltasrytas", "typography"] {
            assert!(!spelling(word), "{word} should be accepted in {report}");
        }

        let split = text.find("tiltasrytas").unwrap() + "tiltas".len();
        let has_split = session.layout().pages.iter().flat_map(|page| &page.items).any(|item| {
            let skaf_docs_layout::Placed::Lines { para, .. } = item else { return false };
            para.hyph_after.iter().any(|&cluster| para.clusters.get(cluster as usize).is_some_and(|run| run.end == split))
        });
        assert!(has_split, "the installed pattern finds the tiltas-rytas boundary at byte {split}");
    }

    fn replace_proofing_text(session: &mut Session, text: &str, lang: &str) {
        for (command, args) in [("document.setText", json!({"text": text})), ("select.all", json!({})), ("review.language", json!({"lang": lang}))] {
            session.run(command, &args).unwrap();
        }
    }

    fn indexed_locale(locale: &str, title: &str) -> FixedBackend {
        let mut index = FixedBackend::sample();
        let example = index.packs.first().unwrap().clone();
        index.packs.push(crate::packs::Pack { locale: locale.into(), name: title.into(), ..example });
        index
    }

    #[test]
    fn status_does_not_offer_unavailable_dictionaries_for_languages_without_builtin_spelling() {
        with_backend(FixedBackend::sample(), |session, _| {
            for tag in ["ja-JP", "zh-CN", "th-TH"] {
                assert!(packs::missing_dictionary(Some(tag)).is_none(), "{tag}");
            }
            replace_proofing_text(session, "おはようございます", "ja-JP");
            assert!(packs::missing(session).is_empty());
        });
        with_backend(indexed_locale("ja", "Japanese"), |session, _| {
            replace_proofing_text(session, "おはようございます", "ja-JP");
            assert!(packs::missing_dictionary(Some("ja-JP")).is_some());
            let offers = packs::missing(session);
            assert_eq!(offers.len(), 1);
            assert_eq!(offers[0].locale, "ja");
        });
    }

    #[test]
    fn regional_spelling_identity_preserves_shared_hyphenation_and_grammar() {
        use skaf_docs_proof::{ProofLang, check_grammar_in, hyphen};

        let variants = [
            ("de-CH", "de-ch", ProofLang::De, ["Rechtschreibung", "Silbentrennung"]),
            ("pt-PT", "pt-pt", ProofLang::Pt, ["computador", "informação"]),
        ];
        for (tag, identity, shared, words) in variants {
            let dialect = ProofLang::from_tag(Some(tag));
            assert_eq!(dialect.tag(), identity);
            assert!(packs::proofable(tag));
            for word in words {
                let standard = hyphen::word_breaks_in(word, shared).0;
                assert_eq!(hyphen::word_breaks_in(word, dialect).0, standard, "{word}");
                if shared == ProofLang::De && skaf_docs_proof::packs::embedded_locales().contains(&"de") {
                    assert!(!standard.is_empty(), "{word}");
                }
            }
        }

        let checks = |lang| {
            check_grammar_in("Ele disse que que viria .", lang).into_iter().map(|issue| (issue.start, issue.end, issue.message)).collect::<Vec<_>>()
        };
        let baseline = checks(ProofLang::Pt);
        assert!(!baseline.is_empty());
        assert_eq!(checks(ProofLang::from_tag(Some("pt-PT"))), baseline);
    }

    #[test]
    fn region_stripping_checks_ascii_codes_after_the_primary_subtag() {
        let classifiers = [
            ("KE", true),
            ("ke", true),
            ("419", true),
            ("ZZ", true),
            ("", false),
            ("x", false),
            ("ken", false),
            ("4190", false),
            ("41", false),
            ("Cyrl", false),
            ("fonipa", false),
            ("é1", false),
            ("\u{202e}\u{202e}", false),
        ];
        for (piece, region) in classifiers {
            assert_eq!(packs::is_region(piece), region, "{piece:?}");
        }
        let regionless = [
            ("ro-MD", "ro"),
            ("zh-Hant-TW", "zh-Hant"),
            ("ca-ES-valencia", "ca-valencia"),
            ("es_419", "es"),
            ("de", "de"),
            ("en-GB-x-example", "en-x-example"),
            ("", ""),
            ("-", "-"),
        ];
        for (complete, stripped) in regionless {
            assert_eq!(packs::without_region(complete), stripped, "{complete:?}");
        }
        let slashless = "-".repeat(10_000);
        let _ = packs::without_region(&slashless);
        let _ = packs::without_region("\u{0}-\u{202e}");
    }

    #[test]
    fn uncached_get_resolves_the_available_pack_and_discards_other_provisional_offers() {
        with_uncached(indexed_locale("kl", "Kalaallisut"), |session, backend| {
            session.run("document.setText", &json!({"text":"Good afternoon\nAluu\ntlhIngan Hol"})).unwrap();
            for (index, tag) in [(1, "kl-GL"), (2, "tlh")] {
                assert!(skaf_docs_proof::missing_dictionary(Some(tag)).is_some());
                session.run("caret.set", &json!({"pos":{"block":index,"off":0}})).unwrap();
                session.run("select.paragraph", &json!({})).unwrap();
                session.run("review.language", &json!({"lang":tag})).unwrap();
            }
            assert!(packs::available().is_empty());
            assert!(packs::missing(session).is_empty());
            assert_eq!(packs::unlisted(session), ["kl-GL", "tlh"]);
            assert!(packs::start_get("kl-GL").is_err());
            assert!(!packs::fetched());

            backend.enable_network().unwrap();
            assert_eq!(packs::start_get("kl-GL"), Ok(false));
            assert!(packs::fetched());
            let installed = packs::installed();
            assert_eq!(installed.len(), 1);
            assert!(packs::is_installed("kl"));
            assert!(packs::unlisted(session).is_empty());
            assert!(packs::missing(session).is_empty());
        });
    }

    #[test]
    fn explicit_refresh_cannot_replay_a_get_denied_before_download_consent() {
        with_uncached(indexed_locale("kl", "Kalaallisut"), |_, backend| {
            let denied = packs::start_get("kl-GL");
            assert!(denied.is_err());
            backend.enable_network().unwrap();
            assert_eq!(packs::start_refresh(), Ok(false));
            assert!(packs::fetched());
            assert!(packs::find("kl").is_some());
            assert!(packs::installed().is_empty());
        });
    }

    #[test]
    fn a_fetched_index_retires_the_placeholder_for_an_unknown_pack() {
        with_uncached(FixedBackend::sample(), |session, backend| {
            replace_proofing_text(session, "Qapla’", "tlh");
            assert_eq!(packs::unlisted(session), ["tlh"]);
            backend.enable_network().unwrap();

            assert_eq!(packs::start_get("tlh"), Ok(false));
            assert!(packs::fetched());
            assert!(packs::find("tlh").is_none());
            assert!(packs::installed().is_empty());
            assert!(packs::unlisted(session).is_empty());
            assert!(packs::missing(session).is_empty());
        });
    }

    #[test]
    fn session_start_only_refreshes_an_uncached_index_with_downloads_and_a_background_executor() {
        with_uncached(indexed_locale("kl", "Kalaallisut"), |_, backend| {
            assert!(!packs::refresh_if_stale(), "a command-line session has no background executor");
            packs::set_background(Some(Arc::new(|| {})));
            assert!(!packs::refresh_if_stale(), "downloads are off");
            backend.enable_network().unwrap();
            assert!(!packs::refresh_if_stale(), "turning on downloads does not retry this session's automatic refresh");
            assert!(!packs::fetched());
        });

        let opted_in = indexed_locale("kl", "Kalaallisut");
        opted_in.enable_network().unwrap();
        with_uncached(opted_in, |session, _| {
            replace_proofing_text(session, "Kumoorn", "kl");
            packs::set_background(Some(Arc::new(|| {})));
            let generation = packs::finished();
            assert!(packs::refresh_if_stale(), "an opted-in app session starts a fetch");
            wait_for_finish(generation);
            assert!(packs::fetched());
            let offers = packs::missing(session);
            assert_eq!(offers.iter().map(|pack| pack.locale.as_str()).collect::<Vec<_>>(), ["kl"]);
            assert!(!packs::refresh_if_stale(), "the session already refreshed");
            assert!(packs::installed().is_empty());
        });
    }

    #[test]
    fn caret_proofing_resolves_the_typing_language_without_retagging_existing_text() {
        with_backend(FixedBackend::sample(), |session, _| {
            let original = "English sample";
            session.run("document.setText", &json!({"text":original})).unwrap();
            session.run("caret.set", &json!({"pos":{"block":0,"off":original.len()}})).unwrap();
            assert!(packs::missing(session).is_empty());
            let previous = packs::document_languages(session);

            let proof = |no_proof| json!({"lang":"nl-NL","noProof":no_proof});
            session.run("review.language", &proof(false)).unwrap();
            assert_eq!(packs::document_languages(session), previous);
            assert!(session.sel.is_collapsed());
            assert_eq!(packs::caret_language(session).as_deref(), Some("nl-NL"));
            assert_eq!(packs::missing(session).iter().map(|pack| pack.locale.as_str()).collect::<Vec<_>>(), ["nl"]);

            session.run("review.language", &proof(true)).unwrap();
            assert!(packs::caret_language(session).is_none());
            assert!(packs::missing(session).is_empty());
        });
    }
}
