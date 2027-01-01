//! Decode common inline records without retaining a tree beyond the paragraph.
use super::{
    El, controls, formatting,
    review::{Change, Review},
};
use document::{
    CharProps, InlineObject, Paragraph, TextColor,
    math::MathJc,
    para::{COLUMN_BREAK, LINE_BREAK, OBJ, PAGE_BREAK, PTabAlign, PTabBase, RubyAlign},
    props::{BreakClear, LinkHistory, SmartTag, TabLeader},
};
use equations::omml;
use opc::Rels;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Story {
    open: HashMap<u32, String>,
    permissions: HashMap<u32, u32>,
    open_comments: HashSet<u32>,
    closed_comments: HashSet<u32>,
    scratch: String,
    continuation: Fields,
    hidden_by_field: bool,
    moves: super::review::Moves,
}

impl Story {
    pub(super) fn finished(&self) -> bool {
        self.continuation.streaming() && self.open.is_empty() && self.open_comments.is_empty() && self.closed_comments.is_empty()
    }

    pub(super) fn finish_instructions(&mut self, output: &mut Paragraph) -> Option<()> {
        if !self.continuation.streaming() {
            self.continuation.suppressed = Suppression::Tracking;
            while !self.continuation.streaming() {
                self.continuation.close(output, &Default::default())?;
            }
            if self.hidden_by_field && !output.objects.is_empty() {
                output.mark.hidden = None;
            }
        }
        Some(())
    }

    pub(super) fn move_range(&mut self, node: &El, review: &mut Review) -> Option<()> {
        self.moves.boundary(node, review)
    }

    pub(super) fn paragraph(
        &mut self,
        node: &El,
        object: &mut impl FnMut(&El) -> Option<Vec<InlineObject>>,
        review: &mut Review,
        rels: &Rels,
    ) -> Option<Paragraph> {
        let mut p = Paragraph::new();
        if node.attrs.iter().any(|(key, _)| {
            !matches!(key.as_str(), "w:rsidR" | "w:rsidDel" | "w:rsidRDefault" | "w:rsidP" | "w:rsidRPr" | "w14:paraId" | "w14:textId")
        }) {
            return None;
        }
        let mut field = std::mem::take(&mut self.continuation);
        for (index, child) in node.elements().enumerate() {
            match child.name.as_str() {
                "w:pPr" if index == 0 => {
                    if child.child("w:rPr").is_some_and(|mark| mark.child("w:moveTo").is_some() || mark.child("w:moveFrom").is_some()) {
                        review.mark_moves = self.moves.clone();
                        for boundary in node.elements().skip(1).take_while(|item| !matches!(item.name.as_str(), "w:moveTo" | "w:moveFrom")) {
                            if matches!(boundary.name.as_str(), "w:moveToRangeStart" | "w:moveFromRangeStart") {
                                review.mark_moves.start(boundary)?;
                            }
                        }
                    }
                    p.props = formatting::reviewed_paragraph(child, Some(&mut p.mark), review)?;
                    review.mark_moves = Default::default();
                }
                "w:r" if field.is_none() && child.child("w:commentReference").is_some() => {
                    let id = comment_reference(child)?;
                    if !self.closed_comments.remove(&id) {
                        if self.open_comments.remove(&id) {
                            p.push_object(InlineObject::CommentEnd { id }, &CharProps::default());
                        } else {
                            if !review.anchors.insert(id) {
                                return None;
                            }
                            // A lone reference anchors a point annotation at its own location.
                            p.push_object(InlineObject::CommentEnd { id }, &CharProps::default());
                        }
                    }
                }
                "w:commentRangeStart" | "w:commentRangeEnd" if field.is_none() => {
                    formatting::leaf(child, &["w:id"])?;
                    let id = child.attr_u32("w:id")?;
                    let object = if child.name == "w:commentRangeStart" {
                        if !review.anchors.insert(id) || !self.open_comments.insert(id) {
                            return None;
                        }
                        InlineObject::CommentStart { id }
                    } else {
                        if !self.open_comments.remove(&id) {
                            continue;
                        }
                        if !self.closed_comments.insert(id) {
                            return None;
                        }
                        InlineObject::CommentEnd { id }
                    };
                    p.push_object(object, &CharProps::default());
                }
                "w:moveToRangeStart" | "w:moveFromRangeStart" | "w:moveToRangeEnd" | "w:moveFromRangeEnd" => {
                    self.move_range(child, review)?;
                }
                "w:r"
                | "w:ins"
                | "w:del"
                | "w:moveTo"
                | "w:moveFrom"
                | "w:hyperlink"
                | "w:smartTag"
                | "w:customXml"
                | "mc:AlternateContent"
                | "w:fldSimple"
                | "m:oMath"
                | "m:oMathPara"
                | "w:sdt" => {
                    let mut runs = RunReader {
                        paragraph: &mut p,
                        field: &mut field,
                        text: &mut self.scratch,
                        object,
                        review,
                        rels,
                        control_depth: 0,
                        moves: &self.moves,
                        bookmarks: &mut self.open,
                        smart_tags: None,
                    };
                    runs.read(child, Change::default(), None, None)?;
                }
                "w:br" | "w:cr" if field.is_none() => {
                    formatting::leaf(child, &["w:type"])?;
                    let ch = match child.attr("w:type") {
                        Some(name) if name.eq_ignore_ascii_case("page") => PAGE_BREAK,
                        Some(name) if name.eq_ignore_ascii_case("column") => COLUMN_BREAK,
                        None | Some("textWrapping") => LINE_BREAK,
                        _ => return None,
                    };
                    p.push_text(ch.encode_utf8(&mut [0; 4]), &CharProps::default());
                }
                "w:permStart" if field.is_none() => {
                    formatting::leaf(child, &["w:id", "w:edGrp", "w:ed"])?;
                    let file_id = child.attr_u32("w:id")?;
                    let group = child.attr("w:edGrp").unwrap_or("");
                    let editor = child.attr("w:ed").unwrap_or("");
                    if group.len() > 4096 || editor.len() > 4096 || self.permissions.len() >= 8192 {
                        return None;
                    }
                    let id = review.next_permission;
                    review.next_permission = id.checked_add(1)?;
                    if self.permissions.insert(file_id, id).is_some() {
                        return None;
                    }
                    p.push_object(InlineObject::PermStart { id, group: group.to_owned(), editor: editor.to_owned() }, &Default::default());
                }
                "w:permEnd" if field.is_none() => {
                    formatting::leaf(child, &["w:id"])?;
                    let id = self.permissions.remove(&child.attr_u32("w:id")?)?;
                    p.push_object(InlineObject::PermEnd { id }, &Default::default());
                }
                "w:bookmarkStart" if field.is_legacy_form_instruction() => bookmark(&mut self.open, &mut p, child)?,
                "w:bookmarkStart" | "w:bookmarkEnd" if field.streaming() && !field.suppressed.active() => bookmark(&mut self.open, &mut p, child)?,
                "w:proofErr" => formatting::leaf(child, &["w:type"])?,
                _ if child.name.starts_with("w:")
                    && child.attrs.len() == 1
                    && child.children.is_empty()
                    && child.attr("r:id").and_then(|id| rels.by_id(id)).is_some_and(|r| !r.external && r.ty.starts_with("urn:")) =>
                {
                    review.extension_ids.insert(child.attr("r:id")?.to_owned());
                }
                _ => return None,
            }
        }
        if self.scratch.capacity() > 64 << 10 {
            self.scratch = String::new();
        }
        self.hidden_by_field = field.in_instruction() && p.text.is_empty() && p.mark.hidden.is_none();
        if self.hidden_by_field {
            p.mark.hidden = Some(true);
        }
        if !field.in_instruction() && !field.streaming() {
            field.promote(&mut p)?;
            review.field_ranges = true;
        }
        self.continuation = field;
        Some(p)
    }
}

