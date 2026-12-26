use crate::Session;
use serde_json::json;
use skaf_docs_fonts::{FontDb, word::resolve};
use skaf_docs_model::{Document, StoryRef, props::CharProps};

const BOLD_THRESHOLD: f32 = 600.0;

fn two_clipboards(family: &str) -> [Session; 2] {
    let text = "Inventory report";
    let html = format!("<mark><span style=\"font-family: '{family}'\">{text}</span></mark>");
    let rtf = format!(r"{{\rtf1\ansi{{\fonttbl{{\f0\fnil {family};}}}}\f0 {text}\par}}");
    [json!({"html": html}), json!({"rtf": rtf})].map(|clipboard| {
        let mut session = Session::new(Document::new());
        session.run("edit.paste", &clipboard).unwrap();
        assert!(session.doc.plain_text(StoryRef::Body).starts_with(text));
        session.sel.drag.start = session.doc.start_of(StoryRef::Body);
        session
    })
}

fn appearance(session: &Session) -> (f32, bool) {
    let paragraph = session.doc.body[0].as_para().unwrap();
    let properties = session.doc.styles.resolve_char(paragraph.props.style.as_deref(), paragraph.props_of_char(0));
    let font = resolve(&properties.font, properties.bold, properties.italic).face;
    (font.weight, font.italic)
}

fn first_run(session: &Session) -> &CharProps {
    session.doc.body[0].as_para().unwrap().props_of_char(0)
}

#[test]
fn bold_button_makes_text_pasted_in_a_bold_face_regular() {
    let family_names = [
        ("Inter", "Bold", false),
        ("SourceSans3", "Bold", false),
        ("Source Serif 4", "Bold", true),
        ("Inter", "BoldItalic", false),
        ("Inter", "Bold Italic", true),
        ("SourceSerif4", "BoldIt", false),
        ("Inter", "Bold", true),
    ];
    for (family, suffix, spaced) in family_names {
        let delimiter = if spaced { ' ' } else { '-' };
        let name = format!("{family}{delimiter}{suffix}");
        for mut session in two_clipboards(&name) {
            let (weight, italic) = appearance(&session);
            assert!(weight >= BOLD_THRESHOLD, "{name} rendered at {weight}");
            session.run("format.bold", &json!({})).unwrap();
            let (weight, still_italic) = appearance(&session);
            assert!(weight < BOLD_THRESHOLD, "{name} rendered at {weight} after toggling");
            assert_eq!(still_italic, italic, "{name}");
        }
    }
}

fn register_fixture_face(family: &str, bold: bool, italic: bool, aliases: &[(&str, &str)]) {
    let source = resolve(family, bold, italic).face;
    let mut bytes = source.data().to_vec();
    let table_count = u16::from_be_bytes(bytes[4..6].try_into().unwrap()) as usize;
    let names = bytes[12..12 + 16 * table_count].as_chunks::<16>().0.iter().find(|record| &record[..4] == b"name").unwrap();
    let offset = u32::from_be_bytes(names[8..12].try_into().unwrap()) as usize;
    let end = offset + u32::from_be_bytes(names[12..16].try_into().unwrap()) as usize;
    let wide = |name: &str| name.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    for &(original, alias) in aliases {
        for (from, to) in [(original.as_bytes().to_vec(), alias.as_bytes().to_vec()), (wide(original), wide(alias))] {
            assert_eq!(from.len(), to.len());
            let table = &mut bytes[offset..end];
            let matches: Vec<_> = table.windows(from.len()).enumerate().filter_map(|(i, window)| (window == from).then_some(i)).collect();
            for start in matches {
                table[start..start + to.len()].copy_from_slice(&to);
            }
        }
    }
    FontDb::global().add_font(bytes);
}

#[test]
fn family_named_bold_without_regular_face_does_not_set_bold_flag() {
    const FAMILY: &str = "FableLab Bold";
    register_fixture_face("Source Sans 3", true, false, &[("Source Sans 3", FAMILY)]);
    let resolved = resolve(FAMILY, false, false);
    assert!(!resolved.substituted);
    assert!(resolved.face.weight >= BOLD_THRESHOLD);
    for session in two_clipboards(FAMILY) {
        let props = first_run(&session);
        assert_ne!(props.bold, Some(true));
        assert_ne!(props.bold_cs, Some(true));
    }
}

#[test]
fn bold_italic_face_without_lighter_italic_does_not_set_bold_flag() {
    const FAMILY: &str = "Ink Atlas Four";
    const ALIASES: &[(&str, &str)] = &[("Source Serif 4", FAMILY), ("SourceSerif4", "InkAtlasFour")];
    register_fixture_face("Source Serif 4", false, false, ALIASES);
    register_fixture_face("Source Serif 4", true, true, ALIASES);

    assert!(resolve(FAMILY, false, false).face.weight < BOLD_THRESHOLD);
    let only_italic = resolve(FAMILY, false, true).face;
    assert!(only_italic.italic && only_italic.weight >= BOLD_THRESHOLD);
    for alias in ["InkAtlasFour-BoldIt", "Ink Atlas Four Bold Italic"] {
        for session in two_clipboards(alias) {
            let (weight, italic) = appearance(&session);
            assert!(weight >= BOLD_THRESHOLD && italic, "{alias}");
            assert_ne!(first_run(&session).bold, Some(true), "{alias}");
            assert_ne!(first_run(&session).bold_cs, Some(true), "{alias}");
        }
    }
}
