//! Resolve print settings from page metadata and the values entered in the dialog.

use std::fmt;

use skaf_pdf_engine::print::{
    self as pdf, Binding, BookletSubset, Content, Layout, Orientation, PageOrder, Settings,
    SizeMode, Subset,
};
use skaf_pdf_engine::render::PageInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Range,
    Scale,
    Tile,
    Overlap,
    Sheets,
}

#[derive(Debug)]
pub(super) enum PlanError {
    Field(Field, String),
    Pages(pdf::PrintError),
}

impl PlanError {
    pub(super) fn field(&self) -> Option<Field> {
        match self {
            Self::Field(field, _) => Some(*field),
            Self::Pages(_) => None,
        }
    }
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Field(_, message) => f.write_str(message),
            Self::Pages(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PlanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Field(..) => None,
            Self::Pages(error) => Some(error),
        }
    }
}

pub(super) struct Plan {
    pub(super) settings: Settings,
    pub(super) booklet_range: Option<(usize, usize)>,
}

pub(super) enum PageSelection<'a> {
    All,
    Listed(&'a [usize]),
    Range(&'a str),
}

pub(super) enum LayoutInput<'a> {
    Size(SizeMode),
    CustomScale(&'a str),
    Poster {
        scale: &'a str,
        overlap: &'a str,
        cut_marks: bool,
    },
    Multiple {
        per_sheet: usize,
        order: PageOrder,
        border: bool,
        auto_rotate: bool,
    },
    Booklet {
        sheets: &'a str,
        binding: Binding,
        subset: BookletSubset,
    },
}

pub(super) struct Request<'a> {
    pub(super) selection: PageSelection<'a>,
    pub(super) subset: Subset,
    pub(super) reverse: bool,
    pub(super) layout: LayoutInput<'a>,
    pub(super) paper: (f64, f64),
    pub(super) orientation: Orientation,
    pub(super) content: Content,
    pub(super) as_image: bool,
    pub(super) grayscale: bool,
    pub(super) dpi: usize,
}

pub(super) fn range_pages(
    pages: &[PageInfo],
    range: &str,
    subset: Subset,
    reverse: bool,
) -> Result<Vec<usize>, pdf::PrintError> {
    let labels = pages
        .iter()
        .map(|page| page.label.clone())
        .collect::<Vec<_>>();
    pdf::select_pages(labels.len(), Some(range), &labels, subset, reverse)
}

pub(super) const SCALE_RANGE: std::ops::RangeInclusive<f64> = 1. ..=6400.;

fn scale(value: &str, field: Field) -> Result<f64, PlanError> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| SCALE_RANGE.contains(n))
        .ok_or_else(|| PlanError::Field(field, "Enter a scale from 1 to 6,400%.".into()))
}

fn overlap(value: &str) -> Result<f64, PlanError> {
    let mm = value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.)
        .ok_or_else(|| {
            PlanError::Field(Field::Overlap, "Enter an overlap of 0 mm or more.".into())
        })?;
    Ok(mm * 72. / 25.4)
}

fn booklet_range(value: &str, selected_pages: usize) -> Result<Option<(usize, usize)>, PlanError> {
    let range = value.trim();
    if range.is_empty() {
        return Ok(None);
    }
    let (first, last) = range.split_once('-').unwrap_or((range, range));
    let parse = |value: &str| {
        value.trim().parse::<usize>().map_err(|_| {
            PlanError::Field(
                Field::Sheets,
                "Enter one sheet or a range, such as 1-3.".into(),
            )
        })
    };
    let (first, last) = (parse(first)?, parse(last)?);
    let count = selected_pages.div_ceil(4);
    if first == 0 || first > last || last > count {
        return Err(PlanError::Field(
            Field::Sheets,
            format!("Choose sheets between 1 and {count}."),
        ));
    }
    Ok(Some((first, last)))
}