fn bookmark(open: &mut HashMap<u32, String>, p: &mut Paragraph, child: &El) -> Option<()> {
    if child.attr("w:displacedByCustomXml").is_some_and(|v| !matches!(v, "next" | "prev")) {
        return None;
    }
    match child.name.as_str() {
        "w:bookmarkStart" => {
            formatting::leaf(child, &["w:id", "w:name", "w:colFirst", "w:colLast", "w:displacedByCustomXml"])?;
            // Outside tables Word also writes the neutral 0..0 column pair.
            match (child.attr("w:colFirst"), child.attr("w:colLast")) {
                (None, None) | (Some("0"), Some("0")) => (),
                _ => return None,
            }
            let name = child.attr("w:name")?;
            let key = child.attr("w:id")?.trim().parse::<u32>().ok()?;
            if name.is_empty() || name.len() > 255 || open.len() >= 8192 || open.contains_key(&key) {
                return None;
            }
            open.insert(key, name.to_owned());
            p.push_object(InlineObject::BookmarkStart { name: name.to_owned() }, &CharProps::default());
        }
        "w:bookmarkEnd" => {
            formatting::leaf(child, &["w:id", "w:name", "w:displacedByCustomXml"])?;
            let key = child.attr("w:id")?.trim().parse::<u32>().ok()?;
            if let Some(name) =
                open.remove(&key).or_else(|| child.attr("w:name").filter(|name| !name.is_empty() && name.len() <= 255).map(str::to_owned))
            {
                p.push_object(InlineObject::BookmarkEnd { name }, &CharProps::default());
            }
        }
        _ => return None,
    }
    Some(())
}

fn comment_reference(run: &El) -> Option<u32> {
    if run.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "w:rsidR" | "w:rsidRPr" | "w:rsidDel")) {
        return None;
    }
    let mut children = run.elements();
    let mut reference = children.next()?;
    if reference.name == "w:rPr" {
        formatting::character(reference)?;
        reference = children.next()?;
    }
    if reference.name != "w:commentReference" || children.next().is_some() {
        return None;
    }
    formatting::leaf(reference, &["w:id"])?;
    reference.attr_u32("w:id")
}

const MAX_FIELD_DEPTH: usize = 32;
const MAX_FIELD_TEXT: usize = 64 << 10;

#[derive(Default)]
enum FieldMode {
    #[default]
    Instruction,
    Value(String),
    Range,
    Link(String),
}

#[derive(Default)]
struct Field {
    instruction: String,
    form: String,
    instruction_sizes: [Option<f32>; 2],
    props: CharProps,
    mode: FieldMode,
    show_code: bool,
    locked: bool,
    dirty: bool,
}

