//! The calculation order (`/CO`, ISO 32000-2 §12.7.3): the calculated fields in the order they
//! recalculate, the fields each one's formula reads, and what is wrong with that order.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use craft_pdf::cos::{Document, ObjRef, Object};

use crate::{Field, FormError, fields};

/// At most this many reads between calculated fields are checked. A group name stands for every
/// field under it, so a form could otherwise make a check build billions of them.
const MAX_LINKS: usize = 1 << 20;

/// A calculated field, at its place in the calculation order.
#[derive(Clone, Debug, PartialEq)]
pub struct CalculatedField {
    /// The field's full name.
    pub name: String,
    /// The field object. Two calculated fields can share a name in a malformed form; this tells
    /// them apart.
    pub obj: ObjRef,
    /// The fields its formula reads, each once, as the formula names them: a name also stands for
    /// the fields under it. A script's names built at run time (`getField("row" + i)`) aren't here.
    pub reads: Vec<String>,
    /// `/CO` lists it. A field it leaves out calculates after the listed ones.
    pub listed: bool,
    /// What is wrong with its formula or its place in the order.
    pub issues: Vec<CalculationIssue>,
}

/// Something wrong with a calculated field's formula or its place in the calculation order.
#[derive(Clone, Debug, PartialEq)]
pub enum CalculationIssue {
    /// It reads `field`, which the form doesn't have (a field deleted, renamed outside Skaf,
    /// or mistyped), so the formula gets no value there.
    MissingField { field: String },
    /// It reads `field`, which calculates after it, so it uses that field's previous value.
    RunsTooEarly { field: String },
    /// Its formula reads its own result: it reads `fields`, which read it back (itself, when it
    /// reads itself directly). No order is right for a loop: one of the formulas has to change.
    Cycle { fields: Vec<String> },
    /// `/CO` leaves it out. Skaf calculates it after the listed fields, but other PDF viewers
    /// may not calculate it at all.
    NotInOrder,
    /// Its script also reads fields by names it builds at run time (`getField("row" + i)`). Those
    /// aren't in `reads`, so the order isn't checked against them.
    BuiltNames,
}

/// A form's calculation order and what is wrong with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CalculationOrder {
    /// The calculated fields in the order [`crate::recalculate`] runs them: as `/CO` lists them,
    /// then the ones it leaves out, in field order.
    pub fields: Vec<CalculatedField>,
    /// `/CO` entries that calculate nothing: a field without a calculation, a second entry for a
    /// field, or an object that isn't a field (written as `12 0 R`).
    pub extra: Vec<String>,
    /// Fix order's order, as indexes into `fields`.
    fixed: Vec<usize>,
}

impl CalculationOrder {
    /// The names in the order Fix order writes: each field after the calculated fields it reads,
    /// keeping the current order wherever that allows. Reads within a loop are left as they are.
    pub fn fixed(&self) -> Vec<String> {
        self.fixed.iter().filter_map(|&i| self.fields.get(i)).map(|f| f.name.clone()).collect()
    }

    /// Whether Fix order changes anything: a field moves, joins `/CO`, or an extra entry goes.
    pub fn fixable(&self) -> bool {
        if !self.extra.is_empty() || self.fields.iter().any(|field| !field.listed) {
            return true;
        }
        let in_place = self.fixed.iter().copied().zip(0..).take_while(|(source, dest)| source == dest).count();
        in_place != self.fixed.len()
    }
}

/// Whether a field has a calculation: a Calculate tab formula or a custom Calculate script.
pub(crate) fn is_calculated(f: &Field) -> bool {
    f.actions.calculate != crate::af::Calculate::None || f.actions.scripts.calculate.is_some()
}

/// The entries of `/CO`, as written.
pub(crate) fn co_entries(doc: &Document) -> Vec<Object> {
    co_array(doc).as_deref().and_then(Object::as_array).cloned().unwrap_or_default()
}

fn co_array(doc: &Document) -> Option<std::sync::Arc<Object>> {
    let object = crate::read::acroform_object(doc)?;
    object.as_dict()?.get(b"CO").map(|raw| doc.resolve(raw))
}

/// Keep `/CO` in step with whether field `obj` calculates: a field that gets a calculation joins
/// the end of the order, one that loses it leaves, and one whose calculation changes keeps its
/// place, so editing a formula doesn't undo an order set by hand.
pub(crate) fn keep_listed(doc: &mut Document, field: ObjRef, calculates: bool) -> Result<(), FormError> {
    let stored = co_array(doc);
    let entries = stored.as_deref().and_then(Object::as_array).map_or(&[][..], Vec::as_slice);
    let is_field = |entry: &Object| entry.as_ref() == Some(field);
    if calculates == entries.iter().any(is_field) {
        return Ok(());
    }
    let mut order: Vec<_> = entries.iter().filter(|entry| !is_field(entry)).cloned().collect();
    if calculates {
        order.push(Object::Ref(field));
    }
    write_co(doc, order)
}

