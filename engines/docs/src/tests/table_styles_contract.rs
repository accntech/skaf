use super::*;
use serde_json::Value;
use skaf_docs_layout::Placed;
use skaf_docs_model::{
    Document, Rgb, StyleKind, TextColor,
    props::{Align, BorderStyle, Underline, VAlign},
    styles::TablePart,
};

fn table(edit: &mut Session, rows: usize, cols: usize, flags: Value, text: &str) {
    run(edit, "insert.table", json!({"rows":rows,"cols":cols}));
    run(edit, "text.insert", json!({"text":text}));
    run(edit, "table.look", flags);
}
fn drawing_fills(edit: &mut Session, colors: &[(Rgb, usize)]) {
    let page = &edit.layout().pages[0];
    for (ink, count) in colors {
        assert_eq!(page.items.iter().filter(|draw| matches!(draw,Placed::Fill {color,..} if color==ink)).count(), *count, "{ink:?}");
    }
}
fn first_table(doc: &Document) -> &skaf_docs_model::Table {
    doc.body.iter().find_map(|b| b.as_table()).unwrap()
}
fn docx(edit: &Session) -> Document {
    skaf_docs_docx::read(&skaf_docs_docx::write(&edit.doc).unwrap()).unwrap()
}
fn apply_region(edit: &mut Session, name: &str, args: Value) {
    let mut args = args;
    args["style"] = json!(name);
    run(edit, "table.modifyStyle", args);
}

#[test]
fn named_table_styles_apply_and_update_bands_then_round_trip_as_table_styles() {
    let mut edit = s();
    table(&mut edit, 3, 2, json!({"headerRow":true,"bandedRows":true}), "Index");
    let style = run(
        &mut edit,
        "table.newStyle",
        json!({"name":"Index Table","basedOn":"Table Grid",
            "wholeTable":{"size":10},"headerRow":{"fill":"283E69","bold":true,"color":"FFFFFF","borders":true},
            "bandedRows":{"fill":"E8E8E8","italic":true}
        }),
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (path, _, _) = edit.sel.drag.end.path.cell().unwrap();
    assert_eq!(edit.doc.table(StoryRef::Body, &path).unwrap().props.style.as_deref(), Some(style.as_str()));
    for (cmd, args) in [
        ("table.newStyle", json!({"name":"index table"})),
        ("table.newStyle", json!({"name":"Other","basedOn":"Heading 1"})),
        ("table.style", json!({"style":"Normal"})),
    ] {
        assert!(edit.run(cmd, &args).is_err());
    }
    let old = Rgb(40, 62, 105);
    let band = Rgb(232, 232, 232);
    let new = Rgb(167, 12, 32);
    let mut first_cell = path.0;
    first_cell.extend([0, 0, 0]);
    let heading = |edit: &mut Session| {
        edit.layout().pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { path, para, .. } if path.0 == first_cell => Some(para.styles[0].rc.clone()),
                _ => None,
            })
            .unwrap()
    };
    drawing_fills(&mut edit, &[(old, 2), (band, 2)]);
    let header = heading(&mut edit);
    assert!(header.bold && header.size == 10.);
    assert_eq!(header.color, TextColor::explicit(Rgb::WHITE));
    run(&mut edit, "table.modifyStyle", json!({"headerRow":{"fill":"A70C20","bold":false},"bandSize":2}));
    drawing_fills(&mut edit, &[(old, 0), (new, 2), (band, 4)]);
    assert!(!heading(&mut edit).bold);
    let reopened = docx(&edit);
    let named = reopened.styles.get(&style).unwrap();
    assert_eq!((named.kind, named.name.as_str(), named.based_on.as_deref()), (StyleKind::Table, "Index Table", Some("TableGrid")));
    let regions = named.table.as_ref().unwrap();
    assert_eq!((regions.header_fill, regions.band_fill, regions.band_size, regions.col_band_size), (Some(new), Some(band), Some(2), Some(1)));
    assert_eq!((regions.header_chr.bold, regions.band_chr.italic), (Some(false), Some(true)));
    assert!(regions.header_borders.is_some_and(|b| b.any_visible()));
    assert_eq!(first_table(&reopened).props.style.as_deref(), Some(style.as_str()));
}

