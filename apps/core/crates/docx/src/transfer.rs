//! Prepare the shared document for editing or interchange without encoding it.
use crate::DocxError;
use document::{
    Block, CharProps, Document, InlineObject, Paragraph, SectionProps,
    geom::finite,
    para::{GroupChild, MAX_GROUP_CHILDREN},
    props::{Kashida, LineSpacing},
};
use std::sync::Arc;

type Result<T> = std::result::Result<T, DocxError>;

const GROUP_DEPTH: usize = 32;

pub fn from_shared_model(mut source: Document) -> Result<Document> {
    normalize(&mut source)?;
    crate::fit::extract(&mut source);
    Ok(source)
}

pub fn to_shared_model(source: &Document) -> Result<Document> {
    let mut doc = source.clone();
    normalize(&mut doc)?;
    if let Some(state) = doc.fit_state.take() {
        crate::fit::attach(&mut doc, &state)?;
    }
    Ok(doc)
}

fn normalize(doc: &mut Document) -> Result<()> {
    let inherits_kashida = doc.styles.default_para.kashida.is_some() || doc.styles.styles.iter().any(|s| s.para.kashida.is_some());
    let mut stories = std::iter::once(&mut doc.body)
        .chain(doc.parts.values_mut().map(|part| &mut part.blocks))
        .chain(
            [&mut doc.footnote_separators, &mut doc.endnote_separators]
                .into_iter()
                .flat_map(|notes| [&mut notes.separator, &mut notes.continuation_separator, &mut notes.continuation_notice])
                .filter_map(Option::as_mut),
        )
        .chain(doc.glossary.iter_mut().map(|entry| &mut entry.blocks));
    stories.try_for_each(|story| normalize_story(story, 0, inherits_kashida))?;

    if doc.styles.styles.iter().any(|style| style.para.fmt_change.is_some() || style.chr.fmt_change.is_some()) {
        for style in &mut Arc::make_mut(&mut doc.styles).styles {
            let para = style.para.fmt_change.take();
            let chr = style.chr.fmt_change.take();
            style.para_change = style.para_change.take().or(para);
            style.chr_change = style.chr_change.take().or(chr);
        }
    }
    let full_mask = |list: &document::numbering::AbstractNum| list.explicit_levels == Some([true; 9]) && list.levels.len() == 9;
    if doc.numbering.abstracts.iter().any(full_mask) {
        for list in Arc::make_mut(&mut doc.numbering).abstracts.iter_mut().filter(|list| full_mask(list)) {
            list.explicit_levels = None;
        }
    }
    // The codec's in-memory foreign markup cache applies to its original story
    // snapshot. Preserved package parts travel through the shared byte store.
    doc.kept = Default::default();
    validate_section(&doc.last_section)
}

pub(super) fn validate_section(mut section: &SectionProps) -> Result<()> {
    for _ in 0..=xml_tree::Limits::default().max_depth / 3 {
        if [
            section.page_w,
            section.page_h,
            section.margin_top,
            section.margin_bottom,
            section.margin_left,
            section.margin_right,
            section.header,
            section.footer,
            section.header_gap,
            section.footer_gap,
            section.gutter,
            section.columns.space,
        ]
        .into_iter()
        .any(|value| !value.is_finite())
            || section.columns.widths.iter().any(|(width, space)| !width.is_finite() || !space.is_finite())
            || section.line_numbers.as_ref().is_some_and(|line| !line.distance.is_finite())
            || section.doc_grid.is_some_and(|grid| !grid.line_pitch.is_finite())
        {
            return Err(DocxError::Xml("Section geometry contains a non-finite measurement".into()));
        }
        let Some(change) = &section.fmt_change else { return Ok(()) };
        section = &change.edit.previous;
    }
    Err(DocxError::Limit("Section formatting changes are nested too deeply".into()))
}

