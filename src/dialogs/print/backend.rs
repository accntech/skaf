//! Prepare the same imposed PDF for preview and output.
use std::ops::Range;
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow, ensure};
use baya_pdf_engine::{
    DocId, EditError, Session,
    print::{
        self, BookletSubset, Layout, PageOrder, Settings, Sheet,
        spool::{self, Duplex, Printer},
    },
    render::{PRINT_TAG, PageRenderer, RenderConfig, RenderRequest},
};
use gpui::RenderImage;

type OpenSnapshot = Box<dyn FnOnce() -> Result<(Session, DocId), EditError> + Send>;

pub(super) struct Snapshot {
    open: OpenSnapshot,
    can_save: bool,
    layers: Vec<bool>,
}

pub(super) fn can_save(doc: &baya_pdf_engine::Document) -> bool {
    doc.allows_copying()
        && doc
            .permissions()
            .is_none_or(|access| access.print_high_quality())
}

pub(super) fn capture(session: &Session, id: DocId) -> Result<Snapshot> {
    let doc = session.get(id).context("The source PDF was closed.")?;
    ensure!(doc.allows_printing(), "This PDF does not allow printing.");
    let can_save = can_save(doc);
    Ok(Snapshot {
        open: Box::new(session.output_copy_job(id)?),
        can_save,
        layers: doc.info.layers.iter().map(|layer| layer.visible).collect(),
    })
}

#[cfg(test)]
thread_local! {
    pub(super) static TEST_PRINTERS: std::cell::Cell<Vec<Printer>> = const { std::cell::Cell::new(Vec::new()) };
}

pub(super) fn discover() -> Vec<Printer> {
    #[cfg(test)]
    return TEST_PRINTERS.take();
    #[cfg(not(test))]
    spool::printers()
}

#[derive(Clone)]
pub(super) struct Prepared {
    bytes: Arc<Vec<u8>>,
    sheets: Arc<Vec<Sheet>>,
    layout: Layout,
    paper: (f64, f64),
    can_save: bool,
    grey_pages: bool,
}

pub(super) fn prepare(
    snapshot: Snapshot,
    settings: &Settings,
    booklet_range: Option<(usize, usize)>,
) -> Result<Prepared> {
    let (mut session, id) = (snapshot.open)()?;
    for (layer, visible) in snapshot.layers.into_iter().enumerate() {
        session.set_layer_visible(id, layer, visible);
    }
    let doc = session.get(id).context("The source PDF was closed.")?;
    let sizes = doc
        .info
        .pages
        .iter()
        .map(|p| (f64::from(p.width), f64::from(p.height)))
        .collect::<Vec<_>>();
    let mut sheets = print::layout(&sizes, settings)?;
    let side_range = booklet_range
        .map(|(first, last)| booklet_sides(settings.layout, sheets.len(), first, last))
        .transpose()?;
    let mut bytes = Arc::new(session.print_pdf(id, settings)?);
    if let Some(range) = side_range.filter(|range| range.len() != sheets.len()) {
        let imposed = session.open("Print sheets", None, bytes, None)?;
        bytes = session.extract(imposed, &range.clone().collect::<Vec<_>>())?;
        sheets = sheets.drain(range).collect();
    }
    Ok(Prepared {
        bytes,
        sheets: Arc::new(sheets),
        layout: settings.layout,
        paper: settings.paper,
        can_save: snapshot.can_save,
        grey_pages: settings
            .raster
            .as_ref()
            .is_some_and(|raster| raster.grayscale || raster.black_only),
    })
}

fn booklet_sides(
    layout: Layout,
    side_count: usize,
    first: usize,
    last: usize,
) -> Result<Range<usize>> {
    let Layout::Booklet { subset, .. } = layout else {
        anyhow::bail!("A sheet range is only available for booklets.");
    };
    let sides = if subset == BookletSubset::BothSides {
        2
    } else {
        1
    };
    ensure!(
        first > 0 && first <= last && last <= side_count / sides,
        "Enter a booklet sheet range from 1 to {}.",
        side_count / sides
    );
    Ok((first - 1) * sides..last * sides)
}

impl Prepared {
    pub(super) fn sheets(&self) -> &[Sheet] {
        &self.sheets
    }

    pub(super) fn preview(&self, index: usize) -> Result<Arc<RenderImage>> {
        let &(width, height) = &self
            .sheets
            .get(index)
            .context("This print side is unavailable.")?
            .size;
        let scale = (960. / width.max(height)) as f32;
        let config = RenderConfig {
            for_print: true,
            ..Default::default()
        };
        let mut renderer = PageRenderer::new(self.bytes.clone(), config);
        let rendered = renderer.render(RenderRequest {
            page: index,
            scale,
            tag: PRINT_TAG,
            ..Default::default()
        });
        if let Some(error) = rendered.error {
            return Err(anyhow!(error));
        }
        crate::content::raster(rendered.width, rendered.height, rendered.rgba.to_vec())
    }

    pub(super) fn pdf(&self) -> Result<Arc<Vec<u8>>> {
        ensure!(
            self.can_save,
            "This PDF’s permissions prevent saving a print copy."
        );
        Ok(self.bytes.clone())
    }

