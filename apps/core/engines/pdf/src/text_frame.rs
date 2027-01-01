//! Keep the frame with the paragraph, even when the page's reading order changes.
//! The PDF graphics matrix turns the actual glyphs. A marked-content point records
//! the empty space around them for subsequent edits in Skaf.
use crate::{Edit, EditError, TextBlock, artwork::page_streams};
use craft_pdf::cos::content::{Matrix, Op, Pieces, serialize_ops};
use craft_pdf::cos::{Dict, Document, Object, Stream};
use edit::objects::TEXT_FRAME_NAME;

/// Unscaled PDF user space, measured along the text's own axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextFrame {
    pub center: [f64; 2],
    pub size: [f64; 2],
    /// Counterclockwise degrees, like TextBlock::rotation.
    pub rotation: f64,
}

impl TextFrame {
    fn valid(self) -> bool {
        self.center.into_iter().chain(self.size).all(|x| x.is_finite() && x.abs() <= 1e9)
            && self.size.iter().all(|x| *x > 0.)
            && self.rotation.is_finite()
            && self.rotation.abs() <= 360.
    }

    fn marker(self) -> Op {
        let [x, y] = self.center;
        let [w, h] = self.size;
        let mut dict = Dict::new();
        dict.set(b"Box".to_vec(), Object::Array([x, y, w, h, self.rotation].map(Object::Real).to_vec()));
        Op::new("DP", vec![Object::name(TEXT_FRAME_NAME), Object::Dict(dict)])
    }

    fn read(op: &Op) -> Option<Self> {
        let [x, y, w, h, a] = op.operands.get(1)?.as_dict()?.get(b"Box")?.as_array()?.as_slice() else { return None };
        let frame = Self { center: [x.as_f64()?, y.as_f64()?], size: [w.as_f64()?, h.as_f64()?], rotation: a.as_f64()? };
        frame.valid().then_some(frame)
    }
}

/// Only the paragraph planner can construct a framed insertion or replacement.
#[derive(Clone, Debug, PartialEq)]
pub struct FramedText {
    pub(crate) edit: Box<Edit>,
    pub(crate) frame: TextFrame,
    pub(crate) original_rotation: f64,
}

fn unsupported() -> EditError {
    EditError::Invalid("Unable to isolate this text box from the page's other content.".into())
}

// The rich text writer needs an upright baseline. Work in that coordinate
// system on a private copy, then remove the temporary change of axes. This
// leaves the original page matrix in charge of the rewritten text.
fn rewrite_turned(
    doc: &mut Document,
    edit: &Edit,
    angle: f64,
    run: impl FnOnce(&mut Document, &Edit) -> Result<(), EditError>,
) -> Result<(), EditError> {
    let Edit::EditTextBlock { page, block, text, style } = edit else { return Err(unsupported()) };
    let page = *page;
    let blocks = edit::text_blocks(doc, page)?;
    let source = blocks.get(*block).ok_or_else(unsupported)?;
    let lines = edit::text_lines(doc, page)?;
    let positions = |b: &TextBlock, lines: &[edit::TextLine], shift: usize| {
        b.lines.iter().filter_map(|&i| lines.get(i).map(|l| l.first_paint_pos().1 + shift)).collect::<Vec<_>>()
    };
    // The temporary stream adds one operator. Match paint positions as well as
    // words because reading order changes and a page may repeat the same text.
    let shifted = positions(source, &lines, 1);
    let p = model::pages(doc).into_iter().nth(page).ok_or_else(unsupported)?;
    let current = p.dict.get(b"Contents").ok_or_else(unsupported)?;
    let mut contents = match doc.resolve(current).as_ref() {
        Object::Array(a) => a.clone(),
        _ => vec![current.clone()],
    };
    let (s, c) = (-angle).to_radians().sin_cos();
    let axes = [c, s, -s, c, 0., 0.];
    let bytes = serialize_ops(&[Op::new("cm", axes.map(Object::Real).to_vec())]);
    let temporary = Object::Stream(Stream::from_raw(Dict::new(), bytes));
    contents.insert(0, temporary.clone());
    let mut working = doc.clone();
    working.update_dict(p.obj, |d| d.set(b"Contents".to_vec(), Object::Array(contents))).map_err(edit::EditError::from)?;
    let blocks = edit::text_blocks(&working, page)?;
    let lines = edit::text_lines(&working, page)?;
    let block = blocks
        .iter()
        .position(|b| b.rotation.abs() < 0.001 && b.editor_text == source.editor_text && positions(b, &lines, 0) == shifted)
        .ok_or_else(unsupported)?;
    let mut style = style.clone();
    style.offset = style.offset.map(|[x, y]| [c * x - s * y, s * x + c * y]);
    run(&mut working, &Edit::EditTextBlock { page, block, text: text.clone(), style })?;
    let object = working.get(p.obj);
    let entries = object.as_dict().and_then(|d| d.get(b"Contents")).and_then(Object::as_array).ok_or_else(unsupported)?;
    if entries.first() != Some(&temporary) || entries.len() < 2 {
        return Err(unsupported());
    }
    let restored = if entries.len() == 2 { entries[1].clone() } else { Object::Array(entries[1..].to_vec()) };
    working.update_dict(p.obj, |d| d.set(b"Contents".to_vec(), restored)).map_err(edit::EditError::from)?;
    *doc = working;
    Ok(())
}

