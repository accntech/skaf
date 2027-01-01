//! Compare the displayed content, then replay the edit script with the
//! original run boundaries. A word borrows from its paragraph unless a
//! field supplies display text inside that word.
use super::*;
use document::Part;
type Stories = BTreeMap<u32, Part>;

struct Token<'a> {
    text: Cow<'a, str>,
    object: Option<&'a InlineObject>,
    first: &'a CharProps,
    // Byte position at which a different style starts. Most tokens have none.
    switches: Vec<(usize, &'a CharProps)>,
}
impl<'a> Token<'a> {
    fn style(&self, at: usize) -> &'a CharProps {
        let count = self.switches.partition_point(|(offset, _)| *offset <= at);
        if count == 0 { self.first } else { self.switches[count - 1].1 }
    }
    fn write(&self, out: &mut Paragraph, mut decorate: impl FnMut(&CharProps) -> CharProps) {
        if let Some(item) = self.object {
            out.push_object(item.clone(), &decorate(self.first));
            return;
        }
        let mut active = self.first;
        let mut begin = 0;
        let stops = self.switches.iter().copied().chain(std::iter::once((self.text.len(), self.first)));
        out.append_text_runs(
            &self.text,
            stops.map(|(end, next)| {
                let record = (end - begin, decorate(active));
                active = next;
                begin = end;
                record
            }),
        );
    }
    fn key<'b>(&'b self, stories: &Stories, opts: &CompareOptions) -> Match<'b> {
        if let Some(o) = self.object {
            if matches!(o, InlineObject::Field { .. }) && opts.fields != FieldMode::Default {
                return Match::Field((opts.fields == FieldMode::Compare).then_some(o));
            }
            return Match::Drawing(Box::new(drawing(stories, o)));
        }
        let text = if opts.case && opts.white_space { Cow::Borrowed(&*self.text) } else { Cow::Owned(opts.key(&self.text)) };
        Match::Word(text)
    }
}

