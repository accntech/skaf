use skaf_docs_model::{
    Rgb,
    props::{Shading, ShadingPattern},
};

use super::palette;

// [MS-DOC] 2.9.121. Values that have no equivalent in OOXML are
// rejected so that the caller can retain the original file.
fn pattern(value: u16) -> Option<ShadingPattern> {
    use ShadingPattern::*;
    const PATTERNS: [ShadingPattern; 26] = [
        Clear,
        Solid,
        Percent5,
        Percent10,
        Percent20,
        Percent25,
        Percent30,
        Percent40,
        Percent50,
        Percent60,
        Percent70,
        Percent75,
        Percent80,
        Percent90,
        HorizontalStripe,
        VerticalStripe,
        ReverseDiagonalStripe,
        DiagonalStripe,
        HorizontalCross,
        DiagonalCross,
        ThinHorizontalStripe,
        ThinVerticalStripe,
        ThinReverseDiagonalStripe,
        ThinDiagonalStripe,
        ThinHorizontalCross,
        ThinDiagonalCross,
    ];
    Some(match value {
        0x25 => Percent12,
        0x26 => Percent15,
        0x2b => Percent35,
        0x2c => Percent37,
        0x2e => Percent45,
        0x31 => Percent55,
        0x33 => Percent62,
        0x34 => Percent65,
        0x39 => Percent85,
        0x3a => Percent87,
        0x3c => Percent95,
        0xffff => ShadingPattern::None,
        _ => *PATTERNS.get(usize::from(value))?,
    })
}

const NIL: Shading = Shading { pattern: ShadingPattern::None, foreground: None, background: None };

pub(crate) fn indexed(operand: &[u8]) -> Option<Shading> {
    let word = u16::from_le_bytes(operand.try_into().ok()?);
    if word == u16::MAX {
        return Some(NIL);
    }
    let color = |index| if index == 0 { Some(None) } else { Some(Some(palette(index)?)) };
    Some(Shading { pattern: pattern(word >> 10)?, foreground: color((word & 31) as u8)?, background: color(((word >> 5) & 31) as u8)? })
}

pub(crate) fn direct(operand: &[u8]) -> Option<Shading> {
    let [r1, g1, b1, auto1, r2, g2, b2, auto2, lo, hi] = *operand else { return None };
    if [lo, hi] == [255; 2] {
        return Some(NIL);
    }
    let color = |r, g, b, tag| match tag {
        0 => Some(Some(Rgb(r, g, b))),
        255 => Some(None),
        _ => None,
    };
    Some(Shading { pattern: pattern(u16::from_le_bytes([lo, hi]))?, foreground: color(r1, g1, b1, auto1)?, background: color(r2, g2, b2, auto2)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_automatic_and_explicit_colors_without_losing_patterns() {
        let stripe = indexed(&((14u16 << 10) | (6 << 5)).to_le_bytes()).unwrap();
        assert_eq!(stripe.pattern, ShadingPattern::HorizontalStripe);
        assert_eq!(stripe.foreground, None);
        assert_eq!(stripe.background, Some(Rgb(255, 0, 0)));
        assert_eq!(direct(&[255; 10]), Some(NIL));
        assert_eq!(indexed(&[255; 2]), Some(NIL));
        assert!(direct(&[0; 9]).is_none());
        assert!(indexed(&[0; 3]).is_none());
    }
}
