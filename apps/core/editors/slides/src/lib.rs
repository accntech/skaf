//! Skaf Slides support for PowerPoint presentations.

pub mod slide_canvas;

pub use office_formats::SLIDES as EXTENSIONS;
pub use skaf_slides_engine::{
    Error, Format, Presentation, PresentationEditor, ShapeBounds, Slide, SlideLayout, SlideShape,
    SlideSize,
};
