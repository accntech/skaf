//! Portable checks for shaping and catalog policy. Only the platform discovery
//! suite and the optional Kai face check require external files.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod sysfonts;

use super::*;
use kurbo::Shape;

fn fixture(buffer: FontBytes, alias: &str) -> FontFace {
    names::Found::regular(alias).open(buffer).unwrap()
}
fn local() -> FontDb {
    let fonts = FontDb::with_font_dirs(vec![]);
    fonts.set_system_fallback(false);
    fonts
}

#[test]
#[ignore = "requires a locally licensed kaiu.ttf via SKAF_DOCS_TEST_KAI_FONT"]
fn kai_contours_include_complete_character_body() {
    let fonts = local();
    let file = std::env::var_os("SKAF_DOCS_TEST_KAI_FONT").unwrap();
    assert_ne!(fonts.add_font(std::fs::read(file).unwrap()), 0);
    let kai = fonts.face("DFKai-SB", "Regular");
    assert_eq!(kai.family, "DFKai-SB");
    for ch in "中文契約".chars() {
        let id = kai.glyph_for(ch);
        let path = fonts.outline(&kai, id);
        let bounds = path.bounding_box();
        assert!(bounds.width().min(bounds.height()) > kai.units_per_em() / 2., "{ch}");
        assert!(Arc::ptr_eq(&path, &fonts.outline(&kai, id)));
    }
}

#[cfg(all(unix, not(target_os = "macos"), not(target_arch = "wasm32")))]
#[test]
fn flatpak_includes_host_and_guest_fonts() {
    use std::path::Path;
    let dirs = system_font_dirs();
    assert!(dirs.contains(&PathBuf::from("/usr/share/fonts")));
    let host = Path::new("/run/host");
    for relative in ["user-fonts", "user-fonts-legacy", "local-fonts", "fonts"] {
        assert!(dirs.contains(&host.join(relative)));
    }
}

#[test]
fn capped_paths_match_at_the_exact_limit() {
    let db = local();
    let face = db.face(FALLBACK_FAMILY, "Regular");
    for ch in ['g', 'O', '%'] {
        let gid = face.glyph_for(ch);
        let reference = face.glyph_outline(gid);
        let count = reference.elements().len();
        assert!(count > 4);
        for budget in [0, count - 1, count, count + 1] {
            let path = face.glyph_outline_capped(gid, budget);
            assert_eq!(path.as_ref(), (budget >= count).then_some(&reference));
        }
    }
}
#[test]
fn fallback_keys_are_unique_bounded_and_invalidated() {
    let db = local();
    let id = db.face(FALLBACK_FAMILY, "Regular").id();
    let query = |chars: &[char]| db.fallback_for_run(chars, id, false, false).map(|f| f.id());
    assert_eq!(query(&['分', '类', '分']), query(&['类', '分']));
    {
        let cache = db.run_fallbacks.read().unwrap();
        assert_eq!(cache.faces, db.read_faces().len());
        assert_eq!(cache.map.len(), 1);
        assert!(cache.map.contains_key(&(vec!['分', '类'], id, false, false)));
    }
    let chars: Vec<_> = (0x4e00..0x4e00 + 50000).filter_map(char::from_u32).collect();
    for start in 0..30 {
        query(&chars[start..]);
    }
    assert!(db.run_fallbacks.read().unwrap().chars <= RUN_FALLBACK_CACHE_CHARS);
    db.set_system_fallback(false);
    assert_eq!(db.run_fallbacks.read().unwrap().map.len(), 0);
}

const PIXELS: f32 = 11. * 96. / 72. * 1.45;
#[test]
fn pixel_aligned_height_preserves_width_and_reuses_cached_path() {
    let db = local();
    let font = db.face(FALLBACK_FAMILY, "Regular");
    let id = font.glyph_for('x');
    let path = db.hinted_outline(&font, id, PIXELS).unwrap();
    let raster = path.bounding_box();
    let unhinted = db.outline(&font, id).bounding_box().scale_from_origin(f64::from(PIXELS) / font.upem);
    for y in [raster.y0, raster.y1] {
        assert!((y.round() - y).abs() < 0.02);
    }
    assert!((unhinted.y0.round() - unhinted.y0).abs() > 0.02);
    for delta in [unhinted.x0 - raster.x0, unhinted.x1 - raster.x1] {
        assert!(delta.abs() < 0.01);
    }
    assert!(Arc::ptr_eq(&path, &db.hinted_outline(&font, id, PIXELS).unwrap()));
    for invalid in [f32::INFINITY, f32::NAN, f32::NEG_INFINITY, -12., 0., 1., 3.99, 96.01, 1e9] {
        assert!(db.hinted_outline(&font, id, invalid).is_none());
    }
    assert!(db.hinted_outline(&font, u32::MAX, 20.).is_none_or(|p| p.elements().is_empty()));
}