#[derive(PartialEq)]
enum Match<'a> {
    Word(Cow<'a, str>),
    Field(Option<&'a InlineObject>),
    Drawing(Box<(InlineObject, Vec<String>)>),
}

fn drawing(stories: &Stories, source: &InlineObject) -> (InlineObject, Vec<String>) {
    let mut shape = source.clone();
    let mut contents = Vec::new();
    for slot in shape.text_box_slots() {
        if let Some(id) = slot.take() {
            contents.push(stories.get(&id).map(part_text).unwrap_or_default());
        }
    }
    if let InlineObject::Field { instr, result, .. } = &mut shape
        && !result.is_empty()
    {
        instr.clear();
    }
    (shape, contents)
}

/// A note position is the length of the normalized prefix plus the same
/// displayed text. Never allocate one copy of the entire prefix per note.
fn positions(p: &Paragraph, opts: &CompareOptions) -> (String, Vec<usize>) {
    let mut offsets = Vec::new();
    let mut shown = String::new();
    let mut chars = 0;
    let mut gap = false;
    let mut objects = p.objects.iter();
    for (at, c) in p.text.char_indices() {
        let span = if c == OBJ {
            let Some(next) = objects.next() else { continue };
            if matches!(next, InlineObject::NoteRef { .. }) {
                offsets.push(chars);
            }
            next.plain_text()
        } else {
            &p.text[at..at + c.len_utf8()]
        };
        shown.push_str(span);
        for ch in span.chars() {
            if !opts.white_space && ch.is_whitespace() {
                gap = chars > 0;
                continue;
            }
            chars += usize::from(gap) + if opts.case { 1 } else { ch.to_lowercase().count() };
            gap = false;
        }
    }
    (opts.key(&shown), offsets)
}

pub(super) fn same_objects(stories: &Stories, opts: &CompareOptions, left: &Paragraph, right: &Paragraph) -> bool {
    if left.objects.len() != right.objects.len() {
        return false;
    }
    let mut notes = false;
    let mut aligned_field_anchors = None;
    for (a, b) in left.objects.iter().zip(&right.objects) {
        if opts.fields != FieldMode::Default && matches!(a, InlineObject::Field { .. }) && matches!(b, InlineObject::Field { .. }) {
            let anchors_match = aligned_field_anchors
                .get_or_insert_with(|| left.text == right.text || !(opts.case && opts.white_space) && opts.key(&left.text) == opts.key(&right.text));
            if !*anchors_match || opts.fields == FieldMode::Compare && a != b {
                return false;
            }
            continue;
        }
        if a != b && drawing(stories, a) != drawing(stories, b) {
            return false;
        }
        notes |= matches!(a, InlineObject::NoteRef { .. });
    }
    !notes || left.text == right.text || positions(left, opts) == positions(right, opts)
}

#[derive(Clone, Copy)]
enum TokenAssembly {
    Closed,
    Borrowing { begin: usize },
    Owning,
}

struct Splitter<'a> {
    input: &'a str,
    units: Vec<Token<'a>>,
    assembly: TokenAssembly,
    characters: bool,
}
impl<'a> Splitter<'a> {
    fn add(&mut self, at: usize, text: &'a str, source: bool, props: &'a CharProps) {
        let assembly = if let Some(last) = self.units.last_mut().filter(|_| !matches!(self.assembly, TokenAssembly::Closed)) {
            let previous = last.switches.last().map_or(last.first, |change| change.1);
            if !std::ptr::eq(previous, props) && previous != props {
                last.switches.push((last.text.len(), props));
            }
            match self.assembly {
                TokenAssembly::Borrowing { begin } if source && begin + last.text.len() == at => {
                    last.text = Cow::Borrowed(&self.input[begin..at + text.len()]);
                    TokenAssembly::Borrowing { begin }
                }
                _ => {
                    last.text.to_mut().push_str(text);
                    TokenAssembly::Owning
                }
            }
        } else {
            self.units.push(Token {
                text: if source { Cow::Borrowed(text) } else { Cow::Owned(text.into()) },
                first: props,
                switches: vec![],
                object: None,
            });
            if source { TokenAssembly::Borrowing { begin: at } } else { TokenAssembly::Owning }
        };
        self.assembly = if self.characters || text.ends_with(' ') { TokenAssembly::Closed } else { assembly };
    }
    fn consume(&mut self, origin: usize, span: &'a str, source: bool, props: &'a CharProps) {
        if self.characters {
            for (at, ch) in span.char_indices() {
                self.add(origin + at, &span[at..at + ch.len_utf8()], source, props);
            }
        } else {
            let mut offset = origin;
            for word in span.split_inclusive(' ') {
                self.add(offset, word, source, props);
                offset += word.len();
            }
        }
    }
}

fn split(p: &Paragraph, characters: bool, fields: FieldMode) -> Vec<Token<'_>> {
    let mut result = Splitter { input: &p.text, units: vec![], assembly: TokenAssembly::Closed, characters };
    let mut objects = p.objects.iter();
    let mut ranges = p.run_ranges().peekable();
    let mut at = 0;
    while at < p.text.len() {
        while ranges.peek().is_some_and(|(range, _)| range.end <= at) {
            ranges.next();
        }
        let (mut stop, style) = match ranges.peek() {
            Some((range, style)) if range.start <= at => (range.end.min(p.text.len()), *style),
            Some((range, _)) => (range.start.min(p.text.len()), &p.mark),
            None => (p.text.len(), &p.mark),
        };
        stop = p.text.ceil_char_boundary(stop);
        let span = &p.text[at..stop];
        if let Some(index) = span.find(OBJ) {
            result.consume(at, &span[..index], true, style);
            at += index;
            match objects.next() {
                Some(object) if object.plain_text().is_empty() || fields != FieldMode::Default && matches!(object, InlineObject::Field { .. }) => {
                    result.units.push(Token { text: Cow::Borrowed(""), object: Some(object), first: style, switches: vec![] });
                    result.assembly = TokenAssembly::Closed;
                }
                Some(object) => result.consume(at, object.plain_text(), false, style),
                None => result.consume(at, "\u{fffd}", false, style),
            }
            at += OBJ.len_utf8();
        } else {
            result.consume(at, span, true, style);
            at = stop;
        }
    }
    result.units
}