/// Write `/CO` (none when `co` is empty), creating the form if needed.
fn write_co(doc: &mut Document, co: Vec<Object>) -> Result<(), FormError> {
    let af_ref = crate::author::ensure_form(doc)?;
    doc.update_dict(af_ref, |d| {
        if co.is_empty() {
            d.remove(b"CO");
        } else {
            d.set(b"CO".to_vec(), Object::Array(co));
        }
    })?;
    Ok(())
}

/// The calculated fields in the order they recalculate, as indexes into `fields` paired with
/// whether `/CO` lists them, and the `/CO` entries that calculate nothing.
pub(crate) fn run_order(doc: &Document, fields: &[Field]) -> (Vec<(usize, bool)>, Vec<String>) {
    let mut by_obj = HashMap::with_capacity(fields.len());
    for (index, field) in fields.iter().enumerate() {
        by_obj.entry(field.obj).or_insert(index);
    }
    let mut visited = vec![false; fields.len()];
    let mut run = Vec::new();
    let mut extra = Vec::new();
    for entry in co_entries(doc) {
        if let Some(&index) = entry.as_ref().and_then(|reference| by_obj.get(&reference)) {
            let field = &fields[index];
            if !visited[index] && is_calculated(field) {
                visited[index] = true;
                run.push((index, true));
            } else {
                extra.push(field.name.clone());
            }
        } else {
            extra.push(entry.as_ref().map_or_else(|| "not a reference".to_owned(), |reference| reference.to_string()));
        }
    }
    for (index, field) in fields.iter().enumerate() {
        if !visited[index] && is_calculated(field) {
            run.push((index, false));
        }
    }
    (run, extra)
}

#[cfg(test)]
thread_local! {
    /// Read names compared while merging a field's reads.
    pub(crate) static NAMES_COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The form's calculation order (`fields` as [`fields`] reads them), with each calculated field's
/// reads and issues, and Fix order's order.
pub fn calculation_order(doc: &Document, fields: &[Field]) -> CalculationOrder {
    let (run, extra) = run_order(doc, fields);
    let mut dependencies = Vec::with_capacity(run.len());
    let mut runtime = Vec::with_capacity(run.len());
    for &(index, _) in &run {
        let field = &fields[index];
        let mut names = field.actions.calculate.reads();
        let mut dynamic = false;
        if let Some(script) = &field.actions.scripts.calculate {
            let (extra_names, built) = crate::af::script_dependencies(script);
            let known: HashSet<_> = names.iter().map(String::as_str).collect();
            let mut append = Vec::new();
            for name in extra_names {
                #[cfg(test)]
                NAMES_COMPARED.with(|n| n.set(n.get() + 1));
                if !known.contains(name.as_str()) {
                    append.push(name);
                }
            }
            names.extend(append);
            dynamic = built;
        }
        dependencies.push(names);
        runtime.push(dynamic);
    }
    let graph = links(run.iter().map(|&(index, _)| fields[index].name.as_str()), &dependencies);
    let groups = components(&graph);
    let fixed = fixed_order(&graph, &groups);
    let mut names: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
    names.sort_unstable();

    let mut calculated = Vec::with_capacity(run.len());
    for (place, ((&(index, listed), reads), dynamic)) in run.iter().zip(dependencies).zip(runtime).enumerate() {
        let field = &fields[index];
        let mut issues = Vec::new();
        for name in &reads {
            if !found(&names, name) {
                issues.push(CalculationIssue::MissingField { field: name.clone() });
            }
        }
        let mut cycle = Vec::new();
        for &dependency in &graph[place] {
            let target = &fields[run[dependency].0];
            if groups[dependency] == groups[place] {
                cycle.push(target.name.clone());
            } else if dependency > place {
                issues.push(CalculationIssue::RunsTooEarly { field: target.name.clone() });
            }
        }
        if !cycle.is_empty() {
            issues.push(CalculationIssue::Cycle { fields: cycle });
        }
        if !listed {
            issues.push(CalculationIssue::NotInOrder);
        }
        if dynamic {
            issues.push(CalculationIssue::BuiltNames);
        }
        calculated.push(CalculatedField { name: field.name.clone(), obj: field.obj, reads, listed, issues });
    }
    CalculationOrder { fields: calculated, extra, fixed }
}

/// Whether a formula's read `name` finds a field in `names` (sorted): the field of that name or a
/// field under it (`row` for `row.1`), as [`links`], [`crate::recalculate`] and the scripts'
/// `getField` look names up. Acrobat's widget names (`price.0`) aren't fields to any of them, so
/// a read of one gets no value and is missing too.
fn found(names: &[&str], name: &str) -> bool {
    if names.binary_search(&name).is_ok() {
        return true;
    }
    let locate = |candidate: &&str| candidate.bytes().cmp(name.bytes().chain(std::iter::once(b'.'))).is_lt();
    let child = names.partition_point(locate);
    names.get(child).and_then(|candidate| candidate.strip_prefix(name)).is_some_and(|rest| rest.starts_with('.'))
}

/// For each calculated field (by its place in `names`), the places of the calculated fields it
/// reads, sorted. A read name finds the field of that name and the fields under it, as
/// [`crate::recalculate`] looks values up.
fn links<'a>(names: impl Iterator<Item = &'a str>, reads: &[Vec<String>]) -> Vec<Vec<usize>> {
    let mut lookup: Vec<_> = names.enumerate().map(|(position, name)| (name, position)).collect();
    lookup.sort_unstable();
    let mut charged = 0;
    let mut last_row = vec![usize::MAX; lookup.len()];
    let mut prefix = String::new();
    let mut graph = Vec::with_capacity(reads.len());
    for (row, names) in reads.iter().enumerate() {
        let mut edges = Vec::new();
        for name in names {
            if charged == MAX_LINKS {
                break;
            }
            prefix.clear();
            prefix.push_str(name);
            prefix.push('.');
            let exact = lookup.partition_point(|(candidate, _)| *candidate < name.as_str());
            let nested = lookup.partition_point(|(candidate, _)| *candidate < prefix.as_str());
            let equal = lookup[exact..].iter().take_while(|(candidate, _)| *candidate == name);
            let under = lookup[nested..].iter().take_while(|(candidate, _)| candidate.starts_with(&prefix));
            for &(_, destination) in equal.chain(under).take(MAX_LINKS - charged) {
                charged += 1;
                // Charge even duplicates, but only allocate space for distinct edges.
                if last_row[destination] != row {
                    last_row[destination] = row;
                    edges.push(destination);
                }
            }
        }
        edges.sort_unstable();
        graph.push(edges);
    }
    graph
}

