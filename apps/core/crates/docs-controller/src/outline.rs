//! Visual heading detection and batch heading application for unstyled documents.

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use serde_json::{Value, json};
use skaf_docs_engine::{
    CmdError, CmdResult, CommandSpec, Session,
    doc::{Document, Paragraph, Path, StoryRef, styles::StyleSheet},
};

/// A body paragraph visually identified as a likely heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestedHeading {
    pub block: usize,
    pub level: u8,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct VisualRank {
    size_hp: u32,
    bold: bool,
    all_caps: bool,
}

fn half_points(size: f32) -> u32 {
    (size.max(1.0) * 2.0).round() as u32
}

fn paragraph_visuals(doc: &Document, para: &Paragraph) -> Option<(VisualRank, usize)> {
    let style = para.props.style.as_deref();
    let mut size_counts: HashMap<u32, usize> = HashMap::new();
    let mut total_chars = 0usize;
    let mut bold_chars = 0usize;
    let mut alpha_chars = 0usize;
    let mut upper_chars = 0usize;

    let mut offset = 0usize;
    for run in &para.runs {
        let end = (offset + run.len).min(para.text.len());
        let slice = para.text.get(offset..end).unwrap_or("");
        offset = end;
        let resolved = doc.styles.resolve_char(style, &run.props);
        if resolved.hidden {
            continue;
        }
        let hp = half_points(resolved.size);
        for ch in slice.chars() {
            if ch.is_whitespace() || ch == '\u{fffc}' {
                continue;
            }
            total_chars += 1;
            *size_counts.entry(hp).or_default() += 1;
            if resolved.bold {
                bold_chars += 1;
            }
            if ch.is_alphabetic() {
                alpha_chars += 1;
                if ch.is_uppercase() {
                    upper_chars += 1;
                }
            }
        }
    }

    if total_chars == 0 {
        return None;
    }

    let size_hp = size_counts
        .into_iter()
        .max_by_key(|&(hp, count)| (count, hp))
        .map(|(hp, _)| hp)?;
    let bold = bold_chars * 2 >= total_chars;
    let all_caps = alpha_chars >= 3 && upper_chars == alpha_chars;
    Some((
        VisualRank {
            size_hp,
            bold,
            all_caps,
        },
        total_chars,
    ))
}

