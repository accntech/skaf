use super::{
    DecodeBudget, Dict, Document, HashMap, HashSet, MAX_DEPTH, Matrix, ObjRef, Object, Op, Pieces, RedactError, num, overlaps, page_streams, res_dict,
};

/// Drop every `replaced` name of the XObject resources `xo` that the rewritten `content` no
/// longer draws, so a full-rewrite save stops reaching the original image or form it named. A
/// name still drawn is kept: by a surviving `Do` (the same image shown again outside a mark), or
/// by a form without /Resources of its own, which draws through `xo` too. Such forms are read
/// within `budget`, what is left of the page's allowance ([`resource_ops`]). Fails, as the cleanup
/// of the fonts and properties these forms draw with does, when that can't be told: such a form
/// doesn't decode (an image codec or a /Filter it can't run, say) or runs past `budget` (for the
/// fonts' cleanup, an allowance of its own when no Type 3 font is listed), the walk passes
/// 2,000,000 operators, or the parser can't read all of such a form or of `content`.
/// Corrupt data in such a form is read, tolerantly, up to the damage, which may be nothing.
pub(crate) fn prune(doc: &Document, budget: &mut DecodeBudget, xo: &mut Dict, replaced: &[Vec<u8>], content: &[Vec<u8>]) -> Result<(), RedactError> {
    if replaced.is_empty() {
        return Ok(());
    }
    let drawn = xobjects_used(doc, budget, xo, content)?;
    for n in replaced {
        if !drawn.contains(n.as_slice()) {
            xo.remove(n);
        }
    }
    Ok(())
}

/// The XObject names of the resource dictionary `xo` that `content` draws: directly, or through
/// a form that has no /Resources of its own (such a form draws through its caller's). Each such
/// form is read once, however many names are asked about, with its `/DecodeParms` given by
/// reference. The flag says whether some of what `content` draws could not be read (a form that
/// will not decode, or nesting past the limit), so a name missing from the set may still be drawn.
/// Operators are read one at a time, since only the `Do`s matter: no stream's are held whole, and
/// each form is decoded only in its turn.
fn names_content_draws(doc: &Document, content: &[Vec<u8>], xo: &Dict) -> (HashSet<Vec<u8>>, bool) {
    let mut survey = CallerResources { doc, xo, names: HashSet::new(), checked: HashSet::new(), pending: Vec::new(), unknown: false };
    survey.read(Pieces::join(content).data(), 0);
    while let Some((reference, depth)) = survey.pending.pop() {
        if let Object::Stream(stream) = &*doc.get(reference) {
            match doc.with_direct_parms(stream).decoded() {
                Ok(content) => survey.read(&content, depth),
                Err(_) => survey.unknown = true,
            }
        }
    }
    (survey.names, survey.unknown)
}

struct CallerResources<'a> {
    doc: &'a Document,
    xo: &'a Dict,
    names: HashSet<Vec<u8>>,
    checked: HashSet<ObjRef>,
    pending: Vec<(ObjRef, usize)>,
    unknown: bool,
}

impl CallerResources<'_> {
    fn read(&mut self, bytes: &[u8], depth: usize) {
        for op in craft_pdf::cos::content::ops(bytes) {
            let Some(name) = op.last_name().filter(|_| op.is("Do")) else { continue };
            if self.names.contains(name) {
                continue;
            }
            self.names.insert(name.to_vec());
            let Some(reference) = self.xo.reference(name) else { continue };
            let value = self.doc.get(reference);
            let Object::Stream(stream) = &*value else { continue };
            if stream.dict.name(b"Subtype") != Some(b"Form")
                || stream.dict.get(b"Resources").is_some_and(|res| crate::read_value(self.doc, res, |res| res.as_dict().is_some()))
                || !self.checked.insert(reference)
            {
                continue;
            }
            if depth >= MAX_DEPTH {
                self.unknown = true;
            } else {
                self.pending.push((reference, depth + 1));
            }
        }
    }
}

