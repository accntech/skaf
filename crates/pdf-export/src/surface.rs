//! Each page or pattern owns its drawing state until it can be closed.
//!
//! The backend expects every graphics push and marked-content section to end
//! before dropping a surface. Catch drawing failures while the surface is
//! still alive so that cleanup runs outside the original unwind.
use std::{
    ops::{Deref, DerefMut},
    panic::{AssertUnwindSafe, catch_unwind},
};

use krilla::surface::Surface as Writer;

use crate::{ContentTag, FillRule, Identifier, NormalizedF32, Path, PdfError, Transform, export::panic_error};

enum Scope {
    Graphics,
    MarkedContent,
}

pub(crate) struct Surface<'a> {
    writer: Writer<'a>,
    scope: Vec<Scope>,
    failure: Option<PdfError>,
}

pub(crate) fn paint_surface(writer: Writer<'_>, paint: impl FnOnce(&mut Surface<'_>)) -> Result<(), PdfError> {
    let mut surface = Surface { writer, scope: Vec::new(), failure: None };
    let painted = catch_unwind(AssertUnwindSafe(|| paint(&mut surface))).map_err(panic_error);
    let failure = painted
        .err()
        .or_else(|| surface.failure.take())
        .or_else(|| (!surface.scope.is_empty()).then(|| PdfError::Write("PDF export left a drawing scope open".into())));

    while let Some(scope) = surface.scope.pop() {
        // A failed layer can still contain unfinished backend graphics. Keep
        // clearing outer scopes and finish the writer even if one pop fails.
        let _ = catch_unwind(AssertUnwindSafe(|| match scope {
            Scope::Graphics => surface.writer.pop(),
            Scope::MarkedContent => surface.writer.end_tagged(),
        }));
    }
    let closed = catch_unwind(AssertUnwindSafe(|| surface.writer.finish())).map_err(panic_error);
    failure.map_or(closed, Err)
}

impl Surface<'_> {
    pub(crate) fn fail(&mut self, error: PdfError) {
        if self.failure.is_none() {
            self.failure = Some(error);
        }
    }

    pub(crate) fn push_transform(&mut self, transform: &Transform) {
        self.scope.push(Scope::Graphics);
        self.writer.push_transform(transform);
    }

    pub(crate) fn push_clip_path(&mut self, path: &Path, rule: &FillRule) {
        self.scope.push(Scope::Graphics);
        self.writer.push_clip_path(path, rule);
    }

    pub(crate) fn push_opacity(&mut self, opacity: NormalizedF32) {
        self.scope.push(Scope::Graphics);
        self.writer.push_opacity(opacity);
    }

    pub(crate) fn pop(&mut self) {
        self.scope.pop();
        self.writer.pop();
    }

    pub(crate) fn start_tagged(&mut self, tag: ContentTag) -> Identifier {
        let id = self.writer.start_tagged(tag);
        self.scope.push(Scope::MarkedContent);
        id
    }

    pub(crate) fn end_tagged(&mut self) {
        self.scope.pop();
        self.writer.end_tagged();
    }
}

impl<'a> Deref for Surface<'a> {
    type Target = Writer<'a>;
    fn deref(&self) -> &Self::Target {
        &self.writer
    }
}

impl DerefMut for Surface<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.writer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PageSettings, Size, SpanTag};

    #[test]
    fn a_drawing_panic_is_recoverable_with_open_graphics_and_tag_scopes() {
        let mut document = krilla::Document::new();
        let mut page = document.start_page_with(PageSettings::new(Size::from_wh(612.0, 792.0).unwrap()));
        let error = paint_surface(page.surface(), |canvas| {
            canvas.push_transform(&Transform::from_translate(1.0, 1.0));
            canvas.start_tagged(ContentTag::Span(SpanTag::empty()));
            std::panic::resume_unwind(Box::new("interrupted PDF drawing"));
        });
        page.finish();
        assert!(matches!(error, Err(PdfError::Write(message)) if message.contains("interrupted PDF drawing")));
    }
}