impl Field {
    fn new(node: &El, props: CharProps) -> Option<Self> {
        let flag = |key| node.attr(key).map_or(Some(false), |flag| super::toggle(Some(flag)));
        Some(Self { props, show_code: flag("skaf:showCode")?, locked: flag("w:fldLock")?, dirty: flag("w:dirty")?, ..Self::default() })
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Suppression {
    #[default]
    Tracking,
    Skipping(std::num::NonZeroU32),
}

impl Suppression {
    fn active(&self) -> bool {
        matches!(self, Self::Skipping(_))
    }

    fn begin(&mut self) -> Option<()> {
        let depth = match self {
            Self::Tracking => 1,
            Self::Skipping(depth) => depth.get().checked_add(1)?,
        };
        *self = Self::Skipping(std::num::NonZeroU32::new(depth)?);
        Some(())
    }

    fn end(&mut self) -> bool {
        let Self::Skipping(depth) = self else { return false };
        *self = std::num::NonZeroU32::new(depth.get() - 1).map_or(Self::Tracking, Self::Skipping);
        true
    }
}

#[derive(Default)]
struct Fields {
    stack: Vec<Field>,
    suppressed: Suppression,
}

impl Fields {
    fn is_none(&self) -> bool {
        self.stack.is_empty()
    }

    /// Ranged results emerge directly into the paragraph. Scalar values stay
    /// buffered until the corresponding end marker arrives.
    fn streaming(&self) -> bool {
        self.stack.last().is_none_or(|item| matches!(item.mode, FieldMode::Range | FieldMode::Link(_)))
    }

    /// Legacy form bookmarks can open after the begin marker. The form is
    /// emitted as a single object, so open its bookmark before that object.
    fn is_legacy_form_instruction(&self) -> bool {
        !self.suppressed.active() && matches!(&self.stack[..], [field] if !field.form.is_empty() && matches!(field.mode, FieldMode::Instruction))
    }

    fn in_instruction(&self) -> bool {
        self.stack.last().is_some_and(|item| matches!(item.mode, FieldMode::Instruction))
    }

    fn toc(&self) -> bool {
        self.stack.iter().rev().any(|item| matches!(item.mode, FieldMode::Range) && code_is(&item.instruction, "TOC"))
    }

    // Scalar results cannot represent several formats or span paragraphs.
    fn promote(&mut self, output: &mut Paragraph) -> Option<()> {
        let Some(item) = self.stack.last_mut() else { return Some(()) };
        let FieldMode::Value(cached) = &item.mode else { return Some(()) };
        let instruction = item.instruction.trim();
        if instruction.is_empty() || !item.form.is_empty() {
            return None;
        }
        output.push_object(
            InlineObject::FieldStart { instr: instruction.to_owned(), locked: item.locked, dirty: item.dirty, form: String::new() },
            &item.props,
        );
        if !cached.is_empty() {
            output.push_text(cached, &item.props);
        }
        item.mode = FieldMode::Range;
        Some(())
    }

    fn result(&mut self, out: &mut Paragraph) -> Option<()> {
        let nested_in_code = self.stack.len() >= 2 && matches!(self.stack[self.stack.len() - 2].mode, FieldMode::Instruction);
        let Some(item) = self.stack.last_mut() else { return Some(()) };
        if !matches!(item.mode, FieldMode::Instruction) {
            return Some(());
        }
        let instr = item.instruction.trim();
        if !item.form.is_empty() && !super::legacy_form::instruction(instr) {
            return None;
        }
        let Some(kind) = instr.split_ascii_whitespace().next() else {
            self.stack.pop();
            return Some(());
        };
        item.mode = if nested_in_code {
            FieldMode::Value(String::new())
        } else if ["ADDIN", "TOC", "INCLUDEPICTURE"].iter().any(|tag| kind.eq_ignore_ascii_case(tag)) {
            out.push_object(
                InlineObject::FieldStart { instr: instr.to_owned(), locked: item.locked, dirty: item.dirty, form: String::new() },
                &item.props,
            );
            FieldMode::Range
        } else if let Some(target) =
            document::link::hyperlink_target(instr).filter(|target| target.len() <= 8192 && !target.chars().any(char::is_control))
        {
            FieldMode::Link(target)
        } else {
            FieldMode::Value(String::new())
        };
        Some(())
    }

    fn close(&mut self, out: &mut Paragraph, end_props: &CharProps) -> Option<()> {
        if self.suppressed.end() {
            return Some(());
        }
        if let Some(item) = self.stack.pop() {
            if let Some(parent) = self.stack.last_mut().filter(|parent| matches!(parent.mode, FieldMode::Instruction)) {
                if let FieldMode::Value(cached) = &item.mode {
                    if parent.instruction.len().checked_add(cached.len())? > MAX_FIELD_TEXT {
                        return None;
                    }
                    parent.instruction.push_str(cached);
                }
                return Some(());
            }
            match item.mode {
                FieldMode::Link(_) => (),
                FieldMode::Range => out.push_object(InlineObject::FieldEnd, end_props),
                mode @ (FieldMode::Instruction | FieldMode::Value(_)) => {
                    let instruction = matches!(mode, FieldMode::Instruction);
                    let mut instr = item.instruction.trim().to_owned();
                    let mut visible = if let FieldMode::Value(cached) = mode { cached } else { String::new() };
                    if instruction && let Some(mut enclosure) = document::eq::Enclosure::parse(&instr) {
                        // Word raises the smaller text for its shrink style. For
                        // an unraised overstrike, a larger symbol run grows the
                        // border around full-size text.
                        if !instr.to_ascii_lowercase().contains(r"\s\up")
                            && let [Some(symbol), Some(text)] = item.instruction_sizes
                            && symbol > text
                        {
                            enclosure.set_style(document::eq::EncloseStyle::Enlarge);
                        }
                        instr = enclosure.instr();
                        visible = enclosure.text;
                    }
                    if instruction && instr.split_ascii_whitespace().next().is_some_and(|kind| kind.eq_ignore_ascii_case("ADDIN")) {
                        out.push_object(InlineObject::FieldStart { instr, locked: item.locked, dirty: item.dirty, form: String::new() }, &item.props);
                        out.push_object(InlineObject::FieldEnd, end_props);
                    } else if !instr.is_empty() {
                        out.push_object(
                            InlineObject::Field {
                                instr,
                                result: visible,
                                locked: item.locked,
                                dirty: item.dirty,
                                code: item.show_code,
                                form: item.form,
                            },
                            &item.props,
                        );
                    }
                }
            }
        }
        Some(())
    }

    fn marker(&mut self, node: &El, fmt: &CharProps, out: &mut Paragraph) -> Option<()> {
        let marker = node.attr("w:fldCharType")?;
        let form = if marker == "begin" {
            if node.attrs.iter().any(|(key, value)| match key.as_str() {
                "w:fldCharType" | "w:fldLock" | "w:dirty" => false,
                "xmlns:mc" => value != "http://schemas.openxmlformats.org/markup-compatibility/2006",
                "xmlns:skaf" => value != "urn:skaf-docs:field-view",
                "mc:Ignorable" => value != "skaf",
                "skaf:showCode" => false,
                _ => true,
            }) {
                return None;
            }
            let mut children = node.elements();
            let definition = match children.next() {
                Some(child) => super::legacy_form::read(child)?,
                None => String::new(),
            };
            if children.next().is_some() {
                return None;
            }
            definition
        } else {
            formatting::leaf(node, &["w:fldCharType"])?;
            String::new()
        };
        match marker {
            "begin" => {
                self.promote(out)?;
                if self.stack.len() == MAX_FIELD_DEPTH {
                    self.suppressed.begin()?;
                } else {
                    let mut field = Field::new(node, fmt.clone())?;
                    field.form = form;
                    self.stack.push(field);
                }
            }
            "separate" if node.attrs.len() == 1 => {
                if !self.suppressed.active() {
                    self.result(out)?;
                }
            }
            "end" if node.attrs.len() == 1 => {
                if !self.suppressed.active()
                    && self.stack.last().is_some_and(|item| !item.form.is_empty() && !super::legacy_form::instruction(&item.instruction))
                {
                    return None;
                }
                self.close(out, fmt)?;
            }
            _ => return None,
        }
        Some(())
    }

    fn instruction(&mut self, node: &El, props: &CharProps) -> Option<()> {
        formatting::leaf(node, &["xml:space"])?;
        if self.suppressed.active() {
            return Some(());
        }
        let Some(frame) = self.stack.last_mut() else { return Some(()) };
        let text = node.text();
        if !matches!(frame.mode, FieldMode::Instruction) || frame.instruction.len().checked_add(text.len())? > MAX_FIELD_TEXT {
            return None;
        }
        if frame.instruction.is_empty() {
            frame.instruction_sizes[0] = props.size;
        } else {
            frame.instruction_sizes[1] = props.size;
        }
        frame.instruction.push_str(&text);
        Some(())
    }

    fn flush(&mut self, text: &mut String, p: &mut Paragraph, props: &CharProps) -> Option<()> {
        if text.is_empty() {
            return Some(());
        }
        if self.in_instruction() && self.stack.iter().all(|item| item.instruction.is_empty() && item.form.is_empty()) {
            self.stack.clear();
            self.suppressed = Suppression::Tracking;
        }
        let varied =
            self.stack.last().is_some_and(|item| matches!(&item.mode, FieldMode::Value(cached) if !cached.is_empty()) && &item.props != props);
        if varied {
            self.promote(p)?;
        }
        match self.stack.last_mut() {
            Some(Field { mode: FieldMode::Instruction, .. }) => {
                text.clear();
                return Some(());
            }
            Some(Field { mode: FieldMode::Value(cached), props: saved_props, .. }) => {
                if cached.len().checked_add(text.len())? > MAX_FIELD_TEXT {
                    return None;
                }
                if cached.is_empty() {
                    *saved_props = props.clone();
                }
                cached.push_str(text);
            }
            _ => {
                let inherited = self.stack.iter().rev().find_map(|item| match &item.mode {
                    FieldMode::Link(target) => Some(target),
                    _ => None,
                });
                if let Some(target) = inherited.filter(|_| props.link.is_none()) {
                    let linked = CharProps { link: Some(target.clone()), ..props.clone() };
                    p.push_text(text, &linked);
                } else {
                    p.push_text(text, props);
                }
            }
        }
        text.clear();
        Some(())
    }
}

fn code_is(code: &str, name: &str) -> bool {
    code.split_ascii_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case(name))
}

struct Link {
    address: String,
    history: Option<LinkHistory>,
    location: Option<String>,
    tooltip: Option<std::sync::Arc<str>>,
    target_frame: Option<Arc<String>>,
}

impl Link {
    fn read(node: &El, rels: &Rels) -> Option<Self> {
        if node.attrs.iter().any(|(key, value)| {
            !matches!(key.as_str(), "w:anchor" | "r:id" | "w:history" | "w:docLocation" | "w:tooltip" | "w:tgtFrame") || value.len() > 8192
        }) {
            return None;
        }
        let base = match node.attr("r:id") {
            Some(id) => {
                let relation = rels.by_id(id)?;
                if !super::parts::external_hyperlink(relation) || relation.target_raw.len() > 8192 {
                    return None;
                }
                relation.target_raw.as_str()
            }
            None => "",
        };
        let address = match node.attr("w:anchor") {
            Some(anchor) if !anchor.is_empty() => format!("{}#{anchor}", base.split('#').next()?),
            _ => base.to_owned(),
        };
        if !address.is_empty() && (!document::link::is_safe_href(&address) || address.chars().any(char::is_control)) {
            return None;
        }
        let history = match node.attr("w:history") {
            None => Some(LinkHistory::Omitted),
            Some(value) => (!super::toggle(Some(value))?).then_some(LinkHistory::Off),
        };
        let target_frame = node.attr("w:tgtFrame");
        if target_frame.is_some_and(|name| name.len() > 255 || name.chars().any(char::is_control)) {
            return None;
        }
        Some(Self {
            address,
            history,
            location: node.attr("w:docLocation").map(str::to_owned),
            tooltip: node.attr("w:tooltip").map(Into::into),
            target_frame: target_frame.map(|name| Arc::new(name.to_owned())),
        })
    }