#[cfg(test)]
pub(in crate::cmd::tools) fn token_borrowing_stats(p: &Paragraph, characters: bool) -> (usize, usize, usize, usize) {
    let mut stats = (0, 0, 0, std::mem::size_of::<Token>());
    for unit in split(p, characters, FieldMode::Default) {
        stats.0 += 1;
        if unit.object.is_none() {
            stats.1 += usize::from(matches!(unit.text, Cow::Borrowed(_)));
            stats.2 += usize::from(unit.switches.is_empty());
        }
    }
    stats
}

/// A normalized scalar may stand for multiple input bytes or for part of
/// an expanded lowercase letter. Use original byte starts for style changes.
fn letter_origins<'a>(value: &'a str, opts: &'a CompareOptions) -> impl Iterator<Item = usize> + 'a {
    value
        .char_indices()
        .filter(move |(_, ch)| opts.white_space || !ch.is_whitespace())
        .flat_map(move |(index, ch)| std::iter::repeat_n(index, if opts.case { 1 } else { ch.to_lowercase().count() }))
}

/// Pair spaces within their own gap, clamping surplus characters to the
/// beginning of the next visible run. All produced boundaries are UTF-8 safe.
pub(super) fn map_byte_offsets(source: &str, dest: &str, opts: &CompareOptions) -> Vec<usize> {
    if source == dest {
        return (0..=source.len()).collect();
    }
    if opts.key(source) != opts.key(dest) {
        let scale = source.len().max(1) as u128;
        return (0..=source.len()).map(|n| dest.floor_char_boundary((n as u128 * dest.len() as u128 / scale) as usize)).collect();
    }
    let mut output = vec![dest.len(); source.len() + 1];
    let mut targets = letter_origins(dest, opts);
    let mut cursor = 0;
    for (at, ch) in source.char_indices() {
        let mut offset = cursor;
        if !opts.white_space && ch.is_whitespace() {
            if let Some(space) = dest[cursor..].chars().next().filter(|ch| ch.is_whitespace()) {
                cursor += space.len_utf8();
            }
        } else {
            // One source scalar can represent multiple lower-case scalars.
            // Style starts at the first, the following gap starts after the last.
            let count = if opts.case { 1 } else { ch.to_lowercase().count() };
            for n in 0..count {
                let Some(target) = targets.next() else { break };
                if n == 0 {
                    offset = target;
                }
                cursor = target + dest[target..].chars().next().map_or(0, char::len_utf8);
            }
        }
        output[at..at + ch.len_utf8()].fill(offset);
    }
    output
}

fn untracked(src: &CharProps) -> CharProps {
    let mut clean = src.clone();
    clean.del = None;
    clean.ins = None;
    clean.fmt_change = None;
    clean
}

fn combine_style(doc: &mut Document, ctx: &DiffCtx, base: &CharProps, revised: &CharProps) -> CharProps {
    let left = untracked(base);
    if ctx.plain_revised {
        return left;
    }
    let mut right = untracked(revised);
    right.fmt_change = fmt_prop_change(doc, ctx, left.formatting(), &right.formatting());
    if let Some(id) = ctx.preserve_del {
        right.del = revised.del.map(|_| id).or(base.del);
    }
    right
}

fn paired(doc: &mut Document, ctx: &DiffCtx, out: &mut Paragraph, left: &Token, right: &Token) {
    if ctx.opts.fields == FieldMode::KeepOriginal
        && let Some(field @ InlineObject::Field { .. }) = left.object
        && matches!(right.object, Some(InlineObject::Field { .. }))
    {
        let props = combine_style(doc, ctx, left.first, right.first);
        out.push_object(field.clone(), &props);
        return;
    }
    if left.switches.is_empty() && right.switches.is_empty() {
        right.write(out, |current| combine_style(doc, ctx, left.first, current));
        return;
    }
    let changed = left.text != right.text;
    let forward = changed.then(|| map_byte_offsets(&left.text, &right.text, ctx.opts));
    let backward = changed.then(|| map_byte_offsets(&right.text, &left.text, ctx.opts));
    let target = |n: usize| forward.as_ref().map_or(n, |map| map[n]);
    let origin = |n: usize| backward.as_ref().map_or(n, |map| map[n]);
    let mut boundaries = Vec::with_capacity(left.switches.len() + right.switches.len() + 2);
    boundaries.extend([0, right.text.len()]);
    boundaries.extend(right.switches.iter().map(|change| change.0));
    boundaries.extend(left.switches.iter().map(|change| target(change.0)));
    boundaries.sort_unstable();
    boundaries.dedup();
    let pieces = boundaries.windows(2).map(|span| {
        let start = span[0];
        let style = combine_style(doc, ctx, left.style(origin(start)), right.style(start));
        (span[1] - start, style)
    });
    out.append_text_runs(&right.text, pieces);
}

