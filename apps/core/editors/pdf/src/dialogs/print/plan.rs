//! Use page labels from the PDF or Docs preview with the shared print planner.

use skaf_pdf_engine::{
    print::{PrintError, Subset},
    render::PageInfo,
};

pub(super) use desktop_shell::print::plan::{
    Field, LayoutInput, PageSelection, Plan, PlanError, Request, SCALE_RANGE,
};

fn labels(pages: &[PageInfo]) -> Vec<String> {
    pages.iter().map(|page| page.label.clone()).collect()
}

pub(super) fn range_pages(
    pages: &[PageInfo],
    range: &str,
    subset: Subset,
    reverse: bool,
) -> Result<Vec<usize>, PrintError> {
    desktop_shell::print::plan::range_pages(pages.len(), &labels(pages), range, subset, reverse)
}

pub(super) fn plan(request: Request<'_>, pages: &[PageInfo]) -> Result<Plan, PlanError> {
    let page_labels = if matches!(request.selection, PageSelection::Range(_)) {
        labels(pages)
    } else {
        Vec::new()
    };
    desktop_shell::print::plan::plan(request, pages.len(), &page_labels)
}
