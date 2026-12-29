use crate::{alignment, geometry::normalized};
use skaf_pdf_engine::{Edit, FieldProps, FormField, NewField};
use std::collections::BTreeSet;

pub(super) use crate::geometry::Rect;
pub(super) type Pos = [f64; 2];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Check,
    Radio,
    Signature,
    Comb,
    Date,
    Dropdown,
    List,
}

impl Kind {
    fn base_name(self) -> &'static str {
        match self {
            Self::Radio => "Group",
            Self::Text => "Text",
            Self::List => "List",
            Self::Comb => "Comb",
            Self::Signature => "Signature",
            Self::Dropdown => "Dropdown",
            Self::Check => "Checkbox",
            Self::Date => "Date",
        }
    }

    pub(super) fn size(self) -> [f64; 2] {
        match self {
            Self::Check | Self::Radio => [16., 16.],
            Self::Signature => [164., 42.],
            Self::List => [134., 72.],
            Self::Date => [94., 22.],
            _ => [134., 22.],
        }
    }

    pub(super) fn centered(self, [width, height]: Pos) -> Rect {
        let [w, h] = self.size();
        let (w, h) = (w.min(width), h.min(height));
        [
            (width - w) / 2.,
            (height - h) / 2.,
            (width + w) / 2.,
            (height + h) / 2.,
        ]
    }

    pub(super) fn field(self, group: Option<&FormField>) -> NewField {
        let options = || vec!["Option 1".into(), "Option 2".into()];
        match self {
            Self::Text => NewField::Text { multiline: false },
            Self::Check => NewField::CheckBox,
            Self::Radio => {
                let mut used = BTreeSet::new();
                if let Some(field) = group {
                    for (i, widget) in field.widgets.iter().enumerate() {
                        used.extend(field.export_of(i));
                        used.extend(widget.on_state.as_deref());
                    }
                }
                let next = used.len() + 1;
                let export = (1..next)
                    .map(|i| format!("Option {i}"))
                    .find(|s| !used.contains(s.as_str()))
                    .unwrap_or_else(|| format!("Option {next}"));
                NewField::Radio {
                    group: group.map(|f| f.name.clone()),
                    export,
                }
            }
            Self::Signature => NewField::Signature,
            Self::Comb => NewField::Comb { cells: 8 },
            Self::Date => NewField::Date,
            Self::Dropdown => NewField::Combo {
                options: options(),
                editable: false,
            },
            Self::List => NewField::List {
                options: options(),
                multi: false,
            },
        }
    }
}

const GRIP_RADIUS: f64 = 4.;
pub(super) const GRIP_HIT_RADIUS: f64 = 9.;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Create(Kind),
    Move,
    Resize(usize),
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    pub(super) start: Pos,
    pub(super) original: Rect,
    pub(super) preview: Rect,
    pub(super) operation: Operation,
}

fn corners([x, y, u, v]: Rect) -> [Pos; 4] {
    [[x, y], [u, y], [u, v], [x, v]]
}

/// Position the same handles for painting and picking. Spread close corners apart so
/// small fields remain movable, and keep every visible knob inside the paper.
pub(super) fn grip_centers(rect: Rect, page: Pos, zoom: f32) -> [Pos; 4] {
    let rect = rect.map(|value| value * f64::from(zoom));
    let page = page.map(|value| value * f64::from(zoom));
    let ends = |axis: usize| {
        let start = rect[axis];
        let end = rect[axis + 2];
        let extent = page[axis];
        let radius = GRIP_RADIUS.min(extent / 2.);
        let span = (end - start)
            .max(3. * GRIP_HIT_RADIUS)
            .min(extent - 2. * radius);
        let lo = ((start + end - span) / 2.).clamp(radius, (extent - radius - span).max(radius));
        [lo, lo + span]
    };
    let [x, u] = ends(0);
    let [y, v] = ends(1);
    corners([x, y, u, v])
}

