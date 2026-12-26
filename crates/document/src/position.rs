use std::fmt::{self, Display, Formatter};

use super::{Deserialize, Serialize};

/// No key selects the body. Key zero remains a valid secondary story.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct StoryRef(pub Option<u32>);

#[allow(non_upper_case_globals)]
impl StoryRef {
    pub const Body: Self = Self(None);
    pub const fn part(key: u32) -> Self {
        Self(Some(key))
    }
    pub const fn native_name(&self) -> &'static str {
        if self.0.is_some() { "part" } else { "body" }
    }
}

impl Serialize for StoryRef {
    fn serialize<S: serde::Serializer>(&self, writer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            None => writer.serialize_unit_variant("StoryRef", 0, self.native_name()),
            Some(id) => writer.serialize_newtype_variant("StoryRef", 1, self.native_name(), &id),
        }
    }
}

impl<'de> Deserialize<'de> for StoryRef {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename = "StoryRef")]
        enum Address {
            #[serde(rename = "body")]
            Main,
            #[serde(rename = "part")]
            Key(u32),
        }
        Ok(match Address::deserialize(input)? {
            Address::Main => Self::Body,
            Address::Key(key) => Self::part(key),
        })
    }
}

/// A block address in document order. Each containing cell contributes three indexes: its table, row and cell.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
pub struct Path(pub Vec<u32>);

impl Path {
    pub fn top(block: usize) -> Self {
        Self::at(&[], block as u32)
    }

    /// Append a block index to a slice borrowed from the walker's active path.
    pub(crate) fn at(container: &[u32], block: u32) -> Self {
        let mut path = Vec::with_capacity(container.len() + 1);
        path.extend_from_slice(container);
        path.push(block);
        Self(path)
    }

    /// The index of the final block in its container.
    pub fn last(&self) -> usize {
        self.0.last().map_or(0, |&block| block as usize)
    }

    pub fn with_last(&self, block: usize) -> Self {
        let Some((_, container)) = self.0.split_last() else { return Self::default() };
        Self::at(container, block as u32)
    }

    /// All the steps that identify the container of this block.
    pub fn parent(&self) -> &[u32] {
        &self.0[..self.0.len().saturating_sub(1)]
    }

    /// Number of containing cells.
    pub fn depth(&self) -> usize {
        match self.0.split_last() {
            Some((_, route)) => route.as_chunks::<3>().0.len(),
            None => 0,
        }
    }

    /// Resolve the immediate table address, row and cell.
    pub fn cell(&self) -> Option<(Self, usize, usize)> {
        let [table @ .., row, cell] = self.parent() else { return None };
        if !table.len().saturating_sub(1).is_multiple_of(3) || table.is_empty() {
            return None;
        }
        Some((Self(table.to_vec()), *row as usize, *cell as usize))
    }
}

impl Display for Path {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        if let Some((first, rest)) = self.0.split_first() {
            Display::fmt(first, formatter)?;
            for step in rest {
                write!(formatter, "/{step}")?;
            }
        }
        Ok(())
    }
}

/// A paragraph address identifies a block through its story and table path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ParagraphAddress {
    pub story: StoryRef,
    pub path: Path,
}

/// A stored UTF-8 byte offset in one addressed paragraph.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Pos {
    pub paragraph: ParagraphAddress,
    pub off: usize,
}

crate::native_record::native_adapter! {
    Pos, SavedPosition, "Pos",
    wire { "story" => root: StoryRef, "path" => route: Path, "off" => byte: usize },
    from record => Self::new(record.root, record.route, record.byte),
    project position { "story" => position.story, "path" => &position.path, "off" => position.off }
}

impl std::ops::Deref for Pos {
    type Target = ParagraphAddress;

    fn deref(&self) -> &Self::Target {
        &self.paragraph
    }
}

impl std::ops::DerefMut for Pos {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.paragraph
    }
}

/// The positions of opening and ending markers in a document story.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerPositions {
    pub start: Pos,
    pub end: Pos,
}

impl MarkerPositions {
    pub fn same_paragraph(&self) -> bool {
        self.start.paragraph == self.end.paragraph
    }

    pub fn content_start(&self, marker_length: usize) -> Pos {
        Pos { off: self.start.off.saturating_add(marker_length), ..self.start.clone() }
    }

    /// Test a range after its opening marker through its closing boundary.
    /// Check the story before comparing paragraph paths, which are only
    /// comparable as positions within the same story.
    pub fn contains_content(&self, p: &Pos, marker_length: usize) -> bool {
        if p.story != self.start.story {
            return false;
        }
        let first = (&self.start.path, self.start.off.saturating_add(marker_length));
        let last = (&self.end.path, self.end.off);
        (first..=last).contains(&(&p.path, p.off))
    }
}

impl Pos {
    pub fn new(story: StoryRef, path: Path, off: usize) -> Self {
        Self { paragraph: ParagraphAddress { story, path }, off }
    }

    pub fn with_path(mut self, path: Path) -> Self {
        self.paragraph.path = path;
        self
    }

    pub fn into_parts(self) -> (StoryRef, Path, usize) {
        (self.paragraph.story, self.paragraph.path, self.off)
    }

    pub fn body(block: usize, off: usize) -> Self {
        Self::new(StoryRef::Body, Path::top(block), off)
    }
}