/// Every page-tree node with a /Resources of its own, and the pages that draw through it (the
/// nearest such node above a page, or the page itself). Cycles are cut as in
/// `baya_pdf_model::pages`. The flag is false when a node was reached twice (listed under two
/// parents, or in a cycle) or the walk stopped early: a page may then draw through a holder it
/// isn't listed under.
pub(crate) fn resource_holders(doc: &Document, verify_parents: bool) -> (Vec<(ObjRef, Vec<ObjRef>)>, bool) {
    let Some(top) = doc.root().and_then(|root| doc.get(root).as_dict()?.reference(b"Pages")) else { return (Vec::new(), true) };
    let mut holders: Vec<(ObjRef, Vec<ObjRef>)> = Vec::new();
    let mut complete = true;
    let mut pending = vec![(top, None, None)];
    let mut visited = HashSet::new();
    while let Some((node, parent, inherited)) = pending.pop() {
        if !visited.insert(node) || visited.len() > 1_000_000 {
            complete = false;
            if verify_parents {
                break;
            }
            continue;
        }
        let value = doc.get(node);
        let Some(dict) = value.as_dict() else { continue };
        if verify_parents
            && match dict.get(b"Parent") {
                None => parent.is_some(),
                Some(value) => value.as_ref().is_none_or(|reference| Some(reference) != parent),
            }
        {
            complete = false;
            break;
        }
        let source = if dict.contains(b"Resources") {
            let index = holders.len();
            holders.push((node, Vec::new()));
            Some(index)
        } else {
            inherited
        };
        if dict.name(b"Type") == Some(b"Pages") || (dict.name(b"Type") != Some(b"Page") && dict.contains(b"Kids")) {
            if let Some(children) = dict.get(b"Kids") {
                crate::read_value(doc, children, |value| {
                    pending.extend(value.as_array().into_iter().flatten().filter_map(Object::as_ref).map(|child| (child, Some(node), source)));
                });
            }
        } else if let Some(holder) = source.and_then(|index| holders.get_mut(index)) {
            holder.1.push(node);
        }
    }
    (holders, complete)
}

/// Unlink the image and form XObjects nothing draws from the page-tree resource dictionaries
/// that still name them: Delete Image and Replace Image take an image off the page but leave it
/// listed there, and so in a full-rewrite save. A name stays when anything that draws through the
/// dictionary uses it ([`names_drawn`]), and a dictionary whose use can't be told is left as it
/// is, as is every one when a page is listed twice in the page tree. A dictionary that loses an
/// entry is replaced by a private copy on its node, as in [`unlink_doomed`]. Returns how many
/// names went.
pub(crate) fn unlink_undrawn(doc: &mut Document) -> Result<usize, RedactError> {
    let (holders, complete) = resource_holders(doc, false);
    if !complete {
        return Ok(0);
    }
    let page_numbers = baya_pdf_model::pages(doc).into_iter().enumerate().map(|(index, page)| (page.obj, index)).collect();
    let mut removed = 0;
    for (holder, pages) in holders {
        let value = doc.get(holder);
        let Some(mut resources) =
            value.as_dict().and_then(|dict| dict.get(b"Resources")).and_then(|value| crate::read_value(doc, value, |value| value.as_dict().cloned()))
        else {
            continue;
        };
        let mut xobjects = res_dict(doc, &resources, b"XObject");
        let mut candidates: Vec<_> = xobjects
            .iter()
            .filter_map(|(name, object)| {
                let reference = object.as_ref()?;
                matches!(&*doc.get(reference), Object::Stream(stream) if matches!(stream.dict.name(b"Subtype"), Some(b"Image" | b"Form")))
                    .then(|| name.clone())
            })
            .collect();
        let initial = candidates.len();
        for _ in 0..MAX_DEPTH {
            if candidates.is_empty() {
                break;
            }
            let Some(drawn) = names_drawn(doc, &resources, &pages, &page_numbers) else { break };
            let previous = candidates.len();
            candidates.retain(|name| {
                let used = drawn.contains(name);
                if !used {
                    xobjects.remove(name);
                }
                used
            });
            if candidates.len() == previous {
                break;
            }
            // Removing one unused form may make other forms unreachable.
            resources.set(b"XObject".to_vec(), Object::Dict(xobjects.clone()));
        }
        if candidates.len() < initial {
            removed += initial - candidates.len();
            doc.update_dict(holder, |holder| holder.set(b"Resources".to_vec(), Object::Dict(resources)))?;
        }
    }
    Ok(removed)
}

