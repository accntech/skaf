//! Bound the XML size when a sparse equation needs rectangular padding.
use skaf_docs_archive::{Archive, Limits};
use skaf_docs_model::{
    Document, InlineObject, Path, StoryRef,
    math::{MNode, MRun, Math},
};

fn saved_size(dimension: usize, wide_row: usize) -> u64 {
    let mut rows: Vec<_> = (0..=dimension).map(|_| Vec::new()).collect();
    rows[wide_row] = (0..dimension).map(|_| vec![MNode::Run(MRun::new("x"))]).collect();
    let mut equation = Math::default();
    equation.nodes.push(MNode::Matrix { rows, col_jc: Vec::new() });
    let mut source = Document::from_text("");
    let line = source.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    let anchor = InlineObject::Equation { math: equation, display: true, linear: String::default() };
    line.insert_object(0, anchor, &Default::default()).unwrap();
    let encoded = skaf_docs_docx::write(&source).unwrap();
    let budget = Limits::new(10_000, 64 * 1024 * 1024);
    Archive::open(&encoded, budget).unwrap().declared_size("word/document.xml").unwrap() as u64
}

#[test]
fn wide_row_position_does_not_affect_padding_inside_the_row_limit() {
    use skaf_docs_model::math::MAX_MATRIX_ROWS;
    let first = saved_size(MAX_MATRIX_ROWS - 1, 0);
    for position in [MAX_MATRIX_ROWS / 2, MAX_MATRIX_ROWS - 1] {
        assert_eq!(saved_size(MAX_MATRIX_ROWS - 1, position), first);
    }
}

#[test]
fn excessive_rows_and_width_do_not_multiply_into_output_size() {
    let small = saved_size(2500, 0);
    let large = saved_size(5000, 0);
    assert_eq!(large, small, "both dimensions already exceed the writer limits");
    assert!(large < 1_000_000, "sparse matrix expanded to {large} bytes");
}
