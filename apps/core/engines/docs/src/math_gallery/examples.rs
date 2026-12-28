//! Worked equations and Unicode characters shown in the equation picker.
pub const BUILT_INS: &[(&str, &str, &str)] = &[
    ("pythagoras", "Length of a right triangle's longest side", "r=√(p^2+q^2)"),
    ("area", "Area expressed through circle diameter", "A=π(d/2)^2"),
    ("quadratic", "The two solutions of pu²+qu+r=0", "u=(−q±√(q^2−4pr))/(2p)"),
    ("binomial", "Expand a power of two terms", "(u+v)^m=∑_(j=0)^m▒〖(m¦j)u^(m−j)v^j〗"),
    ("expansion", "First terms of the generalized binomial expansion", "(1+t)^m=1+mt+(m(m−1)t^2)/(2!)+(m(m−1)(m−2)t^3)/(3!)+⋯"),
    ("euler", "Value of a complex exponential at π", "e^(iπ)=−1"),
    ("derivative", "Tangent slope from a secant slope", "g'(t)=lim┬(s→t)⁡〖(g(s)−g(t))/(s−t)〗"),
    ("taylor", "Exponential as a sum over factorials", "e^t=∑_(j=0)^∞▒〖t^j/(j!)〗"),
    ("gaussian", "Area under a symmetric Gaussian", "2∫_0^∞▒〖e^(−t^2) dt〗=√π"),
    ("fourier", "Real Fourier series for a period of 2π", "g(t)=c_0/2+∑_(j=1)^∞▒〖c_j cos⁡〖jt〗+d_j sin⁡〖jt〗〗"),
    ("trig1", "Combine sine values into a product", "sin⁡u±sin⁡v=2 sin⁡〖(u±v)/2〗 cos⁡〖(u∓v)/2〗"),
    ("trig2", "Combine cosine values into a product", "cos⁡u+cos⁡v=2 cos⁡〖(u+v)/2〗 cos⁡〖(u−v)/2〗"),
    ("normal", "Gaussian density with location m and scale s", "g(t)=e^(−(t−m)^2/(2s^2))/(s√(2π))"),
    ("bayes", "Posterior probability from likelihood and prior", "P(H|D)=(P(D|H)P(H))/P(D)"),
];

macro_rules! greek {
    () => {
        "αβγδεζηθικλμνξοπρστυφχψωΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩ"
    };
}

macro_rules! script_latin {
    () => {
        "𝒜ℬ𝒞𝒟ℰℱ𝒢ℋℐ𝒥𝒦ℒℳ𝒩𝒪𝒫𝒬ℛ𝒮𝒯𝒰𝒱𝒲𝒳𝒴𝒵𝒶𝒷𝒸𝒹ℯ𝒻ℊ𝒽𝒾𝒿𝓀𝓁𝓂𝓃ℴ𝓅𝓆𝓇𝓈𝓉𝓊𝓋𝓌𝓍𝓎𝓏"
    };
}

macro_rules! fraktur_latin {
    () => {
        "𝔄𝔅ℭ𝔇𝔈𝔉𝔊ℌℑ𝔍𝔎𝔏𝔐𝔑𝔒𝔓𝔔ℜ𝔖𝔗𝔘𝔙𝔚𝔛𝔜ℨ𝔞𝔟𝔠𝔡𝔢𝔣𝔤𝔥𝔦𝔧𝔨𝔩𝔪𝔫𝔬𝔭𝔮𝔯𝔰𝔱𝔲𝔳𝔴𝔵𝔶𝔷"
    };
}

macro_rules! double_struck_latin {
    () => {
        "𝔸𝔹ℂ𝔻𝔼𝔽𝔾ℍ𝕀𝕁𝕂𝕃𝕄ℕ𝕆ℙℚℝ𝕊𝕋𝕌𝕍𝕎𝕏𝕐ℤ𝕒𝕓𝕔𝕕𝕖𝕗𝕘𝕙𝕚𝕛𝕜𝕝𝕞𝕟𝕠𝕡𝕢𝕣𝕤𝕥𝕦𝕧𝕨𝕩𝕪𝕫𝟘𝟙𝟚𝟛𝟜𝟝𝟞𝟟𝟠𝟡"
    };
}

