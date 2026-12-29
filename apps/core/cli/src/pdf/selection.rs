//! Bounded expansion shared by print, extract, split and page edits. Each
//! caller resolves its own page labels, indexing convention and error messages.
pub(crate) fn expand<T, E>(
    spans: impl IntoIterator<Item = Result<(usize, usize), E>>,
    limit: usize,
    mut select: impl FnMut(usize) -> Option<T>,
    too_many: impl Fn() -> E,
) -> Result<Vec<T>, E> {
    let mut remaining = limit;
    let mut pages = Vec::new();
    for pair in spans {
        let (start, end) = pair?;
        let length = start.abs_diff(end).saturating_add(1);
        remaining = remaining.checked_sub(length).ok_or_else(&too_many)?;
        if start <= end {
            pages.extend((start..=end).filter_map(&mut select));
        } else {
            pages.extend((end..=start).rev().filter_map(&mut select));
        }
    }
    Ok(pages)
}