fn normalize_story(blocks: &mut [Arc<Block>], depth: usize, inherits_kashida: bool) -> Result<()> {
    for block in blocks {
        if let Some(normalized) = normalize_block(block, depth, inherits_kashida)? {
            *block = Arc::new(normalized);
        }
    }
    Ok(())
}

fn normalize_block(block: &Block, depth: usize, inherits_kashida: bool) -> Result<Option<Block>> {
    match block {
        Block::Text(para) => {
            if let Some(section) = &para.section {
                validate_section(section)?;
            }
            if !needs_normalization(para, inherits_kashida)? {
                return Ok(None);
            }
            let mut updated = para.clone();
            normalize_para(&mut updated, inherits_kashida);
            Ok(Some(Block::Text(updated)))
        }
        Block::Grid(table) => {
            // A nested table, row and cell consume three input XML levels.
            if depth >= xml_tree::Limits::default().max_depth / 3 {
                return Err(DocxError::Limit("Tables are nested too deeply".into()));
            }
            let mut updated = None;
            for (row, record) in table.rows.iter().enumerate() {
                for (column, cell) in record.cells.iter().enumerate() {
                    for (index, block) in cell.blocks.iter().enumerate() {
                        if let Some(normalized) = normalize_block(block, depth + 1, inherits_kashida)? {
                            let copy = updated.get_or_insert_with(|| table.clone());
                            copy.rows[row].cells[column].blocks[index] = Arc::new(normalized);
                        }
                    }
                }
            }
            Ok(updated.map(Block::Grid))
        }
    }
}

macro_rules! paragraph_floats {
    ($props:ident $($borrow:tt)*) => {
        [
            $($borrow)* $props.indent_left, $($borrow)* $props.indent_right, $($borrow)* $props.indent_first,
            $($borrow)* $props.indent_left_chars, $($borrow)* $props.indent_right_chars, $($borrow)* $props.indent_first_chars,
            $($borrow)* $props.space_before, $($borrow)* $props.space_after, $($borrow)* $props.space_before_lines,
            $($borrow)* $props.space_after_lines, $($borrow)* $props.drop_cap_distance,
        ]
    };
}

macro_rules! character_floats {
    ($props:ident $($borrow:tt)*) => {
        [
            $($borrow)* $props.size, $($borrow)* $props.size_cs, $($borrow)* $props.kern,
            $($borrow)* $props.spacing, $($borrow)* $props.scale, $($borrow)* $props.position,
        ]
    };
}

fn invalid(value: Option<f32>) -> bool {
    value.is_some_and(|number| !number.is_finite())
}

fn invalid_run(run: &CharProps) -> bool {
    character_floats!(run).into_iter().any(invalid)
}

fn invalid_line_spacing(spacing: Option<LineSpacing>) -> bool {
    matches!(spacing, Some(LineSpacing::Multiple(value) | LineSpacing::Physical { length: value, .. }) if !value.is_finite())
}

fn needs_normalization(para: &Paragraph, inherits_kashida: bool) -> Result<bool> {
    let props = &para.props;
    let mut changed = (!inherits_kashida && para.props.kashida == Some(Kashida::None))
        || invalid_line_spacing(para.props.line_spacing)
        || paragraph_floats!(props).into_iter().any(invalid)
        || invalid_run(&para.mark)
        || para.runs.iter().any(|run| invalid_run(&run.props));
    for item in &para.objects {
        changed |= invalid_drawing_geometry(item);
        if let InlineObject::Group { children, .. } = item {
            let mut count = 0;
            changed |= validate_group(children, 0, &mut count)?;
        }
    }
    Ok(changed)
}