pub(super) fn plan(request: Request<'_>, metadata: &[PageInfo]) -> Result<Plan, PlanError> {
    let pages = match request.selection {
        PageSelection::All => {
            pdf::select_pages(metadata.len(), None, &[], request.subset, request.reverse)
                .map_err(PlanError::Pages)?
        }
        PageSelection::Listed(pages) => {
            pdf::select_listed(metadata.len(), pages, request.subset, request.reverse)
                .map_err(PlanError::Pages)?
        }
        PageSelection::Range(range) => {
            if range.trim().is_empty() {
                return Err(PlanError::Field(
                    Field::Range,
                    "Enter a page range, such as 1, 3-5.".into(),
                ));
            }
            range_pages(metadata, range, request.subset, request.reverse).map_err(|error| {
                PlanError::Field(
                    Field::Range,
                    format!("{error}. Check the range and page subset."),
                )
            })?
        }
    };
    let mut sheets = None;
    let layout = match request.layout {
        LayoutInput::Size(mode) => Layout::Size(mode),
        LayoutInput::CustomScale(value) => {
            Layout::Size(SizeMode::Custom(scale(value, Field::Scale)?))
        }
        LayoutInput::Poster {
            scale: value,
            overlap: mm,
            cut_marks,
        } => Layout::Poster {
            scale: scale(value, Field::Tile)?,
            overlap: overlap(mm)?,
            cut_marks,
        },
        LayoutInput::Multiple {
            per_sheet,
            order,
            border,
            auto_rotate,
        } => {
            let mut layout = Layout::multiple(per_sheet);
            if let Layout::Multiple {
                order: value,
                border: bordered,
                auto_rotate: rotate,
                ..
            } = &mut layout
            {
                *value = order;
                *bordered = border;
                *rotate = auto_rotate;
            }
            layout
        }
        LayoutInput::Booklet {
            sheets: value,
            binding,
            subset,
        } => {
            sheets = booklet_range(value, pages.len())?;
            Layout::Booklet {
                binding,
                subset,
                creep: 0.,
            }
        }
    };
    Ok(Plan {
        settings: Settings {
            pages,
            layout,
            paper: request.paper,
            orientation: request.orientation,
            content: request.content,
            raster: (request.as_image || request.grayscale).then(|| pdf::Raster {
                dpi: request.dpi as f64,
                grayscale: request.grayscale,
                ..Default::default()
            }),
            ..Default::default()
        },
        booklet_range: sheets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> Vec<PageInfo> {
        ["Cover", "i", "ii", "Chapter", "Index"]
            .into_iter()
            .map(|label| PageInfo {
                width: 612.,
                height: 792.,
                label: label.into(),
                crop: [0., 0., 612., 792.],
                rotation: 0,
            })
            .collect()
    }

    fn request(layout: LayoutInput<'_>) -> Request<'_> {
        Request {
            selection: PageSelection::All,
            subset: Subset::All,
            reverse: false,
            layout,
            paper: (612., 792.),
            orientation: Orientation::Portrait,
            content: Content::default(),
            as_image: false,
            grayscale: false,
            dpi: 300,
        }
    }

    fn field_error(request: Request<'_>, metadata: &[PageInfo]) -> Option<Field> {
        plan(request, metadata).err().expect("field error").field()
    }

    #[test]
    fn applies_page_labels_order_and_subset() {
        let pages = metadata();
        let mut input = request(LayoutInput::Size(SizeMode::Fit));
        input.selection = PageSelection::Range("Index, Cover-ii");
        input.subset = Subset::Odd;
        input.reverse = true;
        assert_eq!(plan(input, &pages).unwrap().settings.pages, [2, 0, 4]);

        let mut input = request(LayoutInput::Size(SizeMode::Fit));
        input.selection = PageSelection::Listed(&[3, 1, 0]);
        input.subset = Subset::Even;
        assert_eq!(plan(input, &pages).unwrap().settings.pages, [3, 1]);

        for range in [" ", "missing"] {
            let mut input = request(LayoutInput::Size(SizeMode::Fit));
            input.selection = PageSelection::Range(range);
            assert_eq!(field_error(input, &pages), Some(Field::Range));
        }
        for listed in [&[][..], &[pages.len()][..]] {
            let mut input = request(LayoutInput::Size(SizeMode::Fit));
            input.selection = PageSelection::Listed(listed);
            assert!(matches!(plan(input, &pages), Err(PlanError::Pages(_))));
        }
    }

    #[test]
    fn validates_only_the_active_scale_fields_and_converts_overlap_to_points() {
        let pages = metadata();
        let fixed = plan(request(LayoutInput::Size(SizeMode::Fit)), &pages).unwrap();
        assert!(matches!(fixed.settings.layout, Layout::Size(SizeMode::Fit)));
        assert_eq!(
            field_error(request(LayoutInput::CustomScale("0")), &pages),
            Some(Field::Scale),
        );
        let custom = plan(request(LayoutInput::CustomScale(" 6400 ")), &pages).unwrap();
        assert!(matches!(
            custom.settings.layout,
            Layout::Size(SizeMode::Custom(6400.))
        ));

        let poster = |scale, overlap| {
            request(LayoutInput::Poster {
                scale,
                overlap,
                cut_marks: true,
            })
        };
        let settings = plan(poster("100", "25.4"), &pages).unwrap().settings;
        let Layout::Poster {
            scale,
            overlap,
            cut_marks,
        } = settings.layout
        else {
            panic!("expected Poster layout")
        };
        assert_eq!(scale, 100.);
        assert!((overlap - 72.).abs() < 1e-10);
        assert!(cut_marks);
        assert_eq!(field_error(poster("NaN", "0"), &pages), Some(Field::Tile));
        assert_eq!(
            field_error(poster("100", "-1"), &pages),
            Some(Field::Overlap)
        );
    }

    #[test]
    fn applies_booklet_sheet_range_to_selected_pages() {
        let pages = metadata();
        let booklet = |sheets| {
            request(LayoutInput::Booklet {
                sheets,
                binding: Binding::default(),
                subset: BookletSubset::BothSides,
            })
        };
        let planned = plan(booklet("2"), &pages).unwrap();
        assert_eq!(planned.booklet_range, Some((2, 2)));
        assert_eq!(plan(booklet(""), &pages).unwrap().booklet_range, None);
        for invalid in ["3", "2-1", "0", "1-a"] {
            assert_eq!(field_error(booklet(invalid), &pages), Some(Field::Sheets));
        }
        let mut filtered = booklet("2");
        filtered.subset = Subset::Even;
        assert_eq!(field_error(filtered, &pages), Some(Field::Sheets));
    }

    #[test]
    fn configures_multiple_and_raster_settings() {
        let mut input = request(LayoutInput::Multiple {
            per_sheet: 4,
            order: PageOrder::Vertical,
            border: true,
            auto_rotate: false,
        });
        input.grayscale = true;
        input.dpi = 600;
        let settings = plan(input, &metadata()).unwrap().settings;
        assert!(matches!(
            settings.layout,
            Layout::Multiple {
                order: PageOrder::Vertical,
                border: true,
                auto_rotate: false,
                ..
            }
        ));
        assert_eq!(settings.paper, (612., 792.));
        let raster = settings.raster.unwrap();
        assert_eq!(raster.dpi, 600.);
        assert!(raster.grayscale);
    }

    #[test]
    fn scale_boundaries_and_raster_modes_are_independent() {
        let pages = metadata();
        for invalid in ["0.999", "6400.001", "inf", ""] {
            assert_eq!(
                field_error(request(LayoutInput::CustomScale(invalid)), &pages),
                Some(Field::Scale),
            );
        }
        let fixed = || request(LayoutInput::CustomScale("1"));
        let vector = plan(fixed(), &pages).unwrap().settings;
        assert!(matches!(vector.layout, Layout::Size(SizeMode::Custom(1.))));
        assert!(vector.raster.is_none());

        let mut raster = fixed();
        raster.as_image = true;
        let result = plan(raster, &pages).unwrap().settings.raster.unwrap();
        assert_eq!(result.dpi, 300.);
        assert!(!result.grayscale);
    }
}
