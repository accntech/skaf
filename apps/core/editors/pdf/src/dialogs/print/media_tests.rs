use super::{Options, Orientation, PaperChoice, SizeMode, paper_choices};

fn paper(label: &str, dimensions: (f64, f64)) -> (String, (f64, f64)) {
    (label.to_owned(), dimensions)
}

#[test]
fn printer_default_is_used_for_a_new_destination() {
    let letter = paper("Letter", (612., 792.));
    let a4 = paper("A4", (595., 842.));
    let (choices, index) = paper_choices(vec![letter, a4.clone()], Some(a4), None, None, false);
    assert_eq!(choices.len(), 2);
    assert_eq!(choices[index].label, "A4");
    assert_eq!(choices[index].size, (595., 842.));
}

#[test]
fn matches_a_legacy_saved_paper_after_a_driver_renames_it() {
    let (legacy_label, size) = super::pdf::PAPERS[0];
    let a4 = paper("A4", (595., 842.));
    let (choices, index) = paper_choices(
        vec![a4.clone(), paper("Letter", size)],
        Some(a4),
        None,
        Some(legacy_label),
        false,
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
        true,
    );
    assert_eq!(choices[index].label, "Slip");

    let (choices, index) = paper_choices(vec![a4.clone()], Some(a4), Some(&custom), None, false);
    assert_eq!(choices[index].label, "A4");

    let (choices, index) = paper_choices(Vec::new(), None, Some(&custom), None, false);
    assert_eq!(choices[index].label, "Custom slip");
}

#[test]
fn letter_document_prefers_letter_over_saved_a4_settings() {
    let a4 = paper("A4", (595.2756, 841.8898));
    let letter = paper("US Letter (driver)", (612., 792.));
    let (choices, index) =
        paper_choices(vec![a4.clone(), letter], Some(a4), None, Some("A4"), true);
    assert_eq!(choices[index].label, "US Letter (driver)");

    let preset: super::Preset = Options {
        orientation: Orientation::Landscape,
        grayscale: true,
        ..Options::default()
    }
    .preset(super::Layout::Size(SizeMode::Fit), "A4");
    let options = Options::from_preset(Some(&preset), true);
    assert_eq!(options.sizing, SizeMode::Actual);
    assert_eq!(options.orientation, Orientation::Auto);
    assert!(options.grayscale);

    let options = Options::from_preset(Some(&preset), false);
    assert_eq!(options.sizing, SizeMode::Fit);
    assert_eq!(options.orientation, Orientation::Landscape);
}

#[test]
fn printer_presets_round_trip_layout_and_image_options() {
    use super::{Binding, BookletSubset, Layout, Mode, PageOrder, Preset};
    let restore = |options: Options, layout| {
        let json =
            serde_json::to_string(&options.preset::<super::DocumentJob>(layout, "A4")).unwrap();
        let preset: Preset = serde_json::from_str(&json).unwrap();
        Options::from_preset(Some(&preset), false)
    };
    let multiple = restore(
        Options {
            mode: Mode::Multiple,
            per_sheet: 6,
            order: PageOrder::VerticalReversed,
            border: true,
            rotate: false,
            as_image: true,
            dpi: 150,
            ..Options::from_preset::<super::DocumentJob>(None, false)
        },
        Layout::multiple(6),
    );
    assert!(multiple.mode == Mode::Multiple);
    assert_eq!(multiple.per_sheet, 6);
    assert_eq!(multiple.order, PageOrder::VerticalReversed);
    assert!(multiple.border && !multiple.rotate && multiple.as_image);
    assert_eq!(multiple.dpi, 150);

    let booklet = restore(
        Options {
            mode: Mode::Booklet,
            binding: Binding::Right,
            sides: BookletSubset::BackOnly,
            ..Options::from_preset::<super::DocumentJob>(None, false)
        },
        Layout::Booklet {
            binding: Binding::Right,
            subset: BookletSubset::BackOnly,
            creep: 0.,
        },
    );
    assert!(booklet.mode == Mode::Booklet);
    assert_eq!(booklet.binding, Binding::Right);
    assert_eq!(booklet.sides, BookletSubset::BackOnly);
}

#[test]
fn legacy_presets_keep_default_layout_controls() {
    let preset: super::Preset = serde_json::from_str(r#"{"paper":"A4","duplex":"off","grayscale":false,"content":"document","sizing":"custom","scale":85,"orientation":"auto"}"#).unwrap();
    let options = Options::from_preset(Some(&preset), false);
    assert_eq!(options.sizing, SizeMode::Custom(85.));
    assert!(options.mode == super::Mode::Size && options.rotate);
    assert_eq!(options.per_sheet, 2);
    assert_eq!(options.dpi, 300);
}

#[test]
fn driver_choices_follow_the_advertised_value_after_reordering() {
    let mut tray = super::DriverChoice::new(super::pdf::spool::PrinterOption {
        key: "InputSlot".into(),
        label: "Tray".into(),
        group: String::new(),
        default: "Auto".into(),
        choices: vec![
            ("Auto".into(), "Auto".into()),
            ("Lower".into(), "Tray 2".into()),
        ],
    })
    .unwrap();
    tray.selected = Some(1);
    let saved = [tray.setting().unwrap()];
    tray.option.choices.reverse();
    tray.restore(&saved);
    assert_eq!(tray.selected, Some(0));
    tray.option.choices.remove(0);
    tray.restore(&saved);
    assert_eq!(tray.selected, None);
}

#[test]
fn paper_choices_order_common_sizes_before_dimensions_and_keep_variants_paired() {
    let reported = vec![
        paper("101.6 × 180.6 mm", (288., 511.94)),
        paper("101.6 × 180.6 mm (Borderless)", (288., 511.94)),
        paper("3.5 × 5 in", (252., 360.)),
        paper("3.5 × 5 in (Borderless)", (252., 360.)),
        paper("4 × 6 in", (288., 432.)),
        paper("4 × 6 in (Borderless)", (288., 432.)),
        paper("A4", (595.28, 841.89)),
        paper("Envelope #10", (297., 684.)),
        paper("Folio (8.5 × 13 in)", (612., 936.)),
        paper("US Letter", (612., 792.)),
    ];
    let (choices, index) = paper_choices(
        reported,
        Some(paper("A4", (595.28, 841.89))),
        None,
        Some("4x6.Fullbleed"),
        false,
    );
    let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "A4",
            "US Letter",
            "Folio (8.5 × 13 in)",
            "3.5 × 5 in",
            "3.5 × 5 in (Borderless)",
            "4 × 6 in",
            "4 × 6 in (Borderless)",
            "Envelope #10",
            "101.6 × 180.6 mm",
            "101.6 × 180.6 mm (Borderless)",
        ]
    );
    assert_eq!(choices[index].label, "4 × 6 in (Borderless)");
}
