use super::*;
use crate::linked_chart as store;
use skaf_docs_model::graphic::{Embedded, EmbeddedRef, GraphicItem, GraphicKind};

impl Context<'_, '_> {
    pub(in crate::input::parts) fn extended_chart(&mut self, chosen: &El, node: &El) -> Option<Vec<InlineObject>> {
        let mut obj = self.frame(chosen.child("w:drawing")?)??;
        let InlineObject::Graphic { graphic, w, h, .. } = &mut obj else { return None };
        let key = self.preview_id(node.child("mc:Fallback")?)?;
        let g = Arc::make_mut(graphic);
        let saved = Arc::make_mut(g.source.as_mut()?);
        saved.replace_xml(chosen.attr("Requires")?);
        g.items = vec![GraphicItem::Image { media: key, rect: [0., 0., *w, *h] }];
        Some(vec![obj])
    }
    pub(super) fn linked(&mut self, el: &El, (w, h): Pair, float: Float) -> Option<InlineObject> {
        let alt = float.alt.text.clone();
        let make = |graphic| InlineObject::Graphic { graphic, w, h, alt, float };
        let (tag, kind) = match el.attr("uri")? {
            crate::diagram_parts::NS if el.child("dgm:relIds").is_some() => {
                let ids = el.child("dgm:relIds")?;
                let mut names = Vec::with_capacity(5);
                for (attr, role, _) in crate::diagram_parts::ROLES {
                    let r = self.rels.by_id(ids.attr(attr)?)?;
                    if r.kind() != role || r.external {
                        return None;
                    }
                    names.push(self.pkg.canonical(&r.target)?);
                }
                let edges = self.pkg.rels(&names[0]).ok()?;
                let [drawing] = edges.list.as_slice() else { return None };
                if drawing.ty != crate::diagram_parts::DRAWING || drawing.external || drawing.id != "rId1" {
                    return None;
                }
                self.cache.use_file(&rels_path(&names[0]));
                names.push(self.pkg.canonical(&drawing.target)?);
                let mut parts = Vec::with_capacity(5);
                for (i, path) in names.into_iter().enumerate() {
                    if !path.starts_with("word/diagrams/") || !path.ends_with(".xml") || (i != 0 && self.pkg.has(&rels_path(&path))) {
                        return None;
                    }
                    let data = self.pkg.read_limited(&path, 1 << 20).ok()??;
                    self.cache.linked_bytes = self.cache.linked_bytes.checked_add(data.len().max(4096)).filter(|v| *v <= 48 << 20)?;
                    self.cache.use_file(&path);
                    parts.push(data);
                }
                let g = crate::diagram_parts::read(&parts, &self.doc.settings.theme_colors, w, h)?;
                return Some(make(Arc::new(g)));
            }
            chart::NS | chart::STRICT_NS => ("c:chart", "chart"),
            store::EXT => (if el.child("cx:chart").is_some() { "cx:chart" } else { "c:chart" }, "chartEx"),
            _ if el.child("dgm:relIds").is_none() && el.elements().all(|n| n.name == "a:blip") => {
                return Some(make(Arc::new(Graphic { kind: GraphicKind::Diagram, w, h, ..Default::default() })));
            }
            _ => return None,
        };
        let Some(edge) = el
            .child(tag)
            .and_then(|n| n.attr("r:id"))
            .and_then(|id| self.rels.by_id(id))
            .filter(|r| !r.external && (r.kind() == kind || (kind == "chartEx" && tag == "c:chart" && r.kind() == "chart")))
        else {
            return Some(make(Arc::new(Graphic { w, h, ..Default::default() })));
        };
        let path = self.pkg.canonical(&edge.target)?;
        let size = (path.clone(), w.to_bits(), h.to_bits());
        if let Some(g) = self.cache.linked.get(&size) {
            return Some(make(g.clone()));
        }
        if self.cache.linked.len() >= 256 || !normalize(&path).starts_with("word/charts/") || !path.ends_with(".xml") {
            return None;
        }
        let mut refs = vec![self.capture(&path, kind, &edge.id)?];
        let relations = self.pkg.rels(&path).ok()?;
        self.cache.use_file(&rels_path(&path));
        if relations.list.len() > 64 {
            return None;
        }
        for rel in &relations.list {
            if rel.external {
                return None;
            }
            let Some(child) = self.pkg.canonical(&rel.target) else { continue };
            if child == path && store::accessory(rel.kind()).is_none() {
                continue;
            }
            if child != path {
                let key = normalize(&child);
                if key.ends_with(".rels") || key == "word/document.xml" {
                    continue;
                }
                store::accessory(rel.kind())?;
                match rel.kind() {
                    "package" if key.starts_with("word/embeddings/") || key.starts_with("word/charts/") => {
                        if !key.ends_with(".xlsx") {
                            return None;
                        }
                    }
                    "chartColorStyle" | "chartStyle" if key.starts_with("word/charts/") && key.ends_with(".xml") => (),
                    _ => return None,
                }
                if self.pkg.has(&rels_path(&child)) {
                    return None;
                }
            }
            refs.push(self.capture(&child, rel.kind(), &rel.id)?);
        }
        let data = self.doc.passthrough.get(refs[0].target())?;
        let mut editor = false;
        let items = if kind == "chart" {
            self.cache.linked_bytes = self.cache.linked_bytes.checked_add(data.len()).filter(|v| *v <= 48 << 20)?;
            let (spec, plot) = chart::linked_preview(data)?;
            editor = spec.three_d || refs.iter().any(|edge| edge.kind == "package" && edge.target() != refs[0].target());
            self.cache.chart_work += spec.series.iter().map(|s| s.values.len()).sum::<usize>().max(64);
            if self.cache.chart_work > 250000 {
                return None;
            }
            crate::diagrams::plot_items(&spec, &self.doc.settings.theme_colors, w, h, plot)
        } else {
            vec![]
        };
        if editor && refs.iter().skip(1).all(|edge| edge.target() != refs[0].target()) {
            self.cache.chart_records.entry(path.clone()).or_insert_with(|| refs.clone());
            refs.truncate(1);
            refs[0].kind = store::REL.into();
            *refs[0].target_mut() = path;
        }
        let source = Arc::new(Embedded::new(el.to_xml(), refs));
        let result = Arc::new(Graphic { source: Some(source), items, w, h, ..Default::default() });
        self.cache.linked.insert(size, result.clone());
        Some(make(result))
    }
    fn capture(&mut self, path: &str, kind: &str, id: &str) -> Option<EmbeddedRef> {
        let target = format!("{}{path}", store::PREFIX);
        if !store::key(&target) || id.len() > 256 {
            return None;
        }
        if !self.doc.passthrough.contains_key(&target) {
            let bytes = self.pkg.read_limited(path, if kind == "package" { 16 << 20 } else { 4 << 20 }).ok()??;
            let bytes = if kind == "chart" { crate::strict::retained(bytes)? } else { bytes };
            self.cache.linked_bytes = self.cache.linked_bytes.checked_add(bytes.len()).filter(|v| *v <= 48 << 20)?;
            self.doc.passthrough.insert(target.clone(), Arc::new(bytes));
            self.cache.use_file(path);
        }
        Some(EmbeddedRef::new(id.into(), kind.into(), target, false))
    }
}