#[test]
fn automatic_hinting_wins_over_embedded_instructions() {
    let db = local();
    let face = db.face(FALLBACK_FAMILY, "Regular");
    let source = face.skrifa().unwrap();
    let outlines = source.outline_glyphs();
    assert!(outlines.prefer_interpreter());
    let setup = |engine| {
        let target = Target::Smooth { preserve_linear_metrics: true, mode: SmoothMode::Light, symmetric_rendering: true };
        let opts = HintingOptions { target, engine };
        HintingInstance::new(&outlines, Size::new(PIXELS), face.location(), opts).unwrap()
    };
    let auto = setup(Engine::Auto(None));
    let instructions = setup(Engine::Interpreter);
    let mut differences = 0;
    for ch in "EveryThursday".chars() {
        let id = face.glyph_for(ch);
        let glyph = outlines.get(GlyphId::new(id)).unwrap();
        let reference = |hinter: &HintingInstance| {
            let mut pen = face::FlipPen { over: false, hinted: true, room: usize::MAX, path: BezPath::default() };
            glyph.draw(DrawSettings::hinted(hinter, false), &mut pen).unwrap();
            pen.path
        };
        let result = db.hinted_outline(&face, id, PIXELS).unwrap();
        assert_eq!(result.as_ref(), &reference(&auto));
        differences += usize::from(*result != reference(&instructions));
    }
    assert!(differences > 0);
}

#[test]
fn outline_slot_limit_is_fifo() {
    let mut cache = BoundedCache::new(2);
    for i in 1..=3 {
        cache.insert(i, i * 10);
    }
    assert_eq!(cache.len(), 2);
    assert_eq!([1, 2, 3].map(|id| cache.get(&id).copied()), [None, Some(20), Some(30)]);
}

#[test]
fn mixed_thai_run_needs_one_complete_shaping_face() {
    let text: Vec<_> = "[D]น้ำค่ำปั้นฝั่งปู่๑๒๓๔๕๖๗๘๙๐฿1,250.50".chars().collect();
    let db = FontDb::test_fonts();
    let latin = db.face(FALLBACK_FAMILY, "Regular").id();
    assert!(!db.read_faces().is_empty());
    assert!(db.read_faces().iter().all(|f| !f.covers('น')));
    assert!(db.fallback_for_run(&text, latin, false, false).is_none());
    let thai = include_bytes!("../../tests/fixtures/NotoSansThai.ttf");
    assert_ne!(db.add_font(thai.to_vec()), 0);
    let choice = db.fallback_for_run(&text, latin, false, false).unwrap();
    assert_ne!(choice.id(), latin);
    assert!(text.iter().all(|&ch| choice.covers(ch)));
    assert!(choice.has_layout_tables());

    let packaged = local();
    let has_thai = crate::FONT_PACK.iter().any(|f| f.supports_script("Thai"));
    let skip = packaged.face(FALLBACK_FAMILY, "Regular").id();
    assert_eq!(packaged.fallback_for('น', 0).is_some(), has_thai);
    assert_eq!(packaged.fallback_for_run(&text, skip, false, false).is_some(), has_thai);
}