/// Every name used with `Do` by what draws through `res`, the resource dictionary of `pages`:
/// their content, their annotations' appearances, and every form, tiling pattern, Type 3 glyph
/// and soft mask those can reach, with /Resources of their own or not. A name such a stream
/// doesn't define is looked up in the resources of whatever draws it, up to the page's, so a `Do`
/// anywhere in there may draw from `res`. Going by name keeps more than it must, never less.
/// Each stream is read once, against one budget. `None` when that can't be told: a page or
/// stream that won't decode, or the budget spent.
fn names_drawn(doc: &Document, resources: &Dict, pages: &[ObjRef], index: &HashMap<ObjRef, usize>) -> Option<HashSet<Vec<u8>>> {
    let mut drawn = HashSet::new();
    let mut streams = Vec::new();
    let mut dictionaries = std::collections::VecDeque::new();
    dictionaries.push_back(resources.clone());
    for page in pages {
        let page_obj = doc.get(*page);
        let empty = Dict::new();
        let dict = page_obj.as_dict().unwrap_or(&empty);
        let (_, content) = page_streams(doc, dict, index.get(page).copied().unwrap_or(0)).ok()?;
        note_xobject_names(Pieces::join(&content).data(), &mut drawn);
        for annotation in crate::annots_of(doc, dict) {
            crate::read_value(doc, &annotation, |annotation| {
                if let Some(appearance) = annotation.as_dict().and_then(|dict| dict.get(b"AP")) {
                    crate::read_value(doc, appearance, |appearance| {
                        for (_, placement) in appearance.as_dict().into_iter().flat_map(Dict::iter) {
                            crate::read_value(doc, placement, |value| match value {
                                Object::Stream(_) if placement.as_ref().is_some() => streams.extend(placement.as_ref()),
                                value => streams.extend(value.as_dict().into_iter().flat_map(Dict::iter).filter_map(|(_, variant)| variant.as_ref())),
                            });
                        }
                    });
                }
            });
        }
    }
    let mut budget = DecodeBudget::page();
    let mut visited = HashSet::new();
    loop {
        while let Some(dict) = dictionaries.pop_front() {
            let (nested, type3) = drawn_through(doc, &dict);
            streams.extend(nested);
            for own in type3 {
                budget.enter_form().then_some(())?;
                dictionaries.push_back(own);
            }
        }
        let Some(reference) = streams.pop() else { return Some(drawn) };
        if !visited.insert(reference) {
            continue;
        }
        let object = doc.resolve(&Object::Ref(reference));
        let Object::Stream(stream) = &*object else { continue };
        budget.enter_form().then_some(())?;
        note_xobject_names(&budget.decode_strict(doc, stream).ok()?, &mut drawn);
        if let Some(own) = stream.dict.get(b"Resources").and_then(|value| crate::read_value(doc, value, |value| value.as_dict().cloned())) {
            dictionaries.push_back(own);
        }
    }
}

fn note_xobject_names(data: &[u8], names: &mut HashSet<Vec<u8>>) {
    for op in craft_pdf::cos::content::ops(data) {
        if op.is("Do")
            && let Some(name) = op.last_name()
            && !names.contains(name)
        {
            names.insert(name.to_vec());
        }
    }
}

/// Stream references a resource dictionary can draw using any of its categories. The Type 3
/// font resource dictionaries have their own subsequent entries in the walk.
fn drawn_through(doc: &Document, res: &Dict) -> (Vec<ObjRef>, Vec<Dict>) {
    let mut streams = Vec::new();
    let mut fonts = Vec::new();
    for key in [b"XObject".as_slice(), b"Pattern", b"Font", b"ExtGState"] {
        let Some(value) = res.get(key) else { continue };
        crate::read_value(doc, value, |value| {
            for (_, item) in value.as_dict().into_iter().flat_map(Dict::iter) {
                crate::read_value(doc, item, |value| match key {
                    b"XObject" => {
                        if matches!(value, Object::Stream(s) if s.dict.name(b"Subtype") == Some(b"Form")) {
                            streams.extend(item.as_ref());
                        }
                    }
                    b"Pattern" => {
                        if matches!(value, Object::Stream(s) if s.dict.int(b"PatternType") == Some(1)) {
                            streams.extend(item.as_ref());
                        }
                    }
                    b"Font" => {
                        if let Some(font) = value.as_dict().filter(|font| font.name(b"Subtype") == Some(b"Type3")) {
                            if let Some(procs) = font.get(b"CharProcs") {
                                crate::read_value(doc, procs, |procs| {
                                    streams.extend(
                                        procs.as_dict().into_iter().flat_map(Dict::iter).filter_map(|(_, program)| stream_reference(doc, program)),
                                    );
                                });
                            }
                            fonts.extend(font.get(b"Resources").and_then(|value| crate::read_value(doc, value, |value| value.as_dict().cloned())));
                        }
                    }
                    b"ExtGState" => {
                        if let Some(mask) = value.as_dict().and_then(|dict| dict.get(b"SMask")) {
                            streams.extend(crate::read_value(doc, mask, |mask| stream_reference(doc, mask.as_dict()?.get(b"G")?)));
                        }
                    }
                    _ => {}
                });
            }
        });
    }
    (streams, fonts)
}