/// Gabow's path-based SCC algorithm. `open` holds unassigned nodes and `roots` holds
/// candidate roots. A back edge merges candidate roots after the target's discovery time.
fn components(links: &[Vec<usize>]) -> Vec<usize> {
    #[derive(Clone, Copy)]
    enum Visit {
        Unvisited,
        Open(usize),
        Assigned(usize),
    }

    let size = links.len();
    let mut visits = vec![Visit::Unvisited; size];
    let mut open = Vec::new();
    let mut roots = Vec::new();
    let mut stack = Vec::new();
    let mut sequence = 0usize;
    let mut group = 0usize;
    let discover = |node, sequence: &mut usize, visits: &mut [Visit], open: &mut Vec<usize>, roots: &mut Vec<usize>| {
        visits[node] = Visit::Open(*sequence);
        *sequence += 1;
        open.push(node);
        roots.push(node);
    };
    for start in 0..size {
        if !matches!(visits[start], Visit::Unvisited) {
            continue;
        }
        discover(start, &mut sequence, &mut visits, &mut open, &mut roots);
        stack.push((start, links[start].iter()));
        while let Some((node, edges)) = stack.last_mut() {
            if let Some(&target) = edges.next() {
                match visits[target] {
                    Visit::Unvisited => {
                        discover(target, &mut sequence, &mut visits, &mut open, &mut roots);
                        stack.push((target, links[target].iter()));
                    }
                    Visit::Open(index) => {
                        while roots.last().is_some_and(|root| matches!(visits[*root], Visit::Open(order) if order > index)) {
                            roots.pop();
                        }
                    }
                    Visit::Assigned(_) => {}
                }
                continue;
            }
            if roots.last() == Some(node) {
                roots.pop();
                while let Some(member) = open.pop() {
                    visits[member] = Visit::Assigned(group);
                    if member == *node {
                        break;
                    }
                }
                group += 1;
            }
            stack.pop();
        }
    }
    visits
        .into_iter()
        .map(|visit| {
            let Visit::Assigned(group) = visit else { unreachable!("completed graph walk leaves no unassigned nodes") };
            group
        })
        .collect()
}