#[test]
fn a_direct_cell_vertical_alignment_overrides_the_table_style_after_export_and_reopen() {
    let mut edit = s();
    table(&mut edit, 2, 2, json!({}), "Item");
    run(&mut edit, "table.properties", json!({"rowHeight":125.,"rowHeightRule":"exact"}));
    let y = |edit: &mut Session| {
        edit.layout().pages[0]
            .items
            .iter()
            .find_map(|item| match item {
                Placed::Lines { para, y, .. } if para.text_len == 4 => Some(*y),
                _ => None,
            })
            .unwrap()
    };
    let expected = y(&mut edit);
    run(&mut edit, "table.newStyle", json!({"name":"Centered","wholeTable":{"vAlign":"center"}}));
    assert!(y(&mut edit) > expected + 20.);
    run(&mut edit, "table.cellAlign", json!({"value":"topLeft"}));
    assert_eq!(first_table(&edit.doc).rows[0].cells[0].props.valign, Some(VAlign::Top));
    assert!((y(&mut edit) - expected).abs() < 0.5);
    let saved = docx(&edit);
    let cells = &first_table(&saved).rows[0].cells;
    assert_eq!((cells[0].props.valign, cells[1].props.valign), (Some(VAlign::Top), None));
    assert!((y(&mut Session::new(saved)) - expected).abs() < 0.5);
}