// Both paragraph writers insert one balanced q … Q group just before a BT,
// or split a shared text object with ET q … Q BT. They can remove shows and
// restore spacing elsewhere, so compare only the graphics and text boundaries.
// Require a unique insertion, never rotate a neighbouring group by proximity.
fn structure(pieces: &Pieces) -> Result<Vec<(u8, usize)>, EditError> {
    let mut parser = craft_pdf::cos::content::ops(pieces.data());
    let mut events = Vec::new();
    for (i, op) in parser.by_ref().enumerate() {
        if i >= 500_000 {
            return Err(unsupported());
        }
        if matches!(op.op.as_slice(), b"q" | b"Q" | b"BT" | b"ET" | b"cm") {
            events.push((op.op[0], i));
        }
    }
    if parser.skipped() != 0 || parser.ambiguous_images() != 0 {
        return Err(unsupported());
    }
    Ok(events)
}

enum GroupText {
    Empty,
    Open,
    Complete,
}

impl GroupText {
    fn advance(self, op: u8) -> Option<Self> {
        match (self, op) {
            (Self::Empty | Self::Complete, b'B') => Some(Self::Open),
            (Self::Open, b'E') => Some(Self::Complete),
            (_, b'B' | b'E') => None,
            (text, _) => Some(text),
        }
    }
}

fn inserted_group(old: &[(u8, usize)], new: &[(u8, usize)]) -> Option<usize> {
    let extra = new.len().checked_sub(old.len()).filter(|n| *n >= 4)?;
    let prefix = old.iter().zip(new).take_while(|(a, b)| a.0 == b.0).count();
    let suffix = old.iter().rev().zip(new.iter().rev()).take_while(|(a, b)| a.0 == b.0).count();
    let mut found = None;
    for at in old.len() - suffix..=prefix {
        let group = &new[at..at + extra];
        let inner = if group[0].0 == b'E' && group[extra - 1].0 == b'B' {
            &group[1..extra - 1]
        } else if old.get(at).is_some_and(|o| o.0 == b'B') {
            group
        } else {
            continue;
        };
        if inner.first()?.0 == b'q' && inner.last()?.0 == b'Q' {
            if found.is_some() {
                return None;
            }
            found = Some(inner);
        }
    }
    let group = found?;
    let mut depth = 0usize;
    let mut text = GroupText::Empty;
    for &(op, _) in &group[1..group.len() - 1] {
        match op {
            b'q' => depth += 1,
            b'Q' => depth = depth.checked_sub(1)?,
            _ => text = text.advance(op)?,
        }
    }
    (matches!(text, GroupText::Complete) && depth == 0).then_some(group[0].1)
}