    fn apply(&self, props: &mut CharProps) {
        if self.address.is_empty() {
            return;
        }
        props.link = Some(self.address.clone());
        props.link_history = self.history;
        props.link_location.clone_from(&self.location);
        props.link_tooltip.clone_from(&self.tooltip);
        props.link_target_frame.clone_from(&self.target_frame);
    }
}

struct RunReader<'a, F> {
    paragraph: &'a mut Paragraph,
    field: &'a mut Fields,
    text: &'a mut String,
    object: &'a mut F,
    review: &'a mut Review,
    rels: &'a Rels,
    control_depth: usize,
    moves: &'a super::review::Moves,
    bookmarks: &'a mut HashMap<u32, String>,
    smart_tags: Option<Arc<Vec<Arc<SmartTag>>>>,
}

impl<F: FnMut(&El) -> Option<Vec<InlineObject>>> RunReader<'_, F> {
    fn read(&mut self, node: &El, change: Change, link: Option<&Link>, display: Option<MathJc>) -> Option<()> {
        match node.name.as_str() {
            "w:r" if display.is_none() => self.run(node, change, link),
            "w:ins" | "w:del" | "w:moveTo" | "w:moveFrom" => {
                self.field.promote(self.paragraph)?;
                let change = change.parse_with_ranges(self.review, node, self.moves)?;
                for child in node.elements() {
                    self.read(child, change, link, display)?;
                }
                Some(())
            }
            "mc:AlternateContent" if display.is_none() && self.control_depth < controls::MAX_DEPTH => {
                self.control_depth += 1;
                let branch = alternate(node)?;
                let single_visual = branch.elements().nth(1).is_none();
                for child in branch.elements() {
                    match child.name.as_str() {
                        "w:drawing" | "w:pict" if self.field.streaming() => {
                            let mut properties = CharProps::default();
                            change.apply(&mut properties);
                            if let Some(link) = link {
                                link.apply(&mut properties);
                            }
                            let source = if single_visual { node } else { child };
                            for object in (self.object)(source)? {
                                self.paragraph.push_object(object, &properties);
                            }
                        }
                        _ => self.read(child, change, link, None)?,
                    }
                }
                self.control_depth -= 1;
                Some(())
            }
            "w:smartTag" if display.is_none() && self.field.is_none() && !node.attrs.is_empty() => self.smart_tag(node, change, link),
            "w:smartTag" | "w:customXml" if node.attrs.is_empty() => {
                for child in node.elements() {
                    self.read(child, change, link, display)?;
                }
                Some(())
            }
            "w:proofErr" if self.control_depth > 0 || link.is_some() || change.insert.is_some() || change.delete.is_some() => {
                formatting::leaf(node, &["w:type"])
            }
            "w:bookmarkStart" | "w:bookmarkEnd"
                if (self.control_depth > 0 || link.is_some()) && self.field.streaming() && !self.field.suppressed.active() =>
            {
                self.field.flush(self.text, self.paragraph, &CharProps::default())?;
                bookmark(self.bookmarks, self.paragraph, node)
            }
            "w:hyperlink" if display.is_none() && link.is_none() && !self.field.in_instruction() => {
                self.field.promote(self.paragraph)?;
                self.review.field_ranges |= self.field.stack.last().is_some_and(|item| matches!(item.mode, FieldMode::Range));
                let depth = self.field.stack.len();
                let excess = self.field.suppressed;
                let link = Link::read(node, self.rels)?;
                for child in node.elements() {
                    self.read(child, change, Some(&link), None)?;
                }
                (self.field.stack.len() == depth && self.field.suppressed == excess).then_some(())
            }
            "w:fldSimple" if display.is_none() && self.field.streaming() && self.field.stack.len() < MAX_FIELD_DEPTH => {
                if node.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "w:instr" | "w:fldLock" | "w:dirty")) {
                    return None;
                }
                let code = node.attr("w:instr")?;
                if code.len() > MAX_FIELD_TEXT {
                    return None;
                }
                let mut frame = Field::new(node, CharProps::default())?;
                frame.instruction = code.to_owned();
                let depth = self.field.stack.len();
                self.field.stack.push(frame);
                self.field.result(self.paragraph)?;
                self.review.field_ranges |= self.field.stack.last().is_some_and(|field| matches!(field.mode, FieldMode::Range));
                for child in node.elements() {
                    self.read(child, change, link, None)?;
                }
                if self.field.stack.len() != depth + 1 || self.field.suppressed.active() {
                    return None;
                }
                self.field.close(self.paragraph, &CharProps::default())
            }
            "w:sdt" if display.is_none() && link.is_none() && self.field.is_none() && self.control_depth < controls::MAX_DEPTH => {
                let (control, content) = controls::read(node, false)?;
                let placeholder = control.showing_placeholder;
                let object = self.paragraph.objects.len();
                self.paragraph.push_object(InlineObject::ControlStart { control: Box::new(control) }, &CharProps::default());
                let start = self.paragraph.text.len();
                self.control_depth += 1;
                for child in content.elements() {
                    self.read(child, change, None, None)?;
                }
                self.control_depth -= 1;
                if !self.field.is_none() {
                    return None;
                }
                if placeholder {
                    let text = controls::placeholder(self.paragraph.text.get(start..)?);
                    let InlineObject::ControlStart { control } = self.paragraph.objects.get_mut(object)? else { return None };
                    control.placeholder_text = text;
                }
                self.paragraph.push_object(InlineObject::ControlEnd, &CharProps::default());
                Some(())
            }
            "m:oMath" if link.is_none() && self.field.is_none() => equation(node, display, change, self.paragraph),
            "m:oMathPara" if display.is_none() && link.is_none() && self.field.is_none() && node.attrs.iter().all(|(name, _)| name == "xmlns:m") => {
                let alignment = omml::para_jc(node);
                for (i, equation) in node.elements().enumerate() {
                    if i == 0 && equation.name == "m:oMathParaPr" {
                        let property = equation.child("m:jc")?;
                        formatting::leaf(property, &["m:val"])?;
                        if equation.elements().count() != 1 || !matches!(property.attr("m:val")?, "center" | "left" | "right" | "centerGroup") {
                            return None;
                        }
                    } else {
                        self.read(equation, change, None, Some(alignment))?;
                    }
                }
                Some(())
            }
            _ => None,
        }
    }

    fn smart_tag(&mut self, node: &El, change: Change, link: Option<&Link>) -> Option<()> {
        let parent = self.smart_tags.as_ref();
        if parent.is_some_and(|stack| stack.len() == crate::smart_tags::MAX_DEPTH) {
            return None;
        }
        let tag = Arc::new(crate::smart_tags::read(node)?);
        let mut stack = parent.map_or_else(Vec::new, |stack| stack.as_ref().clone());
        stack.push(tag);
        let prior = self.smart_tags.replace(Arc::new(stack));
        for (index, child) in node.elements().enumerate() {
            match child.name.as_str() {
                "w:smartTagPr" if index == 0 => {}
                "w:r" if smart_tag_text_run(child) => self.run(child, change, link)?,
                "w:hyperlink" if child.elements().all(|item| item.is("w:r") && smart_tag_text_run(item)) => self.read(child, change, link, None)?,
                "w:smartTag" if !child.attrs.is_empty() => self.smart_tag(child, change, link)?,
                _ => return None,
            }
        }
        self.smart_tags = prior;
        Some(())
    }

    fn run(&mut self, node: &El, change: Change, link: Option<&Link>) -> Option<()> {
        let Self { paragraph: p, field, text, object, review, .. } = self;
        if node.attrs.iter().any(|(key, _)| !matches!(key.as_str(), "w:rsidR" | "w:rsidRPr" | "w:rsidDel")) {
            return None;
        }
        let mut children = node.elements().peekable();
        let mut props = if children.peek().is_some_and(|child| child.name == "w:rPr") {
            review.run_properties(children.next()?, false)?
        } else {
            CharProps::default()
        };
        props.smart_tags.clone_from(&self.smart_tags);
        change.apply(&mut props);
        if let Some(link) = link {
            link.apply(&mut props);
            if props.link.is_some()
                && field.toc()
                && props.style.as_deref().is_some_and(|style| style.eq_ignore_ascii_case("Hyperlink") || review.toc_link_styles.contains(style))
            {
                props.style = None;
            }
        }
        while let Some(child) = children.next() {
            match child.name.as_str() {
                "w:annotationRef" if child.attrs.is_empty() && child.elements().next().is_none() => (),
                "w:fldChar" => {
                    field.flush(text, p, &props)?;
                    field.marker(child, &props, p)?;
                    review.field_ranges |= field.stack.last().is_some_and(|field| matches!(field.mode, FieldMode::Range));
                }
                "w:delInstrText" if change.delete.is_some() => field.instruction(child, &props)?,
                "w:instrText" => field.instruction(child, &props)?,
                "mc:AlternateContent"
                    if field.is_none()
                        && alternate(child).is_some_and(|branch| {
                            branch.elements().next().is_some_and(|el| matches!(el.name.as_str(), "m:oMath" | "m:oMathPara"))
                        }) =>
                {
                    field.flush(text, p, &props)?;
                    for formula in alternate(child)?.elements() {
                        let display = (formula.name == "m:oMathPara").then(|| omml::para_jc(formula));
                        if let Some(display) = display {
                            for element in formula.children("m:oMath") {
                                equation(element, Some(display), change, p)?;
                            }
                        } else {
                            equation(formula, None, change, p)?;
                        }
                    }
                }
                "w:drawing"
                | "w:pict"
                | "w:object"
                | "mc:AlternateContent"
                | "w:contentPart"
                | "w:footnoteReference"
                | "w:endnoteReference"
                | "w:footnoteRef"
                | "w:endnoteRef"
                | "w:separator"
                | "w:continuationSeparator"
                    if field.is_none() || matches!(child.name.as_str(), "w:drawing" | "w:pict" | "mc:AlternateContent") && field.streaming() =>
                {
                    field.flush(text, p, &props)?;
                    let mut visual = object(child)?;
                    if let Some(value) = child.attr("w:customMarkFollows")
                        && super::toggle(Some(value))?
                    {
                        let [InlineObject::NoteRef { custom, .. }] = visual.as_mut_slice() else {
                            return None;
                        };
                        let label = children.next().filter(|node| node.name == "w:t")?;
                        formatting::leaf(label, &["xml:space"])?;
                        let text = label.text();
                        if text.is_empty() || text.len() > 4096 {
                            return None;
                        }
                        *custom = text.into_owned();
                    }
                    let mut linked = None;
                    let drawing = super::parts::chart_choice(child).and_then(|c| c.child("w:drawing")).unwrap_or(child);
                    if drawing.name == "w:drawing"
                        && props.link.is_none()
                        && let Some(relation) = drawing
                            .elements()
                            .next()
                            .and_then(|frame| frame.child("wp:docPr"))
                            .and_then(|description| description.child("a:hlinkClick"))
                            .and_then(|click| self.rels.by_id(click.attr("r:id")?))
                            .filter(|rel| super::parts::external_hyperlink(rel) && document::link::is_safe_href(&rel.target))
                    {
                        linked = Some(CharProps { link: Some(relation.target.clone()), ..props.clone() });
                    }
                    for object in visual {
                        p.push_object(object, linked.as_ref().unwrap_or(&props));
                    }
                }
                "w:t" | "w:delText" => {
                    if child.name == "w:delText" && change.delete.is_none() {
                        return None;
                    }
                    formatting::leaf(child, &["xml:space"])?;
                    let line = child.text();
                    if line.contains(OBJ) {
                        return None;
                    }
                    if line.contains(['\r', '\n']) {
                        text.extend(line.chars().map(|c| if matches!(c, '\r' | '\n') { ' ' } else { c }));
                    } else {
                        text.push_str(&line);
                    }
                }
                // Pagination hints refer to the last rendering, not hard breaks.
                "w:lastRenderedPageBreak" => formatting::leaf(child, &[])?,
                "w:sym" | "w16se:symEx" if field.is_none() => {
                    let (family, glyph, digits) = if child.name == "w:sym" { ("w:font", "w:char", 4) } else { ("w16se:font", "w16se:char", 8) };
                    if digits == 8 && child.attr("mc:Ignorable") == Some("w16se") {
                        formatting::leaf(child, &[family, glyph, "mc:Ignorable"])?;
                    } else {
                        formatting::leaf(child, &[family, glyph])?;
                    }
                    let font = child.attr(family)?;
                    let raw = child.attr(glyph)?;
                    let code = ["0x", "0X", "U+", "u+", "#x", "#X"].into_iter().find_map(|prefix| raw.strip_prefix(prefix)).unwrap_or(raw);
                    if font.is_empty() || font.len() > 255 || code.len() != digits || !code.bytes().all(|v| v.is_ascii_hexdigit()) {
                        return None;
                    }
                    let code = char::from_u32(u32::from_str_radix(code, 16).ok()?)?;
                    if code.is_control() || matches!(code, OBJ | '\u{fffe}' | '\u{ffff}') {
                        return None;
                    }
                    field.flush(text, p, &props)?;
                    let style = CharProps { sym_font: Some(font.to_owned()), ..props.clone() };
                    p.push_text(code.encode_utf8(&mut [0; 4]), &style);
                }
                "w:ptab" if field.is_none() => {
                    field.flush(text, p, &props)?;
                    formatting::leaf(child, &["w:alignment", "w:relativeTo", "w:leader"])?;
                    match (child.attr("w:alignment").and_then(PTabAlign::from_ooxml), child.attr("w:relativeTo").and_then(PTabBase::from_ooxml)) {
                        (Some(align), Some(relative_to)) => {
                            let leader = match child.attr("w:leader") {
                                None | Some("none") => TabLeader::None,
                                Some("dot") => TabLeader::Dot,
                                Some("hyphen") => TabLeader::Hyphen,
                                Some("underscore") => TabLeader::Underscore,
                                Some("middleDot") => TabLeader::MiddleDot,
                                _ => return None,
                            };
                            p.push_object(InlineObject::PositionalTab { align, relative_to, leader }, &props);
                        }
                        _ => text.push('\t'),
                    }
                }
                "w:ruby" if field.is_none() && link.is_none() => {
                    field.flush(text, p, &props)?;
                    let (guide, base_props) = ruby(child)?;
                    p.push_object(guide, &props.clone().overlaid(&base_props));
                }
                "w:br" => {
                    formatting::leaf(child, &["w:type", "w:clear"])?;
                    if let Some(clear) = child.attr("w:clear") {
                        if !matches!(child.attr("w:type"), None | Some("textWrapping")) {
                            return None;
                        }
                        let mut style = props.clone();
                        style.break_clear = Some(BreakClear::from_ooxml(clear)?);
                        field.flush(text, p, &props)?;
                        text.push(LINE_BREAK);
                        field.flush(text, p, &style)?;
                        continue;
                    }
                    text.push(match child.attr("w:type") {
                        None | Some("textWrapping") => LINE_BREAK,
                        Some(name) if name.eq_ignore_ascii_case("page") => PAGE_BREAK,
                        Some(name) if name.eq_ignore_ascii_case("column") => COLUMN_BREAK,
                        _ => return None,
                    });
                }
                tag @ ("w:tab" | "w:cr" | "w:softHyphen" | "w:noBreakHyphen") => {
                    formatting::leaf(child, &[])?;
                    let ch = match tag {
                        "w:tab" => '\t',
                        "w:cr" => LINE_BREAK,
                        "w:softHyphen" => '\u{ad}',
                        _ => '\u{2011}',
                    };
                    text.push(ch);
                }
                _ => return None,
            }
        }
        field.flush(text, p, &props)
    }
}

