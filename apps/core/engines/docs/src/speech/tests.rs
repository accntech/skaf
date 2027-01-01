//! Read Aloud tests use controllable backends and never launch a system voice.
use super::*;

fn queue_for(input: &str) -> Vec<Utterance> {
    sentences(&Document::from_text(input), &Pos::body(0, 0), None, true)
}

#[test]
fn status_tracks_the_selected_sentence_and_clears_it_on_stop() {
    let items = queue_for("One! Two.");
    let mut reader = ReadAloud::default();
    reader.backend = Backend::Hold;
    let expected = items[1].to_json();
    reader.start(items);
    reader.skip(1);
    let status = reader.status();
    assert_eq!(status["index"], 1);
    assert_eq!(status["count"], 2);
    assert_eq!(status["current"], expected);
    assert!(status["error"].is_null());
    reader.stop();
    assert!(reader.status()["current"].is_null());
}

#[test]
fn offsets_survive_sentence_and_selection_boundaries() {
    let doc = Document::from_text("Lemon. Pear!\nPlum tart.");
    let pivot = Pos::body(0, 7);
    let full = sentences(&doc, &Pos::body(0, 0), None, true);
    assert_eq!(full.iter().map(|u| u.text.as_str()).collect::<Vec<_>>(), ["Lemon.", "Pear!", "Plum tart."]);
    assert_eq!(full[1].start, pivot);
    assert_eq!(full[1].end, Pos::body(0, 12));
    let excerpt = sentences(&doc, &pivot, Some(&Pos::body(1, 4)), true);
    assert_eq!(excerpt.iter().map(|u| u.text.as_str()).collect::<Vec<_>>(), ["Pear!", "Plum"]);
}

#[test]
fn initials_decimals_and_abbreviations_do_not_split_sentences() {
    let expected = ["Lin et al. reported 4.7 (Fig. 9).", "A. Patel replied!", "Ready?", "Wait…", "Use fruit, e.g. pears."];
    let text = expected.join(" ");
    let chars: Vec<_> = text.chars().collect();
    let parts = split_sentences(&text).into_iter().map(|(start, end)| chars[start..end].iter().collect::<String>()).collect::<Vec<_>>();
    assert_eq!(parts, expected);
}

#[test]
fn long_runs_advance_and_remain_bounded() {
    let words = split_sentences(&"test ".repeat(480));
    assert!(words.len() >= 3 && words.iter().all(|(a, b)| b - a <= MAX_SENTENCE + 5));
    for input in ["z".repeat(12_000), "!".repeat(12_000), format!("Say {} again.", "b.".repeat(6000)), "日".repeat(10_000)] {
        let ranges = split_sentences(&input);
        assert!(ranges.len() >= 8);
        assert_eq!(ranges[0].0, 0);
        let mut cursor = 0;
        for (a, b) in ranges {
            assert!(cursor <= a && a < b && b - a <= MAX_UTTERANCE);
            cursor = b;
        }
        assert_eq!(cursor, input.chars().count());
    }
}

#[test]
fn bibliography_and_inline_citations_are_recognized_without_hiding_other_fields() {
    for code in [
        " CITATION Patel24 \\l 1033",
        "BIBLIOGRAPHY",
        "ADDIN EN.CITE <EndNote>",
        "ADDIN CSL_CITATION {}",
        " ADDIN ZOTERO_ITEM CSL_CITATION {}",
        "ADDIN ZOTERO_BIBL {} CSL_BIBLIOGRAPHY",
    ] {
        assert!(is_citation_code(code), "{code}");
    }
    for code in ["ADDIN ZOTERO_PREF_1", "PAGE", "", "ADD", "REF Counter"] {
        assert!(!is_citation_code(code), "{code}");
    }
    for (raw, expected) in [("check [] .", "check."), ("item ( [ ] ) , end", "item, end"), ("  A [ ) ] ;  ( e ) ", "A [ ) ]; ( e )")] {
        assert_eq!(tidy(raw), expected);
    }
}