#[test]
fn weight_suffixes_only_override_light_faces() {
    for (weight, names) in
        [(900., &["Franklin Gothic Heavy ", "Arial Black"][..]), (800., &["Segoe UI ExtraBold"]), (400., &["Arial", "Blackadder ITC"])]
    {
        for name in names {
            assert_eq!(fixture(FontBytes::Static(BUNDLED[0]), name).weight, weight);
        }
    }
    assert_eq!(fixture(FontBytes::Static(BUNDLED[1]), "Source Sans 3 Heavy").weight, 600.);
}
#[test]
fn legacy_family_elides_only_standard_styles() {
    for base in ["Roboto", "Inter"] {
        for style in ["", "Regular", "Bold Italic", "italic", "normal", "Oblique"] {
            assert_eq!(legacy_family(base, style), base);
        }
        for (input, expected) in [
            ("Light", "Light"),
            ("Light Italic", "Light"),
            ("SemiBold", "SemiBold"),
            ("Condensed Bold", "Condensed"),
            ("ExtraBold  Italic", "ExtraBold"),
            ("Medium {wght:520}", "Medium"),
        ] {
            assert_eq!(legacy_family(base, input), format!("{base} {expected}"));
        }
    }
}
#[test]
fn alias_resolution_retains_the_selected_weight() {
    let db = local();
    let list = db.families();
    for alias in ["Inter", "Inter Medium", "Inter SemiBold", "Source Serif 4 Semibold", "Source Sans 3 Semibold"] {
        assert!(list.iter().any(|s| s == alias) && db.has_family(alias));
    }
    for style in ["Regular", "Bold", "Italic"] {
        let chosen = db.face("Source Serif 4 Semibold", style);
        assert_eq!(chosen.family, crate::DEFAULT_FAMILY);
        assert_eq!(chosen.style, "Semibold");
    }
    for weight in ["SemiBold", "Medium"] {
        let name = format!("Inter {weight}").to_lowercase();
        assert_eq!(db.face(&name, "Regular").style, weight);
    }
    assert_eq!(db.styles("Source Sans 3 Semibold"), vec!["Semibold"]);
    let medium = || db.face("Inter Medium", "Medium {wght:520}");
    let a = medium();
    assert_eq!(a.id(), medium().id());
    assert_eq!(a.legacy_family, "Inter Medium");
    let missing = "Source Serif 4 Light";
    assert!(!db.has_family(missing));
    assert_eq!(db.face(missing, "Regular").family, FALLBACK_FAMILY);
}

#[test]
fn full_and_postscript_names_remain_case_insensitive() {
    let db = local();
    let family = crate::DEFAULT_FAMILY;
    for style in ["Italic", "Bold Italic", "Regular", "Bold"] {
        let primary = db.face(family, style);
        assert_eq!(primary.style, style);
        if style == "Regular" {
            assert_eq!(primary.legacy_family, family);
        }
        let reference = primary.skrifa().unwrap();
        for id in [StringId::FULL_NAME, StringId::POSTSCRIPT_NAME] {
            let alias = name(&reference, &[id]).unwrap();
            assert!(db.has_family(&alias));
            assert_eq!(db.face(&alias, "Regular").id(), primary.id());
            let expected = if id == StringId::FULL_NAME && alias == family { db.face(family, "Bold").id() } else { primary.id() };
            assert_eq!(db.face(&alias.to_lowercase(), "Bold").id(), expected);
        }
    }
    for invalid in ["NotAFont Bold", "NotAFont-Bold"] {
        assert!(!db.has_family(invalid));
    }
}

fn words(values: impl IntoIterator<Item = u16>) -> Vec<u8> {
    values.into_iter().flat_map(u16::to_be_bytes).collect()
}

fn variable(family: &str, translation: Option<&str>, count: u16) -> Vec<u8> {
    let mut labels = vec![(0x409, 1, family.to_owned()), (0x409, 2, String::from("Regular"))];
    labels.extend((0..count).map(|slot| (0x409, 256 + slot, format!("Style {slot}"))));
    if let Some(label) = translation {
        labels.push((0x419, 1, label.into()));
    }
    let mut payload = Vec::new();
    let n = labels.len() as u16;
    let mut names = words([0, n, 6 + 12 * n]);
    for (locale, key, label) in labels {
        let offset = payload.len();
        payload.extend(words(label.encode_utf16()));
        names.extend(words([3, 1, locale, key, (payload.len() - offset) as u16, offset as u16]));
    }
    names.extend(payload);
    let mut axis = words([1, 0, 16, 2, 1, 20, count, 8]);
    axis.extend(b"wght");
    axis.extend(words([100, 0, 400, 0, 900, 0, 0, 2]));
    for index in 0..count {
        axis.extend(words([256 + index, 0, 400, 0]));
    }
    mini_font(&[(*b"fvar", axis), (*b"name", names)])
}
fn repeated_member(font: &[u8]) -> Vec<u8> {
    const N: u32 = 1_000_000;
    let offset = 12 + N * 4;
    let mut blob = b"ttcf".to_vec();
    blob.extend([65536, N].into_iter().flat_map(u32::to_be_bytes));
    blob.extend(offset.to_be_bytes().repeat(N as usize));
    blob.extend_from_slice(font);
    rebase_tables(&mut blob[offset as usize..], offset);
    blob
}

