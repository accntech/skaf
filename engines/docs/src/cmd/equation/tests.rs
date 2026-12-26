use super::*;
use crate::math_gallery;
use skaf_docs_model::{
    Document, Path, Pos, StoryRef,
    math::{ColJc, MNode},
    props::{Rgb, TextColor},
};

const BODY: StoryRef = StoryRef::Body;

fn command(editor: &mut Session, id: &str, data: Value) -> Value {
    editor.run(id, &data).unwrap_or_else(|err| panic!("{id}: {err}"))
}

fn invoke(editor: &mut Session, id: &str) -> Value {
    command(editor, id, json!({}))
}

fn empty() -> Session {
    Session::new(Document::new())
}

fn equation(linear: &str) -> Session {
    let mut editor = empty();
    command(&mut editor, "insert.equation", json!({"linear":linear}));
    editor
}

fn active_at(editor: &Session) -> Pos {
    editor.math.as_ref().unwrap().at.clone()
}

fn tree(editor: &Session, at: &Pos) -> Arg {
    require(editor, at).unwrap().nodes().into_owned()
}

fn nodes(editor: &Session) -> Arg {
    tree(editor, &active_at(editor))
}

fn linear(editor: &Session) -> &str {
    require(editor, &active_at(editor)).unwrap().linear
}

fn latex(editor: &mut Session) -> String {
    invoke(editor, "equation.get")["latex"].as_str().unwrap().into()
}

fn type_equation(editor: &mut Session, text: &str) {
    command(editor, "equation.type", json!({"text":text}));
}

fn symbol(editor: &mut Session, text: &str) {
    command(editor, "equation.insertSymbol", json!({"char":text}));
}

fn template(editor: &mut Session, id: &str) {
    command(editor, "equation.insertStructure", json!({"id":id}));
}

fn layers(editor: &mut Session, id: &str, count: usize) {
    for _ in 0..count {
        template(editor, id);
    }
}

fn shift(editor: &mut Session, direction: &str) {
    command(editor, "equation.move", json!({"dir":direction}));
}

fn set_caret(editor: &mut Session, point: Pos) {
    command(editor, "caret.set", json!({"pos":point}));
}

fn set_math_caret(editor: &mut Session, path: Vec<(usize, usize)>, offset: usize) {
    command(editor, "equation.edit", json!({"pos":MathPos::new(path,offset)}));
}

fn cells(editor: &mut Session, count: usize) {
    for _ in 0..count {
        command(editor, "table.quick", json!({"rows":1,"cols":1}));
    }
}

fn native_round_trip(editor: &Session) {
    let encoded = serde_json::to_vec(&editor.doc).unwrap();
    let reopened: Document = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(reopened, editor.doc);
}

fn word_round_trip(editor: &Session) -> Session {
    let encoded = skaf_docs_docx::write(&editor.doc).unwrap();
    Session::new(skaf_docs_docx::read(&encoded).unwrap())
}

fn word_xml(editor: &Session) -> String {
    let encoded = skaf_docs_docx::write(&editor.doc).unwrap();
    let limits = skaf_docs_archive::Limits::new(100, 16 << 20);
    let mut package = skaf_docs_archive::Archive::open(&encoded, limits).unwrap();
    let text = package.read("word/document.xml", 2 << 20).unwrap().unwrap();
    String::from_utf8(text).unwrap()
}

fn no_edit(editor: &mut Session, action: &str, params: Value) {
    let doc = editor.doc.clone();
    let caret = editor.math.clone();
    let selection = editor.sel.clone();
    let revision = editor.rev();
    let history = editor.undo_labels();
    let redo = editor.can_redo();
    assert!(editor.run(action, &params).is_err(), "{action} {params}");
    assert_eq!(editor.doc, doc);
    assert_eq!(editor.math, caret);
    assert_eq!(editor.sel, selection);
    assert_eq!(editor.rev(), revision);
    assert_eq!(editor.undo_labels(), history);
    assert_eq!(editor.can_redo(), redo);
}

fn initial_columns(arg: &mut Arg) {
    for node in arg {
        if let MNode::Matrix { rows, col_jc, .. } = node {
            if col_jc.is_empty() {
                let width = rows.iter().map(Vec::len).max().unwrap_or(0);
                col_jc.resize(width, ColJc::Center);
            }
        }
        for index in 0..me::child_count(node) {
            if let Some(child) = me::child_mut(node, index) {
                initial_columns(child);
            }
        }
    }
}

#[test]
fn the_last_supported_argument_of_each_structure_survives_both_formats() {
    let cases = [("frac.stacked", 31), ("script.sup", 31), ("rad.sqrt", 31), ("fn.sin", 31), ("brk.paren", 15), ("brk.stack2", 15), ("mat.2x2", 15)];
    for (id, count) in cases {
        let mut editor = empty();
        layers(&mut editor, id, count);
        symbol(&mut editor, "Lowest variable");
        no_edit(&mut editor, "equation.insertStructure", json!({"id":id}));
        native_round_trip(&editor);
        let at = active_at(&editor);
        let mut expected = tree(&editor, &at);
        initial_columns(&mut expected);
        assert_eq!(tree(&word_round_trip(&editor), &at), expected, "{id}");
        assert!(word_xml(&editor).contains("Lowest variable"));
        let after = editor.doc.clone();
        invoke(&mut editor, "edit.undo");
        assert!(!word_xml(&editor).contains("Lowest variable"));
        invoke(&mut editor, "edit.redo");
        assert_eq!(editor.doc, after);
    }
}

