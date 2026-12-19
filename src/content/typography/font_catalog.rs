//! Search the available metadata without opening any font files.
use baya_pdf_engine::{FontFamily, text_fonts::FontFile};

#[derive(Clone)]
pub(super) enum FontChoice {
    Original,
    Standard(FontFamily),
    Resource(String),
    Installed(FontFile),
}

pub(super) enum Row {
    Label(&'static str),
    Face {
        index: usize,
        title: String,
        choice: FontChoice,
    },
}

fn group(rows: &mut Vec<Row>, label: &'static str, faces: impl Iterator<Item = Row>) {
    let mut faces = faces.peekable();
    if faces.peek().is_some() {
        rows.push(Row::Label(label));
        rows.extend(faces);
    }
}

pub(super) fn search(
    query: &str,
    document: &[(String, String)],
    installed: Option<&[FontFile]>,
    scanning_page: bool,
) -> Vec<Row> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let matches = |name: &str| {
        if words.is_empty() {
            return true;
        }
        let name = name.to_lowercase();
        words.iter().all(|word| name.contains(word))
    };
    let mut rows = Vec::new();
    if matches("Original font") {
        rows.push(Row::Face {
            index: 0,
            title: "Original font".into(),
            choice: FontChoice::Original,
        });
    }
    // Enumerate before filtering. Equal labels can identify different resources or files.
    let standard = [
        FontFamily::Helvetica,
        FontFamily::Times,
        FontFamily::Courier,
    ];
    group(
        &mut rows,
        "Standard",
        standard
            .into_iter()
            .enumerate()
            .filter(|(_, family)| matches(family.label()))
            .map(|(index, family)| Row::Face {
                index,
                title: family.label().into(),
                choice: FontChoice::Standard(family),
            }),
    );
    group(
        &mut rows,
        "Document",
        document
            .iter()
            .enumerate()
            .filter(|(_, (_, face))| matches(face))
            .map(|(index, (name, face))| Row::Face {
                index,
                title: face.clone(),
                choice: FontChoice::Resource(name.clone()),
            }),
    );
    group(
        &mut rows,
        "Installed and embeddable",
        installed
            .unwrap_or_default()
            .iter()
            .enumerate()
            .filter(|(_, font)| matches(&font.face) || matches(&font.family))
            .map(|(index, font)| Row::Face {
                index,
                title: font.face.clone(),
                choice: FontChoice::Installed(font.clone()),
            }),
    );
    if scanning_page || installed.is_none() {
        rows.push(Row::Label("Finding fonts…"));
    } else if rows.is_empty() {
        rows.push(Row::Label("No matching fonts"));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::{FontChoice, FontFamily, FontFile, Row, search};

    fn font(path: &str, family: &str, face: &str) -> FontFile {
        FontFile {
            path: path.into(),
            family: family.into(),
            face: face.into(),
        }
    }

    #[test]
    fn blank_search_orders_groups_and_loading_precedes_empty() {
        let page = [("F1".into(), "Document Face".into())];
        let fonts = [font("one.ttf", "One", "One Bold")];
        for query in ["", "  \t "] {
            let rows = search(query, &page, Some(&fonts), false);
            assert!(matches!(
                rows.as_slice(),
                [
                    Row::Face {
                        choice: FontChoice::Original,
                        ..
                    },
                    Row::Label("Standard"),
                    Row::Face {
                        choice: FontChoice::Standard(FontFamily::Helvetica),
                        ..
                    },
                    Row::Face {
                        choice: FontChoice::Standard(FontFamily::Times),
                        ..
                    },
                    Row::Face {
                        choice: FontChoice::Standard(FontFamily::Courier),
                        ..
                    },
                    Row::Label("Document"),
                    Row::Face {
                        choice: FontChoice::Resource(_),
                        ..
                    },
                    Row::Label("Installed and embeddable"),
                    Row::Face {
                        choice: FontChoice::Installed(_),
                        ..
                    },
                ]
            ));
        }
        for (installed, scanning) in [(None, false), (Some(&fonts[..]), true)] {
            assert!(matches!(
                search("missing", &page, installed, scanning).as_slice(),
                [Row::Label("Finding fonts…")]
            ));
            assert!(matches!(
                search("face", &page, installed, scanning).as_slice(),
                [
                    Row::Label("Document"),
                    Row::Face { .. },
                    Row::Label("Finding fonts…")
                ]
            ));
        }
        assert!(matches!(
            search("missing", &page, Some(&fonts), false).as_slice(),
            [Row::Label("No matching fonts")]
        ));
    }

    #[test]
    fn words_match_one_name_and_duplicate_labels_keep_source_identity() {
        let page = [
            ("F0".into(), "Other".into()),
            ("F1".into(), "Blue Sky".into()),
            ("F2".into(), "Blue Sky".into()),
        ];
        let fonts = [
            font("zero.ttf", "Blue Sea", "Sky Light"),
            font("one.ttf", "Ocean", "Blue Sky"),
            font("two.ttf", "Ocean", "Blue Sky"),
            font("three.ttf", "Sky Blue", "Cloud"),
        ];
        let rows = search(" SkY   BLUE ", &page, Some(&fonts), false);
        assert!(matches!(rows.as_slice(),[
            Row::Label("Document"),
            Row::Face{index:1,choice:FontChoice::Resource(first),..},
            Row::Face{index:2,choice:FontChoice::Resource(second),..},
            Row::Label("Installed and embeddable"),
            Row::Face{index:1,choice:FontChoice::Installed(a),..},
            Row::Face{index:2,choice:FontChoice::Installed(b),..},
            Row::Face{index:3,title,choice:FontChoice::Installed(c)},
        ] if first=="F1" && second=="F2" && a.path==fonts[1].path && b.path==fonts[2].path && c.path==fonts[3].path && title=="Cloud"));
        assert!(matches!(
            search("times", &[], Some(&[]), false).as_slice(),
            [
                Row::Label("Standard"),
                Row::Face {
                    index: 1,
                    choice: FontChoice::Standard(FontFamily::Times),
                    ..
                }
            ]
        ));
    }
}
