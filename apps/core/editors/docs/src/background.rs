//! Apply decorative page borders and preserve imported edge spacing.
use std::sync::OnceLock;

use serde_json::Value;
use skaf_docs_engine::{
    CmdError, CmdResult, CommandSpec, Session,
    cmd::page::section_end_of_focus,
    doc::{props::BorderStyle, section::PageBorderArt},
};

type PageBordersCommand = fn(&mut Session, &Value) -> CmdResult;
static PAGE_BORDERS: OnceLock<PageBordersCommand> = OnceLock::new();
const EDGES: [&str; 4] = ["top", "left", "bottom", "right"];
const DEFAULT_ART_WIDTH: f32 = 12.;

pub(crate) fn install(commands: &mut [CommandSpec]) {
    if let Some(command) = commands.iter_mut().find(|c| c.id == "design.pageBorders") {
        PAGE_BORDERS.get_or_init(|| command.run);
        command.run = page_borders;
        command.params = concat!(
            r#"{"kind"?: "box|none", "width"?: pt, "color"?: "RRGGBB", "style"?: ""#,
            "single|thick|dotted|dashed|dashSmallGap|dotDash|dotDotDash|dashDotStroked|double|triple|",
            "thinThickSmallGap|thickThinSmallGap|thinThickThinSmallGap|",
            "thinThickMediumGap|thickThinMediumGap|thinThickThinMediumGap|",
            "thinThickLargeGap|thickThinLargeGap|thinThickThinLargeGap|wave|doubleWave|threeDEmboss|threeDEngrave|inset|outset",
            r#"", "sides"?: {"top"|"left"|"bottom"|"right": {"style"?, "width"?: pt, "color"?: "RRGGBB", "space"?: pt} | null}, "applyTo"?: "section|document", "clearOthers"?: bool, "art"?: OOXML art identifier, "replaceArt"?: bool}"#,
        );
    }
}

fn page_borders(s: &mut Session, params: &Value) -> CmdResult {
    let original = PAGE_BORDERS.get().expect("registered page border command");
    let art = params
        .get("art")
        .map(|value| {
            value
                .as_str()
                .and_then(PageBorderArt::from_ooxml)
                .ok_or_else(|| {
                    CmdError::Params("Specify a valid Word page border art name.".into())
                })
        })
        .transpose()?;
    let replace_art = params.get("replaceArt").and_then(Value::as_bool) == Some(true);
    if art.is_some() && replace_art {
        return Err(CmdError::Params(
            "Choose a decorative border or a line style.".into(),
        ));
    }
    let sides = params.get("sides");
    let mut spacing = [None; 4];
    for (space, key) in spacing.iter_mut().zip(EDGES) {
        if let Some(value) = sides
            .and_then(|sides| sides.get(key))
            .and_then(|side| side.get("space"))
        {
            let value = value
                .as_f64()
                .filter(|n| (0. ..=31.).contains(n))
                .ok_or_else(|| {
                    CmdError::Params("Page border spacing must be from 0 to 31 points.".into())
                })?;
            *space = Some(value as f32);
        }
    }
    if art.is_none() && !replace_art && spacing.iter().all(Option::is_none) {
        return original(s, params);
    }
    // The line command clamps widths to 6 pt. Read art widths from the request
    // so the model retains the whole points written to DOCX.
    let decoration = if let Some(art) = art {
        let default = art_width(params)?.unwrap_or(DEFAULT_ART_WIDTH);
        let mut widths = [default; 4];
        for (width, key) in widths.iter_mut().zip(EDGES) {
            if let Some(side) = sides.and_then(|sides| sides.get(key))
                && let Some(value) = art_width(side)?
            {
                *width = value;
            }
        }
        Some((art, widths))
    } else {
        None
    };
    // Resolve the same sections as the engine command before applying style changes that could
    // invalidate layout. Both modifications share its outer undo transaction.
    let sections = if params.get("applyTo").and_then(Value::as_str) == Some("document") {
        s.doc.sections().into_iter().map(|(end, _)| end).collect()
    } else {
        vec![section_end_of_focus(s)]
    };
    let result = original(s, params)?;
    for end in sections {
        let section = s.doc.section_mut(end);
        if let Some(borders) = &mut section.page_borders {
            let [top, right, bottom, left] = &mut borders.outer;
            for (index, (border, distance)) in [top, left, bottom, right]
                .into_iter()
                .zip(spacing)
                .enumerate()
            {
                if let Some(border) = border {
                    if let Some(distance) = distance {
                        border.metrics.space = distance;
                    }
                    let effect = &mut section.page_border_settings.effects[index];
                    if let Some((art, widths)) = decoration.filter(|_| border.is_visible()) {
                        border.style = BorderStyle::Dotted;
                        border.metrics.width = widths[index];
                        effect.art = Some(art);
                    } else if replace_art {
                        effect.art = None;
                    }
                }
            }
        }
    }
    Ok(result)
}