fn normalize_para(para: &mut Paragraph, inherits_kashida: bool) {
    let props = &mut para.props;
    finite_only(paragraph_floats!(props &mut));
    for props in std::iter::once(&mut para.mark).chain(para.runs.iter_mut().map(|r| &mut r.props)) {
        finite_only(character_floats!(props &mut));
    }
    if !inherits_kashida && para.props.kashida == Some(Kashida::None) {
        para.props.kashida = None;
    }
    if let Some(LineSpacing::Multiple(value) | LineSpacing::Physical { length: value, .. }) = &mut para.props.line_spacing {
        *value = finite(*value);
    }
    for item in &mut para.objects {
        normalize_drawing_geometry(item);
        if let InlineObject::Group { children, .. } = item
            && children.iter().any(|member| matches!(member.obj, InlineObject::Group { .. }))
        {
            let mut flat = Vec::new();
            flatten_group(std::mem::take(children), (0., 0.), (1., 1.), None, 0, &mut flat);
            *children = flat;
        } else if let InlineObject::Group { children, .. } = item {
            for member in children {
                member.x = finite(member.x);
                member.y = finite(member.y);
                normalize_drawing_geometry(&mut member.obj);
            }
        }
    }
}

fn finite_only<const N: usize>(values: [&mut Option<f32>; N]) {
    for value in values {
        if invalid(*value) {
            *value = None;
        }
    }
}

fn invalid_drawing_geometry(item: &InlineObject) -> bool {
    let frame = item.frame().is_some_and(|(w, h, _)| !w.is_finite() || !h.is_finite());
    frame
        || match item {
            InlineObject::Group { ch_w, ch_h, .. } => !ch_w.is_finite() || !ch_h.is_finite(),
            InlineObject::Image { crop, .. } => crop.iter().any(|value| !value.is_finite()),
            _ => false,
        }
}

fn normalize_drawing_geometry(item: &mut InlineObject) {
    match item {
        InlineObject::Group { w, h, ch_w, ch_h, .. } => (*w, *h, *ch_w, *ch_h) = (finite(*w), finite(*h), finite(*ch_w), finite(*ch_h)),
        InlineObject::Image { w, h, crop, .. } => (*w, *h, *crop) = (finite(*w), finite(*h), crop.map(finite)),
        InlineObject::Graphic { w, h, .. } | InlineObject::Shape { w, h, .. } => (*w, *h) = (finite(*w), finite(*h)),
        _ => {}
    }
}

fn validate_group(children: &[GroupChild], level: usize, leaves: &mut usize) -> Result<bool> {
    if level > GROUP_DEPTH {
        return Err(DocxError::Limit("Drawing groups are nested too deeply".into()));
    }
    let mut changed = false;
    for member in children {
        if let InlineObject::Group { children, .. } = &member.obj {
            validate_group(children, level + 1, leaves)?;
            changed = true;
        } else {
            if *leaves >= MAX_GROUP_CHILDREN {
                return Err(DocxError::Limit("Too many objects in one drawing group".into()));
            }
            *leaves += 1;
            changed |= !member.x.is_finite() || !member.y.is_finite() || invalid_drawing_geometry(&member.obj);
        }
    }
    Ok(changed)
}

fn flatten_group(
    children: Vec<GroupChild>,
    origin: (f32, f32),
    scale: (f32, f32),
    link: Option<&Arc<str>>,
    level: usize,
    flat: &mut Vec<GroupChild>,
) {
    for mut member in children {
        member.x = finite(origin.0 + member.x * scale.0);
        member.y = finite(origin.1 + member.y * scale.1);
        let (w, h) = member.obj.frame().map_or((0., 0.), |(w, h, _)| (finite(w * scale.0), finite(h * scale.1)));
        let next = member.obj.group_scale(w, h);
        if let InlineObject::Group { children, .. } = member.obj {
            flatten_group(children, (member.x, member.y), next, member.link.as_ref().or(link), level + 1, flat);
        } else {
            normalize_drawing_geometry(&mut member.obj);
            if level > 0 {
                member.obj.set_size(w, h);
            }
            if member.link.is_none() {
                member.link = link.cloned();
            }
            flat.push(member);
        }
    }
}

#[cfg(test)]
mod tests;