#[test]
fn independently_modified_regions_apply_to_all_tables_sharing_the_style() {
    let mut edit = s();
    let look = json!({"headerRow":true,"bandedRows":true,"firstColumn":true,"totalRow":false});
    let style = "RegionTest";
    table(&mut edit, 4, 3, look.clone(), "Item");
    run(&mut edit, "table.newStyle", json!({"name":style,"basedOn":"Table Grid"}));
    run(&mut edit, "caret.docEnd", json!({}));
    table(&mut edit, 4, 3, look, "Item");
    run(&mut edit, "table.style", json!({"style":style}));
    let tables: Vec<_> = edit.doc.body.iter().filter_map(|b| b.as_table()).collect();
    assert_eq!(tables.len(), 2);
    assert!(tables.iter().all(|table| table.props.style.as_deref() == Some(style)));
    apply_region(
        &mut edit,
        style,
        json!({
            "firstRow":{"bold":true,"underline":true,"color":"FFFFFF","font":"Liberation Serif","cellAlign":"bottomCenter",
                "borders":[{"edges":"none"},{"edges":"bottom","style":"double","width":1.5,"color":"B30033"}]},
            "band2Horz":{"fill":"DDEAFA"},
            "nwCell":{"fill":"233446"},
            "parts":[{"part":"lastCol","italic":true}]
        }),
    );
    apply_region(&mut edit, style, json!({"part":"band1Horz","fill":"A7B8C9","vAlign":"center"}));
    let current = edit.doc.styles.get(style).unwrap().clone();
    let header = current.table_part(TablePart::FirstRow);
    assert_eq!((header.chr.bold, header.align, header.v_align), (Some(true), Some(Align::Center), Some(VAlign::Bottom)));
    let edge = Rgb(179, 0, 51);
    let border = header.borders.unwrap();
    assert_eq!(border.outer[2].map(|b| (b.style, b.metrics.width, b.color)), Some((BorderStyle::Double, 1.5, Some(edge))));
    assert_eq!(border.outer[0].unwrap().style, BorderStyle::None);
    assert_eq!(current.table_part(TablePart::LastCol).chr.italic, Some(true));
    assert_eq!(current.table_part(TablePart::Band1Horz).v_align, Some(VAlign::Center));
    drawing_fills(&mut edit, &[(Rgb(35, 52, 70), 2), (Rgb(167, 184, 201), 12), (Rgb(221, 234, 250), 6)]);
    let layout = edit.layout();
    let items = &layout.pages[0].items;
    assert!(
        items.iter().filter(|i| matches!(i,Placed::Rule { border,.. } if border.style==BorderStyle::Double && border.color==Some(edge))).count() >= 6
    );
    let heads: Vec<_> = items
        .iter()
        .filter_map(|i| match i {
            Placed::Lines { para, .. } if para.text_len == 4 => Some((para.rp.align, &para.styles[0].rc)),
            _ => None,
        })
        .collect();
    assert_eq!(heads.len(), 2);
    for (align, character) in heads {
        assert_eq!(align, Align::Center);
        assert!(character.bold && character.underline != Underline::None);
        assert_eq!(character.color, TextColor::explicit(Rgb::WHITE));
    }
    let saved = docx(&edit);
    for part in TablePart::ALL {
        assert_eq!(saved.styles.get(style).unwrap().table_part(part), current.table_part(part), "{}", part.ooxml());
    }
    for mut args in [
        json!({"part":7}),
        json!({"part":"diagonal"}),
        json!({"parts":"unknown"}),
        json!({"parts":[{"fill":"AABBCC"}]}),
        json!({"firstRow":{"borders":{"edges":"diagonal"}}}),
        json!({"firstRow":{"borders":{"style":"checkerboard"}}}),
        json!({"firstRow":{"borders":[1,3]}}),
        json!({"firstRow":{"cellAlign":4}}),
        json!({"firstRow":{"cellAlign":"above"}}),
        json!({"firstRow":{"align":"below"}}),
        json!({"firstRow":{"underline":"zigzag"}}),
        json!({"firstRow":"style"}),
        json!({"fill":"AABBCC"}),
        json!({"bold":true}),
        json!({"borders":false}),
        json!({"firstRow":{"font":3}}),
    ] {
        args["style"] = json!(style);
        assert!(edit.run("table.modifyStyle", &args).is_err(), "{args}");
        assert_eq!(edit.doc.styles.get(style), Some(&current));
    }
    apply_region(&mut edit, style, json!({"firstRow":{"size":2e30,"borders":{"edges":"top","width":-4}}}));
    let header = edit.doc.styles.get(style).unwrap().table_part(TablePart::FirstRow);
    assert_eq!((header.chr.size, header.borders.unwrap().outer[0].unwrap().metrics.width), (Some(1638.), 0.25));
    assert_eq!(header.chr.font.as_deref(), Some("Liberation Serif"));
    for (part, replacement) in [("firstRow", Value::Null), ("lastCol", json!(" "))] {
        let key = if part == "firstRow" { TablePart::FirstRow } else { TablePart::LastCol };
        apply_region(&mut edit, style, json!({"part":part,"font":"Liberation Mono"}));
        apply_region(&mut edit, style, json!({"part":part,"font":replacement}));
        assert_eq!(edit.doc.styles.get(style).unwrap().table_part(key).chr.font, None);
    }
}

#[test]
fn total_row_fill_precedes_column_fills_and_column_banding_survives_docx() {
    let mut edit = s();
    run(&mut edit, "insert.table", json!({"rows":3,"cols":4}));
    run(
        &mut edit,
        "table.look",
        json!({"headerRow":false,"bandedRows":false,
        "firstColumn":true,"lastColumn":true,"totalRow":true,"bandedColumns":true}),
    );
    let name = "Inventory";
    run(
        &mut edit,
        "table.newStyle",
        json!({"name":name,
            "firstColumn":{"fill":"203040","bold":true},"lastColumn":{"fill":"506070"},
            "lastRow":{"fill":"8090A0","borders":true},"bandedColumns":{"fill":"B0C0D0"}
        }),
    );
    let first = Rgb(32, 48, 64);
    let last = Rgb(80, 96, 112);
    let total = Rgb(128, 144, 160);
    let band = Rgb(176, 192, 208);
    drawing_fills(&mut edit, &[(first, 2), (last, 2), (total, 4), (band, 2)]);
    let model = docx(&edit);
    let spec = model.styles.get(name).unwrap().table.as_ref().unwrap();
    assert_eq!((spec.first_col_fill, spec.last_col_fill, spec.total_fill, spec.col_band_fill), (Some(first), Some(last), Some(total), Some(band)));
    assert_eq!(spec.first_col_chr.bold, Some(true));
    assert!(spec.total_borders.is_some_and(|b| b.any_visible()));
}

