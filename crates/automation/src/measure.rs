//! Measurement tools share the engine's PDF user-space geometry and scale semantics.
use crate::{Args, Automation, Result, failed};
use serde_json::{Value, json};
use skaf_pdf_engine::{
    Edit, Style,
    measure::{self, Kind, NewMeasurement, PageUnit, Scale, length::parse_length},
};

use crate::printing::bad;
use skaf_pdf_engine::{
    Document,
    measure::{
        Point,
        groups::{At, GroupEdit},
    },
};
fn distance_arg(a: &Args) -> Result<(Option<f64>, String)> {
    let mut given = a.opt_str("unit")?.map(String::from);
    let distance = match a.get("distance") {
        Some(Value::String(text)) => {
            let length = parse_length(text).map_err(failed)?;
            if let Some(kind) = length.unit {
                let label = kind.label();
                if let Some(other) = &given
                    && !other.trim().eq_ignore_ascii_case(label)
                {
                    return Err(failed(format!("distance {text:?} is in {label} but unit is {other}; pass one or make them agree")));
                }
                given = Some(label.into());
            }
            Some(length.value)
        }
        _ => a.opt_num("distance")?,
    };
    Ok((distance, given.unwrap_or_else(|| "in".into())))
}
struct Drawing<'a> {
    doc: &'a Document,
    page: usize,
}
impl Drawing<'_> {
    fn user(&self, p: Point) -> Result<Point> {
        self.doc.measurement_to_user(self.page, p).map_err(failed)
    }
    fn view(&self, p: Point) -> Result<Point> {
        self.doc.measurement_to_view(self.page, p).map_err(failed)
    }
    fn circle(&self, c: &mut Option<measure::circle::Circle>) -> Result<()> {
        if let Some(fit) = c {
            let factor = measure::distance(self.view([0., 0.])?, self.view([1., 0.])?);
            fit.center = self.view(fit.center)?;
            fit.radius *= factor;
            fit.residual *= factor;
        }
        Ok(())
    }
    fn vertices(&self, a: &Args) -> Result<Vec<Point>> {
        let Some(list) = a.0["points"].as_array() else { return Err(bad("points must be arrays of [x,y]")) };
        if list.len() > measure::MAX_POINTS {
            return Err(bad("at most 2048 measurement vertices are allowed"));
        }
        list.iter()
            .map(|v| {
                let [x, y] = v.as_array().map(Vec::as_slice).unwrap_or_default() else {
                    return Err(failed("each measurement point needs two coordinates"));
                };
                let p = [x.as_f64().ok_or_else(|| failed("invalid x coordinate"))?, y.as_f64().ok_or_else(|| failed("invalid y coordinate"))?];
                if p.iter().any(|v| !(0.0..=1e9).contains(&v.abs())) {
                    return Err(failed("measurement coordinates must be finite and within 1e9 points"));
                }
                self.user(p)
            })
            .collect()
    }
    fn scaled(&self, a: &Args) -> Result<(Scale, Vec<Point>)> {
        let vertices = self.vertices(a)?;
        let first = vertices.first().ok_or_else(|| failed("measurement needs points"))?;
        Ok((self.doc.measurement_scale(self.page, *first).map_err(failed)?, vertices))
    }
    fn calibration(&self, a: &Args) -> Result<Option<Scale>> {
        let precision = u8::try_from(a.opt_int("precision")?.unwrap_or(2)).map_err(|_| failed("precision must be between 0 and 6"))?;
        let (distance, unit) = distance_arg(a)?;
        let modes = ["points", "units_per_point", "page_distance"].map(|k| a.get(k).is_some());
        if modes.iter().filter(|&&v| v).count() > 1 {
            return Err(failed("pass one of calibration points, units_per_point or page_distance"));
        }
        if !modes[2] && a.get("page_unit").is_some() {
            return Err(failed("page_unit is the unit of page_distance; pass page_distance too"));
        }
        if modes[0] {
            let pts = self.vertices(a)?;
            let [left, right] = pts.as_slice() else { return Err(failed("scale calibration needs exactly two points")) };
            let actual = distance.ok_or_else(|| failed("calibration needs a real-world distance"))?;
            return Scale::calibrate(*left, *right, actual, &unit, precision).map(Some).map_err(failed);
        }
        if !modes[1] && !modes[2] {
            return Ok(None);
        }
        let (start, end) = (self.user([0., 0.])?, self.user([1., 0.])?);
        let scale = if let Some(factor) = a.opt_num("units_per_point")? {
            Scale::calibrate(start, end, factor, &unit, precision)
        } else {
            let explicit = a.opt_str("page_unit")?;
            let paper = PageUnit::from_label(explicit.unwrap_or(&unit)).ok_or_else(|| {
                failed(if explicit.is_some() {
                    "page_unit must be pt, in, mm or cm"
                } else {
                    "pass page_unit (pt, in, mm or cm) when unit is not one of them"
                })
            })?;
            let real = distance.ok_or_else(|| failed("a scale ratio needs the real-world distance"))?;
            Scale::ratio(start, end, a.opt_num("page_distance")?.ok_or_else(|| Args::missing("page_distance"))?, paper, real, &unit, precision)
        };
        scale.map(Some).map_err(failed)
    }
}
impl Automation {
    fn drawing(&self, a: &Args) -> Result<Drawing<'_>> {
        Ok(Drawing { doc: self.doc(a)?, page: self.page(a)? })
    }
    pub(crate) fn measurement_add(&mut self, a: &Args, kind: Kind) -> Result<Value> {
        let drawing = self.drawing(a)?;
        let (scale, points) = drawing.scaled(a)?;
        let author = a.author()?;
        let label = a.opt_str("label")?.unwrap_or_default().to_owned();
        let style = Style { color: [0., 0.47, 0.84], ..Default::default() };
        let mark = NewMeasurement { page: drawing.page, kind, scale, style, author, label, points };
        self.apply(a, Edit::AddMeasurement(mark))
    }
    pub(crate) fn measurement_info(&self, a: &Args) -> Result<Value> {
        let drawing = self.drawing(a)?;
        let name = a.opt_str("type")?.unwrap_or("distance");
        let method = Kind::from_name(name).ok_or_else(|| failed("type must be distance, perimeter, area, angle, radius or diameter"))?;
        let (scale, coords) = drawing.scaled(a)?;
        let mut result = measure::reading(method, &coords, &scale).map_err(failed)?;
        drawing.circle(&mut result.circle)?;
        Ok(json!({"scale":scale,"reading":result}))
    }
    pub(crate) fn measurement_list(&self, a: &Args) -> Result<Value> {
        let page = a.get("page").map(|_| self.page(a)).transpose()?;
        let doc = self.doc(a)?;
        let mut all = doc.measurements().map_err(failed)?;
        all.measurements.retain(|item| page.is_none_or(|p| p == item.page));
        for item in &mut all.measurements {
            let drawing = Drawing { doc, page: item.page };
            drawing.circle(&mut item.reading.circle)?;
            for p in &mut item.points {
                *p = drawing.view(*p)?
            }
            item.page = item.page.saturating_add(1);
            item.index = item.index.saturating_add(1);
        }
        let mut unsupported = vec![];
        for item in all.unsupported {
            if page.is_none_or(|p| p == item.page) {
                unsupported.push(json!({"reason":item.reason,"index":item.index.saturating_add(1),"page":item.page.saturating_add(1)}))
            }
        }
        Ok(json!({"measurements":all.measurements,"count":all.measurements.len(),"truncated":all.truncated,"unsupported":unsupported}))
    }
    pub(crate) fn measurement_scale(&mut self, a: &Args) -> Result<Value> {
        let frame = self.drawing(a)?;
        let page = frame.page;
        let Some(scale) = frame.calibration(a)? else {
            let at = frame.user(a.nums("at")?.unwrap_or_default())?;
            return Ok(json!({"scale":frame.doc.measurement_scale(page,at).map_err(failed)?}));
        };
        let info = &frame.doc.info.pages[page];
        let region = a.nums("rect")?.unwrap_or([0., 0., info.width as f64, info.height as f64]);
        if region.iter().any(|v| v.abs() > 1e9) {
            return Err(failed("viewport coordinates must be within 1e9 points"));
        }
        let [x, y] = frame.user([region[0], region[1]])?;
        let [u, v] = frame.user([region[2], region[3]])?;
        let bbox = [x.min(u), y.min(v), x.max(u), y.max(v)];
        let name = a.opt_str("name")?.unwrap_or("Drawing scale").into();
        let value = json!(scale);
        let mut result = self.apply(a, Edit::SetMeasurementScale { bbox, page, scale, name })?;
        result["scale"] = value;
        Ok(result)
    }

    pub(crate) fn measurement_snap(&self, a: &Args) -> Result<Value> {
        let drawing = self.drawing(a)?;
        let pointer = a.nums::<2>("at")?.ok_or_else(|| failed("snapping needs at"))?;
        let radius = a.opt_num("tolerance")?.unwrap_or(6.);
        if !(0.0..=10_000.).contains(&radius) {
            return Err(bad("tolerance must be finite, 0 or more, and no more than 10000 points"));
        }
        let on = |k: &str| a.opt_bool(k).map(|v| v != Some(false));
        let flags = measure::snap::SnapOptions {
            paths: on("paths")?,
            intersections: on("intersections")?,
            endpoints: on("endpoints")?,
            midpoints: on("midpoints")?,
        };
        let origin = drawing.user(pointer)?;
        let range = measure::distance(origin, drawing.user([pointer[0] + radius, pointer[1]])?);
        let map = drawing.doc.measurement_paths(drawing.page).map_err(failed)?;
        let limited = flags.intersections && map.intersection_limited(origin, range);
        let snap = if let Some(hit) = map.snap(origin, range, flags).map_err(failed)? {
            let view = drawing.view(hit.point)?;
            json!({"kind":hit.kind,"point":view,"distance":measure::distance(pointer,view)})
        } else {
            Value::Null
        };
        Ok(json!({"segments":map.segment_count(),"intersection_limited":limited,"truncated":map.truncated,"snap":snap}))
    }
    pub(crate) fn measurement_export(&self, a: &Args) -> Result<Value> {
        let path = self.resolve(a.str("out")?, true)?;
        let entries = self.doc(a)?.measurements().map_err(failed)?;
        crate::write_atomic(&path, measure::csv(&entries.measurements).as_bytes())?;
        Ok(json!({"path":path,"unsupported":entries.unsupported.len(),"truncated":entries.truncated,"count":entries.measurements.len()}))
    }
    pub(crate) fn measurement_groups(&self, a: &Args) -> Result<Value> {
        let data = self.doc(a)?.measurement_groups().map_err(failed)?;
        let mut rows = Vec::with_capacity(data.groups.len());
        for group in data.groups {
            let mut links = Vec::with_capacity(group.members.len());
            for at in group.members {
                links.push(json!({"index":at.index.saturating_add(1),"page":at.page.saturating_add(1)}))
            }
            rows.push(json!({"members":links,"count":links.len(),"name":group.name,"id":group.id}))
        }
        Ok(json!({"read_only":data.read_only,"groups":rows}))
    }
    pub(crate) fn measurement_group_edit(&mut self, a: &Args, tool: &str) -> Result<Value> {
        let name = || a.str("name").map(str::to_owned);
        if tool == "measure_group_add" {
            let title = a.str("name")?;
            let mut result = self.apply(a, Edit::MeasurementGroup(GroupEdit::Add { name: title.to_owned() }))?;
            let after = self.doc(a)?.measurement_groups().map_err(failed)?;
            result["group"] = json!(after.groups.into_iter().find_map(|row| (row.name == title.trim()).then_some(row.id)));
            return Ok(result);
        }
        let group = u32::try_from(a.int("group")?).map_err(|_| bad("group must be a group id from measure_groups"))?;
        let action = match tool {
            "measure_group_delete" => GroupEdit::Delete {
                group,
                move_to: a.opt_int("move_to")?.map(u32::try_from).transpose().map_err(|_| bad("move_to must be a group id"))?,
            },
            "measure_group_rename" => GroupEdit::Rename { group, name: name()? },
            _ => {
                let list = a.0["members"].as_array().ok_or_else(|| bad("members must be a list of {page, index}"))?;
                let mut members = Vec::with_capacity(list.len());
                for entry in list {
                    if let Some(fields) = entry.as_object() {
                        for key in fields.keys() {
                            if key != "index" && key != "page" {
                                return Err(bad(format!("each member takes only page and index, not {key:?}")));
                            }
                        }
                    }
                    let read = |k: &str| {
                        entry[k]
                            .as_u64()
                            .and_then(|v| usize::try_from(v).ok())
                            .and_then(|v| v.checked_sub(1))
                            .ok_or_else(|| bad("each member needs a page and an index, both from 1"))
                    };
                    members.push(At { page: read("page")?, index: read("index")? });
                }
                GroupEdit::Assign { group, members }
            }
        };
        self.apply(a, Edit::MeasurementGroup(action))
    }
}