#[test]
fn splitting_or_navigating_at_the_limit_preserves_the_original_formula_and_redo() {
    let mut editor = empty();
    layers(&mut editor, "frac.stacked", 31);
    type_equation(&mut editor, "p/q");
    let expression = editor.doc.clone();
    no_edit(&mut editor, "equation.type", json!({"text":" "}));
    no_edit(&mut editor, "equation.move", json!({"dir":"next"}));
    invoke(&mut editor, "edit.undo");
    assert!(editor.can_redo());
    no_edit(&mut editor, "equation.insertStructure", json!({"id":"frac.stacked"}));
    invoke(&mut editor, "edit.redo");
    assert_eq!(editor.doc, expression);
}

#[test]
fn nested_table_overhead_reduces_the_budget_for_native_documents() {
    for (depth, count) in [(1, 31), (11, 25), (14, 16)] {
        let mut editor = empty();
        cells(&mut editor, depth);
        for expr in ["k", "j/h"] {
            command(&mut editor, "insert.equation", json!({"linear":expr,"edit":false}));
        }
        layers(&mut editor, "frac.stacked", count);
        type_equation(&mut editor, "Cell value");
        no_edit(&mut editor, "equation.insertStructure", json!({"id":"frac.stacked"}));
        let at = active_at(&editor);
        assert_eq!(at.path.depth(), depth);
        native_round_trip(&editor);
        assert_eq!(tree(&word_round_trip(&editor), &at), tree(&editor, &at));
    }
}

fn lazy_at(editor: &mut Session, at: &Pos, cache: &str) -> Arg {
    let Some(InlineObject::Equation { math, linear, .. }) = editor.doc.para_mut(at.story, &at.path).unwrap().object_at_mut(at.off) else {
        panic!("expected equation at {at:?}");
    };
    math.nodes.clear();
    *linear = cache.to_owned();
    parse_linear(cache)
}

fn legacy() -> (Session, Pos, Arg) {
    let mut editor = equation("t");
    let at = active_at(&editor);
    let cached = format!("{}t{}", "■(".repeat(20), ")".repeat(20));
    let materialized = lazy_at(&mut editor, &at, &cached);
    assert!(validate_depth(&[], &materialized, &at).is_err());
    (editor, at, materialized)
}

#[test]
fn old_equations_can_be_normalized_and_reduced_beyond_the_current_limit() {
    let (mut editor, at, oversize) = legacy();
    no_edit(&mut editor, "equation.type", json!({"text":" "}));
    command(&mut editor, "equation.display", json!({"value":false}));
    let materialized = require(&editor, &at).unwrap();
    assert!(!materialized.display);
    assert_eq!(materialized.math.nodes, oversize);
    set_math_caret(&mut editor, vec![], 0);
    let original = editor.doc.clone();
    let revision = editor.rev();
    let history = editor.undo_labels();
    shift(&mut editor, "end");
    assert_eq!(editor.math.as_ref().unwrap().pos, root_end(&oversize));
    shift(&mut editor, "home");
    assert_eq!(editor.math.as_ref().unwrap().pos, MathPos::default());
    assert_eq!((&editor.doc, editor.rev(), editor.undo_labels()), (&original, revision, history));
}

#[test]
fn imported_overdepth_expression_accepts_removal_but_refuses_further_nesting() {
    let (mut editor, at, materialized) = legacy();
    let original = editor.doc.clone();
    let mut descent = Vec::new();
    let mut argument = &materialized;
    while let Some(next) = argument.first().and_then(|node| me::child(node, 0)) {
        descent.push((0, 0));
        argument = next;
    }
    editor.math.as_mut().unwrap().pos = MathPos::new(descent, 0);
    no_edit(&mut editor, "equation.insertStructure", json!({"id":"frac.stacked"}));
    editor.math.as_mut().unwrap().pos = MathPos::new(vec![(0, 0)], 0);
    command(&mut editor, "equation.structure", json!({"action":"remove","level":0}));
    let reduced = tree(&editor, &at);
    assert!(storage::cost(&reduced) < storage::cost(&materialized));
    assert!(validate_depth(&[], &reduced, &at).is_err());
    assert!(to_linear(&reduced).contains('t'));
    invoke(&mut editor, "edit.undo");
    assert_eq!(editor.doc, original);

    let mut editor = empty();
    layers(&mut editor, "frac.stacked", 31);
    let editing = editor.math.clone().unwrap();
    let Some(InlineObject::Equation { math, .. }) = editor.doc.para_mut(editing.at.story, &editing.at.path).unwrap().object_at_mut(editing.at.off)
    else {
        panic!()
    };
    me::insert_nodes(&mut math.nodes, &editing.pos, parse_linear("⬚/⬚"));
    assert_eq!(storage::cost(&math.nodes), 33);
    command(&mut editor, "equation.display", json!({"value":false}));
    command(&mut editor, "equation.structure", json!({"action":"remove","level":0}));
    assert_eq!(storage::cost(&nodes(&editor)), 32);
}

#[test]
fn conversion_and_selected_text_replacement_refuse_unsafe_depth_atomically() {
    let mut editor = empty();
    layers(&mut editor, "frac.stacked", 31);
    type_equation(&mut editor, "2");
    let expected = editor.doc.clone();
    command(&mut editor, "equation.convert", json!({"to":"linear"}));
    no_edit(&mut editor, "equation.convert", json!({"to":"professional"}));
    invoke(&mut editor, "edit.undo");
    assert_eq!(editor.doc, expected);

    let mut editor = empty();
    cells(&mut editor, 11);
    command(&mut editor, "text.insert", json!({"text":"retain this range"}));
    command(&mut editor, "select.text", json!({"text":"retain this range"}));
    let latex = format!("{}k{}", "\\sqrt{".repeat(30), "}".repeat(30));
    no_edit(&mut editor, "insert.equation", json!({"latex":latex}));
}

