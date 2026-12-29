//! The manifest retains paths until the build emits font bytes.
pub struct PackagedFont<Text = &'static str, Scripts = &'static [&'static str], Asset = &'static [u8]> {
    pub face: FaceName<Text>,
    pub scripts: Scripts,
    pub bytes: Asset,
    pub index: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceName<T> {
    pub family: T,
    pub style: T,
}

impl<T, S, B> std::ops::Deref for PackagedFont<T, S, B> {
    type Target = FaceName<T>;
    fn deref(&self) -> &Self::Target {
        &self.face
    }
}

impl<Text, Scripts, Asset> PackagedFont<Text, Scripts, Asset> {
    pub const fn bundled(family: Text, style: Text, scripts: Scripts, bytes: Asset) -> Self {
        Self { face: FaceName { family, style }, scripts, bytes, index: None }
    }

    #[must_use]
    pub const fn with_index(mut self, index: Option<u32>) -> Self {
        self.index = index;
        self
    }

    pub fn map_asset<Other>(self, load: impl FnOnce(Asset) -> Other) -> PackagedFont<Text, Scripts, Other> {
        PackagedFont { face: self.face, scripts: self.scripts, bytes: load(self.bytes), index: self.index }
    }
}
