//! Package parts staged by comment edits and linked during workbook save.
use std::{collections::BTreeMap, sync::Arc};

use opc::LazyPackage;
use xml_tree::{Canonical, El, Local};

use super::{Error, NAMESPACE, encode_part, qualified, read_part, related_part};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CommentPart {
    People,
    Thread,
}

impl CommentPart {
    fn relation(self) -> &'static str {
        match self {
            Self::People => "person",
            Self::Thread => "threadedComment",
        }
    }

    fn content_type(self) -> &'static str {
        match self {
            Self::People => "application/vnd.ms-excel.person+xml",
            Self::Thread => "application/vnd.ms-excel.threadedcomments+xml",
        }
    }

    fn stem(self) -> &'static str {
        match self {
            Self::People => "xl/persons/skaf-people",
            Self::Thread => "xl/threadedComments/skaf-thread",
        }
    }

    fn root(self) -> &'static str {
        match self {
            Self::People => "personList",
            Self::Thread => "ThreadedComments",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::editing) struct PartEdits {
    pub(super) bytes: BTreeMap<String, Arc<[u8]>>,
    links: BTreeMap<(String, CommentPart), String>,
}

impl PartEdits {
    pub(in crate::editing) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub(in crate::editing) fn snapshot_weight(&self) -> usize {
        self.bytes.values().map(|part| part.len() * 2).sum()
    }

    pub(in crate::editing) fn has_new_people(&self, workbook: &str) -> bool {
        self.links
            .contains_key(&(workbook.to_owned(), CommentPart::People))
    }

    pub(in crate::editing) fn extend(&mut self, changes: Self) {
        self.bytes.extend(changes.bytes);
        self.links.extend(changes.links);
    }

    pub(super) fn open_or_create(
        &mut self,
        package: &mut LazyPackage<'_>,
        staged: &Self,
        source: &str,
        kind: CommentPart,
    ) -> Result<(String, El), Error> {
        let key = (source.to_owned(), kind);
        let rels = package.rels(source)?;
        if let Some(path) = staged
            .links
            .get(&key)
            .cloned()
            .or_else(|| related_part(package, &rels, kind.relation()))
        {
            let root = read_part(package, &path, staged)?;
            if !root.is(Local(kind.root())) {
                return Err(Error::Edit("A workbook comment part has invalid XML."));
            }
            return Ok((path, root));
        }
        if rels
            .list
            .iter()
            .any(|rel| rel.kind() == kind.relation() && !rel.external)
        {
            return Err(Error::Edit("A workbook comment part is missing."));
        }
        // Only add relationships for new parts. Keep original part names and IDs.
        let path = (1..)
            .map(|index| format!("{}{index}.xml", kind.stem()))
            .find(|path| package.canonical(path).is_none() && !staged.bytes.contains_key(path))
            .expect("comment part filenames are unbounded");
        self.links.insert(key, path.clone());
        Ok((path, El::new(kind.root()).with_attr("xmlns", NAMESPACE)))
    }

    pub(super) fn set(&mut self, path: String, root: &El) -> Result<(), Error> {
        self.bytes.insert(path, encode_part(root)?);
        Ok(())
    }

    pub(in crate::editing) fn write_to_package(
        &self,
        package: &mut LazyPackage<'_>,
        replacements: &mut BTreeMap<String, Vec<u8>>,
        additions: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<(), Error> {
        for (path, content) in &self.bytes {
            if package.canonical(path).is_some() {
                replacements.insert(opc::normalize(path), content.to_vec());
            } else {
                additions.insert(path.clone(), content.to_vec());
            }
        }
        if self.links.is_empty() {
            return Ok(());
        }
        const REL_NS: &str = opc::NS_RELATIONSHIPS;
        const CT_NS: &str = opc::NS_CONTENT_TYPES;
        const CONTENT_TYPES: &str = "[Content_Types].xml";
        let mut types = editable_part(package, replacements, CONTENT_TYPES, "ct", CT_NS, "Types")?;
        for ((source, kind), path) in &self.links {
            let rel_path = opc::rels_path(source);
            let mut rels = editable_part(
                package,
                replacements,
                &rel_path,
                "pr",
                REL_NS,
                "Relationships",
            )?;
            let id = (1..)
                .map(|index| format!("rIdSkafComment{index}"))
                .find(|id| {
                    !rels
                        .children(Local("Relationship"))
                        .any(|rel| rel.attr("Id") == Some(id))
                })
                .expect("relationship IDs are unbounded");
            let relation = El::new(qualified(&rels, "Relationship"))
                .with_attr("Id", id)
                .with_attr(
                    "Type",
                    format!(
                        "http://schemas.microsoft.com/office/2017/10/relationships/{}",
                        kind.relation()
                    ),
                )
                .with_attr("Target", format!("/{path}"));
            rels.push(relation);
            replacements.insert(opc::normalize(&rel_path), opc::encode_xml(&rels));

            let part_name = format!("/{path}");
            if let Some(item) = types.elements_mut().find(|el| {
                el.is(Local("Override"))
                    && el
                        .attr("PartName")
                        .is_some_and(|name| name.eq_ignore_ascii_case(&part_name))
            }) {
                item.set_attr("ContentType", kind.content_type());
            } else {
                let item = El::new(qualified(&types, "Override"))
                    .with_attr("PartName", part_name)
                    .with_attr("ContentType", kind.content_type());
                types.push(item);
            }
        }
        replacements.insert(opc::normalize(CONTENT_TYPES), opc::encode_xml(&types));
        Ok(())
    }
}

fn editable_part(
    package: &mut LazyPackage<'_>,
    replacements: &BTreeMap<String, Vec<u8>>,
    path: &str,
    prefix: &str,
    namespace: &str,
    root: &str,
) -> Result<El, Error> {
    let data = match replacements.get(&opc::normalize(path)) {
        Some(bytes) => std::borrow::Cow::Borrowed(bytes.as_slice()),
        None => std::borrow::Cow::Owned(
            package
                .read(path)?
                .ok_or(Error::Edit("Workbook package metadata is missing."))?,
        ),
    };
    let names = [(prefix, namespace)];
    let (original, canonical) = opc::editable_xml(path, &data, &Canonical::new(&names))?;
    if !canonical.is(format!("{prefix}:{root}").as_str()) {
        return Err(Error::Edit("Workbook package metadata has invalid XML."));
    }
    Ok(original)
}
