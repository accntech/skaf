//! Model properties preserved by document interchange.
#[cfg(feature = "reader-schema")]
impl crate::picfx::PicFx {
    pub fn with_soft_edge_emu(mut self, radius: i64) -> Self {
        let max = crate::effects::MAX_SOFT_EDGE as i64 * 12700;
        self.soft_edge_emu = (radius > 0).then(|| radius.min(max) as u32);
        self
    }
}
impl crate::para::SizeFrom {
    pub fn from_ooxml(value: &str, horizontal: bool) -> Option<Self> {
        let side = Self::VALUES.iter().copied().find(|origin| origin.ooxml() == value)?;
        match side {
            Self::LeftMargin | Self::RightMargin if !horizontal => None,
            Self::TopMargin | Self::BottomMargin if horizontal => None,
            _ => Some(side),
        }
    }
    const VALUES: [Self; 8] =
        [Self::Margin, Self::Page, Self::LeftMargin, Self::RightMargin, Self::TopMargin, Self::BottomMargin, Self::InsideMargin, Self::OutsideMargin];
    pub fn ooxml(self) -> &'static str {
        ["margin", "page", "leftMargin", "rightMargin", "topMargin", "bottomMargin", "insideMargin", "outsideMargin"][self.ordinal()]
    }
}
impl crate::para::RelSize {
    pub const MAX_PCT: u32 = 1_000_000;
}

impl crate::Document {
    pub fn stacking_orders(&self) -> (std::collections::BTreeSet<u32>, usize) {
        let mut levels = std::collections::BTreeSet::new();
        let mut missing = 0;
        let notes = [&self.footnote_separators, &self.endnote_separators]
            .into_iter()
            .flat_map(|n| [&n.separator, &n.continuation_separator, &n.continuation_notice])
            .filter_map(Option::as_ref);
        let blocks = std::iter::once(&self.body)
            .chain(notes)
            .chain(self.glossary.iter().map(|b| &b.blocks))
            .chain(self.parts.values().map(|part| &part.blocks))
            .flatten();
        for block in blocks {
            crate::walk::each_para(block, 0, &mut |p| {
                for object in &p.objects {
                    let Some((_, _, placement)) = object.frame() else { continue };
                    if placement.wrap == crate::para::Wrap::Inline {
                        continue;
                    }
                    if placement.z == 0 {
                        missing += 1;
                    } else {
                        levels.insert(placement.z);
                    }
                }
            });
        }
        (levels, missing)
    }
}
