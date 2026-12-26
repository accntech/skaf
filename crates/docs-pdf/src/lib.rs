//! Produce PDF pages from the Skaf Docs layout.
//!
//! [`export()`] paginates a document and writes its pages. Use [`export_layout`] to
//! keep a caller's pagination, or [`export_and_layout`] when the caller also needs
//! the layout used for the file. [`PdfOptions`] controls the selection, print
//! sheet arrangement, page decorations and markup.
//!
//! Text uses subsetted fonts with source character mappings. If a valid layout
//! face cannot be subsetted, the exporter redraws that face as outlines. The
//! writer uses PDF paths for shapes and metafile graphics, embeds raster
//! resources, and provides placeholders for missing or damaged pictures.
//!
//! Optional structure tags identify headings, tables and figures. Hyperlinks
//! can open web or mail URLs or jump to a bookmark in the exported pages.

#![allow(clippy::type_complexity, reason = "Drawing and text APIs share named groups of coordinates and ranges")]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU16,
    sync::Arc,
};

use krilla::{
    annotation::{Annotation, LinkAnnotation, Target},
    color::rgb,
    destination::XyzDestination,
    error::KrillaError,
    geom::{Path, PathBuilder, Point, Size, Transform},
    image::Image,
    metadata::{DateTime, Metadata},
    num::NormalizedF32,
    outline::{Outline, OutlineNode},
    page::PageSettings,
    paint::{Fill, FillRule, LineCap, LineJoin, Stroke, StrokeDash},
    tagging::{Artifact, ArtifactType, ContentTag, Identifier, Node, SpanTag, TableHeaderScope, Tag, TagGroup, TagKind, TagTree},
    text::{Font, GlyphId, KrillaGlyph},
};
use skaf_docs_fonts::FaceRef;
use skaf_docs_geom::Rect;
use skaf_docs_layout::{
    DocLayout, LayoutCache, Page, Placed,
    display::{Draw, ItemDisplay, Paint, Stroke as LineStyle},
    layout,
    para::{ClKind, LineEnd},
};
use skaf_docs_model::{
    Document, Path as DocPath, Rgb, StoryRef,
    graphic::GraphicKind,
    para::{InlineObject, ShapeKind},
};

pub mod imposition;

mod export;
mod exporter;
mod glyphs;
mod metadata;
mod options;
mod paint;
mod picture;
mod surface;
mod tags;
mod viewer_prefs;

pub use export::{export, export_and_layout, export_layout};
pub use metadata::reads_as_date;
pub use options::{PdfError, PdfOptions, SheetError, WATERMARK_MAX_CHARS};
use surface::Surface;

#[cfg(test)]
use {
    export::Fit,
    exporter::Exporter,
    glyphs::{baseline, cluster_ends, left_to_right, split_clusters, split_clusters_with_actual, visual_order},
    metadata::{civil, parse_iso},
    paint::shape_path,
    picture::{load_image, load_image_within},
};

#[cfg(test)]
mod fill_alpha_tests;
#[cfg(test)]
mod tests;