fn stream_reference(doc: &Document, object: &Object) -> Option<ObjRef> {
    object.as_ref().filter(|_| crate::read_value(doc, object, |value| matches!(value, Object::Stream(_))))
}

/// Unlink the XObjects a rewrite dropped or replaced (`doomed`) from every page-tree resource
/// dictionary that still names them. The rewritten page has its own pruned /Resources, but the
/// originals stay reachable, and so stay in a full-rewrite save, when:
/// - the page inherited its /Resources from a /Pages node, which still lists them;
/// - several pages share one resource dictionary, and another page still refers to it;
/// - a form without /Resources drew them through the page's dictionary.
///
/// An entry goes unless a page that draws through that dictionary still draws the name (the same
/// image shown on another page, or again outside a mark). A dictionary that loses an entry is
/// replaced by a private copy on its node, so a dictionary object shared with other nodes is
/// left as it is for them. Retired properties are likewise unlinked only when none of the
/// holder's pages or inheriting forms names them. Fails closed when use cannot be determined.
pub(crate) fn unlink_doomed(doc: &mut Document, doomed: &[ObjRef], retired_properties: &[Object]) -> Result<(), RedactError> {
    crate::type3::unlink_type3(doc)?;
    if doomed.is_empty() && retired_properties.is_empty() {
        return Ok(());
    }
    let doomed: HashSet<ObjRef> = doomed.iter().copied().collect();
    let (holders, _) = resource_holders(doc, false);
    let index: HashMap<ObjRef, usize> = baya_pdf_model::pages(doc).iter().enumerate().map(|(i, p)| (p.obj, i)).collect();
    let holder_nodes: Vec<ObjRef> = holders.iter().map(|(node, _)| *node).collect();
    for (node, users) in holders {
        let Some(mut res) = doc.get(node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) else {
            continue;
        };
        let mut xo = res_dict(doc, &res, b"XObject");
        let names: Vec<Vec<u8>> = xo.iter().filter(|(_, v)| v.as_ref().is_some_and(|r| doomed.contains(&r))).map(|(n, _)| n.to_vec()).collect();
        let properties = res_dict(doc, &res, b"Properties");
        let property_names: Vec<Vec<u8>> = properties.iter().filter(|(_, v)| retired_properties.contains(v)).map(|(n, _)| n.to_vec()).collect();
        if names.is_empty() && property_names.is_empty() {
            continue;
        }
        let mut contents = Vec::new();
        let mut numbers = Vec::new();
        let mut drawn = HashSet::new();
        let mut unreadable = None;
        for user in users {
            let value = doc.get(user);
            let fallback = Dict::new();
            let page = value.as_dict().unwrap_or(&fallback);
            let at = index.get(&user).copied();
            let (_, content) = page_streams(doc, page, at.unwrap_or(0))?;
            if !names.is_empty() {
                let (uses, unknown) = names_content_draws(doc, &content, &xo);
                if unknown && unreadable.is_none() {
                    unreadable = Some(at.map(|index| index + 1));
                }
                drawn.extend(uses);
            }
            if !property_names.is_empty() {
                contents.push(content);
                numbers.push(at.map(|index| index + 1));
            }
        }
        let mut pruned = false;
        for name in names.iter().filter(|name| !drawn.contains(name.as_slice())) {
            if let Some(page) = unreadable {
                let error = RedactError::Refused("a form it draws through resources shared with what was removed can't all be read".into());
                return Err(match page {
                    Some(page) => error.on_page(page),
                    None => error,
                });
            }
            xo.remove(name);
            pruned = true;
        }
        if pruned {
            res.set(b"XObject".to_vec(), Object::Dict(xo));
        }
        pruned |= prune_retired_properties(doc, &mut res, &property_names, &contents, &numbers)?;
        if pruned {
            doc.update_dict(node, |d| d.set(b"Resources".to_vec(), Object::Dict(res)))?;
        }
    }
    // A surviving form can own the same old resource dictionary as a rewritten page. Its
    // unused descriptions and doomed XObjects remain reachable too, even after every page
    // holder is cleaned.
    unlink_from_forms(doc, &holder_nodes, &doomed, retired_properties)?;
    Ok(())
}

