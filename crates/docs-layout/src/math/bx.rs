use super::{MItem, Rgb, Slot};

#[derive(Clone, Copy, Debug)]
pub(super) enum SizeStyle {
    Display,
    Text,
    Script,
    NestedScript,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct St {
    pub(super) size: SizeStyle,
    pub(super) cramped: bool,
    pub(super) upright: bool,
}

impl St {
    pub(super) fn root(display: bool) -> Self {
        let size = if display { SizeStyle::Display } else { SizeStyle::Text };
        Self { size, cramped: false, upright: false }
    }

    pub(super) fn display(self) -> bool {
        matches!(self.size, SizeStyle::Display)
    }

    pub(super) fn level(self) -> u8 {
        match self.size {
            SizeStyle::Display | SizeStyle::Text => 0,
            SizeStyle::Script => 1,
            SizeStyle::NestedScript => 2,
        }
    }

    pub(super) fn script(self) -> Self {
        let size = match self.size {
            SizeStyle::Text | SizeStyle::Display => SizeStyle::Script,
            _ => SizeStyle::NestedScript,
        };
        Self { size, ..self }
    }

    pub(super) fn cramp(self) -> Self {
        Self { cramped: true, ..self }
    }

    pub(super) fn frac(self) -> Self {
        let size = match self.size {
            SizeStyle::Display => SizeStyle::Text,
            SizeStyle::Text => SizeStyle::Script,
            _ => SizeStyle::NestedScript,
        };
        Self { size, ..self }
    }
}

pub(super) use skaf_docs_model::math::MClass as Cls;

/// Separate mathematical classes in eighteenth-em units. Only gaps next
/// to a named operator can survive in a superscript or subscript.
fn gap(left: Cls, right: Cls, script: bool, em: f32) -> f32 {
    use Cls::{Bin, Inner, Op, Ord, Punct, Rel};
    let units = match (left, right) {
        (Op, Ord | Op) | (Ord | Cls::Close | Inner, Op) => 3.,
        _ if script => 0.,
        (Rel, Ord | Op | Cls::Open | Inner) | (Ord | Cls::Close | Inner | Op, Rel) => 5.,
        (Bin, Ord | Op | Cls::Open | Inner) | (Ord | Cls::Close | Inner, Bin) => 4.,
        (Punct, Bin) => 0.,
        (Punct, _) | (Inner, Ord | Cls::Open | Punct) | (Ord | Op | Cls::Close | Inner, Inner) => 3.,
        _ => 0.,
    };
    units * em / 18.
}

#[derive(Clone, Debug)]
pub(super) struct Bx {
    pub(super) w: f32,
    pub(super) a: f32,
    pub(super) d: f32,
    pub(super) items: Vec<MItem>,
    pub(super) ic: f32,
    pub(super) classes: Option<Edges>,
    pub(super) attachment: Option<f32>,
    pub(super) slots: Vec<Slot>,
    pub(super) brk: Option<u8>,
}

impl Default for Bx {
    fn default() -> Self {
        Self {
            w: 0.0,
            a: 0.0,
            d: 0.0,
            items: Vec::new(),
            slots: Vec::new(),
            ic: 0.0,
            classes: Some((Cls::Ord, Cls::Ord)),
            attachment: None,
            brk: None,
        }
    }
}

impl Bx {
    pub(super) fn cls(mut self, class: Cls) -> Self {
        self.classes = Some((class, class));
        self
    }

    pub(super) fn edges(&self) -> Edges {
        self.classes.unwrap_or((Cls::Ord, Cls::Ord))
    }

    /// Add a translated overlay while leaving the caller's horizontal advance intact.
    pub(super) fn put(&mut self, child: Self, dx: f32, dy: f32) {
        let Self { a, d, mut items, mut slots, .. } = child;
        self.a = self.a.max(dy + a);
        self.d = self.d.max(d - dy);
        for item in &mut items {
            item.shift(dx, dy);
        }
        for slot in &mut slots {
            slot.x += dx;
            slot.y += dy;
        }
        append(&mut self.items, items);
        append(&mut self.slots, slots);
    }

    pub(super) fn slot(&mut self, path: &[(usize, usize)], off: usize, x: f32) {
        self.slots.push(Slot { path: path.to_owned(), off, caret: super::SlotGeometry { x, ..Default::default() } });
    }

    pub(super) fn rule(&mut self, origin: [f32; 2], size: [f32; 2], color: Rgb) {
        let [x, y] = origin;
        let [w, h] = size;
        let [right, top] = [x + w, y + h];
        if w > 0.0 && h > 0.0 && [x, y, right, top].into_iter().all(f32::is_finite) {
            self.a = self.a.max(top);
            self.d = self.d.max(-y);
            self.items.push(MItem::Rect { x, y, w, h, color });
        }
    }

