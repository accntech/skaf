//! Keep chart data separate from generated XML. Output paths and relationship
//! types are selected here, never taken directly from a recovered document.
use skaf_docs_model::graphic::EmbeddedRef;
use skaf_docs_model::{Document, graphic::Embedded};
use skaf_docs_opc::{PackageOut, RelOut, RelsOut};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
pub const MIME: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";

/// Resolve editor-created chart records once per package. The writer chooses
/// every output name and only supports internal, typed chart dependencies.
#[derive(Default)]
pub(crate) struct ChartIndex {
    pub parts: HashSet<String>,
    links: HashMap<String, Vec<EmbeddedRef>>,
}
impl ChartIndex {
    pub fn read(doc: &Document, rows: std::str::Lines<'_>) -> Option<Self> {
        let mut result = Self::default();
        let mut files = HashMap::new();
        for row in rows.clone().filter(|s| s.starts_with("P\t")) {
            let mut tokens = row.split('\t').skip(1);
            let path = tokens.next()?;
            let mime = tokens.next()?;
            if files.len() >= 4096 || tokens.next().is_some() || files.insert(path, mime).is_some() {
                return None;
            }
            if mime == MIME {
                if !valid(path, "word/charts/", ".xml") || doc.passthrough.get(path)?.len() > 4 << 20 {
                    return None;
                }
                result.parts.insert(path.to_owned());
                result.links.insert(path.to_owned(), vec![]);
            }
        }
        if result.links.is_empty() {
            return Some(result);
        }
        for row in rows.filter(|s| s.starts_with("R\t")) {
            let mut tokens = row.split('\t').skip(1);
            let from = tokens.next()?;
            let Some(edges) = result.links.get_mut(from) else { continue };
            let id = tokens.next()?;
            let ty = tokens.next()?;
            let path = tokens.next()?;
            let kind = ty.rsplit('/').next()?;
            let (_, mime, expected) = accessory(kind)?;
            if tokens.next()? != "I"
                || tokens.next().is_some()
                || ty != expected
                || files.get(path) != Some(&mime)
                || edges.len() >= 64
                || id.is_empty()
                || id.len() > 256
                || id.chars().any(char::is_control)
            {
                return None;
            }
            let bytes = doc.passthrough.get(path)?;
            if kind == "package" {
                if !(valid(path, "word/embeddings/", ".xlsx") || valid(path, "word/charts/", ".xlsx")) || bytes.len() > 16 << 20 {
                    return None;
                }
            } else if !valid(path, "word/charts/", ".xml") || bytes.len() > 4 << 20 {
                return None;
            }
            result.parts.insert(path.to_owned());
            edges.push(EmbeddedRef::new(id.into(), kind.into(), path.into(), false));
        }
        Some(result)
    }
    pub fn owns_row(&self, row: &str) -> bool {
        let Some((record, rest)) = row.split_once('\t') else { return false };
        let path = rest.split('\t').next().unwrap_or_default();
        match record {
            "P" => self.parts.contains(path),
            "R" => self.links.contains_key(path),
            _ => false,
        }
    }
}
fn valid(path: &str, dir: &str, ext: &str) -> bool {
    path.len() <= 1024
        && path
            .strip_prefix(dir)
            .and_then(|s| s.strip_suffix(ext))
            .is_some_and(|s| !s.is_empty() && !s.contains(['/', '\\', '%', '#', '?', ':']) && !s.chars().any(char::is_control))
}

pub const EXT: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";
pub const EXT_REL: &str = "http://schemas.microsoft.com/office/2014/relationships/chartEx";
pub const PREFIX: &str = "skaf:chart/";
pub fn key(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
}
pub fn accessory(kind: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match kind {
        "package" => (
            "workbook",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package",
        ),
        "chartColorStyle" => {
            ("colors", "application/vnd.ms-office.chartcolorstyle+xml", "http://schemas.microsoft.com/office/2011/relationships/chartColorStyle")
        }
        "chartStyle" => ("style", "application/vnd.ms-office.chartstyle+xml", "http://schemas.microsoft.com/office/2011/relationships/chartStyle"),
        _ => return None,
    })
}
#[derive(Default)]
pub(crate) struct Saved {
    pub index: ChartIndex,
    parts: Vec<(String, &'static str, Arc<Vec<u8>>, RelsOut)>,
    charts: usize,
    bytes: usize,
}
impl Saved {
    pub fn add(&mut self, doc: &Document, source: &Embedded, standard: usize) -> Option<String> {
        let (main, raw) = source.refs.split_first()?;
        let edges = if main.kind == REL && raw.is_empty() { self.index.links.get(main.target())?.as_slice() } else { raw };
        if edges.len() > 64 || self.parts.len() + edges.len() > 4095 {
            return None;
        }
        let (stem, mime) = match main.kind.as_str() {
            "chart" | REL => ("chart", MIME),
            "chartEx" => ("chartEx", "application/vnd.ms-office.chartex+xml"),
            _ => return None,
        };
        self.charts += 1;
        let path = format!("charts/{stem}{}.xml", standard + self.charts);
        let mut get = |edge: &skaf_docs_model::graphic::EmbeddedRef| {
            if edge.external() || !(key(edge.target()) || self.index.parts.contains(edge.target())) {
                return None;
            }
            let data = doc.passthrough.get(edge.target())?;
            self.bytes = self.bytes.checked_add(data.len()).filter(|n| *n <= 64 << 20)?;
            Some(Arc::clone(data))
        };
        let bytes = get(main)?;
        let mut rels = RelsOut::default();
        let mut ids = std::collections::HashSet::new();
        for edge in edges {
            if edge.id.is_empty() || edge.id.len() > 256 || edge.id.chars().any(char::is_control) || !ids.insert(&edge.id) {
                return None;
            }
            let (prefix, mime, ty) = accessory(&edge.kind)?;
            let target = if edge.target() == main.target() {
                path.strip_prefix("charts/")?.to_string()
            } else {
                let ext = if prefix == "workbook" { "xlsx" } else { "xml" };
                let name = format!("{prefix}{}.{}", self.parts.len() + 1, ext);
                self.parts.push((format!("word/charts/{name}"), mime, get(edge)?, RelsOut::default()));
                name
            };
            rels.items.push(RelOut { id: edge.id.clone(), ty: ty.into(), target, external: false });
        }
        self.parts.push((format!("word/{path}"), mime, bytes, rels));
        Some(path)
    }
    pub fn emit(&mut self, pkg: &mut PackageOut) {
        for (path, mime, data, links) in self.parts.drain(..) {
            pkg.typed_shared(&path, mime, data);
            pkg.rels(&path, &links);
        }
    }
    pub fn count(&self) -> usize {
        self.charts
    }
}