fn is_caption(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    [
        "figure ",
        "fig. ",
        "table ",
        "chart ",
        "equation ",
        "exhibit ",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn is_heading_candidate(title: &str, rank: VisualRank, body_hp: u32) -> bool {
    if title.is_empty() || title.chars().count() > 120 {
        return false;
    }
    let words = title.split_whitespace().count();
    if words == 0 || words > 18 || is_caption(title) {
        return false;
    }
    if title.ends_with(',') || title.ends_with(';') || (title.ends_with('.') && words > 6) {
        return false;
    }
    if rank.size_hp >= body_hp + 3 {
        return true;
    }
    if rank.bold && rank.size_hp + 1 >= body_hp {
        return true;
    }
    rank.all_caps && words <= 8 && rank.size_hp + 1 >= body_hp
}

/// Infer likely headings from visual formatting when a document lacks heading styles.
pub fn suggest_headings(doc: &Document) -> Vec<SuggestedHeading> {
    let mut body_sizes: HashMap<u32, usize> = HashMap::new();
    let mut inspected = Vec::new();

    for (block, item) in doc.body.iter().enumerate() {
        let Some(para) = item.as_para() else {
            continue;
        };
        let title = para.plain_text().trim().to_owned();
        if title.is_empty() {
            continue;
        }
        let Some((rank, chars)) = paragraph_visuals(doc, para) else {
            continue;
        };
        *body_sizes.entry(rank.size_hp).or_default() += chars;
        if doc.styles.resolve_para(&para.props).outline_level.is_none() {
            inspected.push((block, title, rank));
        }
    }

    let Some(body_hp) = body_sizes
        .into_iter()
        .max_by_key(|&(hp, count)| (count, std::cmp::Reverse(hp)))
        .map(|(hp, _)| hp)
    else {
        return Vec::new();
    };

    let candidates: Vec<_> = inspected
        .into_iter()
        .filter(|(_, title, rank)| is_heading_candidate(title, *rank, body_hp))
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }

    let distinct: BTreeSet<VisualRank> = candidates.iter().map(|(_, _, rank)| *rank).collect();
    let ordered: Vec<VisualRank> = distinct.into_iter().rev().collect();
    let level_for = |rank: VisualRank| -> u8 {
        let idx = ordered.iter().position(|&r| r == rank).unwrap_or(2);
        (idx + 1).min(3) as u8
    };

    candidates
        .into_iter()
        .map(|(block, title, rank)| SuggestedHeading {
            block,
            level: level_for(rank),
            title,
        })
        .collect()
}

fn ensure_heading_style(session: &mut Session, heading: u8) -> String {
    let id = format!("Heading{heading}");
    if session.doc.styles.get(&id).is_none() {
        let builtin = StyleSheet::builtin();
        let companion = format!("{id}Char");
        for name in [&companion, &id] {
            if session.doc.styles.get(name).is_none()
                && let Some(entry) = builtin.get(name)
            {
                Arc::make_mut(&mut session.doc.styles).upsert(entry.clone());
            }
        }
    }
    id
}

fn apply_suggested(session: &mut Session, params: &Value) -> CmdResult {
    let entries = params["headings"]
        .as_array()
        .ok_or_else(|| CmdError::Params("`headings` array is required".into()))?;
    let mut applied = 0usize;
    for entry in entries {
        let block = entry["block"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| CmdError::Params("Each heading needs a valid `block` index".into()))?;
        let level = entry["level"]
            .as_u64()
            .filter(|v| (1..=9).contains(v))
            .ok_or_else(|| CmdError::Params("Each heading needs a `level` from 1 to 9".into()))?
            as u8;
        let path = Path::top(block);
        if session.doc.para(StoryRef::Body, &path).is_none() {
            continue;
        }
        let style = ensure_heading_style(session, level);
        let para = session.doc.para_mut(StoryRef::Body, &path)?;
        para.props.outline_level = None;
        para.props.style = Some(style);
        para.touch();
        applied += 1;
    }
    Ok(json!({ "applied": applied }))
}

pub(crate) fn install(commands: &mut Vec<CommandSpec>) {
    commands.push(CommandSpec::new(
        "outline.applySuggested",
        "Apply Suggested Headings",
        "Outlining",
        apply_suggested,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_session;
    use skaf_docs_engine::doc::{Block, props::CharProps};

    fn text_block(text: &str, size: Option<f32>, bold: Option<bool>) -> Arc<Block> {
        let props = CharProps {
            size,
            bold,
            ..Default::default()
        };
        Arc::new(Block::Text(Paragraph::with_text(text, props)))
    }

    #[test]
    fn detects_visual_headings_and_skips_body_and_captions() {
        let mut doc = Document::new();
        doc.body = vec![
            text_block("Alpine Field Report", Some(20.0), Some(true)),
            text_block("1. Executive Summary", Some(14.0), Some(true)),
            text_block(
                "Seasonal snowmelt along the upper basin arrived two weeks ahead of the ten-year average across all stations.",
                Some(11.0),
                Some(false),
            ),
            text_block("Figure 1: Basin Gauge Readings", Some(11.0), Some(true)),
            text_block("North Ridge Snowpack", Some(11.0), Some(true)),
            text_block(
                "Shaded gullies still hold firm morning crust requiring traction before nine in the morning on north aspects.",
                Some(11.0),
                Some(false),
            ),
        ];

        let suggested = suggest_headings(&doc);
        assert_eq!(
            suggested,
            vec![
                SuggestedHeading {
                    block: 0,
                    level: 1,
                    title: "Alpine Field Report".into(),
                },
                SuggestedHeading {
                    block: 1,
                    level: 2,
                    title: "1. Executive Summary".into(),
                },
                SuggestedHeading {
                    block: 4,
                    level: 3,
                    title: "North Ridge Snowpack".into(),
                },
            ]
        );
    }

    #[test]
    fn apply_suggested_headings_is_single_undoable_step() -> anyhow::Result<()> {
        let mut doc = Document::new();
        doc.body = vec![
            text_block("Report Title", Some(18.0), Some(true)),
            text_block("Body text paragraph for context.", Some(11.0), Some(false)),
            text_block("Section One", Some(14.0), Some(true)),
        ];
        let mut session = editor_session(doc);

        session.run(
            "outline.applySuggested",
            &json!({"headings": [{"block": 0, "level": 1}, {"block": 2, "level": 2}]}),
        )?;

        let level_at = |s: &Session, i: usize| {
            let p = s.doc.body[i].as_para().unwrap();
            s.doc.styles.resolve_para(&p.props).outline_level
        };
        assert_eq!(level_at(&session, 0), Some(0));
        assert_eq!(level_at(&session, 1), None);
        assert_eq!(level_at(&session, 2), Some(1));

        session.run("edit.undo", &json!({}))?;
        assert_eq!(level_at(&session, 0), None);
        assert_eq!(level_at(&session, 2), None);
        Ok(())
    }
}
