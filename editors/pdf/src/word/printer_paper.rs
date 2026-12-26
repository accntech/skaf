//! Page size choices from the operating system's print queues.

use skaf_pdf_engine::print::spool::{Paper, printer_papers, printer_queues};

/// Read available media on a background thread. Callers retain the built-in sizes
/// when the printer or its media information is unavailable.
pub(super) fn discover() -> Vec<(String, f32, f32)> {
    let queues = printer_queues();
    let Some(printer) = queues
        .iter()
        .find(|printer| printer.default)
        .or(queues.first())
    else {
        return Vec::new();
    };
    printer_papers(&printer.name)
        .into_iter()
        .filter_map(page_size)
        .collect()
}

fn page_size((name, (width, height)): Paper) -> Option<(String, f32, f32)> {
    let (width, height) = (width as f32, height as f32);
    let name = name.trim();
    if name.is_empty()
        || name.chars().any(char::is_control)
        || [width, height]
            .into_iter()
            .any(|side| !side.is_finite() || side <= 0.)
    {
        return None;
    }
    Some((name.into(), width.min(height), width.max(height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printer_paper_uses_portrait_dimensions_in_points() {
        assert_eq!(
            page_size(("  8.5 × 13  ".into(), (936., 612.))),
            Some(("8.5 × 13".into(), 612., 936.))
        );
    }

    #[test]
    fn printer_paper_rejects_unusable_records() {
        for (name, size) in [
            ("", (72., 144.)),
            ("Bad\nName", (72., 144.)),
            ("Paper", (0., 144.)),
            ("Paper", (72., -1.)),
            ("Paper", (f64::NAN, 144.)),
            ("Paper", (72., f64::MAX)),
        ] {
            assert!(page_size((name.into(), size)).is_none());
        }
    }
}
