use super::*;

pub(super) struct Section {
    pub title: &'static str,
    pub tiles: Vec<Tile>,
}

pub(super) struct Tile {
    pub key: String,
    pub label: String,
    pub lines: Option<[String; 3]>,
    pub headings: bool,
    pub selected: bool,
    pub command: &'static str,
    pub params: Value,
}

impl Tile {
    fn bullet(key: String, ch: char, name: &str) -> Self {
        Self {
            key,
            label: format!("{name} bullet"),
            lines: Some([ch.to_string(), String::new(), String::new()]),
            headings: false,
            selected: false,
            command: "para.defineBullet",
            params: json!({"char":ch}),
        }
    }

    fn outline(key: &str, lines: [&str; 3], levels: Vec<Value>) -> Self {
        Self {
            key: format!("word-list-{key}"),
            label: lines.join("  "),
            lines: Some(lines.map(String::from)),
            headings: false,
            selected: false,
            command: "list.define",
            params: json!({"levels":levels}),
        }
    }
}

pub(super) fn number_levels(format: NumFormat, pattern: &str, start: u32) -> Vec<Value> {
    (1..=9).map(|n| json!({
        "format":format.ooxml(), "text":pattern.replace('#', &format!("%{n}")), "start":start
    })).collect()
}

fn numbers() -> Vec<Tile> {
    use NumFormat::*;
    [
        ("parentheses", LowerLetter, "(#)"),
        ("decimal", Decimal, "#."),
        ("decimal-paren", Decimal, "#)"),
        ("roman", UpperRoman, "#."),
        ("capital", UpperLetter, "#."),
        ("letter-paren", LowerLetter, "#)"),
        ("letter", LowerLetter, "#."),
        ("small-roman", LowerRoman, "#."),
    ]
    .into_iter()
    .map(|(key, format, pattern)| {
        let lines = [1, 2, 3].map(|n| pattern.replace('#', &format.format(n)));
        Tile::outline(
            key,
            lines.each_ref().map(String::as_str),
            number_levels(format, pattern, 1),
        )
    })
    .collect()
}

pub(super) fn outline_levels(kind: ListKind) -> Vec<Value> {
    levels_for(kind)
        .into_iter()
        .map(|l| {
            json!({
                "format":l.format.ooxml(), "text":l.text,
                "indentAt":l.indent, "alignedAt":l.indent-l.hanging
            })
        })
        .collect()
}

fn outlines() -> Vec<Tile> {
    let symbols = ["❖", "➢", "▪"];
    let mut tiles = vec![
        Tile::outline(
            "nested",
            ["1)", "a)", "i)"],
            outline_levels(ListKind::NumberedParen),
        ),
        Tile::outline(
            "legal",
            ["1.", "1.1.", "1.1.1."],
            outline_levels(ListKind::Legal),
        ),
        Tile::outline(
            "symbols",
            symbols,
            (0..9)
                .map(|i| json!({"format":"bullet","text":symbols[i%3]}))
                .collect(),
        ),
    ];
    for (preset, lines) in [
        ("article", ["Article I.", "Section 1.01", "(a)"]),
        ("headings", ["1", "1.1", "1.1.1"]),
        ("outlineHeadings", ["I.", "A.", "1."]),
        ("chapter", ["Chapter 1", "", ""]),
    ] {
        tiles.push(Tile {
            key: format!("word-list-{preset}"),
            label: format!("{} · Number all heading styles", lines.join("  ")),
            lines: Some(lines.map(String::from)),
            headings: true,
            selected: false,
            command: "list.multilevelPreset",
            params: json!({"preset":preset}),
        });
    }
    tiles
}

