//! Keep structural equation nodes intact across clipboard operations.
pub use codec::{NS, UNICODEMATH, to_mathml};
use skaf_docs_equations::mathml as codec;
use skaf_docs_model::math;

pub fn linear_to_mathml(linear: &str, display: bool) -> String {
    to_mathml(&math::parse_linear(linear), display, linear)
}

pub fn parse(html_or_math: &str) -> Option<math::Arg> {
    codec::parse(html_or_math).map(|element| codec::to_tree(&element))
}