pub(super) fn pick_grip(rect: Rect, page: Pos, zoom: f32, at: Pos) -> Option<usize> {
    let [x, y] = at.map(|value| value * f64::from(zoom));
    grip_centers(rect, page, zoom)
        .into_iter()
        .enumerate()
        .filter_map(|(index, [u, v])| {
            let dx = (x - u).abs();
            let dy = (y - v).abs();
            (dx <= GRIP_HIT_RADIUS && dy <= GRIP_HIT_RADIUS).then_some((index, dx.hypot(dy)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

pub(super) fn contains([x, y, u, v]: Rect, [px, py]: Pos) -> bool {
    (x..=u).contains(&px) && (y..=v).contains(&py)
}

pub(super) fn overlaps(a: Rect, b: Rect) -> bool {
    (0..2).all(|axis| a[axis].max(b[axis]) + 0.5 < a[axis + 2].min(b[axis + 2]))
}

pub(super) fn translated([x, y, u, v]: Rect, [dx, dy]: Pos, [width, height]: Pos) -> Rect {
    let dx = dx.max(-x).min(width - u);
    let dy = dy.max(-y).min(height - v);
    [x + dx, y + dy, u + dx, v + dy]
}

impl Drag {
    pub(super) fn update(self, at: Pos, page: Pos, zoom: f32, snap: alignment::Snap) -> Rect {
        let [x, y] = self.start;
        let delta = [at[0] - x, at[1] - y];
        let click = delta[0].abs().max(delta[1].abs()) * f64::from(zoom) < 3.;
        match self.operation {
            Operation::Create(kind) if click => {
                let [w, h] = kind.size();
                let [x, y] = snap.point(self.start);
                translated([0., 0., w.min(page[0]), h.min(page[1])], [x, y], page)
            }
            Operation::Create(_) => normalized(snap.point(self.start), snap.point(at)),
            _ if click => self.original,
            Operation::Move => translated(
                self.original,
                snap.movement(self.original, delta, false),
                page,
            ),
            Operation::Resize(i) => {
                let points = corners(self.original);
                let a = points[i];
                normalized(
                    points[(i + 2) % 4],
                    snap.point([
                        (a[0] + delta[0]).clamp(0., page[0]),
                        (a[1] + delta[1]).clamp(0., page[1]),
                    ]),
                )
            }
        }
    }
}

pub(super) struct Placement {
    pub(super) edit: Edit,
    pub(super) name: String,
    pub(super) index: usize,
}

pub(super) fn place(
    kind: Kind,
    page: usize,
    rotation: u16,
    rect: Rect,
    fields: &[FormField],
    group: Option<&FormField>,
) -> Placement {
    let index = group.map_or(0, |g| g.widgets.len());
    let name = if let Some(group) = group {
        group.name.clone()
    } else {
        let base = kind.base_name();
        let taken: BTreeSet<_> = fields
            .iter()
            .map(|f| f.name.split('.').next().unwrap_or_default())
            .collect();
        let next = taken.len() + 1;
        (1..next)
            .map(|i| format!("{base}{i}"))
            .find(|n| !taken.contains(n.as_str()))
            .unwrap_or_else(|| format!("{base}{next}"))
    };
    let add = Edit::AddField {
        page,
        rect,
        kind: kind.field(group),
        name: Some(name.clone()),
    };
    let edit = if rotation == 0 {
        add
    } else {
        let props = FieldProps {
            rotation: Some((index, rotation.into())),
            rect: Some((index, rect)),
            ..Default::default()
        };
        Edit::Batch {
            label: "Add form field".into(),
            edits: vec![
                add,
                Edit::SetFieldProps {
                    name: name.clone(),
                    props: Box::new(props),
                },
            ],
        }
    };
    Placement { edit, name, index }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_placement_fits_paper_smaller_than_the_field() {
        assert_eq!(Kind::Text.centered([40., 42.]), [0., 10., 40., 32.]);
    }

    #[test]
    fn rotated_field_includes_exact_geometry_in_one_edit() {
        let rect = [24., 50., 180., 78.];
        let placement = place(Kind::Text, 2, 90, rect, &[], None);
        assert_eq!(placement.name, "Text1");
        let Edit::Batch { edits, .. } = placement.edit else {
            panic!("expected an atomic placement")
        };
        let [
            Edit::AddField {
                page: 2,
                rect: bounds,
                name,
                ..
            },
            Edit::SetFieldProps {
                name: target,
                props,
            },
        ] = edits.as_slice()
        else {
            panic!("expected field followed by widget properties")
        };
        assert_eq!(name.as_ref(), Some(target));
        assert_eq!(bounds, &rect);
        assert_eq!(props.rect, Some((0, rect)));
        assert_eq!(props.rotation, Some((0, 90)));
    }

    #[test]
    fn drag_threshold_is_in_screen_pixels_and_snaps_after_crossing() {
        let page = [100., 100.];
        let free = alignment::Settings::default().snap(page, 2.);
        let grid = alignment::Settings {
            snap_grid: true,
            ..Default::default()
        }
        .snap(page, 2.);
        let original = [20., 20., 40., 40.];
        let mut drag = Drag {
            start: [20., 20.],
            original,
            preview: original,
            operation: Operation::Create(Kind::Check),
        };
        assert_eq!(
            drag.update([21.49, 21.49], page, 2., free),
            [20., 20., 36., 36.]
        );
        assert_eq!(
            drag.update([21.5, 19.], page, 2., free),
            [20., 19., 21.5, 20.]
        );
        assert_eq!(drag.update([2., 52.], page, 2., grid), [0., 24., 24., 48.]);
        drag.operation = Operation::Move;
        assert_eq!(drag.update([21., 21.], page, 2., grid), original);
        assert_eq!(
            drag.update([46., 27.], page, 2., grid),
            [48., 24., 68., 44.]
        );
        assert_eq!(
            drag.update([-5., 130.], page, 2., free),
            [0., 80., 20., 100.]
        );
        drag.operation = Operation::Resize(0);
        assert_eq!(
            drag.update([-1., 120.], page, 2., free),
            [0., 40., 40., 100.]
        );
        assert_eq!(drag.update([4., 23.], page, 2., grid), [0., 24., 40., 40.]);
        assert!(contains(original, [40., 40.]));
        assert!(!overlaps(original, [39.5, 20., 60., 40.]));
        assert!(overlaps(original, [39.49, 20., 60., 40.]));
    }

    #[test]
    fn radio_placement_avoids_existing_names_and_exports() {
        let mut session = skaf_pdf_engine::Session::new();
        let bytes = session.create_blank(200., 200., 1).unwrap();
        let id = session.open_new("fields.pdf", bytes).unwrap();
        let rect = [10., 10., 26., 26.];
        session
            .apply(id, place(Kind::Radio, 0, 0, rect, &[], None).edit)
            .unwrap();
        let fields = &session.get(id).unwrap().form;
        let next = place(Kind::Radio, 0, 0, rect, fields, None);
        assert_eq!(next.name, "Group2");
        let option = place(Kind::Radio, 0, 0, rect, fields, Some(&fields[0]));
        assert_eq!(option.index, 1);
        assert!(
            matches!(option.edit, Edit::AddField{ kind: NewField::Radio{group:Some(group),export}, .. } if group=="Group1" && export=="Option 2")
        );
    }
}
