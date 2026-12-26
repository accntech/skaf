use super::*;
use skaf_docs::doc::{numbering::default_bullet, symbol_fonts};

#[derive(Default)]
pub(super) struct Library {
    pub recent: Vec<Tile>,
    pub current: Option<Tile>,
    pub presets: Vec<Tile>,
    pub document: Vec<Tile>,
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

pub(super) fn bullet_preview(level: &Level, index: u8) -> String {
    // The gallery uses the UI font. Unmapped private-use codes have no meaning in it.
    let shown = symbol_fonts::map_text(level.chr.font.as_deref().unwrap_or_default(), &level.text);
    if shown.chars().any(|c| {
        matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
    }) {
        return default_bullet(usize::from(index)).to_string();
    }
    shown
}

fn document_tile(
    index: &NumberingIndex<'_>,
    num: u32,
    kind: Gallery,
    current: Option<NumRef>,
) -> Option<Tile> {
    let definition = index.abstract_of(num)?;
    let active = current.filter(|n| n.num() == num);
    let level = active.map_or(0, |n| n.level());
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
            .map(|(label, def)| {
                if def.format == NumFormat::Bullet {
                    bullet_preview(&def, i)
                } else {
                    label
                }
            })
            .unwrap_or_default()
    });
    let description = definition
        .name
        .clone()
        .unwrap_or_else(|| format!("List {num}"));
    Some(Tile {
        key: format!("word-document-list-{num}"),
        label: description,
        lines: Some(lines),
        headings: kind == Gallery::Multi && marker.style.is_some(),
        selected: active.is_some(),
        command: "list.use",
        params,
    })
}

pub(super) fn build(tab: &WordTab, kind: Gallery) -> Library {
    let mut library = Library::default();
    let current = toolbar::paragraph_state(tab)
        .0
        .numbering
        .filter(|n| n.num() != 0);
    let numbering = &tab.session.doc.numbering;
    let index = NumberingIndex::new(numbering);
    let document: Vec<_> = numbering
        .nums
        .iter()
        .filter(|n| n.id != 0)
        .filter_map(|n| document_tile(&index, n.id, kind, current))
        .collect();
    let active = document.iter().find(|t| t.selected);
    let mut tiles = match kind {
        Gallery::Bullets => {
            library.recent = tab
                .lists
                .recent
                .iter()
                .enumerate()
                .map(|(i, &ch)| {
                    Tile::bullet(format!("word-recent-bullet-{i}"), ch, &ch.to_string())
                })
                .collect();
            [('•', "Disc"), ('○', "Circle"), ('▪', "Square")]
                .into_iter()
                .map(|(ch, name)| {
                    Tile::bullet(format!("word-list-{}", name.to_lowercase()), ch, name)
                })
                .collect()
        }
        Gallery::Numbers => numbers(),
        Gallery::Multi => {
            let mut tile = current
                .and_then(|n| document_tile(&index, n.num(), kind, current))
                .unwrap_or_else(|| {
                    Tile::outline(
                        "default",
                        ["1.", "a.", "i."],
                        outline_levels(ListKind::Numbered),
                    )
                });
            tile.key = "word-current-list".into();
            library.current = Some(tile);
            outlines()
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
    library.presets = tiles;
    library.document = document;
    library
}

#[cfg(test)]
mod tests {
    use super::{Gallery, ListState, document_tile};
    use serde_json::json;
    use skaf_docs::doc::{
        numbering::{ListKind, Numbering, NumberingIndex, levels_for},
        props::NumRef,
    };

    #[test]
    fn document_bullet_previews_use_the_font_of_each_level() {
        let mut levels = levels_for(ListKind::Bullet);
        for (level, (font, text)) in levels.iter_mut().zip([
            ("Symbol", "\u{F0B7}"),
            ("Wingdings", "\u{F0A7}"),
            ("Unknown", "\u{F081}"),
            ("Wingdings", "§"),
            ("Arial", "§"),
        ]) {
            level.chr.font = Some(font.into());
            level.text = text.into();
        }
        let mut numbering = Numbering::default();
        let num = numbering.try_add_levels(None, levels).unwrap();
        let index = NumberingIndex::new(&numbering);
        let multi = document_tile(&index, num, Gallery::Multi, None).unwrap();
        assert_eq!(multi.lines.unwrap(), ["•", "▪", "▪"]);

        let mut state = ListState::default();
        for (level, expected) in [(0, "•"), (1, "▪"), (3, "▪"), (4, "§")] {
            let current = Some(NumRef::new(num, level));
            let tile = document_tile(&index, num, Gallery::Bullets, current).unwrap();
            assert_eq!(tile.lines.unwrap()[0], expected);
            assert_eq!(tile.command, "list.use");
            assert_eq!(tile.params, json!({"num":num, "level":level}));
            state.remember(index.level(num, level).unwrap(), level);
        }
        assert_eq!(state.recent, ['§', '▪', '•']);
    }
}