fn rebase_tables(sfnt: &mut [u8], offset: u32) {
    let count = usize::from(u16::from_be_bytes([sfnt[4], sfnt[5]]));
    for row in sfnt[12..].as_chunks_mut::<16>().0.iter_mut().take(count) {
        let address = &mut row[8..12];
        let relative = u32::from_be_bytes(address[..].try_into().unwrap());
        address.copy_from_slice(&(offset + relative).to_be_bytes());
    }
}

#[test]
fn packaged_fonts_can_select_one_member_of_a_collection() {
    static COLLECTION: OnceLock<Vec<u8>> = OnceLock::new();
    let data = COLLECTION.get_or_init(|| {
        let fonts = [font_pack::INTER_REGULAR, BUNDLED[0]];
        let mut collection = b"ttcf".to_vec();
        collection.extend([65_536_u32, 2, 20, 20 + fonts[0].len() as u32].into_iter().flat_map(u32::to_be_bytes));
        for font in fonts {
            let offset = collection.len();
            collection.extend_from_slice(font);
            rebase_tables(&mut collection[offset..], offset as u32);
        }
        collection
    });
    let packed = crate::PackagedFont::bundled(FALLBACK_FAMILY, "Regular", &["Latn"], data.as_slice()).with_index(Some(1));
    let faces: Vec<_> = static_faces(packed.bytes, packed.index).collect();
    assert_eq!(faces.len(), 1);
    assert_eq!((faces[0].family.as_str(), faces[0].index), (FALLBACK_FAMILY, 1));
    assert_eq!(static_faces(data, None).count(), 2);
    assert_eq!(static_faces(data, Some(2)).count(), 0);
}

#[test]
fn localized_names_have_a_limit_before_instance_expansion() {
    let oversized = variable(&"W".repeat(14000), Some(&"Ж".repeat(14000)), 32);
    let all = font_faces(&skrifa::FontRef::new(&oversized).unwrap(), 0);
    assert_eq!(all.len(), 32);
    for found in all {
        assert_eq!(found.family, "W".repeat(MAX_NAME_CHARS));
        assert!(found.legacy.chars().count() <= MAX_NAME_CHARS + 9);
        assert_eq!(found.local.len(), 1);
        assert_eq!(found.local[0].name, "Ж".repeat(MAX_NAME_CHARS));
        assert_eq!(found.local[0].english, found.family);
    }
    let small = variable("Var Test", Some("Вар Тест"), 2);
    let listed = enumerate_faces(&small, 2);
    assert_eq!(listed[0].family, "Var Test");
    assert_eq!(listed[0].local[0].name, "Вар Тест");
}
#[test]
#[cfg_attr(coverage, ignore = "instrumentation invalidates the time bound")]
fn named_instances_and_collection_members_are_capped() {
    use std::time::{Duration, Instant};
    let variable = variable("Var Test", None, 300);
    let members = font_faces(&skrifa::FontRef::new(&variable).unwrap(), 0);
    assert_eq!(members.len(), MAX_FILE_FACES + 1);
    assert_eq!(members[0].style, "Style 0");
    assert_eq!(enumerate_faces(&variable, MAX_FILE_FACES).len(), MAX_FILE_FACES);
    let started = Instant::now();
    let fixed = enumerate_faces(&repeated_member(BUNDLED[0]), MAX_FILE_FACES);
    assert_eq!(fixed.len(), 1);
    assert_eq!(fixed[0].family, FALLBACK_FAMILY);
    assert_eq!(fixed[0].style, "Regular");
    let fonts = local();
    assert_eq!(fonts.add_font(repeated_member(&variable)), MAX_FILE_FACES);
    let failure = fonts.install_font("many.ttf", &variable).unwrap_err();
    assert!(matches!(failure,user::UserFontError::Unusable(ref msg) if msg.contains("more than 256")));
    assert!(started.elapsed() < Duration::from_secs(10));
}

