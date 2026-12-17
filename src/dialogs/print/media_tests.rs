use super::{PAPERS, PaperChoice, paper_choices};

fn paper(label: &str, dimensions: (f64, f64)) -> (String, (f64, f64)) {
    (label.to_owned(), dimensions)
}

#[test]
fn printer_default_is_used_for_a_new_destination() {
    let letter = paper("Letter", (612., 792.));
    let a4 = paper("A4", (595., 842.));
    let (choices, index) = paper_choices(vec![letter, a4.clone()], Some(a4), None, None);
    assert_eq!(choices.len(), 2);
    assert_eq!(choices[index].label, "A4");
    assert_eq!(choices[index].size, (595., 842.));
}

#[test]
fn matches_a_legacy_saved_paper_after_a_driver_renames_it() {
    let (legacy_label, size) = PAPERS[0];
    let a4 = paper("A4", (595., 842.));
    let (choices, index) = paper_choices(
        vec![a4.clone(), paper("Letter", size)],
        Some(a4),
        None,
        Some(legacy_label),
    );
    assert_eq!(choices[index].label, "Letter");
}

#[test]
fn keeps_explicit_paper_when_supported_and_restores_it_after_switching_away() {
    let custom = PaperChoice::from(paper("Custom slip", (303., 499.)));
    let a4 = paper("A4", (595., 842.));
    let (choices, index) = paper_choices(
        vec![a4.clone(), paper("Slip", custom.size)],
        Some(a4.clone()),
        Some(&custom),
        Some("A4"),
    );
    assert_eq!(choices[index].label, "Slip");

    let (choices, index) = paper_choices(vec![a4.clone()], Some(a4), Some(&custom), None);
    assert_eq!(choices[index].label, "A4");

    let (choices, index) = paper_choices(Vec::new(), None, Some(&custom), None);
    assert_eq!(choices[index].label, "Custom slip");
}