/// Retire only properties removed from a rewritten scope, preserving names still used by any
/// content sharing this holder. Different pages' streams must never be concatenated together.
/// `pages` are the (1-based) pages whose content `contents` are, in order, named when theirs
/// refuses; a form's content has none, nor a page the page tree doesn't list.
fn prune_retired_properties(
    doc: &Document,
    res: &mut Dict,
    names: &[Vec<u8>],
    contents: &[Vec<Vec<u8>>],
    pages: &[Option<usize>],
) -> Result<bool, RedactError> {
    if names.is_empty() {
        return Ok(false);
    }
    let mut used = HashSet::new();
    let xobjects = res_dict(doc, res, b"XObject");
    for (index, content) in contents.iter().enumerate() {
        walk_resources(doc, &mut DecodeBudget::page(), &xobjects, content, |op| {
            if let Some(name) = marked_property(&op)
                && !used.contains(name)
            {
                used.insert(name.to_vec());
            }
        })
        .map_err(|error| match pages.get(index).copied().flatten() {
            Some(page) => error.on_page(page),
            None => error,
        })?;
    }
    let mut properties = res_dict(doc, res, b"Properties");
    let mut pruned = false;
    for name in names {
        if !used.contains(name) {
            pruned |= properties.remove(name).is_some();
        }
    }
    if pruned {
        if properties.is_empty() {
            res.remove(b"Properties");
        } else {
            res.set(b"Properties".to_vec(), Object::Dict(properties));
        }
    }
    Ok(pruned)
}

/// Unlink retired properties and `doomed` XObjects from the resources of the forms reachable from
/// the page-tree `holders`, each unless the form's own content (or a form inheriting its
/// resources) still uses the name. Fails closed when that cannot be determined.
fn unlink_from_forms(doc: &mut Document, holders: &[ObjRef], doomed: &HashSet<ObjRef>, retired: &[Object]) -> Result<(), RedactError> {
    let mut pending: Vec<_> = holders
        .iter()
        .filter_map(|&holder| {
            let value = doc.get(holder);
            let resources = value.as_dict()?.get(b"Resources")?;
            crate::read_value(doc, resources, |value| value.as_dict().map(|resources| xobject_slots(doc, resources)))
        })
        .collect();
    let mut visited = HashSet::new();
    while let Some(children) = pending.pop() {
        for reference in children {
            if !visited.insert(reference) {
                continue;
            }
            if visited.len() > 1_000_000 {
                return Err(RedactError::Refused("the forms the document's resources draw are more than can be followed".into()));
            }
            let value = doc.get(reference);
            let Object::Stream(form) = &*value else { continue };
            if form.dict.name(b"Subtype") != Some(b"Form") {
                continue;
            }
            let Some(resources) = form.dict.get(b"Resources").and_then(|value| crate::read_value(doc, value, |value| value.as_dict().cloned()))
            else {
                continue;
            };
            let (resources, changed) = clean_form_holder(doc, form, resources, doomed, retired)?;
            pending.push(xobject_slots(doc, &resources));
            if changed {
                doc.update_dict(reference, |dict| dict.set(b"Resources".to_vec(), Object::Dict(resources)))?;
            }
        }
    }
    Ok(())
}

fn xobject_slots(doc: &Document, resources: &Dict) -> Vec<ObjRef> {
    resources.get(b"XObject").map_or_else(Vec::new, |value| {
        crate::read_value(doc, value, |value| value.as_dict().into_iter().flat_map(Dict::iter).filter_map(|(_, value)| value.as_ref()).collect())
    })
}

