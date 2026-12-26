//! Locations stay structured until a diagnostic is presented to the caller.
use crate::position::StoryRef;
use std::fmt;

pub type Result<T> = std::result::Result<T, DocError>;

#[derive(Clone, Debug, PartialEq)]
pub enum DocError {
    BadOffset(usize),
    BadPath(String),
    BadStory(StoryRef),
    Invalid(String),
}

impl std::error::Error for DocError {}

impl fmt::Display for DocError {
    fn fmt(&self, writer: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(reason) => writer.write_str(reason),
            Self::BadStory(story) => write!(writer, "no story {story:?}"),
            Self::BadPath(path) => write!(writer, "no paragraph at {path}"),
            Self::BadOffset(index) => write!(writer, "offset {index} is not a character boundary in the paragraph"),
        }
    }
}