#[test]
fn deleting_custom_table_styles_through_either_route_keeps_child_appearance_and_undo() {
    for dialog in ["styles.delete", "table.deleteStyle"] {
        let mut edit = s();
        run(&mut edit, "insert.table", json!({"rows":2,"cols":2}));
        run(&mut edit, "table.newStyle", json!({"name":"Ledger","headerRow":{"fill":"B31732"}}));
        run(&mut edit, "table.newStyle", json!({"name":"Regional","basedOn":"Ledger","apply":false,"wholeTable":{"bold":true}}));
        let grid_style = |edit: &Session| first_table(&edit.doc).props.style.clone().unwrap();
        assert_eq!(grid_style(&edit), "Ledger");
        let result = if dialog == "styles.delete" { run(&mut edit, dialog, json!({"style":"Ledger"})) } else { run(&mut edit, dialog, json!({})) };
        if dialog == "styles.delete" {
            assert_eq!((result["deleted"][0].as_str(), result["restyled"].as_u64()), (Some("Ledger"), Some(1)));
        } else {
            assert_eq!((result["deleted"].as_str(), result["tables"].as_u64()), (Some("Ledger"), Some(1)));
        }
        assert!(edit.doc.styles.get("Ledger").is_none());
        assert_eq!(grid_style(&edit), "TableGrid");
        let child = edit.doc.styles.table_style("Regional").unwrap();
        assert_eq!((child.parts.header_fill, child.text.run.bold), (Some(Rgb(179, 23, 50)), Some(true)));
        assert_eq!(edit.doc.styles.get("Regional").unwrap().based_on.as_deref(), Some("TableGrid"));
        run(&mut edit, "edit.undo", json!({}));
        assert!(edit.doc.styles.get("Ledger").is_some());
        assert_eq!(grid_style(&edit), "Ledger");
        assert_eq!(edit.doc.styles.get("Regional").unwrap().based_on.as_deref(), Some("Ledger"));
    }
}

#[test]
fn builtin_table_styles_remain_protected_even_if_marked_custom_in_an_import() {
    for imported in [false, true] {
        let mut edit = s();
        run(&mut edit, "insert.table", json!({"rows":1,"cols":1}));
        if imported {
            for style in &mut Arc::make_mut(&mut edit.doc.styles).styles {
                style.builtin = false;
            }
        }
        for candidate in ["Table Grid", "Normal Table", "TableGrid"] {
            assert!(edit.run("table.deleteStyle", &json!({"style":candidate})).is_err());
        }
        assert!(edit.run("styles.delete", &json!({"style":"Table Grid"})).is_err());
        let current = first_table(&edit.doc).props.style.as_ref().unwrap();
        assert!(edit.doc.styles.get(current).is_some());
        let styles = run(&mut edit, "styles.manage", json!({}));
        let grid = styles.as_array().unwrap().iter().find(|s| s["name"] == "Table Grid").unwrap();
        assert_eq!(grid["builtIn"], true);
    }
}

#[test]
fn deleting_the_only_remaining_cell_removes_the_table_block_and_undo_restores_it() {
    let mut edit = s();
    run(&mut edit, "insert.table", json!({"rows":1,"cols":2}));
    run(&mut edit, "table.deleteCells", json!({}));
    run(&mut edit, "table.deleteColumn", json!({}));
    assert!(!edit.doc.body.iter().any(|block| block.as_table().is_some()));
    run(&mut edit, "edit.undo", json!({}));
    assert!(!first_table(&edit.doc).rows.is_empty());
}