fn clean_form_holder(
    doc: &Document,
    form: &craft_pdf::cos::Stream,
    mut resources: Dict,
    doomed: &HashSet<ObjRef>,
    retired: &[Object],
) -> Result<(Dict, bool), RedactError> {
    let mut xobjects = res_dict(doc, &resources, b"XObject");
    let doomed_names: Vec<_> = xobjects
        .iter()
        .filter(|(_, value)| value.as_ref().is_some_and(|reference| doomed.contains(&reference)))
        .map(|(name, _)| name.clone())
        .collect();
    let properties = res_dict(doc, &resources, b"Properties");
    let retired_names: Vec<_> = properties.iter().filter(|(_, value)| retired.contains(value)).map(|(name, _)| name.clone()).collect();
    if doomed_names.is_empty() && retired_names.is_empty() {
        return Ok((resources, false));
    }
    let content = vec![doc.with_direct_parms(form).decoded()?];
    let images_changed = prune_doomed_xobjects(doc, &content, &mut xobjects, &doomed_names)?;
    if images_changed {
        resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
    }
    let properties_changed = prune_retired_properties(doc, &mut resources, &retired_names, &[content], &[])?;
    Ok((resources, images_changed || properties_changed))
}

fn prune_doomed_xobjects(doc: &Document, content: &[Vec<u8>], xo: &mut Dict, doomed_names: &[Vec<u8>]) -> Result<bool, RedactError> {
    if doomed_names.is_empty() {
        return Ok(false);
    }
    let (drawn, unknown) = names_content_draws(doc, content, xo);
    let mut changed = false;
    for name in doomed_names.iter().filter(|name| !drawn.contains(name.as_slice())) {
        if unknown {
            return Err(RedactError::Refused("a form that may still draw what was removed draws forms that can't all be read".into()));
        }
        changed |= xo.remove(name).is_some();
    }
    Ok(changed)
}

/// The clip that hides everything inside each region: one even-odd clip per region (a big
/// rectangle with the region cut out), in the current user space. Returns `None` when the CTM
/// can't be inverted (nothing is painted then anyway).
pub(super) fn clip_out(rects: &[[f64; 4]], ctm: &Matrix, around: [f64; 4]) -> Option<Vec<Op>> {
    let inverse = ctm.invert()?;
    let [x0, y0, x1, y1] = around;
    let outer = [(x0 - 10.0, y0 - 10.0), (x1 + 10.0, y0 - 10.0), (x1 + 10.0, y1 + 10.0), (x0 - 10.0, y1 + 10.0)];
    let outline = quadrilateral(inverse, outer);
    let mut operators = Vec::new();
    for &[x0, y0, x1, y1] in rects.iter().filter(|rect| overlaps(**rect, around, 0.0)) {
        operators.extend(outline.iter().cloned());
        operators.extend(quadrilateral(inverse, [(x0, y0), (x0, y1), (x1, y1), (x1, y0)]));
        operators.extend([Op::new("W*", vec![]), Op::new("n", vec![])]);
    }
    Some(operators)
}

fn quadrilateral(matrix: Matrix, points: [(f64, f64); 4]) -> [Op; 5] {
    let [start, a, b, c] = points.map(|(x, y)| {
        let (x, y) = matrix.apply(x, y);
        vec![num(x), num(y)]
    });
    [Op::new("m", start), Op::new("l", a), Op::new("l", b), Op::new("l", c), Op::new("h", vec![])]
}

/// The operators of `content`, and of every form without /Resources of its own that it draws
/// through `res`, nested ones too: what draws with these resources. Each such form is read once,
/// with its `/DecodeParms` given by reference, its decoded bytes charged to `budget`, so the
/// cleanups of one page that walk the same forms spend one allowance between them (all but the
/// fonts' cleanup when no Type 3 font is listed, which has one of its own). An error
/// when that can't all be read: the parser can't read all of `content` or of such a form, the walk
/// passes 2,000,000 operators, or such a form doesn't decode or runs past `budget`. Operators are
/// read one at a time, so the walk stops at one past the limit rather than holding them all.
pub(crate) fn resource_ops(doc: &Document, budget: &mut DecodeBudget, res: &Dict, content: &[Vec<u8>]) -> Result<Vec<Op>, RedactError> {
    let mut operators = Vec::new();
    let xobjects = res_dict(doc, res, b"XObject");
    walk_resources(doc, budget, &xobjects, content, |op| operators.push(op))?;
    Ok(operators)
}