fn document_tile(
    index: &NumberingIndex<'_>,
    num: u32,
    kind: Gallery,
    current: Option<NumRef>,
) -> Option<Tile> {
    let definition = index.abstract_of(num)?;
    let active = current.filter(|n| n.num == num);
    let level = active.map_or(0, |n| n.level);
    let marker = index.level(num, level)?;
    let mut params = json!({"num":num});
    let levels = match kind {
        Gallery::Bullets if marker.format == NumFormat::Bullet => [level; 3],
        Gallery::Numbers if !matches!(marker.format, NumFormat::Bullet | NumFormat::None) => {
            [level; 3]
        }
        Gallery::Multi if index.level(num, 1).is_some() || active.is_some() => [0, 1, 2],
        _ => return None,
    };
    if kind != Gallery::Multi {
        params["level"] = json!(level);
    }
    let mut counters = Counters::default();
    let lines = levels.map(|i| {
        counters
            .next_label_indexed(index, num, i)
            .map(|(label, _)| label)
            .unwrap_or_default()
    });
    let description = definition
        .name
        .clone()
        .unwrap_or_else(|| format!("List {num}"));
    Some(Tile {
        key: format!("word-document-list-{num}"),
        label: format!("{description} · {}", lines.join("  ")),
        lines: Some(lines),
        headings: kind == Gallery::Multi && marker.style.is_some(),
        selected: active.is_some(),
        command: "list.use",
        params,
    })
}

pub(super) fn sections(tab: &WordTab, kind: Gallery) -> Vec<Section> {
    let mut sections = Vec::new();
    let current = toolbar::paragraph_state(tab)
        .0
        .numbering
        .filter(|n| n.num != 0);
    let numbering = &tab.session.doc.numbering;
    let index = NumberingIndex::new(numbering);
    let document: Vec<_> = numbering
        .nums
        .iter()
        .filter(|n| n.id != 0)
        .filter_map(|n| document_tile(&index, n.id, kind, current))
        .collect();
    let active = document.iter().find(|t| t.selected);
    let (title, document_title, mut tiles) = match kind {
        Gallery::Bullets => {
            if !tab.lists.recent.is_empty() {
                sections.push(Section {
                    title: "Recently Used Bullets",
                    tiles: tab
                        .lists
                        .recent
                        .iter()
                        .enumerate()
                        .map(|(i, &ch)| {
                            Tile::bullet(format!("word-recent-bullet-{i}"), ch, &ch.to_string())
                        })
                        .collect(),
                });
            }
            let tiles = [('•', "Disc"), ('○', "Circle"), ('▪', "Square")]
                .into_iter()
                .map(|(ch, name)| {
                    Tile::bullet(format!("word-list-{}", name.to_lowercase()), ch, name)
                })
                .collect();
            ("Bullet Library", "Document Bullets", tiles)
        }
        Gallery::Numbers => ("Numbering Library", "Document Number Formats", numbers()),
        Gallery::Multi => {
            let mut tile = current
                .and_then(|n| document_tile(&index, n.num, kind, current))
                .unwrap_or_else(|| {
                    Tile::outline(
                        "default",
                        ["1.", "a.", "i."],
                        outline_levels(ListKind::Numbered),
                    )
                });
            tile.key = "word-current-list".into();
            sections.push(Section {
                title: "Current List",
                tiles: vec![tile],
            });
            ("List Library", "Lists in Current Document", outlines())
        }
    };
    if let Some(active) = active {
        for tile in &mut tiles {
            tile.selected = tile.headings == active.headings
                && match kind {
                    Gallery::Bullets => {
                        tile.lines.as_ref().map(|l| &l[0]) == active.lines.as_ref().map(|l| &l[0])
                    }
                    _ => tile.lines == active.lines,
                };
        }
    }
    tiles.insert(
        0,
        Tile {
            key: "word-list-none".into(),
            label: "None".into(),
            lines: None,
            headings: false,
            selected: active.is_none(),
            command: kind.trigger().0,
            params: json!({"off":true}),
        },
    );
    sections.push(Section { title, tiles });
    if !document.is_empty() {
        sections.push(Section {
            title: document_title,
            tiles: document,
        });
    }
    sections
}