#[test]
fn convert_all_respects_deep_imported_equations_and_rebuilds_linear_ones() {
    let mut editor = Session::new(Document::from_text("\n"));
    command(&mut editor, "insert.equation", json!({"linear":"k"}));
    let original = active_at(&editor);
    invoke(&mut editor, "equation.exit");
    invoke(&mut editor, "caret.docEnd");
    command(&mut editor, "insert.equation", json!({"linear":"p/q"}));
    let second = active_at(&editor);
    command(&mut editor, "equation.convert", json!({"to":"linear"}));
    invoke(&mut editor, "equation.exit");
    let cache = format!("{}k{}", "■(".repeat(20), ")".repeat(20));
    let deep = lazy_at(&mut editor, &original, &cache);
    let report = command(&mut editor, "equation.convert", json!({"to":"professional","all":true}));
    assert_eq!(report["converted"], 2);
    assert_eq!(tree(&editor, &original), deep);
    assert_eq!(tree(&editor, &second), parse_linear("p/q"));
}

#[test]
fn typing_and_gallery_structures_build_editable_formulas() {
    let mut editor = equation("");
    assert!(at_caret(&editor).unwrap().0);
    for typed in ["y", "=", "(p\\pm", " ", "\\sqrt", " ", "(q^2-3rs))/4r", " "] {
        type_equation(&mut editor, typed);
    }
    assert_eq!(linear(&editor), "y=(p±√(q^2-3rs))/4r");
    assert!(matches!(nodes(&editor).get(1), Some(MNode::Frac { .. })));
    invoke(&mut editor, "equation.exit");
    invoke(&mut editor, "edit.undo");
    assert!(editor.math.is_none());

    let mut editor = empty();
    template(&mut editor, "frac.stacked");
    type_equation(&mut editor, "2");
    shift(&mut editor, "down");
    symbol(&mut editor, "π");
    shift(&mut editor, "right");
    template(&mut editor, "nary.sumLimits");
    for (operand, move_next) in [("i=0", true), ("m", true), ("i", false)] {
        type_equation(&mut editor, operand);
        if move_next {
            shift(&mut editor, "next");
        }
    }
    assert_eq!(linear(&editor), "2/π∑_(i=0)^m▒i");
    assert!(latex(&mut editor).contains("\\sum"));
    for _ in 0..20 {
        if editor.math.is_none() {
            break;
        }
        shift(&mut editor, "right");
    }
    assert!(editor.math.is_none());
}

#[test]
fn document_arrows_enter_and_exit_inline_equations_at_their_respective_edges() {
    let mut editor = Session::new(Document::from_text("up\nin"));
    let start = |paragraph, offset| Pos::new(BODY, Path::top(paragraph), offset);
    for row in 0..=1 {
        set_caret(&mut editor, start(row, 1));
        command(&mut editor, "insert.equation", json!({"linear":"p+r","edit":false}));
    }
    let end = 1 + storage::MARKER;
    for (row, offset, dir, math_pos, rest, extra) in [(0, 1, "right", 0, end, end + 1), (1, end, "left", 3, 1, 0)] {
        set_caret(&mut editor, start(row, offset));
        invoke(&mut editor, &format!("caret.{dir}"));
        let active = editor.math.as_ref().unwrap();
        assert_eq!(active.at, start(row, 1));
        assert_eq!(active.pos, MathPos::new(Vec::new(), math_pos));
        for _ in 0..5 {
            if editor.math.is_none() {
                break;
            }
            shift(&mut editor, dir);
        }
        assert_eq!(editor.sel.drag.end, start(row, rest));
        assert!(editor.math.is_none());
        invoke(&mut editor, &format!("caret.{dir}"));
        assert!(editor.math.is_none());
        assert_eq!(editor.sel.drag.end, start(row, extra));
    }

    set_caret(&mut editor, start(0, 1));
    command(&mut editor, "caret.right", json!({"extend":true}));
    assert!(editor.math.is_none());
    assert_eq!((&editor.sel.drag.start, &editor.sel.drag.end), (&start(0, 1), &start(0, end)));

    set_caret(&mut editor, start(0, end));
    invoke(&mut editor, "equation.edit");
    invoke(&mut editor, "caret.left");
    assert!(editor.math.is_none());
    assert_eq!(editor.sel.drag.end, start(0, 1));

    set_caret(&mut editor, start(1, end));
    command(&mut editor, "insert.equation", json!({"linear":"s","edit":false}));
    set_caret(&mut editor, start(1, 1));
    invoke(&mut editor, "equation.edit");
    invoke(&mut editor, "caret.right");
    assert!(editor.math.is_none());
    assert_eq!(editor.sel.drag.end, start(1, end + storage::MARKER));
    set_caret(&mut editor, start(0, 1));
    invoke(&mut editor, "caret.right");
    assert_eq!(editor.math.as_ref().unwrap().pos, MathPos::default());
}