fn smart_tag_text_run(run: &El) -> bool {
    run.elements().all(|item| {
        matches!(item.name.as_str(), "w:rPr" | "w:t" | "w:delText" | "w:tab" | "w:br" | "w:cr" | "w:noBreakHyphen" | "w:softHyphen" | "w:sym")
    })
}

fn ruby(node: &El) -> Option<(InlineObject, CharProps)> {
    if !node.attrs.is_empty() {
        return None;
    }
    let mut children = node.elements();
    let properties = children.next().filter(|node| node.name == "w:rubyPr")?;
    let reading = children.next().filter(|node| node.name == "w:rt")?;
    let base = children.next().filter(|node| node.name == "w:rubyBase")?;
    if children.next().is_some() || !properties.attrs.is_empty() {
        return None;
    }
    let mut align = None;
    let mut size = None;
    let mut raise = None;
    let mut base_size = None;
    let mut lang = None;
    for property in properties.elements() {
        let value = formatting::value(property)?;
        match property.name.as_str() {
            "w:rubyAlign" if align.is_none() => align = Some(RubyAlign::from_ooxml(value)?),
            "w:hps" if size.is_none() => size = Some(formatting::measure(value, 2., 0, 1638)?),
            "w:hpsRaise" if raise.is_none() => raise = Some(formatting::measure(value, 2., -1638, 1638)?),
            "w:hpsBaseText" if base_size.is_none() => base_size = Some(formatting::measure(value, 2., 0, 1638)?),
            "w:lid" if lang.is_none() && value.len() <= 64 => lang = Some(value.to_owned()),
            _ => return None,
        }
    }
    let (ruby, ruby_props) = ruby_text(reading)?;
    let (base, base_props) = ruby_text(base)?;
    Some((
        InlineObject::Ruby {
            base,
            ruby,
            align: align.unwrap_or_default(),
            size: size?,
            raise: raise?,
            base_size: base_size?,
            lang: lang.unwrap_or_default(),
            props: Box::new(ruby_props),
        },
        base_props,
    ))
}