// The picker is a projection of Unicode ranges, built by the compiler.
// These are disjoint within a palette. The singletons are math keyboard
// characters outside the principal blocks.
struct Palette {
    data: [u8; 2048],
    used: usize,
}

impl Palette {
    const fn ranges(prefix: &str, ranges: &[(char, char)]) -> Self {
        let mut result = Self { data: [0; 2048], used: 0 };
        result.append(prefix);
        let mut index = 0;
        while index < ranges.len() {
            let (first, last) = ranges[index];
            let mut scalar = first as u32;
            while scalar <= last as u32 {
                if let Some(ch) = char::from_u32(scalar) {
                    result.append(ch.encode_utf8(&mut [0; 4]));
                }
                scalar += 1;
            }
            index += 1;
        }
        result
    }

    const fn append(&mut self, s: &str) {
        let mut offset = 0;
        while offset < s.len() {
            self.data[self.used] = s.as_bytes()[offset];
            self.used += 1;
            offset += 1;
        }
    }

    #[expect(clippy::panic, reason = "Only const palette declarations call this. Invalid Unicode must fail the build.")]
    const fn symbols(&'static self) -> &'static str {
        let (bytes, _) = self.data.split_at(self.used);
        match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => panic!("invalid palette encoding"),
        }
    }
}

const LETTERS: Palette = Palette::ranges("ÅÆÐØÞßæðøþıȷϜϝ", &[('℀', '⅏'), ('∀', '∂')]);
const OPERATORS: Palette = Palette::ranges("+-*/=<>^|~±×÷", &[('∀', '⋿'), ('⨀', '⫿')]);
const ARROWS: Palette = Palette::ranges("⊸", &[('←', '⇿'), ('⟰', '⟿'), ('⤀', '⥿')]);
const GEOMETRY: Palette = Palette::ranges("°′″‴∎∤∥∦⊥⋕⌒⌓⟂⟐", &[('∟', '∢'), ('∴', '∷'), ('⊕', '⊡'), ('⊾', '⊿'), ('◀', '◿'), ('■', '▿'), ('⦛', '⦯')]);
// Negated arrows, non-membership, excluded order and containment,
// non-entailment, and supplemental strict comparisons.
const NEGATIONS: Palette = Palette::ranges(
    "¬↮∄∉∌∤∦≁≄≉≠≢⨔⫝̸",
    &[
        ('↚', '↛'),
        ('⇍', '⇏'),
        ('≆', '≇'),
        ('≨', '≩'),
        ('≭', '≱'),
        ('≴', '≵'),
        ('≸', '≹'),
        ('⊀', '⊁'),
        ('⊄', '⊅'),
        ('⊈', '⊋'),
        ('⊬', '⊯'),
        ('⋠', '⋭'),
        ('⪇', '⪊'),
        ('⪱', '⪲'),
        ('⪵', '⪶'),
        ('⪹', '⪺'),
        ('⫋', '⫌'),
        ('⫬', '⫮'),
    ],
);

pub const SYMBOL_SETS: &[(&str, &str)] = &[
    ("Basic Math", concat!("+−×÷±∓=≠<≤≪>≥≫≈≅≡~∝!%∗∙", "√∛∜∂∇∆∞∁∩∪∅∈∋∀∃∄¬", "→←↔↑↓∴∵∎⋯⋮⋱⋰°℃℉", "αβγδεϵθϑμπρστφωℵℶ",)),
    ("Greek Letters", concat!(greek!(), "ϐϵϑϰϖϱςϕϝϜ")),
    ("Letter-Like Symbols", LETTERS.symbols()),
    ("Operators", OPERATORS.symbols()),
    ("Arrows", ARROWS.symbols()),
    ("Negated Relations", NEGATIONS.symbols()),
    ("Scripts", concat!(script_latin!(), fraktur_latin!(), double_struck_latin!())),
    ("Geometry", GEOMETRY.symbols()),
];

#[test]
fn picker_ranges_include_supplemental_sets() {
    for (palette, extra) in
        [(LETTERS.symbols(), '℉'), (OPERATORS.symbols(), '⨙'), (ARROWS.symbols(), '⤵'), (NEGATIONS.symbols(), '⪇'), (GEOMETRY.symbols(), '⦜')]
    {
        assert!(palette.contains(extra));
    }
}