impl crate::input::parts::Cache {
    // Transfer the captured bytes to the editor's part inventory once, even
    // for charts that have multiple frames or share one embedded workbook.
    pub(in crate::input) fn finish_charts(&mut self, doc: &mut Document) -> Option<()> {
        use skaf_docs_model::interop::EMBEDDED_PARTS;
        use std::fmt::Write;
        if self.chart_records.is_empty() {
            return Some(());
        }
        let mut inventory = match doc.passthrough.get(EMBEDDED_PARTS) {
            Some(data) => std::str::from_utf8(data).ok()?.to_owned(),
            None => String::new(),
        };
        let mut seen = std::collections::HashMap::new();
        for (chart, links) in &self.chart_records {
            for (i, edge) in links.iter().enumerate() {
                let path = edge.target().strip_prefix(store::PREFIX)?;
                if !store::key(edge.target()) || edge.id.chars().any(char::is_control) {
                    return None;
                }
                let mime = if i == 0 {
                    store::MIME
                } else {
                    let (_, ty, rel) = store::accessory(&edge.kind)?;
                    writeln!(inventory, "R\t{chart}\t{}\t{rel}\t{path}\tI", edge.id).ok()?;
                    ty
                };
                if let Some(old) = seen.insert(path, mime) {
                    if old != mime {
                        return None;
                    }
                } else {
                    writeln!(inventory, "P\t{path}\t{mime}").ok()?;
                    let bytes = doc.passthrough.get(edge.target())?.clone();
                    if doc.passthrough.insert(path.into(), bytes).is_some() {
                        return None;
                    }
                }
                if inventory.len() > 2 << 20 {
                    return None;
                }
            }
        }
        // Drop temporary capture names unless another frame still refers
        // to them, so recovery snapshots store each workbook only once.
        let keep: std::collections::HashSet<_> =
            self.linked.values().filter_map(|g| g.source.as_deref()).flat_map(|s| s.refs.iter().map(|r| r.target().as_str())).collect();
        for edge in self.chart_records.values().flatten() {
            if !keep.contains(edge.target().as_str()) {
                doc.passthrough.remove(edge.target());
            }
        }
        doc.passthrough.insert(EMBEDDED_PARTS.into(), Arc::new(inventory.into_bytes()));
        Some(())
    }
}
