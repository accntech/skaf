//! A per-document transfer context. Copy small typed values across the two
//! schemas. Keep large byte stores and repeated drawings reference counted.
use crate::DocxError;
use serde::{Serialize, de::DeserializeOwned};
use skaf_docs_model as editor;
use skaf_docs_reader_model as codec;
use std::{collections::HashMap, sync::Arc};

type Result<T> = std::result::Result<T, DocxError>;

#[derive(Default)]
struct Scratch(Vec<u8>);

impl Scratch {
    fn map<T: DeserializeOwned>(&mut self, input: &(impl Serialize + ?Sized)) -> Result<T> {
        self.0.clear();
        let result = serde_json::to_writer(&mut self.0, input).and_then(|()| serde_json::from_slice(&self.0));
        // Do not hold a large one-off diagram or XML payload for the rest of a long import.
        if self.0.capacity() > 256 * 1024 {
            self.0 = Vec::new();
        }
        result.map_err(|e| DocxError::Xml(format!("Cannot convert {} ({e})", std::any::type_name::<T>())))
    }
}

pub(crate) fn convert_ref<T: DeserializeOwned>(source: &(impl Serialize + ?Sized)) -> Result<T> {
    Scratch::default().map(source)
}

use skaf_docs_model::geom::finite as point;

// Numeric values in external files can overflow floating-point storage. Keep
// the old missing-value behavior when transferring typed formatting directly.
fn finite_only<const N: usize>(values: [&mut Option<f32>; N]) {
    for value in values {
        if value.is_some_and(|v| !v.is_finite()) {
            *value = None;
        }
    }
}

fn clean_run(props: &mut editor::CharProps) {
    finite_only([&mut props.size, &mut props.size_cs, &mut props.kern, &mut props.spacing, &mut props.scale, &mut props.position]);
}

fn copy_mark(props: &editor::CharProps) -> editor::CharProps {
    if props.is_empty() {
        return Default::default();
    }
    let mut copied = props.clone();
    clean_run(&mut copied);
    copied
}

// One typed traversal keeps resource limits and field coverage consistent for both schemas.
mod import {
    use super::*;
    use super::{codec as src, editor as dst};

    fn group_child(x: f32, y: f32, obj: dst::InlineObject) -> dst::para::GroupChild {
        dst::para::GroupChild { x, y, obj }
    }

    include!("walk.rs");
}

mod export {
    use super::*;
    use super::{codec as dst, editor as src};

    fn group_child(x: f32, y: f32, obj: dst::InlineObject) -> dst::para::GroupChild {
        dst::para::GroupChild { x, y, obj, link: None }
    }

    include!("walk.rs");
}

pub fn from_shared_model(mut source: codec::Document) -> Result<editor::Document> {
    let body = std::mem::take(&mut source.body);
    let mut doc = import::Transfer::default().document(&source, body)?;
    doc.media = source.media;
    doc.passthrough = source.passthrough;
    crate::fit::extract(&mut doc);
    Ok(doc)
}

pub fn to_shared_model(source: &editor::Document) -> Result<codec::Document> {
    let mut doc = export::Transfer::default().document(source, source.body.clone())?;
    doc.media.clone_from(&source.media);
    doc.passthrough.clone_from(&source.passthrough);
    if let Some(state) = &source.fit_state {
        crate::fit::attach(&mut doc, state)?;
    }
    Ok(doc)
}