/// Fix order visits ready fields in their current order. Build the reverse edges in contiguous
/// ranges so a large form does not allocate a separate list for each calculated field.
fn fixed_order(links: &[Vec<usize>], component: &[usize]) -> Vec<usize> {
    let size = links.len();
    let mut waiting = vec![0usize; size];
    let mut offsets = vec![0usize; size + 1];
    let dependencies = || {
        links.iter().enumerate().flat_map(|(reader, dependencies)| {
            dependencies
                .iter()
                .copied()
                .filter(move |&dependency| component[reader] != component[dependency])
                .map(move |dependency| (reader, dependency))
        })
    };
    for (reader, dependency) in dependencies() {
        waiting[reader] += 1;
        offsets[dependency + 1] += 1;
    }
    for index in 1..offsets.len() {
        offsets[index] += offsets[index - 1];
    }
    let mut next = offsets[..size].to_vec();
    let mut readers = vec![0usize; offsets[size]];
    for (reader, dependency) in dependencies() {
        readers[next[dependency]] = reader;
        next[dependency] += 1;
    }

    let mut ready: BinaryHeap<_> = waiting.iter().enumerate().filter_map(|(index, &count)| (count == 0).then_some(Reverse(index))).collect();
    let mut order = Vec::with_capacity(size);
    while let Some(Reverse(node)) = ready.pop() {
        order.push(node);
        for &reader in &readers[offsets[node]..offsets[node + 1]] {
            waiting[reader] -= 1;
            if waiting[reader] == 0 {
                ready.push(Reverse(reader));
            }
        }
    }
    // Defensive fallback for an incomplete graph, preserving the order of any blocked nodes.
    if order.len() != size {
        order.extend(waiting.iter().enumerate().filter_map(|(node, &remaining)| (remaining != 0).then_some(node)));
    }
    order
}

