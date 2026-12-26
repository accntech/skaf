//! Interchange formats use the same equation nodes as the editor.
#![forbid(unsafe_code)]

pub use skaf_docs_model::{Rgb, math_latex, math_linear, math_symbols, symbol_fonts};
pub mod math {
    pub use skaf_docs_model::math::*;
    pub use skaf_docs_model::math::{parse_interchange_linear as parse_linear, to_interchange_linear as to_linear};
}
pub use math::{Arg, MNode, MRun, Math, MathProps};

pub mod latex_text;
pub mod math_tree;
pub mod mathml;
pub mod omml;