fn character_mode(a: &Paragraph, b: &Paragraph, ctx: &mut DiffCtx) -> bool {
    if ctx.opts.word_level_explicit {
        return false;
    }
    let profile = |p: &Paragraph| {
        let mut balance = 0i32;
        let body = if p.objects.is_empty() { Cow::Borrowed(p.text.as_str()) } else { Cow::Owned(p.plain_text()) };
        for (i, ch) in body.chars().enumerate() {
            if i == MAX_CHAR_DIFF {
                return None;
            }
            if !ch.is_whitespace() {
                balance += if font_store::is_cjk(ch) { 1 } else { -1 };
            }
        }
        Some(balance > 0)
    };
    if let Some((ac, bc)) = profile(a).zip(profile(b)) {
        return ctx.opts.characters || ac && bc;
    }
    if ctx.opts.characters {
        *ctx.char_fallbacks += 1;
    }
    false
}

pub(super) fn word_diff(doc: &mut Document, a: &Paragraph, b: &Paragraph, ctx: &mut DiffCtx) -> Paragraph {
    let granular = character_mode(a, b, ctx);
    let left = split(a, granular, ctx.opts.fields);
    let right = split(b, granular, ctx.opts.fields);
    let edits = {
        let before: Vec<_> = left.iter().map(|item| item.key(&doc.parts, ctx.opts)).collect();
        let after: Vec<_> = right.iter().map(|item| item.key(&doc.parts, ctx.opts)).collect();
        let plan = lcs_ops(&before, &after, ctx.budget);
        let atomic_fields =
            ctx.opts.fields != FieldMode::Default && left.iter().chain(&right).any(|token| matches!(token.object, Some(InlineObject::Field { .. })));
        if granular && !atomic_fields { collapse_noise_matches(&plan) } else { plan }
    };
    let mut result = Paragraph::new();
    let source = if ctx.plain_revised && b.props.is_empty() { a } else { b };
    result.props = source.props.formatting();
    result.props.fmt_change = fmt_prop_change(doc, ctx, a.props.formatting(), &result.props);
    result.mark = combine_style(doc, ctx, &a.mark, &b.mark);
    let mut old = left.iter();
    let mut new = right.iter();
    let mut cursor = 0;
    while let Some(&op) = edits.get(cursor) {
        if op == Op::Same {
            if let (Some(x), Some(y)) = (old.next(), new.next()) {
                paired(doc, ctx, &mut result, x, y);
            }
            cursor += 1;
            continue;
        }
        let start = cursor;
        while edits.get(cursor).is_some_and(|o| *o != Op::Same) {
            cursor += 1;
        }
        let run = &edits[start..cursor];
        let replace = run.contains(&Op::Del);
        for action in run {
            match action {
                Op::Del => {
                    if let Some(item) = old.next() {
                        item.write(&mut result, |src| {
                            let mut style = untracked(src);
                            style.del = Some(ctx.del);
                            style
                        });
                    }
                }
                Op::Ins => {
                    if let Some(item) = new.next() {
                        item.write(&mut result, |src| {
                            let mut style = untracked(src);
                            if !ctx.plain_revised && src.del.is_some() {
                                style.del = ctx.preserve_del;
                            }
                            if replace || style.del.is_none() {
                                style.ins = Some(ctx.ins);
                            }
                            style
                        });
                    }
                }
                Op::Same => (),
            }
        }
    }
    result.normalize();
    result.touch();
    result
}
