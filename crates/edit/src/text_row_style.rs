//! Compare the dominant faces of adjacent source rows.
use super::TextLine;
fn family(line: &TextLine) -> String {
    let mut name = baya_pdf_fonts::embedding::face_key(&line.base_font);
    const ENDINGS: [&str; 16] = [
        "bolditalic",
        "boldoblique",
        "semibold",
        "demibold",
        "regular",
        "boldit",
        "italic",
        "oblique",
        "medium",
        "light",
        "bold",
        "roman",
        "psmt",
        "mt",
        "ps",
        "it",
    ];
    while let Some(suffix) = ENDINGS.iter().find(|&&s| name.ends_with(s)) {
        if suffix.len() == name.len() {
            break;
        }
        name.truncate(name.len() - suffix.len())
    }
    name
}
fn widest<'a>(rows: &[usize], lines: &'a [TextLine]) -> Option<&'a TextLine> {
    let width = |row: &TextLine| row.rect[2] - row.rect[0];
    rows.iter().filter_map(|&n| lines.get(n)).reduce(|a, b| if width(a).total_cmp(&width(b)).is_gt() { a } else { b })
}
pub(super) fn compatible(previous: &[usize], next: &[usize], lines: &[TextLine]) -> bool {
    let Some((a, b)) = widest(previous, lines).zip(widest(next, lines)) else { return false };
    if a.size.min(b.size) < 0.65 * a.size.max(b.size) {
        return false;
    }
    a.face.is_some() || b.face.is_some() || a.base_font == b.base_font || family(a) == family(b)
}
