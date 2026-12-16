//! Baya PDF image optimization, document cleanup and stream recompression.
//!
//! Run on a working document and publish only a successful result. Cancellation
//! and malformed input can stop a pass after earlier objects have changed.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
mod audit;
mod external_refs;
mod form_actions;
pub mod fragments;
mod images;
mod links;
mod pool;
mod predict;
mod samples;
mod settings;
mod streams;
mod tiles;
mod unused;
pub use audit::{SpaceCategory, SpaceUse, audit_space};
use craft_pdf::cos::{CryptMethod, Dict, Document, ImageBudget, ObjRef, Object};
pub use images::{ImageMeasurement, ImageTarget, effective_resolutions, image_measurements, recolour_image};
pub use pool::give_way_to_other_programs;
pub use predict::FlatePredictor;
pub use samples::{NotDecoded, Samples, decode_samples, encode_samples};
pub use settings::*;
pub(crate) use streams::stored_len;
pub use tiles::{DOWNSAMPLED_ABOVE, TileReport, tile_large_images};
#[cfg(test)]
use {
    craft_pdf::{
        cos::Stream,
        filters::{Filter, Params},
    },
    streams::{LZW_REWRITE_WORK, lzw_to_flate},
};

#[derive(thiserror::Error, Debug)]
pub enum OptimizeError {
    #[error("the document has no page tree")]
    NoPages,
    #[error("form action traversal limit reached at object {0}")]
    ActionLimit(ObjRef),
    #[error("PDF {chosen} cannot represent this encryption, which requires PDF {required} or newer")]
    IncompatibleEncryption { required: &'static str, chosen: &'static str },
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
    #[error("external action or bookmark limit reached at object {0}")]
    ExternalRefLimit(ObjRef),
    #[error("the optimization was cancelled")]
    Cancelled,
}
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Stage {
    Reading { done: usize, total: usize },
    Images { done: usize, total: usize },
    Fragments,
    CleanUp,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub merged_images: usize,
    pub fragments_merged: usize,
    pub images: usize,
    pub images_resampled: usize,
    pub images_recompressed: usize,
    pub images_refused: usize,
    pub image_bytes_before: usize,
    pub image_bytes_after: usize,
    pub images_predicted: usize,
    pub thumbnails: usize,
    pub alternate_images: usize,
    pub tags_removed: bool,
    pub search_indexes: usize,
    pub print_settings: usize,
    pub form_actions: usize,
    pub streams_compressed: usize,
    pub lzw_streams: usize,
    pub invalid_links: usize,
    pub invalid_bookmarks: usize,
    pub unreferenced_dests: usize,
    pub external_links: usize,
    pub external_bookmarks: usize,
    pub unused_xobjects: usize,
}