    pub(super) fn advance(&mut self, child: Self, spacing: f32) {
        let x = self.w + spacing;
        self.w = x + child.w;
        self.put(child, x, 0.0);
    }
}

fn append<T>(destination: &mut Vec<T>, mut source: Vec<T>) {
    if destination.is_empty() && source.capacity() > destination.capacity() {
        *destination = source;
    } else {
        destination.append(&mut source);
    }
}

pub(super) fn finalize(box_: &mut Bx, path: &[(usize, usize)], em: f32) {
    if box_.slots.is_empty() {
        return;
    }
    let top = box_.a.max(0.72 * em);
    let bottom = box_.d.max(0.22 * em);
    let unmeasured = box_.slots.iter_mut().filter(|slot| slot.a <= 0. && slot.d <= 0.);
    for slot in unmeasured.filter(|slot| slot.path == path) {
        (slot.a, slot.d) = (top - slot.y, bottom + slot.y);
    }
}

pub(super) type Edges = (Cls, Cls);

fn visible_classes(atom: &Bx, before: Option<Cls>, after: Option<Cls>) -> Edges {
    use Cls::*;
    let original = atom.edges();
    let unary = (original.0 == Bin && matches!(before, None | Some(Bin | Op | Rel | Cls::Open | Punct)))
        || (original.1 == Bin && matches!(after, None | Some(Rel | Cls::Close | Punct)));
    if unary {
        let ordinary = |class| if class == Bin { Ord } else { class };
        (ordinary(original.0), ordinary(original.1))
    } else {
        original
    }
}

/// Preserve positions for invisible atoms while carrying the last visible atom's normalized class.
fn scan<'a>(atoms: impl Iterator<Item = &'a Bx>, mut visit: impl FnMut(usize, Edges, Option<Cls>)) {
    let mut visible = atoms.enumerate().filter(|(_, atom)| atom.classes.is_some()).peekable();
    let mut left = None;
    while let Some((index, current)) = visible.next() {
        let right = visible.peek().map(|(_, next)| next.edges().0);
        let classes = visible_classes(current, left, right);
        visit(index, classes, left);
        left = Some(classes.1);
    }
}

pub(super) fn classes(atoms: &[Bx]) -> Vec<Edges> {
    let mut output = atoms.iter().map(Bx::edges).collect::<Vec<_>>();
    scan(atoms.iter(), |index, edges, _| output[index] = edges);
    output
}

pub(super) fn gaps_between(atoms: &[Bx], st: St, em: f32) -> Vec<f32> {
    gaps_for(atoms.iter(), st, em)
}

pub(super) fn gaps_for<'a>(atoms: impl ExactSizeIterator<Item = &'a Bx>, st: St, em: f32) -> Vec<f32> {
    let mut values = vec![0.0; atoms.len()];
    scan(atoms, |index, classes, left| {
        values[index] = left.map_or(0.0, |left| gap(left, classes.0, st.level() != 0, em));
    });
    values
}

pub(super) fn compose(atoms: Vec<Bx>, st: St, em: f32) -> Bx {
    let mut atoms = atoms.into_iter();
    if atoms.len() == 1 {
        return atoms.next().unwrap_or_default();
    }
    let mut output = Bx { ic: atoms.as_slice().last().map_or(0.0, |b| b.ic), ..Bx::default() };
    let mut left = None;
    while let Some(atom) = atoms.next() {
        let spacing = if atom.classes.is_none() {
            0.0
        } else {
            let next = atoms.as_slice().iter().find_map(|b| b.classes.map(|pair| pair.0));
            let (first, last) = visible_classes(&atom, left, next);
            let space = left.map_or(0.0, |class| gap(class, first, st.level() != 0, em));
            let (original_first, original_last) = atom.edges();
            let first = if left.is_none() { original_first } else { output.edges().0 };
            output.classes = Some((first, original_last));
            left = Some(last);
            space
        };
        output.advance(atom, spacing);
    }
    output
}

pub(super) fn hcat(parts: Vec<Bx>) -> Bx {
    let mut output = Bx::default();
    let mut parts = parts.into_iter();
    if let Some(first) = parts.next() {
        let (start, end) = first.edges();
        output.classes = Some((start, parts.as_slice().last().map_or(end, |part| part.edges().1)));
        output.advance(first, 0.0);
    }
    for child in parts {
        output.advance(child, 0.0);
    }
    output
}

#[cfg(test)]
mod style_tests {
    use super::{Cls, St, gap};

    #[test]
    fn operators_keep_their_thin_gap_in_scripts_but_relations_do_not() {
        let width = |left, right, script| gap(left, right, script, 18.);
        assert_eq!(width(Cls::Op, Cls::Ord, true), 3.);
        assert_eq!(width(Cls::Inner, Cls::Op, true), 3.);
        assert_eq!(width(Cls::Ord, Cls::Rel, true), 0.);
        assert_eq!(width(Cls::Ord, Cls::Rel, false), 5.);
        assert_eq!(width(Cls::Bin, Cls::Open, false), 4.);
        assert_eq!(width(Cls::Punct, Cls::Bin, false), 0.);
    }

    #[test]
    fn display_fractions_use_text_size_and_scripts_stop_shrinking_at_two_levels() {
        let display = St::root(true).cramp();
        let text = display.frac();
        assert!(display.display() && !text.display());
        assert_eq!(text.level(), 0);
        assert_eq!(display.script().level(), 1);
        assert_eq!(text.frac().level(), 1);
        let mut nested = text.script();
        for _ in 0..32 {
            nested = nested.frac();
            assert!(nested.cramped && !nested.display());
            assert_eq!(nested.level(), 2);
        }
    }
}
