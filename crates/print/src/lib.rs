//! Baya PDF sheet layout, print-ready PDF export and system spooler integration.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use craft_pdf::cos::content::Matrix;
use craft_pdf::cos::{DecodeBudget, Dict, Document, ObjRef, Object, SaveOptions, Stream, write_full};

pub mod colour;
mod font_names;
pub mod range;
pub mod spool;
#[cfg(test)]
mod tests;

pub use range::{Subset, position, select_listed, select_pages};

mod error;
mod imposition;
mod settings;
mod sheets;

pub use error::{PrintError, WORDINGS, Words, in_english};
#[cfg(test)]
use imposition::{PAGES_LISTED, appearance, appearance_matrix, decoded_contents, page_form, prints};
pub use imposition::{impose, keep_printed, sheet_pages};
pub use settings::{
    Binding, BookletSubset, Content, Crop, LABEL_PAPER, Layout, MAX_GRID, Orientation, PAPERS, PageOrder, Raster, Settings, SizeMode, booklet_duplex,
    booklet_job_duplex, cups_media, custom_media, driver_needs_grayscale, media_option, paper_media, paper_media_option,
};
#[cfg(test)]
use sheets::text_direction;
pub use sheets::{
    LABEL_MARGIN, MARGIN, MAX_CREEP, Placement, Sheet, add_cups_orientation, cups_orientation, layout, matching_paper, text_reads_up, texts_read_up,
};
pub use spool::{open_printer_preferences, printer_default_paper, printer_paper_info, printer_papers, show_printer_properties};

/// Stable serialized print settings.
pub mod names {
    use super::{Binding, Content, SizeMode, spool::Duplex};

    const DUPLEX: &[(Option<Duplex>, &str)] =
        &[(None, "printer"), (Some(Duplex::Off), "off"), (Some(Duplex::LongEdge), "long-edge"), (Some(Duplex::ShortEdge), "short-edge")];
    const CONTENT: &[(Content, &str)] = &[
        (Content::Document, "document"),
        (Content::DocumentAndMarkups, "document-and-markups"),
        (Content::DocumentAndStamps, "document-and-stamps"),
        (Content::FormFieldsOnly, "form-fields-only"),
    ];
    const MODES: &[(SizeMode, &str)] = &[(SizeMode::Fit, "fit"), (SizeMode::Actual, "actual"), (SizeMode::Shrink, "shrink")];
    const BINDINGS: &[(Binding, &str)] = &[(Binding::Left, "left"), (Binding::Right, "right")];

    fn label<T: PartialEq>(list: &[(T, &'static str)], item: T, default: &'static str) -> &'static str {
        list.iter().find_map(|(value, name)| (*value == item).then_some(*name)).unwrap_or(default)
    }

    fn value<T: Copy>(list: &[(T, &str)], name: &str) -> Option<T> {
        list.iter().find_map(|&(value, spelling)| (spelling == name).then_some(value))
    }

    pub fn duplex(option: Option<Duplex>) -> &'static str {
        label(DUPLEX, option, "printer")
    }

    pub fn parse_duplex(name: &str) -> Option<Option<Duplex>> {
        value(DUPLEX, name)
    }

    pub fn content(option: Content) -> &'static str {
        label(CONTENT, option, "document-and-markups")
    }

    pub fn parse_content(name: &str) -> Option<Content> {
        value(CONTENT, name)
    }

    pub fn size_mode(mode: SizeMode) -> &'static str {
        label(MODES, mode, "custom")
    }

    pub fn parse_size_mode(name: &str, scale: f64) -> Option<SizeMode> {
        if name == "custom" { Some(SizeMode::Custom(scale)) } else { value(MODES, name) }
    }

    pub fn binding(which: Binding) -> &'static str {
        label(BINDINGS, which, "left")
    }

    pub fn parse_binding(name: &str) -> Option<Binding> {
        value(BINDINGS, name)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_choice_round_trips_through_its_name_and_unknown_names_are_none() {
            for d in [None, Some(Duplex::Off), Some(Duplex::LongEdge), Some(Duplex::ShortEdge)] {
                assert_eq!(parse_duplex(duplex(d)), Some(d));
            }
            for c in [Content::Document, Content::DocumentAndMarkups, Content::DocumentAndStamps, Content::FormFieldsOnly] {
                assert_eq!(parse_content(content(c)), Some(c));
            }
            for m in [SizeMode::Fit, SizeMode::Actual, SizeMode::Shrink, SizeMode::Custom(62.5)] {
                assert_eq!(parse_size_mode(size_mode(m), 62.5), Some(m));
            }
            for b in [Binding::Left, Binding::Right] {
                assert_eq!(parse_binding(binding(b)), Some(b));
            }
            assert_eq!(parse_binding("Right"), None);
            assert_eq!(parse_duplex("Long-Edge"), None);
            assert_eq!(parse_content(""), None);
            assert_eq!(parse_size_mode("fit-to-page", 100.0), None);
        }
    }
}