impl FramedText {
    pub(crate) fn apply(&self, doc: &mut Document, run: impl FnOnce(&mut Document, &Edit) -> Result<(), EditError>) -> Result<(), EditError> {
        if !self.frame.valid() || !self.original_rotation.is_finite() {
            return Err(unsupported());
        }
        let (page, old) = match self.edit.as_ref() {
            Edit::AddText { page, .. } => (*page, None),
            Edit::EditTextBlock { page, .. } => (*page, Some(structure(page_streams(doc, *page)?.pieces())?)),
            _ => return Err(unsupported()),
        };
        if old.is_some() && self.original_rotation.abs() > 0.001 {
            rewrite_turned(doc, &self.edit, self.original_rotation, run)?;
        } else {
            run(doc, &self.edit)?;
        }
        let streams = page_streams(doc, page)?;
        let pieces = streams.pieces();
        let start = match &old {
            Some(before) => inserted_group(before, &structure(pieces)?).ok_or_else(unsupported)?,
            None => craft_pdf::cos::content::ops(pieces.data())
                .position(|op| pieces.piece_of(op.span.start) + 1 == streams.len())
                .ok_or_else(unsupported)?,
        };
        let mut matrix = Matrix::IDENTITY;
        let mut stack = Vec::new();
        let mut insertion = None;
        for (index, op) in craft_pdf::cos::content::ops(pieces.data()).enumerate() {
            if index == start {
                if !op.is("q") {
                    return Err(unsupported());
                }
                insertion = Some(op.span.end);
                break;
            }
            match op.op.as_slice() {
                b"q" if stack.len() < 512 => stack.push(matrix),
                b"q" => return Err(unsupported()),
                b"Q" => matrix = stack.pop().unwrap_or_default(),
                b"cm" => matrix = Matrix(op.nums().ok_or_else(unsupported)?).then(&matrix),
                _ => {}
            }
        }
        let at = insertion.ok_or_else(unsupported)?;
        let mut ops = vec![self.frame.marker()];
        let angle = self.frame.rotation - self.original_rotation;
        let rotate = angle.rem_euclid(360.).min((-angle).rem_euclid(360.)) > 1e-6;
        if rotate {
            let [x, y] = self.frame.center;
            let (s, c) = angle.to_radians().sin_cos();
            let turn = Matrix::translate(-x, -y).then(&Matrix([c, s, -s, c, 0., 0.])).then(&Matrix::translate(x, y));
            let local = matrix.then(&turn).then(&matrix.invert().ok_or_else(unsupported)?);
            if local.0.iter().any(|v| !v.is_finite() || v.abs() > 1e9) {
                return Err(unsupported());
            }
            ops.push(Op::new("cm", local.0.map(Object::Real).to_vec()));
        }
        let mut bytes = vec![b'\n'];
        bytes.extend(serialize_ops(&ops));
        let updated = pieces.splice([(at..at, bytes)]);
        // Rotated additions are ordinary editable page text. PCAdded only describes
        // unrotated paint and would return stale geometry to the object inventory.
        streams.replace(doc, updated, old.is_none() && rotate)?;
        Ok(())
    }
}

fn may_have_text_frames(data: &[u8]) -> bool {
    data.split(|&byte| byte == b'/').skip(1).any(|part| part.starts_with(TEXT_FRAME_NAME.as_bytes()))
}

// Associate each paragraph with the innermost marker enclosing its first show.
// The check on the angle filters stale markers after other content edits.
pub(crate) fn frames(doc: &Document, page: usize, blocks: &[TextBlock]) -> Vec<Option<TextFrame>> {
    let Ok(streams) = page_streams(doc, page) else { return vec![] };
    let data = streams.pieces().data();
    if !may_have_text_frames(data) {
        return vec![];
    }
    frame_markers(doc, page, blocks, data).into_iter().map(|entry| entry.map(|(frame, _)| frame)).collect()
}