fn ruby_text(node: &El) -> Option<(String, CharProps)> {
    if !node.attrs.is_empty() {
        return None;
    }
    let run = node.child("w:r")?;
    if node.elements().count() != 1
        || run
            .attrs
            .iter()
            .any(|(k, v)| !matches!(k.as_str(), "w:rsidR" | "w:rsidRPr" | "w:rsidDel") || v.len() != 8 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    let mut children = run.elements();
    let mut first = children.next()?;
    let props = if first.name == "w:rPr" {
        let props = formatting::character(first)?;
        first = children.next()?;
        props
    } else {
        CharProps::default()
    };
    if first.name != "w:t" || children.next().is_some() {
        return None;
    }
    formatting::leaf(first, &["xml:space"])?;
    let value = first.text();
    (!value.is_empty() && value.len() <= 8192 && !value.contains([OBJ, '\r', '\n', '\t'])).then_some((value.into_owned(), props))
}

fn alternate(node: &El) -> Option<&El> {
    node.elements().find(|branch| match branch.name.as_str() {
        "mc:Choice" => branch.attr("Requires").is_some_and(|required| {
            !required.trim().is_empty()
                && required.len() <= 1024
                && required.split_ascii_whitespace().all(|name| matches!(name, "m" | "wps" | "wpg" | "wpc" | "w14" | "w15" | "cx"))
        }),
        "mc:Fallback" => true,
        _ => false,
    })
}

fn equation(node: &El, display: Option<MathJc>, change: Change, paragraph: &mut Paragraph) -> Option<()> {
    if node.attrs.iter().any(|(name, _)| name != "xmlns:m")
        || node.descendants().any(|child| matches!(child.name.as_str(), "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" | "w:hyperlink"))
    {
        return None;
    }
    let mut math = omml::read_omath(node, display.unwrap_or_default());
    if math.nodes.is_empty() {
        return None;
    }
    let mut props = CharProps::default();
    change.apply(&mut props);
    props.color = omml::lift_color(&mut math).map(TextColor::explicit);
    let linear = document::math::to_linear(&math.nodes);
    paragraph.push_object(InlineObject::Equation { linear, display: display.is_some(), math }, &props);
    Some(())
}