#[test]
fn citation_cleanup_matches_a_small_exhaustive_oracle() {
    // Exhaust short sequences with whitespace of different widths, including
    // malformed bracket pairs. The oracle can be slow because inputs are tiny.
    let alphabet = ['(', ')', '[', ']', ' ', '\t', '\u{a0}', '.', ',', ';', ':', 'ü'];
    for mut seed in 0..alphabet.len().pow(5) {
        let mut sample = String::new();
        for _ in 0..5 {
            sample.push(alphabet[seed % alphabet.len()]);
            seed /= alphabet.len();
        }
        let mut normal = sample.clone();
        loop {
            let mut candidate = normal.split_whitespace().collect::<Vec<_>>().join(" ");
            for token in ["( )", "[ ]", "()", "[]"] {
                candidate = candidate.replace(token, "");
            }
            for mark in [".", ",", ":", ";"] {
                candidate = candidate.replace(&format!(" {mark}"), mark);
            }
            if normal == candidate {
                break;
            }
            normal = candidate;
        }
        assert_eq!(tidy(&sample), normal, "{sample:?}");
    }
}

#[test]
fn deeply_nested_empty_groups_do_not_need_recursion() {
    let depth = 45_000;
    let start = std::time::Instant::now();
    let empty = format!("before {}{} after", "[ (".repeat(depth), ") ]".repeat(depth));
    assert_eq!(tidy(&empty), "before after");
    let full = format!("{}中{}", "(".repeat(depth), ")".repeat(depth));
    assert_eq!(tidy(&full), full);
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn inclusive_citation_index_agrees_with_interval_membership() {
    let mut ranges = vec![(Pos::body(0, 11), Pos::body(3, 4)), (Pos::body(1, 9), Pos::body(1, 9)), (Pos::body(4, 7), Pos::body(4, 2))];
    for col in [17, 19, 20, 26, 29] {
        ranges.push((Pos::body(3, col), Pos::body(3, col + 2)));
    }
    let lookup = Spans::new(ranges.clone());
    for line in 0..6 {
        for byte in 0..48 {
            let at = Pos::body(line, byte);
            assert_eq!(lookup.contains(&at), ranges.iter().any(|(lo, hi)| lo <= &at && &at <= hi));
        }
    }
    let large = Spans::new((0..250_000).step_by(5).map(|a| (Pos::body(1, a), Pos::body(1, a + 1))).collect());
    for n in 0..250_000 {
        assert_eq!(large.contains(&Pos::body(1, n)), n % 5 < 2);
    }
}

fn player(backend: Backend) -> ReadAloud {
    let mut reader = ReadAloud::default();
    reader.backend = backend;
    reader.start(queue_for("Left. Center. Right."));
    reader
}

#[test]
fn playback_clamps_navigation_and_tracks_reading_sessions() {
    let mut reader = player(Backend::Hold);
    assert_eq!(reader.current().unwrap().text, "Left.");
    let first = reader.shared.write().readings;
    for (jump, at) in [(1, 1), (i64::MAX, 2), (i64::MIN, 0)] {
        reader.skip(jump);
        assert_eq!(reader.progress(), (at, 3));
    }
    reader.play_pause();
    assert_eq!(reader.state(), State::Paused);
    for (input, expected) in [(9., MAX_RATE), (f32::NAN, 1.), (-1., MIN_RATE)] {
        reader.set_rate(input);
        assert_eq!(reader.rate(), expected);
    }
    reader.start(queue_for("East. West."));
    reader.play_pause();
    reader.play_pause();
    assert_eq!(reader.state(), State::Playing);
    assert_eq!(reader.shared.write().readings, first + 1);
    reader.stop();
    assert_eq!(reader.state(), State::Stopped);
    assert!(!reader.open && reader.current().is_none());
}

#[test]
fn natural_completion_can_replay_but_an_empty_queue_cannot() {
    let mut reader = player(Backend::Instant);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while reader.state() != State::Stopped {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(reader.open);
    assert_eq!(reader.progress(), (3, 3));
    reader.backend = Backend::Hold;
    reader.play_pause();
    assert_eq!(reader.progress(), (0, 3));
    assert_eq!(reader.state(), State::Playing);
    reader.start(vec![]);
    reader.skip(-1);
    reader.skip(1);
    reader.play_pause();
    assert_eq!(reader.state(), State::Stopped);
}

#[test]
fn resume_clears_errors_without_skipping_the_interrupted_utterance() {
    for (index, interruption) in [(0, State::Paused), (1, State::Stopped)] {
        let mut reader = player(Backend::Hold);
        reader.skip(index);
        {
            let mut state = reader.shared.write();
            state.error = Some("interrupted".into());
            state.state = interruption;
        }
        reader.play_pause();
        assert_eq!(reader.state(), State::Playing);
        assert_eq!(reader.progress().0, index as usize);
        assert!(reader.error().is_none());
        reader.stop();
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn dispatcher_reports_why_sound_stopped() {
    for (reply, reason) in [(ssip::Outcome::Halted, HALTED_BY_OTHER), (ssip::Outcome::NotStarted, NOT_STARTED)] {
        assert!(matches!(dispatcher_spoken(Ok(reply)),Spoken::Halted(text) if text==reason));
    }
    assert!(!NOT_STARTED.contains("another program"));
}

#[test]
fn script_detection_handles_matches_ties_and_latin_context() {
    for (phrase, lang) in [
        ("Добрый день", "ru"),
        ("Їжак і ґава", "uk"),
        ("Καλή μέρα", "el"),
        ("صباح الخير", "ar"),
        ("בוקר טוב", "he"),
        ("おはよう世界", "ja"),
        ("中国文字", "zh"),
        ("한국어", "ko"),
        ("สวัสดี", "th"),
        ("Русский in an English text", "ru"),
        ("ab дг αβ", "ru"),
        ("αβ дг", "ru"),
    ] {
        assert_eq!(detect_language(phrase), Some(lang), "{phrase}");
    }
    for phrase in ["a word like кот is short", "   ", "", "Latin alone", "12345", "?…"] {
        assert!(detect_language(phrase).is_none(), "{phrase}");
    }
}

#[test]
fn run_and_complex_script_hints_must_fit_the_spoken_text() {
    for (text, tag, bidi, expected) in [
        ("Danke", "de-DE", None, "de-DE"),
        ("Privet", "ru-RU", None, "ru-RU"),
        ("Москва", "uk-UA", None, "uk-UA"),
        ("Москва", "en-US", None, "ru"),
        ("سلام", "en-US", Some("fa-IR"), "fa-IR"),
        ("سلام", "en-US", Some("he-IL"), "ar"),
        ("שלום", "en-US", Some("he-IL"), "he-IL"),
        ("Next", "en-US", Some("fa-IR"), "en-US"),
        ("日本語", "ja-JP", None, "ja-JP"),
        ("日本語", "ko-KR", None, "ko-KR"),
        ("日本語", "en-US", None, "zh"),
    ] {
        assert_eq!(speech_language(text, Some(tag), bidi).as_deref(), Some(expected), "{text} {tag}");
    }
    assert_eq!(speech_language("дом", None, None).as_deref(), Some("ru"));
    assert!(speech_language("Text", None, None).is_none());
    assert!(speech_language("Text", Some("en'; extra '"), None).is_none());
    let mut doc = Document::from_text("Солнце.\nSun.");
    for label in ["en-US", "ru-RU"] {
        let items = sentences(&doc, &Pos::body(0, 0), None, true);
        assert_eq!(items[0].lang.as_deref(), Some("ru"));
        assert_eq!(items[1].lang.as_deref(), Some(label));
        for run in &mut doc.para_mut(document::StoryRef::Body, &document::Path::top(1)).unwrap().runs {
            run.props.lang = Some("ru-RU".into());
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn windows_uses_a_fixed_executable_and_validated_language() {
    for (setting, base) in [(None, r"C:\Windows"), (Some(""), r"C:\Windows"), (Some(r"E:\System"), r"E:\System")] {
        let root = setting.map(Into::into);
        let shell = windows_speech(root.clone(), 1., None);
        let expected = std::path::Path::new(base).join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
        assert_eq!(windows_powershell(root), expected);
        assert_eq!(shell.program, expected);
        assert_eq!(shell.creation_flags, 1 << 27);
        assert_eq!(&shell.args[..3], ["-NoProfile", "-NonInteractive", "-Command"]);
        let code = &shell.args[3];
        assert!(code.contains("UTF8") && code.contains("$s.Rate = 0;") && !code.contains("SelectVoice"));
    }
    for tag in ["ru-RU", "en-US"] {
        let script = &windows_speech(None, MAX_RATE, Some(tag)).args[3];
        let guard = format!("TwoLetterISOLanguageName -ne '{}'", &tag[..2]);
        assert!(script.contains("$s.Rate = 10;") && script.contains("UTF8") && script.contains("SelectVoice"));
        assert!(script.find(&guard).unwrap() < script.find("GetInstalledVoices").unwrap());
        assert!(!script.contains("Солнце"));
    }
    assert!(!windows_speech(None, 1., Some("en'; unsafeToken; '")).args[3].contains("unsafeToken"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn desktop_adapters_bound_rates_and_reject_control_characters() {
    for (value, output) in [(MIN_RATE, -50), (0., -50), (1., 0), (1.5, 25), (2., 50), (MAX_RATE, 100), (15., 100), (f32::NAN, 0)] {
        assert_eq!(spd_rate(value), output);
    }
    for (input, clean) in [
        ("HU-hu", "hu-HU"),
        (" pt-BR ", "pt-BR"),
        ("sr-Latn-RS", "sr-RS"),
        ("zh-Hant-TW", "zh-TW"),
        ("es-419", "es-419"),
        ("de-CH-1996", "de-CH"),
        ("sr-Cyrl", "sr"),
        ("en-GB", "en-GB"),
        ("hu", "hu"),
    ] {
        assert_eq!(dispatcher_language(Some(input)).as_deref(), Some(clean));
    }
    for junk in [None, Some("hu\r\nQUIT"), Some("x-none")] {
        assert_eq!(dispatcher_language(junk), None);
    }
    for tag in [None, Some("en-GB"), Some("en-US"), Some("--bad"), Some("x-none")] {
        assert_eq!(espeak_args("170", tag), ["-s", "170", "--stdin"]);
    }
    for (tag, primary) in [("ru-RU", "ru"), ("hu-HU", "hu"), ("uk", "uk")] {
        assert_eq!(espeak_args("170", Some(tag)), ["-s", "170", "-v", primary, "--stdin"]);
    }
    for voice in [VoiceChoice::Requested, VoiceChoice::Default] {
        for exit in [PlaybackExit::Completed, PlaybackExit::Unsuccessful, PlaybackExit::Interrupted] {
            assert_eq!(voice.retry(exit), matches!(voice, VoiceChoice::Requested) && exit == PlaybackExit::Unsuccessful);
        }
    }
}

#[test]
fn mac_voice_choice_prefers_the_users_default_and_then_region() {
    let list = "Albert en_US # A\nBad News en_US # B\nBahh en_US # C\nSamantha en_US # D\nDaniel en_GB # E\nEddy (RU) ru_RU # F\nMilena ru_RU # G\nLesya uk_UA # H\n";
    for (tag, system, expected) in [
        ("en-US", "en", None),
        ("en", "en", None),
        ("en-US", "ru", Some("Samantha")),
        ("en-GB", "ru", Some("Daniel")),
        ("ru-RU", "en", Some("Eddy (RU)")),
        ("ru", "en", Some("Eddy (RU)")),
        ("uk", "en", Some("Lesya")),
        ("el", "en", None),
    ] {
        assert_eq!(mac_voice(tag, list, system).as_deref(), expected);
    }
    for empty in ["", "malformed\n\n", "Bahh en_US # Test\nAlbert en_US # Test"] {
        assert!(mac_voice("en-US", empty, "ru").is_none());
    }
    for (selected, locale, expected) in [
        (Some("Milena"), Some("en_US"), "ru"),
        (Some("absent"), Some("de_DE"), "de"),
        (None, Some("ru_RU.UTF-8"), "ru"),
        (None, Some("C"), "en"),
        (None, None, "en"),
    ] {
        assert_eq!(mac_default_language(selected, list, locale), expected);
    }
}