pub(crate) fn move_frames(doc: &mut Document, page: usize, selected: &[usize], [dx, dy]: [f64; 2]) -> Result<(), EditError> {
    if selected.is_empty() {
        return Ok(());
    }
    let streams = page_streams(doc, page)?;
    let data = streams.pieces().data();
    if !may_have_text_frames(data) {
        return Ok(());
    }
    let blocks = edit::text_blocks(doc, page)?;
    let markers = frame_markers(doc, page, &blocks, data);
    let mut patches = std::collections::BTreeMap::new();
    for &index in selected {
        if let Some(Some((frame, span))) = markers.get(index) {
            let mut frame = *frame;
            frame.center = [frame.center[0] + dx, frame.center[1] + dy];
            if !frame.valid() {
                return Err(unsupported());
            }
            patches.insert(span.start, (span.clone(), serialize_ops(&[frame.marker()])));
        }
    }
    if patches.is_empty() {
        return Ok(());
    }
    if markers
        .iter()
        .enumerate()
        .any(|(i, entry)| !selected.contains(&i) && entry.as_ref().is_some_and(|(_, span)| patches.contains_key(&span.start)))
    {
        return Err(EditError::Invalid("Select the entire text box to move it.".into()));
    }
    let updated = streams.pieces().splice(patches.into_values());
    streams.replace(doc, updated, false).map_err(Into::into)
}

type FrameMark = (TextFrame, std::ops::Range<usize>);

#[derive(Clone, Default)]
enum MarkerScope {
    #[default]
    Unmarked,
    Marked(FrameMark),
}

#[derive(Default)]
struct FrameMarkers {
    current: MarkerScope,
    saved: Vec<MarkerScope>,
}

impl FrameMarkers {
    fn advance(&mut self, op: Op) -> std::ops::ControlFlow<()> {
        match op.op.as_slice() {
            b"q" if self.saved.len() < 512 => self.saved.push(self.current.clone()),
            b"q" => return std::ops::ControlFlow::Break(()),
            b"Q" => self.current = self.saved.pop().unwrap_or_default(),
            b"DP" if op.name(0) == Some(TEXT_FRAME_NAME.as_bytes()) => {
                self.current = TextFrame::read(&op).map_or(MarkerScope::Unmarked, |frame| MarkerScope::Marked((frame, op.span)));
            }
            _ => {}
        }
        std::ops::ControlFlow::Continue(())
    }

    fn for_rotation(&self, rotation: f64) -> Option<FrameMark> {
        match &self.current {
            MarkerScope::Marked(mark) if (mark.0.rotation - rotation).to_radians().cos() > 0.99999 => Some(mark.clone()),
            MarkerScope::Unmarked | MarkerScope::Marked(_) => None,
        }
    }
}