    pub(super) fn print(
        &self,
        printer: &Printer,
        copies: u32,
        duplex: Option<Duplex>,
        driver_options: Vec<(String, String)>,
    ) -> Result<String> {
        let mut job = self.job(printer, copies, duplex)?;
        ensure!(!cfg!(test), "Native printing is disabled in tests.");
        job.options.extend(driver_options);
        let gdi = spool::gdi_driver(&printer.name);
        let payload = if cfg!(windows) {
            std::borrow::Cow::Owned(baya_pdf_engine::spooler::spooler_copy(
                (*self.bytes).clone(),
                &mut job,
                gdi,
            ))
        } else {
            std::borrow::Cow::Borrowed(self.bytes.as_slice())
        };
        Ok(spool::submit(&payload, &job)?)
    }

    fn job(&self, printer: &Printer, copies: u32, duplex: Option<Duplex>) -> Result<spool::Job> {
        ensure!(
            (1..=999).contains(&copies),
            "Enter between 1 and 999 copies."
        );
        let duplex = match self.layout {
            Layout::Booklet { subset, .. } => {
                ensure!(
                    subset != BookletSubset::BothSides || printer.two_sided != Some(false),
                    "This printer does not support two-sided printing. Print the front and back separately."
                );
                Some(print::booklet_duplex(subset))
            }
            Layout::Multiple {
                order: PageOrder::CutStack,
                ..
            } => Some(Duplex::Off),
            _ => duplex,
        };
        ensure!(
            !matches!(duplex, Some(Duplex::LongEdge | Duplex::ShortEdge))
                || printer.two_sided != Some(false),
            "This printer does not support two-sided printing."
        );
        let mut options = vec![print::paper_media_option(None, self.paper)];
        print::add_cups_orientation(&mut options, &self.sheets);
        Ok(spool::Job {
            printer: Some(printer.name.clone()),
            copies,
            duplex,
            grey_pages: self.grey_pages,
            options,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn booklet_sheet_range_keeps_both_sides_in_order() -> Result<()> {
        let booklet = |subset| Layout::Booklet {
            subset,
            binding: print::Binding::Left,
            creep: 0.,
        };
        assert_eq!(
            booklet_sides(booklet(BookletSubset::BothSides), 6, 2, 3)?,
            2..6
        );
        assert_eq!(
            booklet_sides(booklet(BookletSubset::BackOnly), 3, 2, 3)?,
            1..3
        );
        assert!(booklet_sides(booklet(BookletSubset::BothSides), 6, 2, 4).is_err());
        assert!(booklet_sides(booklet(BookletSubset::BothSides), 6, 0, 1).is_err());
        assert!(booklet_sides(Layout::default(), 6, 1, 2).is_err());
        Ok(())
    }

    #[test]
    fn imposed_booklet_preview_and_output_have_the_selected_sides() -> Result<()> {
        let mut session = Session::new();
        let bytes = session.create_blank(612., 792., 12)?;
        let id = session.open("Booklet.pdf", None, bytes, None)?;
        let settings = Settings {
            pages: (0..12).collect(),
            paper: (612., 792.),
            orientation: print::Orientation::Auto,
            layout: Layout::Booklet {
                subset: BookletSubset::BothSides,
                binding: print::Binding::Left,
                creep: 0.,
            },
            content: print::Content::Document,
            crops: vec![],
            raster: None,
            area: None,
        };
        let prepared = prepare(capture(&session, id)?, &settings, Some((2, 2)))?;
        assert_eq!(prepared.sheets().len(), 2);
        assert_eq!(
            print::sheet_pages(prepared.sheets()),
            vec![vec![9, 2], vec![3, 8]]
        );
        assert!(prepared.preview(1).is_ok());
        assert!(prepared.preview(2).is_err());
        let renderer = PageRenderer::new(prepared.pdf()?, RenderConfig::default());
        assert_eq!(renderer.page_count(), 2);
        let mut printer = Printer {
            name: "Office".into(),
            description: String::new(),
            default: true,
            two_sided: Some(true),
        };
        let job = prepared.job(&printer, 2, Some(Duplex::Off))?;
        assert_eq!(job.copies, 2);
        assert_eq!(job.duplex, Some(Duplex::ShortEdge));
        printer.two_sided = Some(false);
        assert!(prepared.job(&printer, 2, None).is_err());
        Ok(())
    }

    #[test]
    fn restricted_user_can_preview_low_resolution_print_but_cannot_save_pdf() -> Result<()> {
        use baya_pdf_engine::{Algorithm, Edit, Printing, Protection};

        let mut session = Session::new();
        let id = session.open_new("Protected.pdf", session.create_blank(300., 400., 1)?)?;
        session.apply(
            id,
            Edit::Protect(Protection {
                open_password: Some("user".into()),
                permissions_password: Some("owner".into()),
                algorithm: Algorithm::Aes128,
                printing: Printing::Low,
                copy: true,
                ..Default::default()
            }),
        )?;
        let bytes = session.save_bytes(id)?;
        let reader = session.open("Protected.pdf", None, bytes.clone(), Some("user"))?;
        let owner = session.open("Protected.pdf", None, bytes, Some("owner"))?;
        let snapshot = capture(&session, reader)?;
        assert!(!snapshot.can_save);
        assert!(capture(&session, owner)?.can_save);
        let settings = Settings {
            pages: vec![0],
            paper: (612., 792.),
            orientation: print::Orientation::Auto,
            layout: Layout::default(),
            content: print::Content::Document,
            crops: vec![],
            raster: None,
            area: None,
        };
        let prepared = prepare(snapshot, &settings, None)?;
        assert!(prepared.preview(0).is_ok());
        assert!(prepared.pdf().is_err());
        Ok(())
    }
}