#[test]
fn numbering_conversion_latex_and_display_actions_remain_available() {
    let mut editor = equation("A=πr^2");
    type_equation(&mut editor, "#(4)");
    invoke(&mut editor, "equation.enter");
    assert_eq!(linear(&editor), "A=πr^2#(4)");
    command(&mut editor, "equation.number", json!({"value":false}));
    assert_eq!(linear(&editor), "A=πr^2");
    invoke(&mut editor, "equation.number");
    for form in ["linear", "professional"] {
        command(&mut editor, "equation.convert", json!({"to":form}));
    }
    assert_eq!(linear(&editor), "A=πr^2#");
    command(&mut editor, "equation.display", json!({"value":false}));
    assert!(!at_caret(&editor).unwrap().0);
    command(&mut editor, "equation.justify", json!({"jc":"right"}));
    let value = require(&editor, &active_at(&editor)).unwrap();
    assert_eq!(value.math.jc, skaf_docs_model::math::MathJc::Right);
    assert!(value.display);
    command(&mut editor, "equation.set", json!({"latex":"\\frac{u}{v}"}));
    assert_eq!(linear(&editor), "u/v");
    for _ in 0..50 {
        if editor.math.is_none() {
            break;
        }
        invoke(&mut editor, "equation.backspace");
    }
    assert!(editor.math.is_none());
    assert!(editor.doc.para_at(&editor.sel.drag.end).unwrap().objects.is_empty());
}

#[test]
fn gallery_result_keeps_all_categories_and_builtin_commands() {
    let categories = invoke(&mut empty(), "equation.gallery");
    assert_eq!(categories["structures"].as_array().unwrap().len(), 11);
    assert_eq!(categories["symbols"].as_array().unwrap().len(), math_gallery::SYMBOL_SETS.len());
    let builtin = categories["builtins"].as_array().unwrap();
    for (record, (id, label, expr)) in builtin.iter().zip(math_gallery::BUILT_INS) {
        assert_eq!(record, &json!({"id":id,"label":label,"linear":expr}));
        let mut editor = empty();
        command(&mut editor, "insert.equation", json!({"builtin":id,"edit":false}));
        assert!(at_caret(&editor).is_some());
    }
    assert_eq!(builtin.len(), math_gallery::BUILT_INS.len());
}

#[test]
fn clearing_numbers_keeps_all_array_rows_through_save_and_undo() {
    for (input, expected) in [("█(p#(5)@q#(6))", "█(p@q)"), ("█(p@q#(6))", "█(p@q)"), ("p#(5)", "p")] {
        let mut editor = equation(input);
        command(&mut editor, "equation.number", json!({"value":false}));
        assert_eq!(linear(&editor), expected);
        assert_eq!(invoke(&mut word_round_trip(&editor), "equation.get")["linear"], expected);
        invoke(&mut editor, "edit.undo");
        assert_eq!(linear(&editor), input);
    }
}

fn imported(body: &str) -> Session {
    let mut archive = skaf_docs_archive::Writer::new();
    let content = concat!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/></Types>"#
    );
    let relationship = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="doc" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let document = format!(
        concat!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
            r#"xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">"#,
            r#"<w:body><w:p><m:oMath>{}</m:oMath></w:p><w:sectPr/></w:body></w:document>"#
        ),
        body
    );
    for (name, xml) in [("[Content_Types].xml", content), ("_rels/.rels", relationship), ("word/document.xml", &document)] {
        archive.add(name, xml.as_bytes(), skaf_docs_archive::Compression::Deflated).unwrap();
    }
    let mut editor = Session::new(skaf_docs_docx::read(&archive.finish().unwrap()).unwrap());
    invoke(&mut editor, "equation.edit");
    editor
}

fn text_run(value: &str) -> String {
    format!("<m:r><m:t>{value}</m:t></m:r>")
}

