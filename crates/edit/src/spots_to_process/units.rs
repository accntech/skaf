//! A page and its annotations' appearances are converted whole or not at all: their streams share
//! colour state, so converting part of them would leave operators in a space that is gone.
//!
//! A unit with any doubt (a stream that can't be read or followed, or a Type 3 glyph that may set
//! colours in a converted space) is refused when it would change anything. A stream drawn by more
//! than one unit is converted only when every unit drawing it gives it the same rewrite and none
//! of them is refused; otherwise all of them are refused, until no more are.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft_pdf::cos::ObjRef;

use super::SpotsConverted;

/// A stream's new decoded bytes, shared by every unit that gives the same ones, and how many
/// colour operators they rewrite.
pub(super) type Rewrite = (Arc<Vec<u8>>, usize);

/// One page and its annotations' appearances, as walked.
#[derive(Default)]
pub(super) struct Unit {
    pub(super) page: Option<ObjRef>,
    /// Each stream walked and its rewrite (`None`: unchanged).
    pub(super) streams: BTreeMap<ObjRef, Option<Rewrite>>,
    /// Why converting this unit would be unsafe, should it change anything.
    pub(super) doubts: Vec<(Option<ObjRef>, String)>,
    /// Streams whose content paints lose their overprint if the unit is converted.
    pub(super) overprinted: Vec<ObjRef>,
    /// Streams the unit may draw but did not walk (too deep, too many, unreadable): no rewrite of
    /// them agrees with it.
    pub(super) unresolved: BTreeSet<ObjRef>,
    /// The unit may draw more streams than could be listed, so it may draw any of them.
    pub(super) unbounded: bool,
    /// The conversions its rewrites use.
    pub(super) uses: BTreeSet<usize>,
}

impl Unit {
    fn changes(&self) -> bool {
        self.streams.values().any(Option::is_some)
    }
}

/// The rewrites of every unit that converts, and the refusals of the rest; the conversions the
/// kept rewrites use are added to `used`.
pub(super) fn settle(units: Vec<Unit>, used: &mut BTreeSet<usize>, report: &mut SpotsConverted) -> BTreeMap<ObjRef, Rewrite> {
    const UNFOLLOWED: &str = "a stream it draws may also be drawn through content that could not be followed, so none of its page was converted";
    const DISAGREE: &str = "a stream it draws is drawn elsewhere under different colour states, so none of its page was converted";
    const SHARED: &str = "a stream it draws is also drawn by a page that could not be converted, so none of its page was converted";
    const UNBOUNDED: &str =
        "a page draws more forms or patterns than can be followed, so it may draw one this page converts; none of its page was converted";

    let unknown_users = units.iter().any(|unit| unit.unbounded);
    let mut rejected = vec![false; units.len()];
    let mut streams: BTreeMap<ObjRef, Vec<usize>> = BTreeMap::new();
    for (index, unit) in units.iter().enumerate() {
        if unit.changes() {
            for (location, reason) in &unit.doubts {
                report.refuse(*location, b"", format!("{reason}, so none of its page was converted"));
            }
            rejected[index] = !unit.doubts.is_empty();
        }
        for &stream in unit.streams.keys() {
            streams.entry(stream).or_default().push(index);
        }
        for &stream in &unit.unresolved {
            if !unit.streams.contains_key(&stream) {
                streams.entry(stream).or_default().push(index);
            }
        }
    }
    if unknown_users {
        for (index, unit) in units.iter().enumerate() {
            if !rejected[index] && !unit.unbounded && unit.changes() {
                report.refuse(unit.page, b"", UNBOUNDED.into());
                rejected[index] = true;
            }
        }
    }
    // Compare each proposed byte sequence once, before propagating rejection along shared streams.
    let mut pending = BTreeSet::new();
    let mut dependents = vec![Vec::new(); units.len()];
    let mut reasons = BTreeMap::new();
    for (&stream, owners) in &streams {
        let Some(proposal) = owners.iter().find_map(|&i| units[i].streams.get(&stream)?.as_ref()) else { continue };
        let reason = if owners.iter().any(|&i| units[i].unresolved.contains(&stream)) {
            Some(UNFOLLOWED)
        } else if owners.iter().any(|&i| units[i].streams.get(&stream).and_then(Option::as_ref) != Some(proposal)) {
            Some(DISAGREE)
        } else {
            None
        };
        if reason.is_some() || owners.iter().any(|&i| rejected[i]) {
            pending.insert((0usize, stream));
        }
        reasons.insert(stream, reason.unwrap_or(SHARED));
        for &i in owners {
            dependents[i].push(stream);
        }
    }
    let mut settled = BTreeSet::new();
    while let Some((pass, stream)) = pending.pop_first() {
        if !settled.insert(stream) {
            continue;
        }
        for &index in &streams[&stream] {
            if std::mem::replace(&mut rejected[index], true) {
                continue;
            }
            report.refuse(units[index].page, b"", reasons[&stream].into());
            for &other in &dependents[index] {
                if !settled.contains(&other) {
                    pending.insert((pass + usize::from(other < stream), other));
                }
            }
        }
    }
    let mut rewrites = BTreeMap::new();
    for (unit, reject) in units.into_iter().zip(rejected) {
        if reject {
            continue;
        }
        used.extend(unit.uses);
        unit.overprinted.into_iter().for_each(|stream| report.overprinted(stream));
        for (stream, rewrite) in unit.streams {
            if let Some(proposal) = rewrite {
                rewrites.entry(stream).or_insert(proposal);
            }
        }
    }
    rewrites
}
