use crate::{RelOut, dir_of, file_of, normalize, percent_decode, resolve};
use skaf_docs_xml::{Node, Options};
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::Arc;

pub fn type_is(actual: &str, requested: &str) -> bool {
    actual.rsplit('/').next() == requested.rsplit('/').next()
}
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Rel<S = String> {
    pub id: S,
    pub ty: S,
    pub target_raw: S,
    pub target: S,
    pub external: bool,
}
impl Rel {
    pub fn kind(&self) -> &str {
        self.ty.rsplit('/').next().unwrap_or_default()
    }
}

impl<'a> RelOut<&'a str> {
    fn attributes(element: &'a skaf_docs_xml::El) -> Option<Self> {
        if element.name != "Relationship" {
            return None;
        }
        Some(Self {
            id: element.attr("Id")?,
            target: element.attr("Target")?,
            ty: element.attr("Type").unwrap_or_default(),
            external: element.attr("TargetMode").is_some_and(|s| s.eq_ignore_ascii_case("external")),
        })
    }
}

/// Resolve each internal path once. Do not percent-decode until the
/// consumer has had a chance to try the exact stored spelling.
pub(super) fn visit_relationships(bytes: &[u8], directory: &str, mut visit: impl FnMut(Rel<&str>)) {
    let Ok(root) = Options::local().parse(bytes) else { return };
    for node in root.children {
        let Node::El(element) = node else { continue };
        let Some(raw) = RelOut::attributes(&element) else { continue };
        let resolved;
        let target = if raw.external {
            raw.target
        } else {
            resolved = resolve(directory, raw.target);
            resolved.as_str()
        };
        visit(Rel { id: raw.id, ty: raw.ty, target_raw: raw.target, target, external: raw.external });
    }
}

#[derive(Default, Debug, Clone)]
pub struct Rels {
    pub list: Vec<Rel>,
    // An index into list avoids an additional owned copy of every XML ID.
    by_name: HashMap<u64, usize>,
}
impl Rels {
    pub fn parse(bytes: &[u8], part: &str) -> Self {
        Self::parse_in(bytes, part, |_| None)
    }
    pub fn parse_in(bytes: &[u8], part: &str, stored: impl Fn(&str) -> Option<String>) -> Self {
        let mut rels = Self::default();
        visit_relationships(bytes, dir_of(part), |edge| {
            let target = if edge.external {
                edge.target.to_owned()
            } else if let Some(exact) = stored(edge.target) {
                exact
            } else if edge.target.contains('%') {
                let decoded = percent_decode(edge.target);
                stored(&decoded).unwrap_or(decoded)
            } else {
                edge.target.to_owned()
            };
            let key = rels.by_name.hasher().hash_one(edge.id);
            rels.by_name.entry(key).or_insert(rels.list.len());
            rels.list.push(Rel { id: edge.id.into(), ty: edge.ty.into(), target_raw: edge.target_raw.into(), target, external: edge.external });
        });
        rels
    }
    pub fn by_id(&self, id: &str) -> Option<&Rel> {
        let index = *self.by_name.get(&self.by_name.hasher().hash_one(id))?;
        // A hash collision or a caller rearranging the public list must
        // never redirect a reference to an unrelated part.
        self.list.get(index).filter(|edge| edge.id == id).or_else(|| self.list.iter().find(|edge| edge.id == id))
    }
    pub fn target(&self, id: &str) -> Option<&str> {
        Some(&self.by_id(id)?.target)
    }
    pub fn first(&self, ty: &str) -> Option<&Rel> {
        self.list.iter().find(|rel| type_is(&rel.ty, ty))
    }
    pub fn all<'a>(&'a self, ty: &'a str) -> impl Iterator<Item = &'a Rel> + 'a {
        self.list.iter().filter(move |rel| type_is(&rel.ty, ty))
    }
}
#[derive(Default, Debug, Clone)]
pub struct ContentTypes {
    overrides: HashMap<Box<str>, Arc<str>>,
    defaults: HashMap<Box<str>, Arc<str>>,
}
impl ContentTypes {
    pub fn parse(bytes: &[u8]) -> Self {
        let Ok(root) = Options::local().parse(bytes) else { return Self::default() };
        let mut types = Self::default();
        // Repeated parts (images, slides, charts) often share a long MIME string.
        let mut pool = HashMap::<&str, Arc<str>>::new();
        for element in root.elements() {
            let (index, attribute) = match element.local() {
                "Override" => (&mut types.overrides, "PartName"),
                "Default" => (&mut types.defaults, "Extension"),
                _ => continue,
            };
            let (Some(name), Some(mime)) = (element.attr(attribute), element.attr("ContentType")) else { continue };
            index.entry(normalize(name).into_boxed_str()).or_insert_with(|| Arc::clone(pool.entry(mime).or_insert_with(|| Arc::from(mime))));
        }
        types
    }
    pub fn of(&self, part: &str) -> Option<&str> {
        let part = crate::lookup_key(part);
        let explicit = self.overrides.get(part.as_ref());
        explicit
            .or_else(|| {
                let (_, suffix) = file_of(&part).rsplit_once('.')?;
                self.defaults.get(suffix)
            })
            .map(AsRef::as_ref)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_verifies_ids_even_after_reordering_or_index_collisions() {
        let mut links = Rels::parse(
            br#"<Relationships>
            <Relationship Id="x" Target="first"/>
            <Relationship Id="x" Target="second"/>
            <Relationship Id="y" Target="third"/>
        </Relationships>"#,
            "dir/body.xml",
        );
        assert_eq!(links.target("x"), Some("dir/first"));
        let key = links.by_name.hasher().hash_one("y");
        links.by_name.insert(key, 0);
        assert_eq!(links.target("y"), Some("dir/third"));
        links.list.swap(0, 2);
        assert_eq!(links.target("x"), Some("dir/second"));
        links.list.remove(0);
        assert_eq!(links.target("y"), None);
    }

    #[test]
    fn content_types_share_mime_values_and_keep_first_normalized_declaration() {
        let types = ContentTypes::parse(
            br#"<Types>
            <Default Extension="PNG" ContentType="image/png"/>
            <Default Extension="png" ContentType="discarded"/>
            <Override PartName="/Word/Item.PNG" ContentType="custom"/>
            <Override PartName="word/item.png" ContentType="discarded"/>
            <Override PartName="word/other" ContentType="custom"/>
            <Override PartName="word/invalid"/>
        </Types>"#,
        );
        assert_eq!(types.of(r"\WORD\ITEM.png"), Some("custom"));
        assert_eq!(types.of("/word/other"), Some("custom"));
        assert_eq!(types.of("word/picture.PNG"), Some("image/png"));
        assert_eq!(types.of("word/invalid"), None);
        assert!(Arc::ptr_eq(&types.overrides["word/item.png"], &types.overrides["word/other"]));
    }
}
