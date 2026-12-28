//! Equation records, tree traversal, and the UnicodeMath writer.
use crate::{math_linear as linear, props::Rgb};
use serde::{Deserialize, Serialize};

/// The contents of an equation slot, such as the numerator of a fraction.
pub type Arg = Vec<MNode>;
pub const MAX_DEPTH: usize = 64;
pub const MAX_MATRIX_COLS: usize = 64;
pub const MAX_MATRIX_ROWS: usize = 1000;
pub const DEFAULT_WRAP_INDENT: f32 = 72.0;

macro_rules! choices {
    ($($(#[$note:meta])* $name:ident { $first:ident $(, $rest:ident)* $(,)? })+) => {$(
        $(#[$note])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { $first, $($rest),* }
    )+};
}

choices! {
    /// Justification when an equation occupies its own line.
    MathJc { CenterGroup, Center, Left, Right }
    /// Placement of binary operators when an equation wraps across lines.
    BrkBin { Before, After, Repeat }
    /// Operators on the two sides of a break using repeat mode.
    BrkBinSub { MinusMinus, MinusPlus, PlusMinus }
    /// Letter weight and slant.
    MSty { Plain, Bold, Italic, BoldItalic }
    /// Mathematical character alphabet.
    MScr { Roman, Script, Fraktur, DoubleStruck, SansSerif, Monospace }
    /// Division presentation.
    FracKind { Bar, Skewed, Linear, NoBar }
    /// Presence of script slots and their placement relative to the base.
    ScriptKind { Sup, Sub, SubSup, Pre }
    /// Placement of limits on a large operator.
    LimLoc { UndOvr, SubSup }
    /// Alignment of entries within a matrix column.
    ColJc { Center, Left, Right }
}

macro_rules! defaults {
    ($($type:ident::$variant:ident),+ $(,)?) => {$(
        impl Default for $type {
            fn default() -> Self { Self::$variant }
        }
    )+};
}
defaults!(MathJc::CenterGroup, BrkBin::Before, BrkBinSub::MinusMinus, MScr::Roman, FracKind::Bar, ColJc::Center);

fn default_value<T: PartialEq + Default>(value: &T) -> bool {
    value.eq(&T::default())
}

/// Tree and display state of an equation. Imported source markup can persist
/// alongside the tree until an edit requires fresh markup.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Math {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Arg,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub omml: String,
    #[serde(default, skip_serializing_if = "default_value")]
    pub jc: MathJc,
    #[serde(default, skip_serializing_if = "default_value")]
    pub linear: bool,
}

impl Math {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Estimate storage allocated when the equation is cloned, counting
    /// children without building a separate tree or a wide list of siblings.
    pub fn heap_bytes(&self) -> usize {
        self.omml.len().saturating_add(measure(&self.nodes))
    }
}

/// The break operator policy and continuation placement for a document's equations.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedMathProps", into = "SavedMathProps")]
pub struct MathProps {
    pub operators: OperatorBreak,
    pub continuation: Continuation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OperatorBreak {
    pub placement: BrkBin,
    pub repeated_subtraction: BrkBinSub,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Continuation {
    pub indent: f32,
    pub at_right: bool,
}

impl Default for MathProps {
    fn default() -> Self {
        Self::new(BrkBin::default(), BrkBinSub::default(), DEFAULT_WRAP_INDENT, false)
    }
}

impl MathProps {
    pub const fn new(placement: BrkBin, repeated_subtraction: BrkBinSub, indent: f32, at_right: bool) -> Self {
        Self { operators: OperatorBreak { placement, repeated_subtraction }, continuation: Continuation { indent, at_right } }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default, rename = "MathProps", rename_all = "camelCase")]
struct SavedMathProps {
    brk_bin: BrkBin,
    brk_bin_sub: BrkBinSub,
    wrap_indent: f32,
    wrap_right: bool,
}

impl Default for SavedMathProps {
    fn default() -> Self {
        MathProps::default().into()
    }
}

impl From<MathProps> for SavedMathProps {
    fn from(value: MathProps) -> Self {
        Self {
            brk_bin: value.operators.placement,
            brk_bin_sub: value.operators.repeated_subtraction,
            wrap_indent: value.continuation.indent,
            wrap_right: value.continuation.at_right,
        }
    }
}

impl From<SavedMathProps> for MathProps {
    fn from(saved: SavedMathProps) -> Self {
        Self::new(saved.brk_bin, saved.brk_bin_sub, saved.wrap_indent, saved.wrap_right)
    }
}

crate::native_record::native_record! {
    /// A sequence of characters sharing equation typography.
    #[derive(Clone, Debug, PartialEq, Default)]
    MRun {
        "text" => text: String,
        /// An unset style uses mathematical slant per character.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        "sty" => sty: Option<MSty>,
        #[serde(default, skip_serializing_if = "default_value")]
        "scr" => scr: MScr,
        #[serde(default, skip_serializing_if = "default_value")]
        "nor" => nor: bool,
        #[serde(default, skip_serializing_if = "default_value")]
        "lit" => lit: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        "size" => size: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        "color" => color: Option<Rgb>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        "font" => font: Option<String>,
        /// Start a new equation line. A positive value selects the alignment operator.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        "brk" => brk: Option<u8>,
    }
}

impl From<String> for MRun {
    fn from(text: String) -> Self {
        Self { text, ..Self::default() }
    }
}

impl MRun {
    pub fn new(text: impl Into<String>) -> Self {
        Self::from(text.into())
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self { sty: Some(MSty::Plain), ..Self::new(text) }
    }

    pub(crate) fn follows(&self, previous: &Self) -> bool {
        self.brk.is_none()
            && self.sty == previous.sty
            && self.scr == previous.scr
            && self.nor == previous.nor
            && self.lit == previous.lit
            && self.size == previous.size
            && self.color == previous.color
            && self.font == previous.font
    }
}

impl MNode {
    pub(crate) fn plain_text_node(text: impl Into<String>) -> Self {
        Self::Run(MRun::new(text))
    }

    /// Create an editable fence whose height follows its contents.
    pub(crate) fn fence([beg, end]: [Option<char>; 2], elems: Vec<Arg>, sep: Option<char>) -> Self {
        Self::Delim { elems, beg, end, sep, grow: true, shp_match: false }
    }
}

// Store the shape of each equation beside its arguments. Generated visitors
// use slots in file order and always include hidden arguments.
macro_rules! equation_nodes {
    ($($(#[$note:meta])* $variant:ident {
        $($(#[$attr:meta])* $field:ident : $kind:ty),* $(,)?
    } => $shape:ident($($slot:ident),+)),+ $(,)?) => {
        /// An equation atom or a structure containing editable arguments.
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "t", rename_all = "camelCase")]
        pub enum MNode {
            Run(MRun),
            $($(#[$note])* $variant { $($(#[$attr])* $field: $kind),* }),+
        }

        impl MNode {
            pub(crate) fn args(&self) -> Arguments<'_> {
                match self {
                    Self::Run(_) => Arguments::None,
                    $(Self::$variant { $($slot),+, .. } => equation_nodes!(@borrow $shape($($slot),+))),+
                }
            }

            fn args_mut(&mut self) -> ArgumentsMut<'_> {
                match self {
                    Self::Run(_) => ArgumentsMut::None,
                    $(Self::$variant { $($slot),+, .. } => equation_nodes!(@borrow_mut $shape($($slot),+))),+
                }
            }

            pub(crate) fn visit_mut<'a>(&'a mut self, update: impl FnMut(&'a mut Arg)) {
                self.args_mut().for_each(update);
            }
        }
    };
    (@borrow fixed($a:ident)) => { Arguments::Fixed([Some($a), None, None].into_iter()) };
    (@borrow fixed($a:ident,$b:ident)) => { Arguments::Fixed([Some($a), Some($b), None].into_iter()) };
    (@borrow fixed($a:ident,$b:ident,$c:ident)) => { Arguments::Fixed([Some($a), Some($b), Some($c)].into_iter()) };
    (@borrow list($slot:ident)) => { Arguments::List($slot.iter()) };
    (@borrow matrix($slot:ident)) => { Arguments::Matrix($slot.iter().flatten()) };
    (@borrow_mut fixed($a:ident)) => { ArgumentsMut::Fixed([Some($a), None, None].into_iter()) };
    (@borrow_mut fixed($a:ident,$b:ident)) => { ArgumentsMut::Fixed([Some($a), Some($b), None].into_iter()) };
    (@borrow_mut fixed($a:ident,$b:ident,$c:ident)) => { ArgumentsMut::Fixed([Some($a), Some($b), Some($c)].into_iter()) };
    (@borrow_mut list($slot:ident)) => { ArgumentsMut::List($slot.iter_mut()) };
    (@borrow_mut matrix($slot:ident)) => { ArgumentsMut::Matrix($slot.iter_mut().flatten()) };
}

fn shown() -> bool {
    true
}

equation_nodes! {
    /// Stacked or inline fraction.
    Frac { #[serde(default)] kind: FracKind, num: Arg, den: Arg } => fixed(num, den),
    Script { kind: ScriptKind, base: Arg, #[serde(default)] sub: Arg, #[serde(default)] sup: Arg } => fixed(base, sub, sup),
    Rad { #[serde(default)] deg: Arg, #[serde(default)] deg_hide: bool, e: Arg } => fixed(deg, e),
    Nary {
        chr: char,
        #[serde(default)] lim_loc: Option<LimLoc>,
        #[serde(default)] grow: bool,
        #[serde(default)] sub_hide: bool,
        #[serde(default)] sup_hide: bool,
        #[serde(default)] sub: Arg,
        #[serde(default)] sup: Arg,
        e: Arg,
    } => fixed(sub, sup, e),
    Delim {
        beg: Option<char>,
        end: Option<char>,
        #[serde(default)] sep: Option<char>,
        #[serde(default = "shown")] grow: bool,
        #[serde(default)] shp_match: bool,
        elems: Vec<Arg>,
    } => list(elems),
    Func { name: Arg, e: Arg } => fixed(name, e),
    Lim { upper: bool, e: Arg, lim: Arg } => fixed(e, lim),
    Acc { chr: char, e: Arg } => fixed(e),
    Bar { top: bool, e: Arg } => fixed(e),
    /// Edge flags are ordered top, bottom, left, right. Strike flags are
    /// horizontal, vertical, rising diagonal, falling diagonal.
    BorderBox { #[serde(default)] hide: [bool; 4], #[serde(default)] strike: [bool; 4], e: Arg } => fixed(e),
    Boxed { e: Arg } => fixed(e),
    GroupChr { chr: char, top: bool, e: Arg } => fixed(e),
    EqArr { rows: Vec<Arg> } => list(rows),
    Matrix { rows: Vec<Vec<Arg>>, #[serde(default)] col_jc: Vec<ColJc> } => matrix(rows),
    Phant {
        #[serde(default = "shown")] show: bool,
        #[serde(default)] zero_wid: bool,
        #[serde(default)] zero_asc: bool,
        #[serde(default)] zero_desc: bool,
        e: Arg,
    } => fixed(e),
}

enum ArgumentsMut<'a> {
    None,
    Fixed(std::array::IntoIter<Option<&'a mut Arg>, 3>),
    List(std::slice::IterMut<'a, Arg>),
    Matrix(std::iter::Flatten<std::slice::IterMut<'a, Vec<Arg>>>),
}

impl<'a> Iterator for ArgumentsMut<'a> {
    type Item = &'a mut Arg;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::None => None,
            Self::Fixed(slots) => slots.next().flatten(),
            Self::List(slots) => slots.next(),
            Self::Matrix(slots) => slots.next(),
        }
    }
}

pub(crate) enum Arguments<'a> {
    None,
    Fixed(std::array::IntoIter<Option<&'a Arg>, 3>),
    List(std::slice::Iter<'a, Arg>),
    Matrix(std::iter::Flatten<std::slice::Iter<'a, Vec<Arg>>>),
}

impl<'a> Iterator for Arguments<'a> {
    type Item = &'a Arg;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::None => None,
            Self::Fixed(iter) => iter.next().flatten(),
            Self::List(iter) => iter.next(),
            Self::Matrix(iter) => iter.next(),
        }
    }

    fn nth(&mut self, index: usize) -> Option<Self::Item> {
        match self {
            Self::None => None,
            Self::Fixed(iter) => iter.nth(index).flatten(),
            Self::List(iter) => iter.nth(index),
            Self::Matrix(iter) => iter.nth(index),
        }
    }
}

fn measure(root: &[MNode]) -> usize {
    let mut size = root.len().saturating_mul(size_of::<MNode>());
    let mut branches = Vec::<(std::slice::Iter<'_, MNode>, Arguments<'_>)>::new();
    let mut siblings = root.iter();
    loop {
        if let Some(node) = siblings.next() {
            if let MNode::Run(run) = node {
                size = size.saturating_add(run.text.len()).saturating_add(run.font.as_ref().map_or(0, String::len));
            } else {
                let mut arguments = node.args();
                if let Some(first) = arguments.next() {
                    branches.push((siblings, arguments));
                    size = size.saturating_add(size_of::<Arg>()).saturating_add(first.len().saturating_mul(size_of::<MNode>()));
                    siblings = first.iter();
                }
            }
        } else if let Some((resume, mut args)) = branches.pop() {
            if let Some(arg) = args.next() {
                branches.push((resume, args));
                size = size.saturating_add(size_of::<Arg>()).saturating_add(arg.len().saturating_mul(size_of::<MNode>()));
                siblings = arg.iter();
            } else {
                siblings = resume;
            }
        } else {
            break;
        }
    }
    size
}

pub fn has_number_mark(row: &[MNode]) -> bool {
    row.iter().any(|node| {
        let MNode::Run(run) = node else { return false };
        !run.nor && !run.lit && run.text.contains('#')
    })
}

pub fn is_integral(symbol: char) -> bool {
    matches!(symbol, '∫'..='∳' | '⨌')
}

pub fn is_nary_char(symbol: char) -> bool {
    is_integral(symbol) || "∑∏∐⋃⋂⋁⋀⨁⨂⨀⨄⨆".contains(symbol)
}

const MATH_START: usize = 0x2190;
const MATH_LIMIT: usize = 0x2b00;

// Two mathematical classes fit in one byte. The zero value initializes
// ordinary symbols, so the bounded tables need no separate presence map.
const fn assign_class(packed: &mut [u8], scalar: usize, class: MClass) {
    let shift = 4 * (scalar % 2);
    let byte = &mut packed[scalar / 2];
    *byte = (*byte & !(0xf << shift)) | (class.packed() << shift);
}

fn read_class(packed: &[u8], scalar: usize) -> Option<MClass> {
    let bits = (*packed.get(scalar / 2)? >> (4 * (scalar % 2))) & 0xf;
    CLASSES.get(usize::from(bits)).copied()
}

/// Delimiters carry their direction so that paired fences cannot be
/// confused with other punctuation during spacing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MClass {
    #[default]
    Ord,
    Op,
    Bin,
    Rel,
    Delimiter {
        opening: bool,
    },
    Punct,
    Inner,
}
#[allow(non_upper_case_globals)]
impl MClass {
    pub const Open: Self = Self::Delimiter { opening: true };
    pub const Close: Self = Self::Delimiter { opening: false };
    const fn packed(self) -> u8 {
        match self {
            Self::Ord => 0,
            Self::Op => 1,
            Self::Bin => 2,
            Self::Rel => 3,
            Self::Open => 4,
            Self::Close => 5,
            Self::Punct => 6,
            Self::Inner => 7,
        }
    }
}

/// Keep each class beside its assigned scalar values. The tables cover the
/// compact ASCII and mathematical-symbol ranges. Other scripts use the
/// fallback in math_class.
macro_rules! operator_classes {
    ($($category:ident [$($ascii:literal),*] [$($unicode:literal),*];)+) => {
        const CLASSES: &[MClass] = &[MClass::Ord, $(MClass::$category,)+];

        const ASCII_CLASS: [u8; 64] = {
            let mut result = [0; 64];
            $($(assign_class(&mut result, $ascii as usize, MClass::$category);)*)+
            result
        };

        const MATH_CLASS: [u8; (MATH_LIMIT - MATH_START).div_ceil(2)] = {
            let mut result = [0; (MATH_LIMIT - MATH_START).div_ceil(2)];
            $($(assign_class(&mut result, $unicode as usize - MATH_START, MClass::$category);)*)+
            result
        };
    };
}

operator_classes! {
    Op [] [];
    Bin ['+', '-', '*'] ['−', '∓', '∔', '∖', '∗', '∘', '∙', '∧', '∨', '∩', '∪', '∸', '≀', '⊎', '⊓', '⊔', '⊕', '⊖', '⊗', '⊘', '⊙', '⊚', '⊛', '⊞', '⊟', '⊠', '⊡', '⊻', '⊼', '⊽', '⋄', '⋅', '⋆', '⋉', '⋊', '⋋', '⋌', '⋎', '⋏', '⋒', '⋓', '⨿'];
    Rel ['=', '<', '>', ':'] ['←', '↑', '→', '↓', '↔', '↕', '↖', '↗', '↘', '↙', '↜', '↝', '↞', '↠', '↢', '↣', '↦', '↩', '↪', '↫', '↬', '↭', '↰', '↱', '↶', '↷', '↺', '↻', '↼', '↽', '↾', '↿', '⇀', '⇁', '⇂', '⇃', '⇄', '⇆', '⇇', '⇈', '⇉', '⇊', '⇋', '⇌', '⇐', '⇑', '⇒', '⇓', '⇔', '⇕', '⇚', '⇛', '⇝', '∈', '∉', '∋', '∌', '∝', '∣', '∤', '∥', '∦', '∴', '∵', '∶', '∷', '∺', '∻', '∼', '≁', '≃', '≄', '≅', '≇', '≈', '≉', '≍', '≎', '≏', '≐', '≑', '≒', '≓', '≔', '≕', '≖', '≗', '≙', '≚', '≜', '≝', '≞', '≟', '≠', '≡', '≢', '≤', '≥', '≦', '≧', '≨', '≩', '≪', '≫', '≭', '≮', '≯', '≰', '≱', '≲', '≳', '≶', '≷', '≺', '≻', '≼', '≽', '⊀', '⊁', '⊂', '⊃', '⊄', '⊅', '⊆', '⊇', '⊈', '⊉', '⊊', '⊋', '⊏', '⊐', '⊑', '⊒', '⊢', '⊣', '⊥', '⊨', '⊩', '⊪', '⊬', '⊭', '⊮', '⊯', '⊲', '⊳', '⊴', '⊵', '⊸', '⋈', '⋐', '⋑', '⋘', '⋙', '⋠', '⋡', '⋢', '⋣', '⋦', '⋧', '⋨', '⋩', '⋪', '⋫', '⋬', '⋭', '⟵', '⟶', '⟷', '⟸', '⟹', '⟺', '⟼', '⩽', '⩾'];
    Open ['(', '[', '{'] ['⌈', '⌊', '⟦', '⟨'];
    Close [')', ']', '}', '!'] ['⌉', '⌋', '⟧', '⟩'];
    Punct [',', ';'] [];
    Inner [] [];
}

pub fn math_class(symbol: char) -> MClass {
    use MClass::*;
    let scalar = symbol as usize;
    if let Some(class) = read_class(&ASCII_CLASS, scalar) {
        return class;
    }
    if let Some(class) = scalar.checked_sub(MATH_START).and_then(|index| read_class(&MATH_CLASS, index))
        && class != Ord
    {
        return class;
    }
    if is_nary_char(symbol) {
        return Op;
    }
    match symbol {
        '±' | '·' | '×' | '÷' => Bin,
        '〈' => MClass::Open,
        '〉' => MClass::Close,
        _ => Ord,
    }
}

/// Select the Unicode mathematical alphabet character for a styled glyph.
pub fn math_alnum(c: char, bold: bool, italic: bool, scr: MScr) -> char {
    let ascii_index = |lower: u8, upper: u8| u32::from(c as u8 - if c.is_ascii_uppercase() { upper } else { lower });
    let variation = usize::from(bold) | usize::from(italic) << 1;
    let scalar = match c {
        'A'..='Z' | 'a'..='z' => {
            let (base, substituted) = match scr {
                MScr::Roman if variation == 0 => return c,
                MScr::Roman => ([0, 0x1d400, 0x1d434, 0x1d468][variation], if variation == 2 { "hℎ" } else { "" }),
                MScr::Script if bold => (0x1d4d0, ""),
                MScr::Script => (0x1d49c, "BℬEℰFℱHℋIℐLℒMℳRℛeℯgℊoℴ"),
                MScr::Fraktur if bold => (0x1d56c, ""),
                MScr::Fraktur => (0x1d504, "CℭHℌIℑRℜZℨ"),
                MScr::DoubleStruck => (0x1d538, "CℂHℍNℕPℙQℚRℝZℤ"),
                MScr::SansSerif => ([0x1d5a0, 0x1d5d4, 0x1d608, 0x1d63c][variation], ""),
                MScr::Monospace => (0x1d670, ""),
            };
            let mut pairs = substituted.chars();
            if let Some(replacement) = std::iter::from_fn(|| Some((pairs.next()?, pairs.next()?))).find_map(|(from, to)| (from == c).then_some(to)) {
                return replacement;
            }
            let lowercase_offset = if c.is_ascii_uppercase() { 0 } else { 26 };
            base + lowercase_offset + ascii_index(b'a', b'A')
        }
        '0'..='9' => {
            let zeros = match scr {
                MScr::Roman if bold => 0x1d7ce,
                MScr::DoubleStruck => 0x1d7d8,
                MScr::SansSerif => {
                    if bold {
                        0x1d7ec
                    } else {
                        0x1d7e2
                    }
                }
                MScr::Monospace => 0x1d7f6,
                _ => return c,
            };
            zeros + ascii_index(b'0', b'0')
        }
        _ if scr == MScr::Roman && variation > 0 => {
            let offset = match c {
                'Α'..='Ω' if c != '\u{3a2}' => c as u32 - 'Α' as u32,
                'α'..='ω' => 26 + c as u32 - 'α' as u32,
                c if italic => match "∂ϵϑϰϕϱϖ".chars().position(|glyph| glyph == c) {
                    Some(i) => 51 + i as u32,
                    None => return c,
                },
                _ => return c,
            };
            [0, 0x1d6a8, 0x1d6e2, 0x1d71c][variation] + offset
        }
        _ => return c,
    };
    char::from_u32(scalar).unwrap_or(c)
}

pub use linear::FUNCTION_NAMES;

pub fn parse_linear(source: &str) -> Arg {
    linear::parse(source)
}

pub fn parse_interchange_linear(source: &str) -> Arg {
    linear::parse_in(source, true)
}

pub fn to_linear(nodes: &[MNode]) -> String {
    UnicodeMath::render(nodes, false)
}

pub fn to_interchange_linear(nodes: &[MNode]) -> String {
    UnicodeMath::render(nodes, true)
}

struct UnicodeMath {
    output: String,
    level: usize,
    interchange: bool,
}

impl UnicodeMath {
    fn render(nodes: &[MNode], interchange: bool) -> String {
        let mut writer = Self { output: String::new(), level: 0, interchange };
        writer.sequence(nodes);
        writer.output
    }

    fn sequence(&mut self, mut nodes: &[MNode]) {
        if self.level > MAX_DEPTH {
            return;
        }
        self.level += 1;
        while let Some((item, tail)) = nodes.split_first() {
            self.node(item);
            if let Some(next) = tail.first()
                && matches!(item, MNode::Lim { .. } | MNode::Script { kind: ScriptKind::Sup | ScriptKind::Sub | ScriptKind::SubSup, .. })
                && self.output.ends_with(word_or_period)
                && (first_emitted(next).is_some_and(word_or_period)
                    || self.interchange && first_emitted(next) == Some(',') && starts_decimal_suffix(tail))
            {
                self.output.push(' ');
            }
            nodes = tail;
        }
        self.level -= 1;
    }

    fn grouped(&mut self, nodes: &[MNode], pair: Option<(char, char)>) {
        if let Some((open, _)) = pair {
            self.output.push(open);
        }
        self.sequence(nodes);
        if let Some((_, close)) = pair {
            self.output.push(close);
        }
    }

    fn operand(&mut self, nodes: &[MNode]) {
        let simple = self.level <= MAX_DEPTH
            && match nodes {
                [MNode::Delim { .. }] => true,
                [MNode::Run(run)] => {
                    let mut chars = run.text.chars();
                    chars.next().is_some_and(|first| {
                        if let Some(second) = chars.next() {
                            word_or_period(first) && word_or_period(second) && chars.all(word_or_period)
                        } else {
                            !"+-−=/^_ ".contains(first)
                        }
                    })
                }
                _ => false,
            };
        self.grouped(nodes, (!simple).then_some(('(', ')')));
    }

    fn script(&mut self, sign: char, nodes: &[MNode]) {
        self.output.push(sign);
        if let [MNode::Run(run)] = nodes {
            let text = run.text.as_str();
            let mut input = text.chars();
            if let Some(first) = input.next()
                && let Some(second) = input.next()
            {
                let number = first.is_ascii_digit() && word_or_period(second) && input.clone().all(word_or_period);
                let word = first.is_alphabetic() && second.is_alphanumeric() && input.all(char::is_alphanumeric);
                if !(number || word) || run.sty == Some(MSty::Plain) && !linear::is_function(text) {
                    self.output.push('(');
                    self.output.push_str(text);
                    self.output.push(')');
                    return;
                }
            }
        }
        self.operand(nodes);
    }

    fn base(&mut self, nodes: &[MNode]) {
        if !self.interchange {
            self.operand(nodes);
            return;
        }
        let stable = match nodes {
            [MNode::Run(run)] => {
                let t = run.text.as_str();
                let first = t.chars().next();
                let collides = first.is_some_and(|c| c.is_ascii_digit() || c == '.')
                    && self.output.ends_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | ','));
                !collides
                    && (t.is_ascii() && !t.is_empty() && linear::decimal_width(t.chars()) == t.len()
                        || first.is_some_and(|c| c.len_utf8() == t.len() && !linear::is_boundary(c))
                        || run.sty == Some(MSty::Plain) && linear::is_function(t))
            }
            [MNode::Delim { beg, end, elems, .. }] => beg.is_some() || end.is_some() || elems.len() != 1,
            _ => false,
        };
        self.grouped(nodes, (!stable).then_some(('〖', '〗')));
    }

    fn fence(&mut self, left: Option<char>, right: Option<char>, sections: &[Arg]) {
        let standard = left.is_some_and(|l| right.is_some() && linear::closer(l) == right);
        let empty = left.is_none() && right.is_none();
        match (standard, empty) {
            (true, _) => self.output.extend(left),
            (_, true) => self.output.push('〖'),
            _ => {
                self.output.push('├');
                self.output.extend(left);
            }
        }
        self.separated(sections, '│', |writer, value| writer.sequence(value));
        match (standard, empty) {
            (true, _) => self.output.extend(right),
            (_, true) => self.output.push('〗'),
            _ => {
                self.output.extend(right);
                self.output.push('┤');
            }
        }
    }

    fn separated<T>(&mut self, values: &[T], separator: char, emit: impl Fn(&mut Self, &T)) {
        if let Some((head, tail)) = values.split_first() {
            emit(self, head);
            for value in tail {
                self.output.push(separator);
                emit(self, value);
            }
        }
    }

    fn prefix(&mut self, symbol: char, arg: &[MNode]) {
        self.output.push(symbol);
        self.operand(arg);
    }

    fn node(&mut self, node: &MNode) {
        match node {
            MNode::Run(run) => self.output.push_str(&run.text),
            MNode::Frac { kind, num, den } => {
                self.operand(num);
                self.prefix(
                    match kind {
                        FracKind::Bar => '/',
                        FracKind::Skewed => '⁄',
                        FracKind::Linear => '∕',
                        FracKind::NoBar => '¦',
                    },
                    den,
                );
            }
            MNode::Script { kind, base, sub, sup } => {
                if *kind != ScriptKind::Pre {
                    self.base(base);
                }
                if *kind != ScriptKind::Sup {
                    self.script('_', sub);
                }
                if *kind != ScriptKind::Sub {
                    self.script('^', sup);
                }
                if *kind == ScriptKind::Pre {
                    self.prefix('▒', base);
                }
            }
            MNode::Rad { deg, deg_hide, e } if !deg_hide && !deg.is_empty() => {
                self.output.push_str("√(");
                self.sequence(deg);
                self.output.push('&');
                self.sequence(e);
                self.output.push(')');
            }
            MNode::Rad { e, .. } => self.prefix('√', e),
            MNode::Nary { chr, sub_hide, sup_hide, sub, sup, e, .. } => {
                self.output.push(*chr);
                if !sub_hide {
                    self.script('_', sub);
                }
                if !sup_hide {
                    self.script('^', sup);
                }
                self.prefix('▒', e);
            }
            MNode::Delim { beg, end, elems, .. } => self.fence(*beg, *end, elems),
            MNode::Func { name, e } => {
                self.sequence(name);
                self.prefix('\u{2061}', e);
            }
            MNode::Lim { upper, e, lim } => {
                self.operand(e);
                self.script(if *upper { '┴' } else { '┬' }, lim);
            }
            MNode::Acc { chr, e } => {
                self.operand(e);
                self.output.push(*chr);
            }
            MNode::Bar { top, e } => self.prefix(if *top { '¯' } else { '▁' }, e),
            MNode::BorderBox { e, .. } => self.prefix('▭', e),
            MNode::Boxed { e } => self.prefix('□', e),
            MNode::GroupChr { chr, e, .. } => self.prefix(*chr, e),
            MNode::Phant { e, .. } => self.prefix('⟡', e),
            MNode::EqArr { rows } => {
                if let [row] = rows.as_slice()
                    && has_number_mark(row)
                {
                    self.sequence(row);
                } else {
                    self.output.push_str("█(");
                    self.separated(rows, '@', |writer, value| writer.sequence(value));
                    self.output.push(')');
                }
            }
            MNode::Matrix { rows, .. } => {
                self.output.push_str("■(");
                self.separated(rows, '@', |writer, row| writer.separated(row, '&', |writer, value| writer.sequence(value)));
                self.output.push(')');
            }
        }
    }
}

fn word_or_period(c: char) -> bool {
    c == '.' || c.is_alphanumeric()
}

fn first_emitted(mut node: &MNode) -> Option<char> {
    for _ in 0..=MAX_DEPTH {
        let argument = match node {
            MNode::Run(r) => return r.text.chars().next(),
            MNode::Frac { num, .. } => num,
            MNode::Script { kind, base, .. } if *kind != ScriptKind::Pre => base,
            MNode::Lim { e, .. } => e,
            MNode::Func { name, .. } => name,
            _ => return None,
        };
        node = argument.first()?;
    }
    None
}

fn starts_decimal_suffix(nodes: &[MNode]) -> bool {
    let mut input = nodes
        .iter()
        .map_while(|node| match node {
            MNode::Run(run) => Some(run.text.chars()),
            _ => None,
        })
        .flatten();
    input.next() == Some(',') && input.next().is_some_and(|digit| digit.is_ascii_digit())
}

pub(crate) const WRAP_DEPTH: usize = MAX_DEPTH / 2;

fn contains_level(nodes: &[MNode], remaining: usize) -> bool {
    if remaining == 1 {
        return !nodes.is_empty();
    }
    nodes.iter().any(|node| node.args().any(|arg| contains_level(arg, remaining - 1)))
}

pub(crate) fn too_deep(node: &MNode) -> bool {
    any_too_deep(std::slice::from_ref(node))
}

pub(crate) fn any_too_deep(nodes: &[MNode]) -> bool {
    contains_level(nodes, WRAP_DEPTH)
}

pub(crate) fn append_run(nodes: &mut Arg, run: MRun) {
    match nodes.last_mut() {
        Some(MNode::Run(previous)) if run.follows(previous) => previous.text.push_str(&run.text),
        _ => nodes.push(MNode::Run(run)),
    }
}

pub(crate) fn compact_argument(nodes: &mut Arg, drop_empty: bool) {
    if drop_empty {
        nodes.retain(|node| !matches!(node, MNode::Run(run) if run.text.is_empty()));
    }
    nodes.dedup_by(|candidate, previous| {
        let (MNode::Run(right), MNode::Run(left)) = (candidate, previous) else { return false };
        if !right.follows(left) {
            return false;
        }
        left.text.push_str(&right.text);
        true
    });
}

struct ArgumentTraversal<'a> {
    nodes: std::slice::IterMut<'a, MNode>,
    slots: ArgumentsMut<'a>,
}

impl<'a> ArgumentTraversal<'a> {
    fn children(nodes: &'a mut [MNode]) -> Self {
        let mut nodes = nodes.iter_mut();
        let slots = match nodes.next() {
            Some(first) => first.args_mut(),
            None => ArgumentsMut::None,
        };
        Self { nodes, slots }
    }

    fn next_child(&mut self) -> Option<&'a mut Arg> {
        loop {
            if let Some(child) = self.slots.next() {
                return Some(child);
            }
            self.slots = self.nodes.next()?.args_mut();
        }
    }
}

pub(crate) fn compact_equation(nodes: &mut Arg, max_depth: usize, drop_empty: bool) {
    compact_argument(nodes, drop_empty);
    let mut active = vec![ArgumentTraversal::children(nodes)];
    // Save one iterator per ancestor argument instead of pushing every
    // argument of a formula or matrix onto the stack at once.
    while !active.is_empty() {
        if active.len() <= max_depth
            && let Some(child) = active.last_mut().and_then(ArgumentTraversal::next_child)
        {
            compact_argument(child, drop_empty);
            active.push(ArgumentTraversal::children(child));
        } else {
            active.pop();
        }
    }
}

/// Join neighbouring, identically styled runs in each editable argument.
/// Retain each argument's backing allocation and the first run's break.
pub fn merge_runs(mut nodes: Arg) -> Arg {
    compact_equation(&mut nodes, usize::MAX, false);
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math_latex::{parse_latex, to_latex};

    fn word(value: &str) -> MNode {
        MNode::Run(MRun::new(value))
    }

    fn script(kind: ScriptKind, base: &str, sub: &str, sup: &str) -> MNode {
        MNode::Script { kind, base: vec![word(base)], sub: parse_linear(sub), sup: parse_linear(sup) }
    }

    fn script_fragment(kind: ScriptKind, base: &str, slot: &str, rhs: &str) -> Arg {
        vec![script(kind, base, slot, rhs)]
    }

    fn roundtrip(expression: &[MNode]) -> String {
        let linear = to_linear(expression);
        assert_eq!(parse_linear(&linear), expression, "{linear}");
        linear
    }

    #[test]
    fn quadratic_formula_parses_into_structures() {
        let formula = parse_linear("x=(-b±√(b^2-4ac))/2a");
        let [lhs, MNode::Frac { num, den, .. }] = formula.as_slice() else { panic!("{formula:?}") };
        assert_eq!(lhs, &word("x="));
        assert_eq!(den.as_slice(), &[word("2a")]);
        assert!(num.iter().any(|node| matches!(node, MNode::Rad {e,..}
            if matches!(e.first(),Some(MNode::Script{kind:ScriptKind::Sup,..})))));
    }

    #[test]
    fn scripts_and_nary() {
        let sum = parse_linear("∑_(i=1)^n▒i^2");
        assert!(matches!(sum.as_slice(), [MNode::Nary { chr: '∑', sub, sup, e, .. }]
            if sub.as_slice() == [word("i=1")] && sup.as_slice() == [word("n")] && matches!(e.first(), Some(MNode::Script { .. }))));
        assert_eq!(parse_linear("x_i^2"), script_fragment(ScriptKind::SubSup, "x", "i", "2"));
    }

    #[test]
    fn functions_and_matrices() {
        assert!(matches!(parse_linear("sin x").as_slice(), [MNode::Func { .. }]));
        let matrix = parse_linear("■(a&b@c&d)");
        assert!(matches!(matrix.as_slice(), [MNode::Matrix{rows,..}] if rows.len() == 2 && rows.first().map(Vec::len) == Some(2)));
    }

    #[test]
    fn linear_round_trip_keeps_structure() {
        let fixtures = [
            ("quadratic formula", "x=(-b±√(b^2-4ac))/2a"),
            ("sum with limits", "∑_(i=1)^n▒i"),
            ("fraction before addition", "a/b+c"),
            ("superscript", "E=mc^2"),
            ("root with degree", "√(3&x)"),
            ("reversed brackets", "├]a[┤"),
            ("one-sided array delimiter", "{█(x@y)┤"),
            ("single and double bars", "|x|+‖v‖"),
            ("brace with a label", "⏞(a+b)┴k"),
            ("prescript", "_1^n▒Y"),
            ("inverse function", "sin^(−1)⁡x"),
            ("limit function", "lim┬(n→∞)⁡a_n"),
            ("combining accents", "A⃗+x̂"),
            ("enclosure and horizontal bars", "▭(a)+¯(b)+▁(c)"),
            ("inner delimiter", "(a│b)"),
            ("equation numbering", "E=mc^2#(1)"),
        ];
        for (feature, input) in fixtures {
            let nodes = parse_linear(input);
            let written = to_linear(&nodes);
            assert_eq!(parse_linear(&written), nodes, "{feature}: {written}");
        }
    }

    fn depth(nodes: &[MNode]) -> usize {
        let mut rows: Vec<(usize, &[MNode])> = vec![(1, nodes)];
        let mut highest = 0;
        while let Some((layer, row)) = rows.pop() {
            if !row.is_empty() {
                highest = highest.max(layer);
            }
            rows.extend(row.iter().flat_map(MNode::args).map(|child| (layer + 1, child.as_slice())));
        }
        highest
    }

    #[test]
    fn deeply_chained_input_stays_shallow() {
        std::thread::Builder::new()
            .stack_size(512 << 10)
            .spawn(|| {
                let inputs = [
                    ("x", "^1", 9999),
                    ("a", "/a", 9999),
                    ("x", "\u{302}", 9999),
                    ("x", "┬a", 9000),
                    ("(a b)", "^1", 9000),
                    ("x", "^1", 9999),
                    ("", "\\sum", 5000),
                    ("\\sin x", "^1", 9000),
                ];
                for (index, (head, unit, count)) in inputs.into_iter().enumerate() {
                    let input = format!("{head}{}", unit.repeat(count));
                    let parsed = if index < 5 { parse_linear(&input) } else { parse_latex(&input) };
                    assert!(!parsed.is_empty());
                    assert!(depth(&parsed) <= 70, "Depth for fixture {index}");
                    let sample = parsed.clone();
                    assert_eq!(sample, parsed);
                    let _ = (to_linear(&parsed), to_latex(&parsed));
                    let encoded = serde_json::to_string(&parsed).unwrap();
                    let decoded: Arg = serde_json::from_str(&encoded).unwrap();
                    assert_eq!(parsed, decoded);
                }
            })
            .unwrap()
            .join()
            .unwrap()
    }

    #[test]
    fn ordinary_nesting_is_still_built() {
        assert_eq!(depth(&parse_linear(&("x".to_owned() + &"^1".repeat(10)))), 11);
        let sum = parse_latex(r"\sum_{i}\sum_{j}a_{ij}");
        assert!(matches!(sum.first(), Some(MNode::Nary{e,..}) if matches!(e.first(), Some(MNode::Nary{..}))));
    }

    #[test]
    fn latex_text_escapes_what_latex_reads_as_markup() {
        let values = ["a}b\\c", "{x}", "50% of #1", "a_b&c$d~e^f", "\\", "\\alpha", "\\{"];
        for value in values {
            let expected = [MNode::Run(MRun { nor: true, ..MRun::plain(value) })];
            assert_eq!(parse_latex(&to_latex(&expected)), expected);
        }
        assert_eq!(parse_latex(&to_latex(&[word("a\\b")])), [word("a\\b")]);
    }

    #[test]
    fn latex_runs_merge_inside_every_structure() {
        for (wrapper, symbol) in [("overline", "¯"), ("underline", "▁"), ("boxed", "▭"), ("phantom", "⟡")] {
            assert_eq!(parse_latex(&format!("\\{wrapper}{{ab}}")), parse_linear(&format!("{symbol}(ab)")));
        }
        let matrix = parse_latex(r"\begin{matrix}uv&wx\\yz&t\end{matrix}");
        assert!(matches!(matrix.as_slice(), [MNode::Matrix{rows,..}] if rows.iter().flatten().all(|c| c.len()==1)));
        let nodes = parse_latex(r"\hat{ab}\underbrace{ab}\underset{ab}{cd}");
        assert!(matches!(nodes.as_slice(), [MNode::Acc { .. }, MNode::GroupChr { .. }, MNode::Lim { .. }]));
        assert!(nodes.iter().flat_map(MNode::args).all(|arg| matches!(arg.as_slice(), [MNode::Run(_)])));
    }

    fn exercise_script_serialization() {
        assert_eq!(roundtrip(&script_fragment(ScriptKind::Sub, "V", "dd", "")), "V_dd");
        assert_eq!(roundtrip(&script_fragment(ScriptKind::Sup, "V", "", "ab")), "V^ab");
        roundtrip(&script_fragment(ScriptKind::SubSup, "V", "in", "2"));
        let sum = MNode::Nary {
            chr: '∑',
            lim_loc: None,
            grow: false,
            sub_hide: false,
            sup_hide: false,
            sub: vec![word("ij")],
            sup: vec![word("n")],
            e: vec![word("x")],
        };
        roundtrip(&[sum]);
        roundtrip(&[MNode::Lim { upper: false, e: vec![word("⟶")], lim: vec![word("yields")] }]);
        assert_eq!(roundtrip(&script_fragment(ScriptKind::SubSup, "V", "10", "2.5")), "V_10^2.5");
        assert_eq!(roundtrip(&script_fragment(ScriptKind::Sub, "V", "d", "")), "V_d");
    }

    #[test]
    fn script_grammar_accepts_multiscalar_operands_and_writes_explicit_boundaries() {
        exercise_script_serialization();
        exercise_script_boundaries();
        exercise_upright_script_styles();
        exercise_mixed_script_operands();
        for (source, expected) in [
            ("V_dd", script_fragment(ScriptKind::Sub, "V", "dd", "")),
            ("V_(dd)", script_fragment(ScriptKind::Sub, "V", "dd", "")),
            ("x^ab", script_fragment(ScriptKind::Sup, "x", "", "ab")),
            ("x^(ab)", script_fragment(ScriptKind::Sup, "x", "", "ab")),
            ("x_i^2", script_fragment(ScriptKind::SubSup, "x", "i", "2")),
            ("a_i b", vec![script(ScriptKind::Sub, "a", "i", ""), word("b")]),
            ("x_ij^kl", script_fragment(ScriptKind::SubSup, "x", "ij", "kl")),
        ] {
            assert_eq!(parse_linear(source), expected);
        }
        assert_eq!(to_linear(&parse_linear("V_(dd)")), "V_dd");
    }

    fn exercise_script_boundaries() {
        for (first, next) in [
            (script(ScriptKind::Sub, "x", "i", ""), word("y")),
            (script(ScriptKind::Sub, "a", "i", ""), script(ScriptKind::Sub, "b", "j", "")),
            (script(ScriptKind::Sup, "x", "", "2"), word("y")),
            (script(ScriptKind::Sup, "x", "", "2"), word("3")),
            (script(ScriptKind::Sub, "x", "i", ""), MNode::Func { name: vec![MNode::Run(MRun::plain("sin"))], e: vec![word("x")] }),
            (MNode::Lim { upper: false, e: vec![word("a")], lim: vec![word("n")] }, word("y")),
            (script(ScriptKind::Sub, "x", "ab", ""), word("y")),
            (script(ScriptKind::Sub, "x", "i", ""), word(".5")),
        ] {
            roundtrip(&[first, next]);
        }
        for (tail, expected) in [("y", "x_i y"), ("+", "x_i+")] {
            assert_eq!(to_linear(&[script(ScriptKind::Sub, "x", "i", ""), word(tail)]), expected);
        }
    }

    fn exercise_upright_script_styles() {
        let expression = script_fragment(ScriptKind::Sub, "x", "max", "");
        let [MNode::Script { sub, .. }] = expression.as_slice() else { panic!("expected a script") };
        assert_eq!(sub.as_slice(), &[MNode::Run(MRun::plain("max"))]);
        for source in ["x_max", "x_(max)"] {
            assert_eq!(parse_linear(source), expression);
        }
        roundtrip(&expression);
        let expr = [MNode::Script { kind: ScriptKind::Sub, base: vec![word("x")], sub: vec![MNode::Run(MRun::plain("ab"))], sup: Vec::new() }];
        assert_eq!(to_linear(&expr), "x_(ab)");
    }

    fn exercise_mixed_script_operands() {
        for suffix in ["2a", "a2", "αβ", "10", "2.5"] {
            let expected = [MNode::Script { kind: ScriptKind::Sub, base: vec![word("x")], sub: vec![word(suffix)], sup: Vec::new() }];
            assert_eq!(parse_linear(&format!("x_{suffix}")), expected);
            assert_eq!(roundtrip(&expected), format!("x_{suffix}"));
        }
    }

    #[test]
    fn hostile_linear_never_panics() {
        let damaged = ["", "/", "^", "_", "√", "∑", "((((", "))))", "■(", "█(@@&&", "a/", "/b", "^^^__", "√(&)", "∫_^▒", "lim_", "sin"];
        for input in damaged {
            drop(to_linear(&parse_linear(input)));
        }
        for oversized in ["(".repeat(5000) + &")".repeat(5000), "√".repeat(3000)] {
            drop(parse_linear(&oversized));
        }
    }

    #[test]
    fn a_long_run_of_letters_parses_in_linear_time() {
        let sample = "x".repeat(30_000);
        for _trial in 0..5 {
            let result = parse_linear(&sample);
            assert!(matches!(result.as_slice(), [MNode::Run(run)] if run.text.len() == 20_000));
        }
        for name in ["sin", "arcsin"] {
            assert!(matches!(parse_linear(&format!("{name} x")).as_slice(), [MNode::Func { .. }]));
        }
        for inline in ["sinx", "arcsinhx"] {
            assert!(matches!(parse_linear(inline).as_slice(), [MNode::Run(_)]));
        }
    }

    #[test]
    fn normalization_preserves_the_first_break_and_hidden_arguments() {
        let component = |text, brk| MNode::Run(MRun { brk, ..MRun::new(text) });
        let nested = MNode::Phant {
            show: false,
            zero_wid: false,
            zero_asc: false,
            zero_desc: false,
            e: vec![component("ab", Some(2)), component("cd", None), component("ef", Some(1))],
        };
        let output = merge_runs(vec![nested]);
        let [MNode::Phant { e, .. }] = output.as_slice() else { panic!("expected phantom") };
        assert_eq!(e.as_slice(), &[component("abcd", Some(2)), component("ef", Some(1))]);
        let equation = Math { nodes: output, omml: "legacy".into(), ..Math::default() };
        assert_eq!(equation.heap_bytes(), 6 + 3 * size_of::<MNode>() + size_of::<Arg>() + 6);
        let sample = serde_json::json!({"t":"delim","beg":"[","end":"]","elems":[]});
        let node: MNode = serde_json::from_value(sample).unwrap();
        assert!(matches!(node, MNode::Delim { grow: true, sep: None, shp_match: false, .. }));
    }
}