fn frame_markers(doc: &Document, page: usize, blocks: &[TextBlock], data: &[u8]) -> Vec<Option<FrameMark>> {
    let Ok(lines) = edit::text_lines(doc, page) else { return vec![] };
    let mut starts = blocks.iter().enumerate().filter_map(|(i, b)| Some((lines.get(*b.lines.first()?)?.first_paint_pos().1, i))).collect::<Vec<_>>();
    starts.sort_unstable();
    let mut starts = starts.into_iter().peekable();
    let mut result = vec![None; blocks.len()];
    let mut markers = FrameMarkers::default();
    for (index, op) in craft_pdf::cos::content::ops(data).enumerate() {
        if markers.advance(op).is_break() {
            break;
        }
        while let Some(&(_, i)) = starts.peek().filter(|(at, _)| *at == index) {
            result[i] = markers.for_rotation(blocks[i].rotation);
            starts.next();
        }
        if starts.peek().is_none() {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AddedText, BlockStyle, ParagraphRequest, Session};
    use testkit::Pdf;

    #[test]
    fn frame_marker_uses_the_skaf_name() {
        let frame = TextFrame { center: [50., 80.], size: [30., 10.], rotation: 0. };
        let marker = frame.marker();
        assert_eq!(marker.name(0), Some(b"SkafText".as_slice()));
        assert!(may_have_text_frames(&serialize_ops(&[marker])));
    }

    #[test]
    fn moving_an_added_paragraph_moves_its_frame_and_glyphs() {
        let mut session = Session::new();
        let blank = session.create_blank(400., 500., 1).unwrap();
        let id = session.open("frame.pdf", None, blank, None).unwrap();
        let frame = TextFrame { center: [160., 250.], size: [160., 40.], rotation: 0. };
        let text = AddedText { rect: [80., 230., 240., 270.], text: "Move this paragraph".into(), ..Default::default() };
        let edit = Edit::FramedText(FramedText { edit: Box::new(Edit::AddText { page: 0, text }), frame, original_rotation: 0. });
        session.apply(id, edit).unwrap();
        let doc = session.get(id).unwrap();
        let before = doc.text_blocks(0)[0].rect;
        assert_eq!(doc.added().len(), 1);

        session.apply(id, Edit::MoveComponents { page: 0, targets: vec![crate::ComponentTarget::Text(0)], offset: [24., -12.] }).unwrap();
        let doc = session.get(id).unwrap();
        let (blocks, _, frames) = doc.canvas_targets_job(0, false).unwrap()();
        assert_eq!(doc.added().len(), 1);
        assert_eq!(frames[0], Some(TextFrame { center: [184., 238.], ..frame }));
        for ((before, after), offset) in before.into_iter().zip(blocks[0].rect).zip([24., -12., 24., -12.]) {
            assert!((after - before - offset).abs() < 0.01);
        }
    }

    #[test]
    fn a_rotated_paragraph_keeps_regular_and_bold_runs_on_rewrite() {
        use crate::{FontFamily, RangeStyle};
        let mut session = Session::new();
        let blank = session.create_blank(400., 500., 1).unwrap();
        let mut id = session.open("mixed.pdf", None, blank, None).unwrap();
        let frame = TextFrame { center: [170., 275.], size: [200., 50.], rotation: -30. };
        for (i, text) in ["Plain bold", "Plain bold!", "Plain bold!"].iter().enumerate() {
            let ranges = match i {
                0 | 2 => vec![RangeStyle {
                    range: if i == 0 { 6..10 } else { 0..5 },
                    family: (i == 0).then_some((FontFamily::Helvetica, true, false)),
                    color: (i == 2).then_some([1., 0., 0.]),
                    resource: None,
                    size: None,
                    underline: None,
                    char_spacing: None,
                    scale: None,
                }],
                _ => vec![],
            };
            let request = ParagraphRequest {
                page: 0,
                block: (i > 0).then_some(0),
                box_rect: [70., 250., 270., 300.],
                frame: Some(frame),
                text: text.to_string(),
                style: BlockStyle { width: Some(200.), ranges, ..Default::default() },
                reflow: true,
                imports: vec![],
            };
            let preview = session.get(id).unwrap().paragraph_job(request, 1.).unwrap()().unwrap();
            session.apply(id, preview.edit).unwrap();
            id = session.open("saved.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
            let doc = session.get(id).unwrap();
            let lines = doc.text_lines(0);
            assert!(lines.iter().any(|l| l.text.contains("Plain") && !l.bold && (i != 2 || l.color[0] > 0.9)), "regular text on edit {i}");
            assert!(lines.iter().any(|l| l.text.contains("bold") && l.bold), "bold text on edit {i}");
            assert!((doc.text_blocks(0)[0].rotation + 30.).abs() < 0.01);
        }
    }

    #[test]
    fn title_can_be_turned_and_edited_again_after_saving() {
        let mut session = Session::new();
        let bytes = Pdf::new()
            .objs([
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>",
            ])
            .stream(
                "",
                "BT /F 89 Tf 1 0 0 1 50 642 Tm (Project) Tj ET
                 BT /F 89 Tf 1 0 0 1 49 560 Tm (Status Report) Tj ET
                 BT /F 12 Tf 1 0 0 1 58 522 Tm (Untouched caption) Tj ET",
            )
            .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman /Encoding /WinAnsiEncoding >>")
            .build();
        let mut id = session.open("title.pdf", None, bytes.into(), None).unwrap();
        let title = |b: &TextBlock| b.editor_text.contains("Project");
        let before = session.get(id).unwrap().text_blocks(0);
        let [x, y, r, t] = before.iter().find(|b| title(b)).unwrap().rect;
        for rotation in [-8., 0.] {
            let doc = session.get(id).unwrap();
            let blocks = doc.text_blocks(0);
            let index = blocks.iter().position(title).unwrap();
            let source = &blocks[index];
            let frame = TextFrame { center: [(x + r) * 0.5, (t + y) * 0.5], size: [r - x, t - y], rotation };
            let request = ParagraphRequest {
                page: 0,
                block: Some(index),
                box_rect: [x, y, r, t],
                frame: Some(frame),
                text: source.editor_text.clone(),
                style: BlockStyle { width: (rotation == 0.).then_some(r - x), ..Default::default() },
                reflow: true,
                imports: vec![],
            };
            let preview = doc.paragraph_job(request, 0.5).unwrap()().unwrap();
            assert!(!preview.overflow);
            session.apply(id, preview.edit).unwrap();
            id = session.open("reopened.pdf", None, session.save_bytes(id).unwrap(), None).unwrap();
            let (saved, _, frames) = session.get(id).unwrap().canvas_targets_job(0, false).unwrap()();
            let i = saved.iter().position(title).unwrap();
            assert!((saved[i].rotation - rotation).abs() < 0.01);
            assert!(frames[i].is_some());
            assert_eq!(saved[i].editor_text, source.editor_text);
            assert_eq!(saved.len(), before.len());
            for other in before.iter().filter(|b| !title(b)) {
                assert!(saved.iter().any(|b| b.rect == other.rect && b.text == other.text));
            }
        }
    }

    #[test]
    fn framed_text_rotates_in_place_and_survives_save_and_undo() {
        for new in [true, false] {
            let mut s = Session::new();
            let bytes = Pdf::new()
                .objs([
                    "<< /Type /Catalog /Pages 2 0 R >>",
                    "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 400 500] >>",
                    "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>",
                ])
                .stream("", "q 1 0 0 1 20 10 cm BT /F 14 Tf 57 290 Td (First) Tj 0 -160 Td (Untouched) Tj ET Q")
                .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
                .build();
            let id = s.open("framed.pdf", None, bytes.into(), None).unwrap();
            let doc = s.get(id).unwrap();
            let before = doc.text_blocks(0);
            let other = before.iter().find(|b| b.text == "Untouched").unwrap().rect;
            let frame = TextFrame { center: [148., 310.], size: [152., 40.], rotation: -32. };
            let request = ParagraphRequest {
                page: 0,
                block: (!new).then_some(0),
                box_rect: [72., 290., 224., 330.],
                text: if new { "New box" } else { "First" }.into(),
                frame: Some(frame),
                style: BlockStyle::default(),
                reflow: false,
                imports: vec![],
            };
            let p = doc.paragraph_job(request, 1.).unwrap()().unwrap();
            assert!(!p.overflow);
            assert!(p.frames.contains(&Some(frame)));
            s.apply(id, p.edit).unwrap();
            let saved = s.open("saved.pdf", None, s.save_bytes(id).unwrap(), None).unwrap();
            let (blocks, _, frames) = s.get(saved).unwrap().canvas_targets_job(0, false).unwrap()();
            let ix = blocks.iter().position(|b| b.text == if new { "New box" } else { "First" }).unwrap();
            assert_eq!(frames[ix], Some(frame));
            assert!((blocks[ix].rotation + 32.).abs() < 0.01);
            assert!((blocks[ix].size - 14.).abs() < 0.001);
            assert_eq!(blocks.iter().find(|b| b.text == "Untouched").unwrap().rect, other);
            s.undo(id).unwrap();
            assert_eq!(s.get(id).unwrap().text_blocks(0), before);
        }
    }

    #[test]
    fn rotating_an_added_paragraph_drops_the_old_object_marker() {
        let mut s = Session::new();
        let blank = s.create_blank(400., 500., 1).unwrap();
        let id = s.open("initial.pdf", None, blank, None).unwrap();
        s.apply(id, Edit::AddText { page: 0, text: AddedText { rect: [70., 270., 230., 300.], text: "First row".into(), ..Default::default() } })
            .unwrap();
        let doc = s.get(id).unwrap();
        let frame = TextFrame { center: [150., 285.], size: [160., 30.], rotation: 35. };
        let req = ParagraphRequest {
            page: 0,
            block: Some(0),
            box_rect: [70., 270., 230., 300.],
            text: "First row".into(),
            frame: Some(frame),
            style: BlockStyle { width: Some(160.), ..Default::default() },
            reflow: true,
            imports: vec![],
        };
        let p = doc.paragraph_job(req, 1.).unwrap()().unwrap();
        s.apply(id, p.edit).unwrap();
        let doc = s.get(id).unwrap();
        assert!(doc.added().is_empty());
        assert!((doc.text_blocks(0)[0].rotation - 35.).abs() < 0.01);
    }
}