pub(crate) fn walk_resources(
    doc: &Document,
    budget: &mut DecodeBudget,
    xobjects: &Dict,
    content: &[Vec<u8>],
    mut visit: impl FnMut(Op),
) -> Result<(), RedactError> {
    let mut walk = ResourceWalk { visited: HashSet::new(), queued: std::collections::VecDeque::new(), remaining: 2_000_000, xobjects };
    let joined = Pieces::join(content);
    if !walk.read(joined.data(), &mut visit) {
        return Err(RedactError::Refused(
            "content that draws with its resources has bytes that can't be read, or more than 2,000,000 operators".into(),
        ));
    }
    while let Some(reference) = walk.queued.pop_front() {
        let value = doc.get(reference);
        let Object::Stream(stream) = &*value else { continue };
        if stream.dict.name(b"Subtype") != Some(b"Form")
            || stream.dict.get(b"Resources").is_some_and(|value| crate::read_value(doc, value, |value| value.as_dict().is_some()))
        {
            continue;
        }
        let refused = budget.refused();
        let data = budget
            .decode(&doc.with_direct_parms(stream))
            .map_err(|error| if budget.refused() > refused { RedactError::past_allowance(error) } else { error.into() })?;
        if !walk.read(&data, &mut visit) {
            return Err(RedactError::Refused(
                "a form without resources of its own has bytes that can't be read, or takes what draws with those resources past 2,000,000 operators"
                    .into(),
            ));
        }
    }
    Ok(())
}

struct ResourceWalk<'a> {
    visited: HashSet<ObjRef>,
    queued: std::collections::VecDeque<ObjRef>,
    remaining: usize,
    xobjects: &'a Dict,
}

impl ResourceWalk<'_> {
    fn read(&mut self, data: &[u8], visit: &mut impl FnMut(Op)) -> bool {
        let mut reader = craft_pdf::cos::content::ops(data);
        for op in reader.by_ref() {
            if self.remaining == 0 {
                return false;
            }
            self.remaining -= 1;
            if op.is("Do")
                && let Some(reference) = op.last_name().and_then(|name| self.xobjects.reference(name))
                && self.visited.insert(reference)
            {
                self.queued.push_back(reference);
            }
            visit(op);
        }
        reader.skipped() == 0
    }
}

pub(crate) fn prune_properties(doc: &Document, budget: &mut DecodeBudget, res: &mut Dict, content: &[Vec<u8>]) -> Result<Vec<Object>, RedactError> {
    let properties = res_dict(doc, res, b"Properties");
    if properties.is_empty() {
        return Ok(Vec::new());
    }
    let mut used = HashSet::new();
    let xobjects = res_dict(doc, res, b"XObject");
    walk_resources(doc, budget, &xobjects, content, |op| {
        if let Some(name) = marked_property(&op)
            && !used.contains(name)
        {
            used.insert(name.to_vec());
        }
    })?;
    let mut kept = Dict::new();
    let mut retired = Vec::new();
    for (name, value) in properties.iter() {
        if used.contains(name) {
            kept.set(name.clone(), value.clone());
        } else {
            retired.push(value.clone());
        }
    }
    if kept.is_empty() {
        res.remove(b"Properties");
    } else {
        res.set(b"Properties".to_vec(), Object::Dict(kept));
    }
    Ok(retired)
}

fn marked_property(op: &Op) -> Option<&[u8]> {
    if matches!(op.op.as_slice(), b"BDC" | b"DP") { op.last_name() } else { None }
}

pub(super) fn prune_form_resources(doc: &Document, budget: &mut DecodeBudget, res: &mut Dict, content: &[Vec<u8>]) -> Result<(), RedactError> {
    let xobjects = res_dict(doc, res, b"XObject");
    let drawn = xobjects_used(doc, budget, &xobjects, content)?;
    let mut kept = Dict::new();
    for (name, value) in xobjects.iter().filter(|(name, _)| drawn.contains(*name)) {
        kept.set(name.clone(), value.clone());
    }
    res.set(b"XObject".to_vec(), Object::Dict(kept));
    Ok(())
}

fn xobjects_used(doc: &Document, budget: &mut DecodeBudget, xobjects: &Dict, content: &[Vec<u8>]) -> Result<HashSet<Vec<u8>>, RedactError> {
    let mut used = HashSet::new();
    walk_resources(doc, budget, xobjects, content, |op| {
        if op.is("Do")
            && let Some(name) = op.last_name()
            && !used.contains(name)
        {
            used.insert(name.to_vec());
        }
    })?;
    Ok(used)
}