fn art_width(params: &Value) -> Result<Option<f32>, CmdError> {
    params
        .get("width")
        .map(|value| {
            value
                .as_f64()
                .map(|width| width.round().clamp(1., 31.) as f32)
                .ok_or_else(|| CmdError::Params("Art border width must be in points.".into()))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use crate::{
        Storage,
        doc::{
            Document,
            props::{Border, BorderStyle, Borders, Rgb},
            section::PageBorderArt,
        },
        editor_session,
    };
    use serde_json::json;

    #[test]
    fn page_background_tools_are_independent_after_save_and_undo() -> anyhow::Result<()> {
        let mut s = editor_session(Document::from_text("A page with all three settings"));
        s.run("design.pageColor", &json!({"color":"DCEBF7"}))?;
        s.run(
            "design.pageBorders",
            &json!({"style":"double","width":2.0,"color":"13579B","applyTo":"document"}),
        )?;
        s.run("watermark.text", &json!({"text":"DRAFT","diagonal":true}))?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("background.docx");
        Storage::default().save(&path, &s.doc, true)?;
        let (_, doc) = Storage::open(&path, std::fs::read(&path)?)?;
        let mut s = editor_session(doc);
        let color = s.doc.settings.page_color;
        let borders = s.doc.last_section.page_borders;
        let watermark = s.doc.settings.watermark.clone();
        assert_eq!(color, Some(Rgb(0xdc, 0xeb, 0xf7)));
        assert!(borders.is_some_and(|b| b.any_visible()));
        assert_eq!(watermark.as_ref().unwrap().typography.text, "DRAFT");
        for (command, remove) in [
            ("watermark.remove", json!({})),
            ("design.pageColor", json!({"color":null})),
            ("design.pageBorders", json!({"kind":"none"})),
        ] {
            s.run(command, &remove)?;
            assert_eq!(
                s.doc.settings.page_color.is_none(),
                command == "design.pageColor"
            );
            assert_eq!(
                s.doc.settings.watermark.is_none(),
                command == "watermark.remove"
            );
            assert_eq!(
                s.doc.last_section.page_borders.is_none(),
                command == "design.pageBorders"
            );
            s.run("edit.undo", &json!({}))?;
            assert_eq!(s.doc.settings.page_color, color);
            assert_eq!(s.doc.settings.watermark, watermark);
            assert_eq!(s.doc.last_section.page_borders, borders);
        }
        Ok(())
    }

    #[test]
    fn recoloring_an_imported_border_preserves_each_sides_spacing() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("page-borders.docx");
        let mut document = Document::from_text("Example");
        document.last_section.page_borders = Some(Borders {
            outer: [
                Some(Border::single(1.).with_spacing(7.)),
                None,
                None,
                Some(Border::single(1.).with_spacing(18.)),
            ],
            ..Default::default()
        });
        Storage::default().save(&path, &document, true)?;
        let (_, document) = Storage::open(&path, std::fs::read(&path)?)?;
        let previous = document.last_section.page_borders.unwrap();
        let mut session = editor_session(document);
        session.run(
            "design.pageBorders",
            &json!({"sides": {
                "top":{"color":"13579B", "width":1., "space":previous.outer[0].unwrap().metrics.space},
                "left":{"color":"13579B", "width":1., "space":previous.outer[3].unwrap().metrics.space}
            }}),
        )?;
        let edited = session.doc.last_section.page_borders.unwrap();
        assert_eq!(edited.outer[0].unwrap().metrics.space, 7.);
        assert_eq!(edited.outer[3].unwrap().metrics.space, 18.);
        assert_eq!(edited.outer[3].unwrap().color, Some(Rgb(19, 87, 155)));
        session.run("edit.undo", &json!({}))?;
        assert_eq!(session.doc.last_section.page_borders, Some(previous));
        session.run("edit.redo", &json!({}))?;
        assert_eq!(session.doc.last_section.page_borders, Some(edited));
        Ok(())
    }

    #[test]
    fn page_border_line_styles_survive_docx_round_trip() -> anyhow::Result<()> {
        use BorderStyle::*;
        let dir = tempfile::tempdir()?;
        let mut session = editor_session(Document::from_text("Border styles"));
        for (name, style) in [
            ("single", Single),
            ("thick", Thick),
            ("dotted", Dotted),
            ("dashed", Dashed),
            ("dashSmallGap", DashSmallGap),
            ("dotDash", DotDash),
            ("dotDotDash", DotDotDash),
            ("dashDotStroked", DashDotStroked),
            ("double", Double),
            ("triple", Triple),
            ("thinThickSmallGap", ThinThickSmallGap),
            ("thickThinSmallGap", ThickThinSmallGap),
            ("thinThickThinSmallGap", ThinThickThinSmallGap),
            ("thinThickMediumGap", ThinThickMediumGap),
            ("thickThinMediumGap", ThickThinMediumGap),
            ("thinThickThinMediumGap", ThinThickThinMediumGap),
            ("thinThickLargeGap", ThinThickLargeGap),
            ("thickThinLargeGap", ThickThinLargeGap),
            ("thinThickThinLargeGap", ThinThickThinLargeGap),
            ("wave", Wave),
            ("doubleWave", DoubleWave),
            ("threeDEmboss", ThreeDEmboss),
            ("threeDEngrave", ThreeDEngrave),
            ("inset", Inset),
            ("outset", Outset),
        ] {
            let path = dir.path().join(format!("line-{name}.docx"));
            let edge = json!({"style": name, "width": 3., "color": "EA712F", "space": 24.});
            session.run(
                "design.pageBorders",
                &json!({"sides": {"top": edge, "right": edge, "bottom": edge, "left": edge}}),
            )?;
            let expected = Some(Borders::box_(Border {
                style,
                color: Some(Rgb(234, 113, 47)),
                metrics: From::from((3., 24.)),
            }));
            assert_eq!(session.doc.last_section.page_borders, expected, "{name}");
            Storage::default().save(&path, &session.doc, true)?;
            let (_, reopened) = Storage::open(&path, std::fs::read(&path)?)?;
            assert_eq!(reopened.last_section.page_borders, expected, "{name}");
        }
        Ok(())
    }

    #[test]
    fn decorative_page_borders_survive_docx_round_trip() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut session = editor_session(Document::from_text("Decorative border"));
        assert_eq!(PageBorderArt::NAMES.len(), 164);
        for &name in PageBorderArt::NAMES {
            let path = dir.path().join(format!("art-border-{name}.docx"));
            let art = PageBorderArt::from_ooxml(name).expect("known art name");
            session.run(
                "design.pageBorders",
                &json!({
                    "art": name,
                    "width": 18.,
                    "sides": {
                        "top": {"width": 15.8, "space": 7.},
                        "left": {},
                        "bottom": {"width": 31.},
                        "right": {"width": 1.}
                    }
                }),
            )?;
            let section = &session.doc.last_section;
            let borders = section.page_borders.expect("applied border");
            for (edge, width, space) in [
                (borders.outer[0], 16., 7.),
                (borders.outer[3], 18., 24.),
                (borders.outer[2], 31., 24.),
                (borders.outer[1], 1., 24.),
            ] {
                let border = edge.expect("applied edge");
                assert_eq!(
                    (border.metrics.width, border.metrics.space),
                    (width, space),
                    "{name}"
                );
            }
            assert_eq!(
                section.page_border_settings.effects.map(|fx| fx.art),
                [Some(art); 4],
                "{name}"
            );
            Storage::default().save(&path, &session.doc, true)?;
            let (_, reopened) = Storage::open(&path, std::fs::read(&path)?)?;
            assert_eq!(reopened.last_section.page_borders, Some(borders), "{name}");
            assert_eq!(
                reopened.last_section.page_border_settings, section.page_border_settings,
                "{name}"
            );
        }
        Ok(())
    }

    #[test]
    fn decorative_page_border_uses_selected_sides_and_undo_restores_line_border()
    -> anyhow::Result<()> {
        let mut session = editor_session(Document::from_text("Decorative border"));
        session.run(
            "design.pageBorders",
            &json!({"style": "triple", "width": 3.}),
        )?;
        session.run("layout.break", &json!({"kind": "nextPage"}))?;
        let before = session.doc.last_section.page_borders;
        let before_settings = session.doc.last_section.page_border_settings;
        let art = PageBorderArt::from_ooxml("birdsFlight").expect("known art name");
        session.run(
            "design.pageBorders",
            &json!({"art": "birdsFlight", "applyTo": "section", "sides": {"left": {}, "right": {}}}),
        )?;
        let after = session
            .doc
            .last_section
            .page_borders
            .expect("applied border");
        assert_eq!((after.outer[0], after.outer[2]), (None, None));
        assert_eq!(after.outer[3].expect("active edge").metrics.width, 12.);
        assert_eq!(after.outer[1].expect("active edge").metrics.width, 12.);
        let settings = session.doc.last_section.page_border_settings;
        assert_eq!(
            settings.effects.map(|fx| fx.art),
            [None, Some(art), None, Some(art)]
        );
        assert_eq!(session.doc.sections()[0].1.page_borders, before);
        assert_eq!(
            session.doc.sections()[0].1.page_border_settings,
            before_settings
        );
        session.run("edit.undo", &json!({}))?;
        assert_eq!(session.doc.last_section.page_borders, before);
        assert_eq!(
            session.doc.last_section.page_border_settings,
            before_settings
        );
        session.run("edit.redo", &json!({}))?;
        assert_eq!(session.doc.last_section.page_borders, Some(after));
        assert_eq!(session.doc.last_section.page_border_settings, settings);
        assert!(
            session
                .run("design.pageBorders", &json!({"art": "unknown"}))
                .is_err()
        );
        assert_eq!(session.doc.last_section.page_borders, Some(after));
        assert_eq!(session.doc.last_section.page_border_settings, settings);
        session.run(
            "design.pageBorders",
            &json!({"art": "birdsFlight", "applyTo": "document", "sides": {"left": {}, "right": {}}}),
        )?;
        assert_eq!(session.doc.sections().len(), 2);
        assert!(session.doc.sections().iter().all(|(_, section)| {
            section.page_borders == Some(after) && section.page_border_settings == settings
        }));
        Ok(())
    }

    #[test]
    fn page_border_line_style_replaces_art_and_undo_restores_it() -> anyhow::Result<()> {
        let mut document = Document::from_text("An art border");
        document.last_section.page_borders = Some(Borders::box_(Border::single(2.)));
        let art = Some(PageBorderArt::from_ooxml("apples").expect("known border art"));
        for effect in &mut document.last_section.page_border_settings.effects {
            effect.art = art;
            effect.frame = true;
        }
        let mut session = editor_session(document);
        let before = session.doc.last_section.page_border_settings;
        let edge = json!({"style": "doubleWave", "width": 2.});
        session.run(
            "design.pageBorders",
            &json!({"replaceArt": true, "sides": {"left": edge, "right": edge}}),
        )?;
        let after = session.doc.last_section.page_border_settings;
        assert_eq!(
            after.effects.map(|effect| effect.art),
            [art, None, art, None]
        );
        assert!(after.effects.iter().all(|effect| effect.frame));
        session.run("edit.undo", &json!({}))?;
        assert_eq!(session.doc.last_section.page_border_settings, before);
        Ok(())
    }

    #[test]
    fn switching_page_border_scope_updates_other_sections_in_one_undo_step() -> anyhow::Result<()> {
        let mut session = editor_session(Document::from_text("First section"));
        session.run("layout.break", &json!({"kind": "nextPage"}))?;
        let art = PageBorderArt::from_ooxml("birdsFlight").expect("known art name");
        let side = json!({"style": "dotted", "width": 12., "color": null, "space": 24.});
        let sides = json!({"top": side, "right": side, "bottom": side, "left": side});

        // Apply decorative border to all pages.
        session.run(
            "design.pageBorders",
            &json!({"sides": sides, "applyTo": "document", "art": "birdsFlight"}),
        )?;
        assert_eq!(session.doc.sections().len(), 2);
        for (_, section) in session.doc.sections() {
            assert!(section.page_borders.is_some_and(|b| b.any_visible()));
            assert_eq!(
                section.page_border_settings.effects.map(|fx| fx.art),
                [Some(art); 4]
            );
        }

        // Restrict to the focused section only (section 2), clearing section 1 in one step.
        session.run(
            "design.pageBorders",
            &json!({"sides": sides, "applyTo": "section", "clearOthers": true, "art": "birdsFlight"}),
        )?;
        assert!(session.doc.sections()[0].1.page_borders.is_none());
        assert_eq!(
            session.doc.sections()[0]
                .1
                .page_border_settings
                .effects
                .map(|fx| fx.art),
            [None; 4]
        );
        assert!(
            session.doc.sections()[1]
                .1
                .page_borders
                .is_some_and(|b| b.any_visible())
        );
        assert_eq!(
            session.doc.sections()[1]
                .1
                .page_border_settings
                .effects
                .map(|fx| fx.art),
            [Some(art); 4]
        );

        // Single undo restores section 1's border and art.
        session.run("edit.undo", &json!({}))?;
        for (_, section) in session.doc.sections() {
            assert!(section.page_borders.is_some_and(|b| b.any_visible()));
            assert_eq!(
                section.page_border_settings.effects.map(|fx| fx.art),
                [Some(art); 4]
            );
        }
        Ok(())
    }
}
