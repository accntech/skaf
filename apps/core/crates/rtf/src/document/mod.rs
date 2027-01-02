mod borders;
mod groups;
mod import;
mod render;

pub use crate::{dttm_to_iso, esc, iso_to_dttm};
pub(crate) use import::decode;
pub use import::import;
pub use render::{export, export_with_generator};

pub const GENERATOR: &str = "Skaf Docs";
const MAX_TABLE_DEPTH: usize = 16;

pub fn parse(input: &[u8]) -> Result<flow::Flow, String> {
    import(input).map(|document| flow::from_doc(&document))
}

#[cfg(test)]
mod tests {
    use super::*;
    use document_reader::{
        Align, InlineObject, RevisionKind,
        props::{BorderStyle, Underline},
    };
    use std::error::Error;

    #[test]
    fn rotated_translucent_shapes_keep_their_transform() -> Result<(), Box<dyn Error>> {
        use document_reader::fill::Fill;
        let doc = import(
            br"{\rtf1\ansi{\shp\shpright120\shpbottom240\shpwr3{\*\shpinst
            {\sp{\sn shapeType}{\sv 3}}{\sp{\sn rotation}{\sv -983040}}
            {\sp{\sn fFlipH}{\sv 1}}{\sp{\sn fFlipV}{\sv 0}}
            {\sp{\sn fillColor}{\sv 255}}{\sp{\sn fillOpacity}{\sv 16384}}}}\par}",
        )?;
        let saved = import(export(&doc).as_bytes())?;
        for state in [&doc, &saved] {
            let object = state.body.iter().filter_map(|b| b.as_para()).flat_map(|p| p.objects.iter()).next();
            let Some(InlineObject::Shape { float, fill: Some(Fill::Flat(document_reader::wordart::ColorOpacity { transparency, .. })), .. }) = object
            else {
                return Err("missing shape or solid color".into());
            };
            assert_eq!(float.rot, -15.);
            assert!(float.flip_h && !float.flip_v);
            assert_eq!(*transparency, 75.);
        }
        Ok(())
    }

    #[test]
    fn mixed_legacy_encoding_and_formatting_stay_in_order() -> Result<(), Box<dyn Error>> {
        let source = br"{\rtf1\ansi\ansicpg932 prefix \'93\'fa\ansicpg1252 Caf\'e9 {\ul \u-10179?\u-8704?}\par}";
        let document = import(source)?;
        let second = import(export(&document).as_bytes())?;
        for doc in [&document, &second] {
            let paragraph = doc.body[0].as_para().ok_or("missing paragraph")?;
            assert_eq!(paragraph.plain_text(), "prefix 日Café 😀");
            assert_eq!(paragraph.props_of_char(paragraph.text.len() - 4).underline, Some(Underline::Single));
        }
        Ok(())
    }

    #[test]
    fn revisions_and_bordered_cells_round_trip() -> Result<(), Box<dyn Error>> {
        let rtf = br"{\rtf1{\*\revtbl {Unknown;}{Eli;}}
\pard\qc\prauth1\prdate72683584{\*\oldpprops\pard\qr}just {\b\crauth1\crdate72683584{\*\oldcprops\b0}new}\par
\trowd\clbrdrb\brdrdb\brdrw20\cellx2000\pard\intbl cell\cell\row}";
        let document = import(rtf)?;
        let result = import(export(&document).as_bytes())?;
        for doc in [&document, &result] {
            let paragraph = doc.body[0].as_para().ok_or("missing paragraph")?;
            assert_eq!(paragraph.props.align, Some(Align::Center));
            let before = paragraph.props.fmt_change.as_deref().ok_or("missing paragraph revision")?;
            assert_eq!(before.edit.previous.align, Some(Align::Right));
            let mark = paragraph.props_of_char("just ".len()).fmt_change.as_deref().ok_or("missing run revision")?;
            assert_eq!(doc.revisions[mark.edit.revision as usize].kind, RevisionKind::Format);
            assert_eq!(doc.revisions[mark.edit.revision as usize].author, "Eli");
            assert_ne!(mark.edit.previous.bold, Some(true));
            let table = doc.body.iter().find_map(|block| block.as_table()).ok_or("missing table")?;
            let border = table.rows[0].cells[0].props.borders.and_then(|edges| edges.outer[2]).ok_or("missing border")?;
            assert_eq!((border.style, border.metrics.width), (BorderStyle::Double, 1.0));
        }
        Ok(())
    }

    #[test]
    fn patterned_and_relief_paragraph_borders_round_trip() -> Result<(), Box<dyn Error>> {
        for (word, style) in [
            ("brdrdashsm", BorderStyle::DashSmallGap),
            ("brdrdashdd", BorderStyle::DotDotDash),
            ("brdrwavydb", BorderStyle::DoubleWave),
            ("brdrdashdotstr", BorderStyle::DashDotStroked),
            ("brdremboss", BorderStyle::ThreeDEmboss),
            ("brdrengrave", BorderStyle::ThreeDEngrave),
            ("brdrinset", BorderStyle::Inset),
            ("brdroutset", BorderStyle::Outset),
        ] {
            let source = format!(r"{{\rtf1\pard\brdrt\{word}\brdrw60 Border\par}}");
            let document = import(source.as_bytes())?;
            let output = export(&document);
            assert!(output.contains(&format!(r"\{word}")), "{word}");
            let result = import(output.as_bytes())?;
            for state in [&document, &result] {
                let paragraph = state.body[0].as_para().ok_or("missing paragraph")?;
                let border = paragraph.props.borders.and_then(|borders| borders.outer[0]).ok_or("missing border")?;
                assert_eq!((border.style, border.metrics.width), (style, 3.));
            }
        }
        Ok(())
    }

    #[test]
    fn exported_landscape_header_keeps_page_margins() -> Result<(), Box<dyn Error>> {
        let source = br"{\rtf1\margl960\margt1440\sectd\lndscpsxn{\header Running head\par}Body\par}";
        let reopened = import(export(&import(source)?).as_bytes())?;
        let page = &reopened.last_section;
        assert!(page.landscape);
        assert!(page.page_w > page.page_h);
        assert_eq!(page.margin_left, 48.0);
        assert_eq!(page.margin_top, 72.0);
        assert!(
            reopened
                .parts
                .values()
                .any(|part| part.blocks.iter().any(|block| { block.as_para().is_some_and(|para| para.plain_text() == "Running head") }))
        );
        Ok(())
    }

    #[test]
    fn scoped_cells_keep_table_direction_and_text() -> Result<(), Box<dyn Error>> {
        let source = br"{\rtf1\trowd\taprtl\cellx800\cellx2400{\intbl\b One}\cell{\intbl Two}\cell\row\pard After\par}";
        let reopened = import(export(&import(source)?).as_bytes())?;
        let table = reopened.body[0].as_table().ok_or("missing table")?;
        assert!(table.props.bidi_visual);
        assert_eq!(table.rows[0].cells[0].blocks[0].as_para().ok_or("missing first cell")?.plain_text(), "One");
        assert_eq!(table.rows[0].cells[1].blocks[0].as_para().ok_or("missing second cell")?.plain_text(), "Two");
        assert_eq!(reopened.body[1].as_para().ok_or("missing paragraph")?.plain_text(), "After");
        Ok(())
    }

    #[test]
    fn near_equal_edges_do_not_add_a_phantom_column() -> Result<(), Box<dyn Error>> {
        let source = br"{\rtf1\trowd\trleft-20\cellx780\cellx2381\intbl One\cell Two\cell\row
\trowd\trleft-20\cellx781\cellx1580\cellx2380\intbl Three\cell Four\cell Five\cell\row}";
        let reopened = import(export(&import(source)?).as_bytes())?;
        let table = reopened.body[0].as_table().ok_or("missing table")?;
        assert_eq!(table.grid, [40.0, 40.0, 40.0]);
        assert_eq!(table.props.indent, Some(-1.0));
        assert_eq!(table.rows[0].cells[1].props.span, 2);
        Ok(())
    }

    #[test]
    fn word_table_uses_row_origin_and_inherits_cell_borders() -> Result<(), Box<dyn Error>> {
        let source = br"{\rtf1\trowd\trleft-40\clbrdrt\brdrtbl\clbrdrb\brdrs\brdrw15\cellx2360\cellx4280\intbl One\cell Two\cell\row}";
        let document = import(source)?;
        let table = document.body[0].as_table().ok_or("missing table")?;
        assert_eq!(table.grid, [120.0, 96.0]);
        let borders = table.rows[0].cells[0].props.borders.ok_or("missing cell borders")?;
        assert!(borders.outer[0].is_none());
        assert_eq!(borders.outer[2].ok_or("missing bottom border")?.metrics.width, 0.75);
        Ok(())
    }

    #[test]
    fn nested_tables_keep_depth_rows_formatting_and_surrounding_text() -> Result<(), Box<dyn Error>> {
        let source = br"{\rtf1
\trowd\cellx4200\cellx5400
\pard\intbl\itap1 Before\par
\pard\intbl\itap2 Red\nestcell{\nonesttables\par}
\pard\intbl\itap3 Deeper\nestcell
{\*\nesttableprops\trowd\cellx320\nestrow}
\itap2\nestcell{\nonesttables\par}
{\*\nesttableprops\trowd\trhdr\cellx800\cellx1300\nestrow}
\pard\intbl\itap2 Next\nestcell
{\*\nesttableprops\trowd\cellx1300\nestrow}
\trowd\cellx4200\cellx5400
\pard\intbl\itap1 After\par\cell
\pard\intbl\itap1 Right\cell\row
\pard Outside\par}";
        let document = import(source)?;
        let output = export(&document);
        let reopened = import(output.as_bytes())?;
        assert!(output.contains(r"\nestrow"));
        let plain = crate::read(output.as_bytes())?;
        assert_eq!(plain.paras().map(crate::Para::text).collect::<Vec<_>>(), ["Before", "Red", "Deeper", "Next", "After", "Right", "Outside"]);
        for doc in [&document, &reopened] {
            let table = doc.body[0].as_table().ok_or("missing outer table")?;
            let outer = &table.rows[0].cells[0].blocks;
            assert_eq!(outer[0].as_para().ok_or("missing leading text")?.plain_text(), "Before");
            let inner = outer[1].as_table().ok_or("missing nested table")?;
            assert_eq!(inner.grid, [40.0, 25.0]);
            assert_eq!(inner.rows.len(), 2);
            assert!(inner.rows[0].props.header);
            let deep = inner.rows[0].cells[1].blocks[0].as_table().ok_or("missing deepest table")?;
            let deep_text = deep.rows[0].cells[0].blocks[0].as_para().ok_or("missing deepest text")?;
            assert_eq!(deep_text.plain_text(), "Deeper");
            assert_eq!(inner.rows[1].cells[0].props.span, 2);
            assert_eq!(outer[2].as_para().ok_or("missing following text")?.plain_text(), "After");
            assert_eq!(table.rows[0].cells[1].blocks[0].as_para().ok_or("missing right cell")?.plain_text(), "Right");
            assert_eq!(doc.body[1].as_para().ok_or("missing outside text")?.plain_text(), "Outside");
        }
        Ok(())
    }

    #[test]
    fn hidden_identifier_and_rtf_controls_cannot_form_hyperlinks() -> Result<(), Box<dyn Error>> {
        let input = br#"{\rtf1{\field{\*\fldinst HYPERLINK "javascript:alert(1)"}{\fldrslt Link}} {\field{\*\fldinst PAGE}{\fldrslt 4}}}"#;
        let doc = import(input)?;
        let paragraph = doc.body[0].as_para().ok_or("missing paragraph")?;
        assert!(paragraph.runs.iter().all(|run| run.props.link.is_none()));
        assert!(matches!(paragraph.objects.first(),Some(InlineObject::Field {instr,result,..}) if &**instr=="PAGE" && &**result=="4"));
        Ok(())
    }
}