/// Drop every `/Pattern` entry this scope saw selected but no surviving painting operator drew
/// with. The `scn` that selected it stays in the content, so the page names a pattern its
/// resources no longer hold; nothing surviving paints with that colour, and
/// `a_page_whose_pruned_pattern_is_still_selected_renders` pins that the page still renders and
/// that operators after the stale selector still draw. A pattern's cell is a content stream of its own which
/// this pass does not enter, so a pattern whose only painting was redacted would otherwise keep
/// its drawing -- text included -- in the saved file (#3647). A pattern some surviving paint
/// still uses, or one the scope never saw, is left alone.
/// `/Pattern` may be an indirect object like any other value, so it is resolved: reading the
/// reference itself as a dictionary found none and pruned nothing, leaving the cell in the file.
/// What is written back is a dictionary of this page's own, so pruning never reaches through a
/// `/Pattern` dictionary another page shares. The pattern objects dropped are added to `pruned`,
/// for [`unlink_pruned_patterns`].
pub(crate) fn prune_patterns(doc: &Document, res: &mut Dict, seen: &[Vec<u8>], painted: &[Vec<u8>], pruned: &mut Vec<ObjRef>) -> usize {
    if seen.is_empty() {
        return 0;
    }
    let mut patterns = res_dict(doc, res, b"Pattern");
    let painted: HashSet<&[u8]> = painted.iter().map(Vec::as_slice).collect();
    let mut removed = 0;
    for name in seen.iter().filter(|name| !painted.contains(name.as_slice())) {
        let Some(value) = patterns.remove(name) else { continue };
        removed += 1;
        let mut next = value.as_ref();
        let mut trace = HashSet::new();
        while trace.len() < MAX_DEPTH {
            let Some(reference) = next.filter(|&reference| trace.insert(reference)) else { break };
            pruned.push(reference);
            next = doc.get(reference).as_ref().as_ref();
        }
    }
    if removed != 0 {
        if patterns.is_empty() {
            res.remove(b"Pattern");
        } else {
            res.set(b"Pattern".to_vec(), Object::Dict(patterns));
        }
    }
    removed
}

/// Unlink the patterns a page's rewrite pruned (`pruned`) from page-tree nodes whose
/// `/Resources` no page inherits any more: a full save keeps whatever Root still reaches, so a
/// `/Pages` node above the page that still names the cell would keep it in the file. That happens
/// when the page's nearest holder was retired but a holder further up, which it shadowed, still
/// names the pattern. A holder some page still inherits from is left alone; whatever stays
/// reachable is checked by `pattern_guard`, which refuses a retained cell it cannot prove safe.
/// When any node's `/Parent` disagrees with where the `/Kids` tree puts it (or the root has
/// one), which holder a page inherits from is ambiguous and a node may be reached only through
/// `/Parent`, so nothing is unlinked and the guard, which follows `/Parent` too, decides.
pub(crate) fn unlink_pruned_patterns(doc: &mut Document, pruned: &[ObjRef]) -> Result<(), RedactError> {
    if pruned.is_empty() {
        return Ok(());
    }
    let pruned: HashSet<ObjRef> = pruned.iter().copied().collect();
    let (holders, complete) = resource_holders(doc, true);
    if !complete {
        return Ok(());
    }
    for (node, _) in holders.into_iter().filter(|(_, users)| users.is_empty()) {
        let Some(mut res) = doc.get(node).as_dict().and_then(|d| d.get(b"Resources")).and_then(|r| doc.resolve(r).as_dict().cloned()) else {
            continue;
        };
        let mut pat = res_dict(doc, &res, b"Pattern");
        let names: Vec<Vec<u8>> = pat.iter().filter(|(_, v)| v.as_ref().is_some_and(|r| pruned.contains(&r))).map(|(n, _)| n.to_vec()).collect();
        if names.is_empty() {
            continue;
        }
        for n in &names {
            pat.remove(n);
        }
        if pat.is_empty() {
            res.remove(b"Pattern");
        } else {
            res.set(b"Pattern".to_vec(), Object::Dict(pat));
        }
        // A private copy on this node: the dictionary object may be shared with other nodes.
        doc.update_dict(node, |d| d.set(b"Resources".to_vec(), Object::Dict(res)))?;
    }
    Ok(())
}