fn coloured_fraction(ink: &str, group: &str) -> String {
    let run = |name| format!(r#"<m:r><w:rPr><w:color w:val="{ink}"/></w:rPr><m:t>{name}</m:t></m:r>"#);
    format!(
        concat!(r#"<m:f><m:fPr><m:ctrlPr><w:rPr><w:color w:val="{}"/></w:rPr></m:ctrlPr></m:fPr>"#, "<m:num>{}</m:num><m:den>{}</m:den></m:f>"),
        group,
        run("p"),
        run("q")
    )
}

#[test]
fn formula_colour_is_stored_on_the_equation_and_survives_the_docx_round_trip() {
    let mut editor = equation("(p+q)/r");
    invoke(&mut editor, "equation.exit");
    invoke(&mut editor, "select.all");
    command(&mut editor, "format.color", json!({"color":"603A90"}));
    assert!(word_xml(&editor).contains(r#"<w:color w:val="603A90"/></w:rPr><m:t"#));
    let mut back = word_round_trip(&editor);
    invoke(&mut back, "equation.edit");
    let at = active_at(&back);
    let props = back.doc.para_at(&at).unwrap().props_of_char(at.off);
    assert_eq!(props.color, Some(TextColor::explicit(Rgb(0x60, 0x3a, 0x90))));
    let mut tree = nodes(&back);
    let mut visited = 0;
    me::each_run_mut(&mut tree, &mut |run| {
        visited += 1;
        assert!(run.color.is_none());
    });
    assert!(visited > 0);
    invoke(&mut back, "select.all");
    command(&mut back, "format.color", json!({"color":"auto"}));
    assert!(!word_xml(&back).contains("603A90"));
}

#[test]
fn passive_navigation_retains_source_omml_and_edits_regenerate_it() {
    let mut editor = imported(&coloured_fraction("D03010", "138030"));
    assert!(word_xml(&editor).contains("138030"));
    shift(&mut editor, "left");
    assert!(word_xml(&editor).contains("138030"));
    type_equation(&mut editor, "z");
    assert_eq!(linear(&editor), "p/qz");
    assert!(word_xml(&editor).contains(">qz<"));

    let mut editor = imported(&coloured_fraction("D03010", "138030"));
    invoke(&mut editor, "select.all");
    command(&mut editor, "format.color", json!({"color":"1448BD"}));
    let xml = word_xml(&editor);
    assert!(xml.contains("1448BD"));
    assert!(!xml.contains("D03010"));
}

#[test]
fn navigation_build_up_refreshes_layout_and_reports_a_transformed_edit() {
    let mut editor = imported(&text_run("p/q"));
    assert!(!editor.dirty);
    let before = editor.rev();
    let ime_before = ime_revision(&mut editor);
    shift(&mut editor, "left");
    let outcome = editor.ime_edit_outcome();
    assert!(outcome.classified && outcome.content_changed && outcome.state_changed && outcome.transformed);
    assert!(editor.dirty && editor.rev() > before);
    assert!(ime_revision(&mut editor) > ime_before);
    assert_eq!(latex(&mut editor), "\\frac{p}{q}");
    invoke(&mut editor, "edit.undo");
    invoke(&mut editor, "equation.edit");
    assert_eq!(latex(&mut editor), "p/q");

    let mut editor = imported(&text_run("wxy"));
    shift(&mut editor, "left");
    assert!(!editor.dirty);
    assert_eq!(editor.undo_depth(), 0);
}

#[test]
fn latex_preserves_text_spacing_and_normalizes_operator_spacing() {
    for (typed, expected) in
        [("\\text{where y}", "\\text{where y}"), ("\\text{a b}", "\\text{a b}"), ("\\text{AB}", "\\text{AB}"), ("u + v", "u+v"), ("u+v", "u+v")]
    {
        let mut editor = empty();
        command(&mut editor, "insert.equation", json!({"latex":typed}));
        assert_eq!(latex(&mut editor), expected);
    }
}

fn run_text(nodes: &[MNode]) -> &str {
    match nodes {
        [MNode::Run(run)] => &run.text,
        _ => panic!("expected one run, got {nodes:?}"),
    }
}

#[test]
fn scripts_group_complete_operands_and_keep_following_terms_outside() {
    for typed in ["T_mn ", "T_(mn) ", "T^mn "] {
        let mut editor = equation("");
        type_equation(&mut editor, typed);
        let root = nodes(&editor);
        let [MNode::Script { sub, sup, .. }] = root.as_slice() else { panic!("{root:?}") };
        let argument = if sub.is_empty() { sup } else { sub };
        assert_eq!(run_text(argument), "mn");
    }
    let mut editor = equation("");
    type_equation(&mut editor, "p^q^r ");
    let root = nodes(&editor);
    let [MNode::Script { base, sup, .. }] = root.as_slice() else { panic!("{root:?}") };
    assert_eq!(run_text(base), "p");
    let [MNode::Script { base, sup, .. }] = sup.as_slice() else { panic!("{sup:?}") };
    assert_eq!(run_text(base), "q");
    assert_eq!(run_text(sup), "r");

    let mut editor = equation("");
    type_equation(&mut editor, "t_m z ");
    let root = nodes(&editor);
    let [MNode::Script { sub, .. }, MNode::Run(out)] = root.as_slice() else { panic!("{root:?}") };
    assert_eq!(run_text(sub), "m");
    assert_eq!(out.text.trim(), "z");

    let mut editor = equation("");
    type_equation(&mut editor, "p_m q_n ");
    let root = nodes(&editor);
    let operands: Vec<_> = root
        .iter()
        .filter_map(|node| match node {
            MNode::Script { sub, .. } => Some(run_text(sub)),
            MNode::Run(run) if run.text.trim().is_empty() => None,
            _ => panic!("{node:?}"),
        })
        .collect();
    assert_eq!(operands, ["m", "n"]);
}

fn ime_revision(editor: &mut Session) -> u64 {
    editor.ime_state_revision().unwrap()
}

#[test]
fn equation_noops_and_lazy_normalization_have_distinct_ime_receipts() {
    let mut editor = equation("k+2");
    shift(&mut editor, "home");
    let revision = ime_revision(&mut editor);
    invoke(&mut editor, "equation.backspace");
    let outcome = editor.ime_edit_outcome();
    assert!(outcome.classified && !outcome.content_changed && !outcome.state_changed);
    assert_eq!(ime_revision(&mut editor), revision);
    assert_eq!(linear(&editor), "k+2");

    let at = active_at(&editor);
    lazy_at(&mut editor, &at, "k+2");
    invoke(&mut editor, "equation.edit");
    shift(&mut editor, "home");
    let revision = ime_revision(&mut editor);
    invoke(&mut editor, "equation.backspace");
    let outcome = editor.ime_edit_outcome();
    assert!(outcome.classified && !outcome.content_changed && outcome.state_changed);
    assert!(ime_revision(&mut editor) > revision);

    for linear_mode in [false, true] {
        let mut editor = equation("δ");
        if linear_mode {
            command(&mut editor, "equation.convert", json!({"to":"linear"}));
        }
        let revision = ime_revision(&mut editor);
        type_equation(&mut editor, "");
        let outcome = editor.ime_edit_outcome();
        assert!(outcome.classified && !outcome.content_changed && !outcome.state_changed);
        assert_eq!(ime_revision(&mut editor), revision);
    }
}

#[test]
fn ime_receipts_distinguish_automatic_rewrites_formatting_and_batch_conversion() {
    for text in ["p/q ", r"\beta "] {
        let mut editor = equation("");
        type_equation(&mut editor, text);
        let outcome = editor.ime_edit_outcome();
        assert!(outcome.classified && outcome.content_changed && outcome.transformed);
    }
    let mut editor = equation("δ");
    for (id, value) in [("equation.justify", json!({"jc":"left"})), ("equation.display", json!({"value":false}))] {
        let before = ime_revision(&mut editor);
        command(&mut editor, id, value);
        let receipt = editor.ime_edit_outcome();
        assert!(receipt.classified && receipt.state_changed && !receipt.content_changed);
        assert!(ime_revision(&mut editor) > before);
    }

    command(&mut editor, "equation.convert", json!({"to":"linear"}));
    invoke(&mut editor, "equation.exit");
    command(&mut editor, "insert.equation", json!({"linear":"q/r","edit":false}));
    command(&mut editor, "equation.convert", json!({"to":"professional","all":true}));
    let outcome = editor.ime_edit_outcome();
    assert!(outcome.classified && outcome.content_changed && outcome.state_changed);
}

fn surrounding(editor: &mut Session, before: usize, after: usize) -> Value {
    command(editor, "equation.deleteSurrounding", json!({"before":before,"after":after}))
}

#[test]
fn surrounding_deletion_respects_unicode_units_and_commits_one_undo_step() {
    let mut editor = equation("λαβγ");
    let depth = editor.undo_depth();
    assert_eq!(surrounding(&mut editor, 2, 0), json!({"before":2,"after":0,"changed":true}));
    assert_eq!(linear(&editor), "λα");
    assert_eq!(editor.undo_depth(), depth + 1);
    let outcome = editor.ime_edit_outcome();
    assert!(outcome.classified && outcome.content_changed);
    invoke(&mut editor, "edit.undo");
    assert_eq!(linear(&editor), "λαβγ");
    shift(&mut editor, "home");
    surrounding(&mut editor, 0, 1);
    assert_eq!(linear(&editor), "αβγ");
    assert_eq!(editor.math.as_ref().unwrap().pos, MathPos::default());
}

#[test]
fn surrounding_delete_refusal_preserves_tree_session_and_history() {
    let mut editor = equation("λα");
    let session = editor.math.as_ref().unwrap().session;
    let at = active_at(&editor);
    let depth = editor.undo_depth();
    let refusal = editor.run("equation.deleteSurrounding", &json!({"before":3,"after":0})).unwrap_err();
    assert!(refusal.to_string().contains("cannot delete"));
    assert_eq!(linear(&editor), "λα");
    assert_eq!(editor.undo_depth(), depth);
    assert_eq!(editor.math.as_ref().unwrap().session, session);
    assert_eq!(active_at(&editor), at);
    assert!(!editor.ime_edit_outcome().classified);
    assert_eq!(editor.last_command.as_ref().map(|(id, _)| id.as_str()), Some("equation.deleteSurrounding"));

    let mut editor = equation("");
    for (before, after) in [(0, 0), (1, 0)] {
        no_edit(&mut editor, "equation.deleteSurrounding", json!({"before":before,"after":after}));
    }
    type_equation(&mut editor, "δ");
    for (before, after) in [(65, 0), (0, 65)] {
        no_edit(&mut editor, "equation.deleteSurrounding", json!({"before":before,"after":after}));
    }
    surrounding(&mut editor, 1, 0);
    assert!(linear(&editor).is_empty());

    for before in [0, 1] {
        let mut editor = empty();
        command(&mut editor, "insert.equation", json!({"latex":"\\frac{p}{q}"}));
        set_math_caret(&mut editor, vec![(0, 0)], 1);
        let doc = editor.doc.clone();
        let caret = editor.math.clone();
        let depth = editor.undo_depth();
        let request = json!({"before":before,"after":1});
        let error = editor.run("equation.deleteSurrounding", &request).unwrap_err();
        assert!(error.to_string().contains("no progress"));
        assert_eq!((&editor.doc, &editor.math, editor.undo_depth()), (&doc, &caret, depth));
    }
}

#[test]
fn equation_typing_cap_counts_unicode_scalars_in_both_representations() {
    let count = crate::MAX_EQUATION_TYPE_CHARS;
    let typed = "λ".repeat(count + 4);
    for linear_mode in [false, true] {
        let mut editor = equation("");
        if linear_mode {
            command(&mut editor, "equation.convert", json!({"to":"linear"}));
        }
        type_equation(&mut editor, &typed);
        assert_eq!(linear(&editor).chars().count(), count);
        assert_eq!(linear(&editor).len(), count * "λ".len());
    }
}

fn typed(fragments: &[&str]) -> Session {
    let mut editor = equation("");
    for fragment in fragments {
        type_equation(&mut editor, fragment);
    }
    editor
}

fn operator(editor: &Session) -> Option<(char, Option<String>, Option<String>, String)> {
    nodes(editor).into_iter().find_map(|node| {
        if let MNode::Nary { chr, sub_hide, sup_hide, sub, sup, e, .. } = node {
            Some((chr, (!sub_hide).then(|| to_linear(&sub)), (!sup_hide).then(|| to_linear(&sup)), to_linear(&e)))
        } else {
            None
        }
    })
}

#[test]
fn unicode_operator_autocorrect_leaves_room_for_limits_until_build_up() {
    let pending = typed(&[r"\int", " "]);
    assert_eq!(linear(&pending), "∫");
    assert!(operator(&pending).is_none());
    let cases: &[(&[&str], char, Option<&str>, Option<&str>, &str)] = &[
        (&[r"\int", " ", "_p^q", " ", "f"], '∫', Some("p"), Some("q"), "f"),
        (&[r"\sum", " ", "_(i=0)^m", " ", "i"], '∑', Some("i=0"), Some("m"), "i"),
        (&[r"\prod", " ", "_j", " ", "p"], '∏', Some("j"), None, "p"),
        (&[r"\int", " ", " ", "q"], '∫', None, None, "q"),
        (&[r"\int", " ", "q", " "], '∫', None, None, "q"),
    ];
    for &(keys, name, lower, upper, operand) in cases {
        assert_eq!(operator(&typed(keys)), Some((name, lower.map(str::to_owned), upper.map(str::to_owned), operand.into())));
    }

    for trigger in ["enter", "right"] {
        let mut editor = typed(&[r"\int", " ", "_1^2"]);
        let at = active_at(&editor);
        if trigger == "enter" {
            invoke(&mut editor, "equation.enter");
            assert_eq!(editor.math.as_ref().unwrap().pos, MathPos::new(vec![], 1));
        } else {
            shift(&mut editor, "right");
            assert!(editor.math.is_none());
        }
        let root = tree(&editor, &at);
        let [MNode::Nary { sub, sup, e, .. }] = root.as_slice() else { panic!("{root:?}") };
        assert_eq!(run_text(sub), "1");
        assert_eq!(run_text(sup), "2");
        assert!(e.is_empty());
    }

    let mut editor = typed(&[r"\int", " ", "_1^2", " ", "f"]);
    let at = active_at(&editor);
    invoke(&mut editor, "equation.exit");
    invoke(&mut editor, "edit.undo");
    assert_eq!(require(&editor, &at).unwrap().linear, "");

    let editor = typed(&[r"\int", " ", r"\int", " ", " ", "g"]);
    let nested = nodes(&editor);
    let [MNode::Nary { e, .. }] = nested.as_slice() else { panic!("{nested:?}") };
    let [MNode::Nary { e, .. }] = e.as_slice() else { panic!("{e:?}") };
    assert_eq!(run_text(e), "g");

    let mut editor = equation("");
    template(&mut editor, "nary.sumLimits");
    type_equation(&mut editor, "i");
    set_math_caret(&mut editor, vec![], 1);
    type_equation(&mut editor, " j");
    assert_eq!(operator(&editor).unwrap().3, "");
    assert!(editor.math.as_ref().unwrap().pos.path.is_empty());
}

#[test]
fn names_autocorrect_when_punctuation_ends_the_name_but_latex_defers_it() {
    let bounded = typed(&[r"\int_1^2", " ", "q"]);
    assert_eq!(operator(&bounded), Some(('∫', Some("1".into()), Some("2".into()), "q".into())));
    assert_eq!(linear(&typed(&[r"\beta+\alpha\delta2"])), r"β+α\delta2");
    assert_eq!(linear(&typed(&[r"\beta(p)"])), "β(p)");
    let mut editor = equation("");
    command(&mut editor, "equation.inputFormat", json!({"format":"latex"}));
    type_equation(&mut editor, r"\beta+");
    assert_eq!(linear(&editor), r"\beta+");
}

#[test]
fn paste_formatting_and_failed_pastes_preserve_the_active_editor() {
    let mut editor = Session::new(Document::from_text("heading "));
    command(&mut editor, "select.text", json!({"text":"heading"}));
    invoke(&mut editor, "format.bold");
    invoke(&mut editor, "edit.copyFormat");
    invoke(&mut editor, "caret.docEnd");
    command(&mut editor, "insert.equation", json!({"linear":"p"}));
    let editing = editor.math.clone();
    invoke(&mut editor, "edit.pasteFormat");
    assert_eq!(editor.math, editing);
    command(&mut editor, "edit.pasteText", json!({"text":" appendix"}));
    assert!(editor.math.is_none());

    let mut editor = equation("q");
    let editing = editor.math.clone();
    let caret = editor.sel.clone();
    for id in ["edit.paste", "edit.pasteMerge"] {
        assert!(editor.run(id, &json!({})).is_err());
        assert_eq!((&editor.math, &editor.sel), (&editing, &caret));
        assert!(!editor.math_left);
    }
    command(&mut editor, "edit.pasteText", json!({"text":" appendix"}));
    assert!(editor.math.is_none());
}

fn weights(editor: &Session, at: &Pos) -> Vec<(String, bool)> {
    let mut expression = tree(editor, at);
    let mut runs = Vec::new();
    me::each_run_mut(&mut expression, &mut |run| {
        runs.push((run.text.clone(), me::is_bold(run)));
    });
    runs
}

fn bold_state(editor: &mut Session) -> bool {
    invoke(editor, "format.state")["bold"].as_bool().unwrap()
}

#[test]
fn bold_at_the_math_caret_styles_only_future_text_and_keeps_docx_format() {
    let mut editor = equation("");
    type_equation(&mut editor, "p");
    for text in ["qu", "v"] {
        invoke(&mut editor, "format.bold");
        assert!(editor.math.is_some());
        type_equation(&mut editor, text);
    }
    let position = active_at(&editor);
    let marking = weights(&editor, &position);
    let expected = vec![("p".to_owned(), false), ("qu".to_owned(), true), ("v".to_owned(), false)];
    assert_eq!(marking, expected);
    assert_eq!(weights(&word_round_trip(&editor), &position), marking);

    let mut editor = equation("");
    command(&mut editor, "equation.convert", json!({"to":"linear"}));
    invoke(&mut editor, "format.bold");
    type_equation(&mut editor, "θ");
    let marking = weights(&editor, &active_at(&editor));
    assert!(marking.iter().any(|(text, _)| text == "θ"));
    assert!(marking.iter().all(|(text, bold)| text.is_empty() || *bold));
}

#[test]
fn selection_bold_applies_to_whole_equations_and_undo_restores_each_step() {
    let mut editor = Session::new(Document::from_text("Before "));
    invoke(&mut editor, "caret.docEnd");
    command(&mut editor, "insert.equation", json!({"linear":"(p+q)/r=s^2"}));
    let at = active_at(&editor);
    invoke(&mut editor, "equation.exit");
    command(&mut editor, "text.insert", json!({"text":" after"}));
    let original = weights(&editor, &at);
    assert!(original.len() > 1);
    assert!(original.iter().all(|(_, bold)| !bold));
    invoke(&mut editor, "select.all");
    invoke(&mut editor, "format.bold");
    let marked = weights(&editor, &at);
    assert!(marked.len() >= original.len());
    assert!(marked.iter().all(|(_, bold)| *bold));
    assert!(weights(&word_round_trip(&editor), &at).iter().all(|(_, bold)| *bold));
    invoke(&mut editor, "format.bold");
    assert!(weights(&editor, &at).iter().all(|(_, bold)| !bold));
    invoke(&mut editor, "edit.undo");
    assert_eq!(weights(&editor, &at), marked);
    invoke(&mut editor, "edit.undo");
    assert_eq!(weights(&editor, &at), original);
}

#[test]
fn caret_bold_is_preserved_on_motion_failure_and_inherited_from_adjacent_runs() {
    let mut editor = equation("");
    assert!(!bold_state(&mut editor));
    invoke(&mut editor, "format.bold");
    assert!(bold_state(&mut editor));
    shift(&mut editor, "up");
    type_equation(&mut editor, "p");
    let at = active_at(&editor);
    assert_eq!(weights(&editor, &at), [("p".into(), true)]);
    shift(&mut editor, "left");
    assert!(bold_state(&mut editor));
    shift(&mut editor, "right");
    assert!(bold_state(&mut editor));
    invoke(&mut editor, "format.bold");
    assert!(!bold_state(&mut editor));
    shift(&mut editor, "left");
    type_equation(&mut editor, "q");
    assert!(weights(&editor, &at).iter().any(|(text, bold)| text.contains('q') && *bold));
}

#[test]
fn caret_bold_undo_is_independent_and_survives_automatic_build_up() {
    let mut editor = equation("");
    type_equation(&mut editor, "p");
    invoke(&mut editor, "format.bold");
    invoke(&mut editor, "edit.undo");
    let at = active_at(&editor);
    assert_eq!(weights(&editor, &at), [("p".into(), false)]);
    type_equation(&mut editor, "q");
    assert!(weights(&editor, &at).iter().all(|(_, bold)| !bold));
    let mut editor = equation("");
    invoke(&mut editor, "format.bold");
    type_equation(&mut editor, "p/q ");
    assert!(matches!(nodes(&editor).as_slice(), [MNode::Frac { .. }]));
    let marked = weights(&editor, &active_at(&editor));
    assert!(marked.len() >= 2 && marked.iter().all(|(_, bold)| *bold));
}

#[test]
fn bold_on_a_selection_preserves_an_imported_equation_over_the_depth_limit() {
    let mut editor = empty();
    layers(&mut editor, "frac.stacked", 31);
    type_equation(&mut editor, "p");
    let editing = editor.math.clone().unwrap();
    let Some(InlineObject::Equation { math, .. }) = editor.doc.para_mut(editing.at.story, &editing.at.path).unwrap().object_at_mut(editing.at.off)
    else {
        panic!()
    };
    me::insert_nodes(&mut math.nodes, &editing.pos, parse_linear("⬚/⬚"));
    assert!(validate_depth(&[], &math.nodes, &editing.at).is_err());
    invoke(&mut editor, "equation.exit");
    invoke(&mut editor, "select.all");
    command(&mut editor, "format.bold", json!({"value":true}));
    let marked = weights(&editor, &editing.at);
    assert!(marked.iter().any(|(text, _)| text == "p"));
    assert!(marked.iter().all(|(_, bold)| *bold));
}

#[test]
fn undo_does_not_transfer_pending_bold_to_the_next_equation() {
    let mut editor = equation("p");
    let first = active_at(&editor);
    invoke(&mut editor, "equation.exit");
    command(&mut editor, "text.insert", json!({"text":" or "}));
    command(&mut editor, "insert.equation", json!({"linear":"q"}));
    let second = active_at(&editor);
    invoke(&mut editor, "equation.exit");

    set_caret(&mut editor, first);
    invoke(&mut editor, "equation.edit");
    invoke(&mut editor, "format.bold");
    type_equation(&mut editor, "r");
    invoke(&mut editor, "equation.exit");
    set_caret(&mut editor, second.clone());
    invoke(&mut editor, "equation.edit");
    invoke(&mut editor, "edit.undo");
    assert_eq!(active_at(&editor), second);
    type_equation(&mut editor, "t");
    let marked = weights(&editor, &second);
    assert!(marked.iter().any(|(text, _)| text.contains('t')));
    assert!(marked.iter().all(|(_, bold)| !bold));
}