/// Set the calculation order (Acrobat: Set Field Calculation Order): `names` calculate first, in
/// that order, then the calculated fields left out, in their current order. `/CO` is written
/// afresh, so it lists every calculated field once and nothing else.
///
/// Two calculated fields can share a full name in a malformed form, and the order then names
/// both: a repeated name stands for the next of them in the current order, so the current order
/// sets back unchanged.
pub fn set_calculation_order(doc: &mut Document, names: &[String]) -> Result<(), FormError> {
    let form = fields(doc);
    let (order, _) = run_order(doc, &form);
    let mut names_to_positions: HashMap<&str, (usize, Vec<usize>)> = HashMap::with_capacity(order.len());
    for (position, &(index, _)) in order.iter().enumerate() {
        if let Some(field) = form.get(index) {
            names_to_positions.entry(&field.name).or_default().1.push(position);
        }
    }
    let mut used = vec![false; order.len()];
    let mut result = Vec::with_capacity(order.len());
    for name in names {
        let Some((selected, positions)) = names_to_positions.get_mut(name.as_str()) else {
            return Err(if form.iter().any(|field| &field.name == name) {
                FormError::Invalid(format!("{name} has no calculation"))
            } else {
                FormError::NoSuchField(name.clone())
            });
        };
        let position = *positions.get(*selected).ok_or_else(|| FormError::Invalid(format!("{name} is in the order twice")))?;
        *selected += 1;
        used[position] = true;
        result.push(Object::Ref(form[order[position].0].obj));
    }
    for ((index, _), used) in order.into_iter().zip(used) {
        if !used && let Some(field) = form.get(index) {
            result.push(Object::Ref(field.obj));
        }
    }
    write_co(doc, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fix order on `links` (node `k` reads `links[k]`), as places.
    fn fix(links: &[Vec<usize>]) -> Vec<usize> {
        fixed_order(links, &components(links))
    }

    #[test]
    fn loops_are_found_without_recursion() {
        // 0 ↔ 1, 2 reads itself, 3 reads 0, 4 alone.
        let c = components(&[vec![1], vec![0], vec![2], vec![0], vec![]]);
        assert_eq!(c[0], c[1]);
        assert!(c[2] != c[0] && c[3] != c[0] && c[4] != c[0] && c[3] != c[4]);
        // A chain a million fields long is one pass, not a million nested calls.
        let n = 1_000_000;
        let chain: Vec<Vec<usize>> = (0..n).map(|k| if k + 1 < n { vec![k + 1] } else { vec![0] }).collect();
        let c = components(&chain);
        assert!(c.iter().all(|x| *x == c[0]), "one loop through every field");
    }

    #[test]
    fn fix_order_moves_only_what_must_move() {
        // Already right: unchanged.
        assert_eq!(fix(&[vec![], vec![0], vec![1], vec![]]), [0, 1, 2, 3]);
        // 0 reads 2: it moves after 2, the rest keep their order.
        assert_eq!(fix(&[vec![2], vec![], vec![], vec![]]), [1, 2, 0, 3]);
        // A chain written backwards comes out forwards.
        assert_eq!(fix(&[vec![1], vec![2], vec![]]), [2, 1, 0]);
        // A loop (0 ↔ 1) keeps its order; 2, which reads it, goes after it.
        assert_eq!(fix(&[vec![1], vec![0], vec![]]), [0, 1, 2]);
        assert_eq!(fix(&[vec![], vec![2], vec![1]]), [0, 1, 2]);
        assert_eq!(fix(&[vec![1, 2], vec![0], vec![]]), [1, 2, 0], "a loop member still waits for what it reads outside the loop");
        // Reading itself is a loop, not a reason to move.
        assert_eq!(fix(&[vec![0], vec![]]), [0, 1]);
    }

    #[test]
    fn a_name_finds_the_fields_under_it() {
        let names = ["row.1", "row", "row.10", "rows", "row-1", "total"];
        let reads = vec![vec![], vec![], vec![], vec![], vec![], vec!["row".to_owned(), "missing".to_owned(), "row".to_owned()]];
        assert_eq!(links(names.into_iter(), &reads)[5], [0, 1, 2], "row, row.1 and row.10; not rows or row-1");
    }

    #[test]
    fn a_read_name_finds_a_field_or_a_group() {
        let mut names = vec!["price", "row.1", "row.2", "rows", "total"];
        names.sort_unstable();
        for name in ["price", "row", "row.1", "rows"] {
            assert!(found(&names, name), "{name}");
        }
        // A widget name finds nothing: recalculation and getField don't resolve it either.
        for name in ["pric", "ro", "row.3", "price.", "price.0", "price.12", "total.0.1", ""] {
            assert!(!found(&names, name), "{name}");
        }
    }

    /// Two thousand formulas each reading a group of two thousand fields would be four million
    /// reads; the checks stop at their cap.
    #[test]
    fn reads_of_a_large_group_are_capped() {
        let n = 2000;
        let names: Vec<String> = (0..n).map(|i| format!("g.{i}")).chain((0..n).map(|i| format!("r{i}"))).collect();
        let reads: Vec<Vec<String>> = (0..2 * n).map(|i| if i < n { Vec::new() } else { vec!["g".to_owned()] }).collect();
        let total: usize = links(names.iter().map(String::as_str), &reads).iter().map(Vec::len).sum();
        assert_eq!(total, MAX_LINKS);
    }

    proptest::proptest! {
        /// Fix order is a reordering of the fields after which none reads a field that calculates
        /// later, except within a loop; an order that is already right comes back unchanged.
        #[test]
        fn fix_order_leaves_nothing_too_early(links in proptest::collection::vec(proptest::collection::vec(0usize..12, 0..4), 1..12)) {
            let n = links.len();
            let links: Vec<Vec<usize>> = links.into_iter().map(|mut l| { l.retain(|j| *j < n); l.sort_unstable(); l.dedup(); l }).collect();
            let component = components(&links);
            // Components are exactly the nodes that reach each other.
            let reach = |from: usize| {
                let mut seen = vec![false; n];
                let mut todo = vec![from];
                while let Some(v) = todo.pop() {
                    for &w in &links[v] {
                        if !seen[w] { seen[w] = true; todo.push(w); }
                    }
                }
                seen
            };
            let reaches: Vec<Vec<bool>> = (0..n).map(reach).collect();
            for a in 0..n {
                for b in 0..n {
                    if a != b {
                        proptest::prop_assert_eq!(component[a] == component[b], reaches[a][b] && reaches[b][a]);
                    }
                }
            }
            let fixed = fixed_order(&links, &component);
            let mut sorted = fixed.clone();
            sorted.sort_unstable();
            proptest::prop_assert_eq!(sorted, (0..n).collect::<Vec<_>>(), "a reordering");
            let mut at = vec![0; n];
            for (place, &k) in fixed.iter().enumerate() {
                at[k] = place;
            }
            for (k, read) in links.iter().enumerate() {
                for &j in read {
                    proptest::prop_assert!(component[j] == component[k] || at[j] < at[k], "{k} reads {j}: {fixed:?}");
                }
            }
            // Fixed once, the order needs no more moves.
            let renumbered: Vec<Vec<usize>> = fixed.iter().map(|&k| { let mut l: Vec<usize> = links[k].iter().map(|&j| at[j]).collect(); l.sort_unstable(); l }).collect();
            proptest::prop_assert_eq!(fix(&renumbered), (0..n).collect::<Vec<_>>());
        }
    }
}