fn check_output(doc: &Document, compatibility: Compatibility) -> Result<(), OptimizeError> {
    let (Some(chosen), Some(handler)) = (compatibility.version(), doc.output_handler()) else { return Ok(()) };
    let security = handler.dict();
    let uses = |algorithm| security.crypt_filters.iter().any(|(_, method)| *method == algorithm);
    let required = match security.v {
        _ if security.v >= 5 || uses(CryptMethod::Aes256) => "1.7",
        4 if uses(CryptMethod::Aes128) => "1.6",
        4 => "1.5",
        _ => return Ok(()),
    };
    if required > chosen {
        return Err(OptimizeError::IncompatibleEncryption { required, chosen });
    }
    Ok(())
}
pub fn optimize(doc: &mut Document, settings: &Settings) -> Result<Report, OptimizeError> {
    optimize_with_progress(doc, settings, &mut |_| true)
}
pub fn optimize_with_progress(doc: &mut Document, settings: &Settings, progress: &mut dyn FnMut(Stage) -> bool) -> Result<Report, OptimizeError> {
    check_output(doc, settings.compatibility)?;
    let pages = baya_pdf_annot::page_refs(doc).map_err(|_| OptimizeError::NoPages)?;
    let mut report = Report::default();
    let mut budget = ImageBudget::new(doc);
    if settings.merge_fragments {
        fragments::run(doc, &pages, &mut report, progress, &mut budget)?;
    }
    images::run(doc, &pages, settings, &mut report, progress, &mut budget)?;
    if !progress(Stage::CleanUp) {
        return Err(OptimizeError::Cancelled);
    }
    report.unused_xobjects = unused::remove_unused(doc, &pages, progress)?;
    clean_catalog(doc, settings, &mut report)?;
    if settings.discard_thumbnails || report.tags_removed {
        for &page in &pages {
            let object = doc.get(page);
            let Some(attrs) = object.as_dict() else { continue };
            let thumbnail = settings.discard_thumbnails && attrs.contains(b"Thumb");
            let tags = report.tags_removed && attrs.contains(b"StructParents");
            if thumbnail || tags {
                doc.update_dict(page, |d| {
                    if thumbnail {
                        d.remove(b"Thumb");
                    }
                    if tags {
                        d.remove(b"StructParents");
                    }
                })?;
                report.thumbnails += usize::from(thumbnail);
            }
        }
    }
    if settings.discard_form_actions {
        report.form_actions = form_actions::discard(doc)?;
    }
    if settings.remove_invalid_links {
        (report.invalid_links, report.invalid_bookmarks) = links::remove_invalid(doc, &pages)?;
    }
    if settings.discard_external_refs {
        (report.external_links, report.external_bookmarks) = external_refs::discard(doc, &pages)?;
    }
    if settings.remove_unreferenced_dests {
        report.unreferenced_dests = links::remove_unreferenced_dests(doc)?;
    }
    streams::rewrite(doc, settings, &mut budget, &mut report, progress)?;
    Ok(report)
}
fn clean_catalog(doc: &mut Document, settings: &Settings, report: &mut Report) -> Result<(), OptimizeError> {
    let version = settings.compatibility.version();
    if let Some(target) = version {
        doc.set_version(target);
    }
    let Some(root) = doc.root() else { return Ok(()) };
    let catalog = doc.get(root);
    let Some(entries) = catalog.as_dict() else { return Ok(()) };
    let override_version = version.is_some() && entries.contains(b"Version");
    report.tags_removed = settings.discard_tags && entries.contains(b"StructTreeRoot");
    if override_version || report.tags_removed {
        doc.update_dict(root, |d| {
            if override_version {
                d.remove(b"Version");
            }
            if report.tags_removed {
                d.remove(b"MarkInfo");
                d.remove(b"StructTreeRoot");
            }
        })?;
    }
    if settings.discard_search_index {
        report.search_indexes = prune(doc, root, entries, "PieceInfo", true, |key| key.windows(5).any(|chunk| chunk.eq_ignore_ascii_case(b"index")))?;
    }
    if settings.discard_print_settings {
        report.print_settings = prune(doc, root, entries, "ViewerPreferences", false, |key| {
            matches!(key, b"PrintArea" | b"PrintClip" | b"PrintScaling" | b"Duplex" | b"PickTrayByPDFSize" | b"NumCopies" | b"PrintPageRange")
        })?;
    }
    Ok(())
}
/// Copy shared catalog entries before pruning, preserving unrelated owners.
fn prune(
    doc: &mut Document,
    root: ObjRef,
    catalog: &Dict,
    field: &str,
    omit_empty: bool,
    reject: impl Fn(&[u8]) -> bool,
) -> Result<usize, OptimizeError> {
    let Some(value) = catalog.get(field.as_bytes()) else { return Ok(0) };
    let resolved = doc.resolve(value);
    let Some(items) = resolved.as_dict() else { return Ok(0) };
    let keys: Vec<_> = items.iter().filter_map(|(name, _)| reject(name).then_some(name)).collect();
    if keys.is_empty() {
        return Ok(0);
    }
    let mut kept = items.clone();
    for key in &keys {
        kept.remove(key);
    }
    let replacement = if omit_empty && kept.is_empty() {
        None
    } else if matches!(value, Object::Ref(_)) {
        Some(Object::Ref(doc.add(Object::Dict(kept))))
    } else {
        Some(Object::Dict(kept))
    };
    doc.update_dict(root, |d| {
        if let Some(obj) = replacement {
            d.set(field.as_bytes().to_vec(), obj);
        } else {
            d.remove(field.as_bytes());
        }
    })?;
    Ok(keys.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lzw_rewrite_preserves_later_filters_and_rejects_encrypted_chains() {
        let plain = b"repeatable input\n".repeat(20);
        let inner = craft_pdf::filters::encode(&Filter::Flate, &Params::default(), &plain).unwrap();
        let outer = craft_pdf::filters::encode(&Filter::Lzw, &Params::default(), &inner).unwrap();
        let mut dict = Dict::new();
        dict.set("Filter", Object::Array(vec![Object::name("LZWDecode"), Object::name("FlateDecode")]));
        let mut input = Stream::from_raw(dict, outer);
        let mut budget = ImageBudget::with_work(1 << 20);
        let output = lzw_to_flate(&input, 1024, &mut budget).unwrap();
        assert_eq!(output.decoded_strict().unwrap(), plain);
        assert_eq!(output.filters().len(), 2);
        let left = budget.work_left();
        input.dict.set("Filter", Object::Array(vec![Object::name("LZWDecode"), Object::name("Crypt")]));
        assert!(lzw_to_flate(&input, 1024, &mut budget).is_none());
        assert_eq!(budget.work_left(), left);
    }

    #[test]
    fn an_lzw_stream_that_decodes_past_the_limit_is_left_as_it_is() {
        let data = b"0 0 m 612 792 l S\n".repeat(64);
        let raw = craft_pdf::filters::encode(&Filter::Lzw, &Params::default(), &data).unwrap();
        let mut dict = Dict::new();
        dict.set(b"Filter".to_vec(), Object::name("LZWDecode"));
        let s = Stream::from_raw(dict, raw);
        let mut budget = ImageBudget::with_work(u64::MAX);
        assert!(lzw_to_flate(&s, data.len() - 1, &mut budget).is_none());
        let converted = lzw_to_flate(&s, data.len(), &mut budget).unwrap();
        assert_eq!(converted.decoded_strict().unwrap(), data);
    }

    /// Rewriting a stream spends the run's allowance: reading it, decoding it, and storing and
    /// checking what it decoded. One the allowance can't pay for stays LZW, and ends the rewriting.
    #[test]
    fn lzw_streams_spend_the_runs_allowance() {
        let data = b"0 0 m 612 792 l S\n".repeat(64);
        let raw = craft_pdf::filters::encode(&Filter::Lzw, &Params::default(), &data).unwrap();
        let mut dict = Dict::new();
        dict.set(b"Filter".to_vec(), Object::name("LZWDecode"));
        let s = Stream::from_raw(dict, raw);
        let cost = (s.raw.len() + data.len()) as u64 + data.len() as u64 * LZW_REWRITE_WORK;
        let mut budget = ImageBudget::with_work(cost + 7);
        assert!(lzw_to_flate(&s, data.len(), &mut budget).is_some());
        assert_eq!(budget.work_left(), 7);
        let mut budget = ImageBudget::with_work(cost);
        assert!(lzw_to_flate(&s, data.len(), &mut budget).is_some(), "exactly enough");
        assert_eq!(budget.work_left(), 0);
        let mut budget = ImageBudget::with_work(cost - 1);
        assert!(lzw_to_flate(&s, data.len(), &mut budget).is_none(), "a step short");
        assert_eq!(budget.work_left(), 0, "and the next stream isn't read");
        assert!(lzw_to_flate(&s, data.len(), &mut budget).is_none());
    }
}
