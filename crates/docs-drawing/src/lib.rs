//! DrawingML input used by the word-processing importer.
#![forbid(unsafe_code)]
pub mod color;
pub mod custgeom;
pub mod preset {
    #[derive(PartialEq, Eq, Debug)]
    pub enum FillMode {
        None,
        Filled,
    }
}
