//! Prepare bounded redaction appearances before the document is changed.

use std::io::{Cursor, Write};

use baya_pdf_annot::OverlayFont;
use baya_pdf_fonts::{Std14, literal, win_ansi};

use super::{Mark, RedactError};

/// Shared by every selected page, including fills, text and PDF operators.
pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;

struct Output<'a> {
    bytes: Vec<u8>,
    remaining: &'a mut usize,
}

impl Output<'_> {
    fn push(&mut self, bytes: &[u8]) -> Result<(), RedactError> {
        let left = self.remaining.checked_sub(bytes.len()).ok_or(RedactError::OverlayLimit)?;
        self.bytes.try_reserve(bytes.len()).map_err(|_| RedactError::OverlayLimit)?;
        self.bytes.extend_from_slice(bytes);
        *self.remaining = left;
        Ok(())
    }

    fn numbers(&mut self, values: &[f64], operator: &[u8]) -> Result<(), RedactError> {
        let mut digits = [0; 320];
        for &value in values {
            if !value.is_finite() {
                return Err(RedactError::OverlayLimit);
            }
            let mut line = Cursor::new(&mut digits[..]);
            write!(line, "{value:.3}").map_err(|_| RedactError::OverlayLimit)?;
            let length = line.position() as usize;
            let end = digits[..length].iter().rposition(|&character| character != b'0').ok_or(RedactError::OverlayLimit)?;
            let length = end + usize::from(digits[end] != b'.');
            self.push(&digits[..length])?;
            self.push(b" ")?;
        }
        self.push(operator)
    }
}

struct Label {
    resource: &'static [u8],
    unit_width: f64,
    space_width: f64,
    literal: Vec<u8>,
}

impl Label {
    fn new(text: &str, font: OverlayFont) -> Self {
        let (resource, face): (&[u8], _) = match font {
            OverlayFont::Helvetica => (b"/PCHelv ", Std14::Helvetica),
            OverlayFont::Times => (b"/PCTimes ", Std14::TimesRoman),
            OverlayFont::Courier => (b"/PCCour ", Std14::Courier),
        };
        let encoded = win_ansi(text);
        let unit_width = encoded.iter().map(|&glyph| face.width(glyph)).sum();
        Self { resource, unit_width, space_width: face.width(b' '), literal: literal(&encoded) }
    }

    fn repeating(&self, across: f64, down: f64, text_len: usize, remaining: usize) -> Result<(usize, usize), RedactError> {
        if !across.is_finite() || !down.is_finite() || across > remaining as f64 || down > remaining as f64 {
            return Err(RedactError::OverlayLimit);
        }
        let columns = across as usize;
        let rows = down as usize;
        let repeated_text = (text_len + 1).checked_mul(columns).and_then(|n| n.checked_sub(1)).ok_or(RedactError::OverlayLimit)?;
        if repeated_text > remaining {
            return Err(RedactError::OverlayLimit);
        }
        Ok((columns, rows))
    }

    fn emit_text(&self, mark: &Mark, rect: [f64; 4], output: &mut Output<'_>) -> Result<(), RedactError> {
        let [left, bottom, right, top] = rect;
        let width = right - left;
        let height = top - bottom;
        let look = &mark.look;
        let mut size = if look.size > 0.0 { look.size } else { (height * 0.7).min(12.0) };
        let advance = self.unit_width * size / 1000.0;
        if look.size <= 0.0 && advance > width - 2.0 && advance > 0.0 {
            size *= (width - 2.0).max(0.0) / advance;
        }
        if size < 2.0 {
            return Ok(());
        }
        let (across, down) = if look.repeat {
            let step = ((self.unit_width + self.space_width) * size / 1000.0).max(0.01);
            let columns = ((width - 2.0) / step).floor().max(1.0);
            let rows = (height / (size * 1.2)).floor().max(1.0);
            self.repeating(columns, rows, mark.overlay.len(), *output.remaining)?
        } else {
            (1, 1)
        };
        let row_width = (across as f64 * self.unit_width + (across - 1) as f64 * self.space_width) * size / 1000.0;
        let mut y = bottom + (height + down as f64 * size * 1.2) / 2.0 - size * 0.95;
        let x = match look.align {
            0 => left + 1.0,
            2 => right - 1.0 - row_width,
            _ => left + (width - row_width) / 2.0,
        };
        if !row_width.is_finite() || !x.is_finite() || !y.is_finite() {
            return Err(RedactError::OverlayLimit);
        }

        let part = &self.literal[1..self.literal.len() - 1];
        let literal_bytes =
            part.len().checked_add(1).and_then(|n| n.checked_mul(across)).and_then(|n| n.checked_add(1)).ok_or(RedactError::OverlayLimit)?;
        if literal_bytes.checked_add(4).and_then(|n| n.checked_mul(down)).is_none_or(|n| n > *output.remaining) {
            return Err(RedactError::OverlayLimit);
        }
        let mut line = Vec::new();
        let text = if across == 1 {
            self.literal.as_slice()
        } else {
            line.try_reserve_exact(literal_bytes).map_err(|_| RedactError::OverlayLimit)?;
            line.push(b'(');
            for i in 0..across {
                if i != 0 {
                    line.push(b' ');
                }
                line.extend_from_slice(part);
            }
            line.push(b')');
            &line
        };
        output.push(b"q ")?;
        output.numbers(&[left, bottom, width, height], b"re W n BT ")?;
        output.numbers(&look.color.map(|component| component.clamp(0.0, 1.0)), b"rg ")?;
        output.push(self.resource)?;
        output.numbers(&[size], b"Tf ")?;
        for _ in 0..down {
            output.push(b"1 0 0 1 ")?;
            output.numbers(&[x, y], b"Tm ")?;
            output.push(text)?;
            output.push(b" Tj ")?;
            y -= size * 1.2;
        }
        output.push(b"ET Q\n")
    }
}

pub(super) fn content(marks: &[&Mark], remaining: &mut usize) -> Result<Vec<u8>, RedactError> {
    let mut output = Output { bytes: Vec::new(), remaining };
    for mark in marks {
        let Some(fill) = mark.fill else { continue };
        output.push(b"q ")?;
        output.numbers(&fill, b"rg\n")?;
        for &[left, bottom, right, top] in &mark.rects {
            output.numbers(&[left, bottom, right - left, top - bottom], b"re f\n")?;
        }
        output.push(b"Q\n")?;
        if mark.overlay.is_empty() {
            continue;
        }
        if mark.overlay.len() > *output.remaining || !mark.look.size.is_finite() || mark.look.color.iter().any(|component| !component.is_finite()) {
            return Err(RedactError::OverlayLimit);
        }
        let label = Label::new(&mark.overlay, mark.look.font);
        for &rect in &mark.rects {
            label.emit_text(mark, rect, &mut output)?;
        }
    }
    Ok(output.bytes)
}
