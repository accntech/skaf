//! RTF uses the flowing word-processing layout and reports any image omissions.
use crate::{Page, as_word};
pub fn rtf(pages: &[Page]) -> String {
    rtf_with_title_checked(pages, "").0
}
pub fn rtf_with_title(pages: &[Page], title: &str) -> String {
    rtf_with_title_checked(pages, title).0
}
pub fn rtf_with_title_checked(pages: &[Page], title: &str) -> (String, Vec<usize>) {
    let metadata = as_word::Meta { title, font: "Helvetica", language: None };
    let (document, dropped) = as_word::flow_doc(pages, &metadata);
    let data = skaf_docs_rtf::doc::export_with_generator(&document, "Skaf");
    (data, dropped)
}