const INTERPRETED: &str = "MingLiU JBMono";
fn interpreter_fixture(limit: u16) -> Vec<u8> {
    let mut tables = user::tests::tables(include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf"));
    for (id, data) in &mut tables {
        if id == b"maxp" {
            data[16..18].copy_from_slice(&limit.to_be_bytes());
        }
        if id != b"name" {
            continue;
        }
        for wide in [true, false] {
            let encode = |s: &str| if wide { words(s.encode_utf16()) } else { s.as_bytes().to_vec() };
            let prior = encode("JetBrains Mono");
            let next = encode(INTERPRETED);
            for i in 0..=data.len() - prior.len() {
                if data[i..].starts_with(&prior) {
                    data[i..i + prior.len()].copy_from_slice(&next);
                }
            }
        }
    }
    mini_font(&tables)
}
#[test]
fn excessive_interpreter_memory_uses_unhinted_paths() {
    for (limit, allowed) in [(660, true), (u16::MAX, false)] {
        let fonts = local();
        assert!(fonts.add_font(interpreter_fixture(limit)) > 0);
        let face = fonts.face(INTERPRETED, "Regular");
        assert_eq!(face.family, INTERPRETED);
        assert_eq!(face.hinter().is_some(), allowed);
        assert_eq!(face.screen_hinter(16.).is_some(), allowed);
        assert!(!face.glyph_outline(face.glyph_for('a')).elements().is_empty());
    }
}
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn sustained_delays_disable_the_interpreter_on_the_current_draw() {
    let trigger = |fast: usize, period: usize| {
        let face = fixture(FontBytes::Static(BUNDLED[0]), "Probe");
        (1..=fast + 64).find(|&step| face.count_hinted(step > fast && step.is_multiple_of(period)))
    };
    assert_eq!(trigger(0, 1), Some(2));
    assert_eq!(trigger(0, 8), None);
    let face = fixture(FontBytes::Static(BUNDLED[0]), "Probe");
    for _ in 0..103 {
        assert!(!face.count_hinted(true));
        assert!(!face.count_hinted(false));
    }
    let mut font = fixture(FontBytes::Owned(Arc::new(interpreter_fixture(660))), INTERPRETED);
    assert!(font.hinter().is_some());
    font.hint_strike = std::time::Duration::ZERO;
    let id = font.glyph_for('a');
    let draw = || font.draw_outline(id, usize::MAX);
    assert!(draw().hinted);
    let result = draw();
    assert!(!result.hinted);
    assert!(font.hinting_off.load(Ordering::Relaxed));
    assert!(!result.path.elements().is_empty());
    assert_eq!(*local().outline(&font, id), result.path);
}
#[test]
fn missing_metric_twin_reports_a_real_substitute() {
    let fonts = FontDb::test_fonts();
    assert!(!fonts.has_family("Carlito"));
    let name = crate::word::core_metric_font("Calibri").unwrap();
    let actual = crate::word::resolve_with_db(&fonts, name, false, false);
    assert!(!crate::word::metric_compatible(name, &actual.face.family));
    assert!(fonts.has_family(&actual.face.family));
}
#[test]
fn cached_tables_do_not_create_a_strong_reference_cycle() {
    let owner = Arc::new(fixture(FontBytes::Static(BUNDLED[0]), "Layout sample"));
    let handle = FaceRef::of(&owner);
    let probe = handle.downgrade();
    drop(owner);
    assert_eq!(handle.family, "Layout sample");
    crate::math::table(&handle);
    crate::word::line_metrics(&handle);
    drop(handle);
    assert!(probe.upgrade().is_none());
}

#[test]
fn custom_weights_share_live_instances_without_polluting_the_registry() {
    let db = local();
    let family = "Variable Sample";
    assert!(db.add_font(variable(family, None, 2)) > 0);
    let base = db.face(family, "Style 0");
    let loaded = db.read_faces().len();
    let request = |w| db.face(family, &format!("Style 0 {{wght:{w}}}"));
    let pinned = request(550);
    assert_eq!(pinned.weight, 550.);
    assert!(Arc::ptr_eq(&pinned, &request(550)));
    assert_ne!(pinned.id(), base.id());
    let evicted = Arc::downgrade(&request(551));
    for w in 200..320 {
        assert_eq!(request(w).weight, w as f32);
    }
    assert_eq!(loaded, db.read_faces().len());
    assert!(evicted.upgrade().is_none());
    assert_eq!(pinned.weight, 550.);
    assert!(db.find(family, "Style 0 {wght:NaN}").is_none());
    assert!(db.find(family, "Style 0 {wght:inf}").is_none());
    let last = Arc::downgrade(&request(500));
    db.remove_document_fonts(&[family]);
    assert!(last.upgrade().is_none());
    assert!(db.find(family, "Style 0 {wght:500}").is_none());
}

#[test]
fn racing_axis_requests_return_one_shared_face() {
    let fonts = local();
    let name = "Racing Sample";
    assert_ne!(fonts.add_font(variable(name, None, 1)), 0);
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    fonts.face(name, "Style 0 {wght:522}")
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|worker| worker.join().unwrap()).collect();
        assert_eq!(results[0].weight, 522.);
        assert!(results.iter().all(|entry| Arc::ptr_eq(entry, &results[0])));
    });
}
