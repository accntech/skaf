//! Colours as sRGB through the colour space in force, for Convert colours: `g`/`rg`/`k`, and
//! `cs` + `sc`/`scn` through the space named. Device spaces, ICCBased by its component count (or
//! its Alternate), CalRGB and CalGray as their device kin, Lab through CIE XYZ with the
//! dictionary's white point, Indexed through its table, Separation and DeviceN through a Type 2
//! (exponential) tint transform into the alternate space; a sampled or PostScript tint function,
//! or a pattern, falls back to a plain darkness so nothing reads as the wrong hue.

use craft_pdf::cos::{Dict, Document, Object};

/// A colour space as far as a fill colour needs it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Space {
    Gray,
    Rgb,
    Cmyk,
    Lab {
        white: [f64; 3],
        range: [f64; 4],
    },
    Indexed {
        base: Box<Space>,
        hival: usize,
        table: Vec<u8>,
    },
    /// Separation and DeviceN: the number of inputs, the alternate space, and the tint
    /// transform when it is a Type 2 function.
    Tint {
        inputs: usize,
        alt: Box<Space>,
        exp: Option<Type2>,
    },
    Pattern,
}

/// Type 2 exponential interpolation parameters: `y_j = C0_j + t^N * (C1_j - C0_j)` on `Domain`,
/// clamped to `Range` if declared.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Type2 {
    c0: Vec<f64>,
    c1: Vec<f64>,
    n: f64,
    domain: [f64; 2],
    range: Vec<Option<[f64; 2]>>,
}

impl Space {
    fn components(&self) -> usize {
        match self {
            Self::Pattern => 0,
            Self::Rgb | Self::Lab { .. } => 3,
            Self::Cmyk => 4,
            Self::Tint { inputs, .. } => *inputs,
            _ => 1,
        }
    }
    fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"G" | b"DeviceGray" | b"CalGray" => Self::Gray,
            b"RGB" | b"DeviceRGB" | b"CalRGB" => Self::Rgb,
            b"CMYK" | b"DeviceCMYK" => Self::Cmyk,
            b"Pattern" => Self::Pattern,
            _ => return None,
        })
    }
}

fn finite(doc: &Document, object: &Object) -> Option<f64> {
    doc.resolve(object).as_f64().filter(|v| v.is_finite())
}
fn numbers(doc: &Document, dict: &Dict, key: &[u8], max: usize) -> Vec<f64> {
    let source = dict.get(key).map(|v| doc.resolve(v));
    source.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(|v| finite(doc, v)).take(max).collect()
}

impl Type2 {
    fn read(doc: &Document, object: &Object, outputs: usize) -> Option<Self> {
        let source = doc.resolve(object);
        let dict = match source.as_ref() {
            Object::Dict(d) => d,
            Object::Stream(s) => &s.dict,
            _ => return None,
        };
        if dict.get(b"FunctionType").and_then(|v| doc.resolve(v).as_int()) != Some(2) {
            return None;
        }
        let limits = |key: &[u8], count: usize| {
            let source = dict.get(key).map(|o| doc.resolve(o));
            source
                .as_deref()
                .and_then(Object::as_array)
                .into_iter()
                .flat_map(|a| a.as_chunks::<2>().0)
                .take(count)
                .map(|[lo, hi]| Some([finite(doc, lo)?, finite(doc, hi)?]))
                .collect::<Vec<_>>()
        };
        let domain = limits(b"Domain", 1).into_iter().next().flatten().filter(|[a, b]| a <= b).unwrap_or([0., 1.]);
        let range = limits(b"Range", outputs).into_iter().map(|pair| pair.map(|[a, b]| [a.min(b), a.max(b)])).collect();
        let n = dict
            .get(b"N")
            .and_then(|v| finite(doc, v))
            .filter(|e| (e.fract() == 0. || domain[0] >= 0.) && (*e >= 0. || domain[0] > 0. || domain[1] < 0.))
            .unwrap_or(1.);
        let vector = |key: &[u8], default| {
            let mut v = numbers(doc, dict, key, outputs);
            v.resize(outputs, default);
            v
        };
        Some(Self { c0: vector(b"C0", 0.), c1: vector(b"C1", 1.), n, domain, range })
    }

    fn evaluate(&self, t: f64) -> Vec<f64> {
        let t = t.clamp(self.domain[0], self.domain[1]);
        let power = if self.n == 1. { t } else { t.powf(self.n) };
        self.c0
            .iter()
            .zip(&self.c1)
            .enumerate()
            .map(|(i, (&lo, &hi))| {
                let result = if power.is_finite() { lo + (hi - lo) * power } else { lo };
                let finite = if result.is_finite() { result } else { 0. };
                self.range.get(i).copied().flatten().map_or(finite, |[a, b]| finite.clamp(a, b))
            })
            .collect()
    }
}

pub(crate) fn space_of(doc: &Document, operand: &Object, cs_res: &Dict, depth: u8) -> Space {
    if depth > 8 {
        return Space::Gray;
    }
    let resolved = doc.resolve(operand);
    let nested = |value: &Object| space_of(doc, value, cs_res, depth + 1);
    if let Some(name) = resolved.as_name() {
        return Space::named(name).or_else(|| cs_res.get(name).map(nested)).unwrap_or(Space::Gray);
    }
    let Some(array) = resolved.as_array() else { return Space::Gray };
    let at = |i| array.get(i).map(|obj| doc.resolve(obj));
    let family = at(0);
    let name = family.as_deref().and_then(Object::as_name).unwrap_or_default();
    if let Some(space) = Space::named(name) {
        return space;
    }
    match name {
        b"ICCBased" => {
            let profile = at(1);
            let dict = profile.as_deref().and_then(|p| if let Object::Stream(s) = p { Some(&s.dict) } else { None });
            if let Some(alt) = dict.and_then(|d| d.get(b"Alternate")) {
                return nested(alt);
            }
            match dict.and_then(|d| d.get(b"N")).and_then(|v| doc.resolve(v).as_int()) {
                Some(1) => Space::Gray,
                Some(4) => Space::Cmyk,
                _ => Space::Rgb,
            }
        }
        b"Lab" => {
            let settings = at(1);
            let params = |key: &[u8], size: usize| {
                settings.as_deref().and_then(Object::as_dict).map(|dict| numbers(doc, dict, key, size + 1)).unwrap_or_default()
            };
            Space::Lab {
                white: params(b"WhitePoint", 3).try_into().unwrap_or([0.9505, 1., 1.089]),
                range: params(b"Range", 4).try_into().unwrap_or([-100., 100., -100., 100.]),
            }
        }
        b"Indexed" | b"I" => {
            let base = array.get(1).map(nested).unwrap_or(Space::Rgb);
            let hival = array.get(2).and_then(|v| finite(doc, v)).unwrap_or_default().clamp(0., 255.) as usize;
            let palette = at(3);
            let table = match palette.as_deref() {
                Some(Object::String(s)) => s.bytes.clone(),
                Some(Object::Stream(s)) => s.decoded().unwrap_or_default(),
                _ => Vec::new(),
            };
            Space::Indexed { base: Box::new(base), hival, table }
        }
        b"Separation" | b"DeviceN" => {
            let names = at(1);
            let value = names.as_deref();
            let array_names = value.and_then(Object::as_array);
            if value.and_then(Object::as_name) == Some(b"None")
                || array_names.is_some_and(|list| !list.is_empty() && list.iter().all(|n| doc.resolve(n).as_name() == Some(b"None")))
            {
                return Space::Pattern;
            }
            let inputs = if name == b"DeviceN" { array_names.map_or(1, |a| a.len().max(1)) } else { 1 };
            let alt = array.get(2).map(nested).unwrap_or(Space::Gray);
            let exp = array.get(3).and_then(|function| Type2::read(doc, function, alt.components().max(1)));
            Space::Tint { inputs, alt: Box::new(alt), exp }
        }
        _ => Space::Gray,
    }
}

fn clamp01(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0., 1.) } else { 0. }
}
pub(crate) fn cmyk(c: f64, m: f64, y: f64, k: f64) -> [f64; 3] {
    let paper = 1. - clamp01(k);
    [c, m, y].map(|channel| (1. - clamp01(channel)) * paper)
}
fn lab(white: [f64; 3], l: f64, a: f64, b: f64) -> [f64; 3] {
    let light = (l + 16.) / 116.;
    let curves = [light + a / 500., light, light - b / 200.];
    let xyz = std::array::from_fn::<_, 3, _>(|i| {
        let v = curves[i];
        let linear = if v >= 6. / 29. { v * v * v } else { 108. / 841. * (v - 4. / 29.) };
        let source = white[i].max(1e-6);
        (source * linear) * [0.9505, 1., 1.089][i] / source
    });
    [[3.2406, -1.5372, -0.4986], [-0.9689, 1.8758, 0.0415], [0.0557, -0.204, 1.057]].map(|row| {
        let c = clamp01(row[0] * xyz[0] + row[1] * xyz[1] + row[2] * xyz[2]);
        if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 }
    })
}
pub(crate) fn rgb(space: &Space, values: &[f64]) -> [f64; 3] {
    let component = |i: usize| values.get(i).copied().filter(|v| v.is_finite()).unwrap_or_default();
    match space {
        Space::Pattern => [0.; 3],
        Space::Gray => [clamp01(component(0)); 3],
        Space::Rgb => std::array::from_fn(|i| clamp01(component(i))),
        Space::Cmyk => cmyk(component(0), component(1), component(2), component(3)),
        Space::Lab { white, range } => lab(
            *white,
            component(0).clamp(0., 100.),
            component(1).clamp(range[0].min(range[1]), range[0].max(range[1])),
            component(2).clamp(range[2].min(range[3]), range[2].max(range[3])),
        ),
        Space::Indexed { base, hival, table } => {
            let width = base.components().max(1);
            let start = (component(0).round().clamp(0., *hival as f64) as usize).saturating_mul(width);
            let bytes = table.get(start..).unwrap_or_default();
            let mut row: Vec<_> = bytes.iter().take(width).map(|b| f64::from(*b) / 255.).collect();
            if let Space::Lab { range, .. } = &**base {
                row.resize(3, 0.);
                row[0] *= 100.;
                row[1] = range[0] + row[1] * (range[1] - range[0]);
                row[2] = range[2] + row[2] * (range[3] - range[2]);
            }
            rgb(base, &row)
        }
        Space::Tint { alt, exp: Some(function), .. } => rgb(alt, &function.evaluate(component(0))),
        Space::Tint { inputs, .. } => [1. - values.iter().take(*inputs).map(|v| clamp01(*v)).fold(0., f64::max); 3],
    }
}

#[cfg(test)]
mod tests {
    use craft_pdf::cos::{Dict, Document, Object, PdfString};

    use super::{Space, rgb, space_of};

    #[test]
    fn preserves_negative_type2_exponent_when_domain_excludes_zero() {
        let doc = Document::new_empty();
        let cs_res = Dict::new();
        let mut tint = Dict::new();
        tint.set(b"FunctionType".to_vec(), Object::Int(2));
        tint.set(b"Domain".to_vec(), Object::Array(vec![Object::Real(0.25), Object::Real(1.0)]));
        tint.set(b"C0".to_vec(), Object::Array(vec![Object::Real(0.0), Object::Real(0.0), Object::Real(0.0)]));
        tint.set(b"C1".to_vec(), Object::Array(vec![Object::Real(0.2), Object::Real(0.2), Object::Real(0.2)]));
        tint.set(b"N".to_vec(), Object::Real(-1.0));
        let sep = Object::Array(vec![Object::name("Separation"), Object::name("Spot"), Object::name("DeviceRGB"), Object::Dict(tint.clone())]);
        let space = space_of(&doc, &sep, &cs_res, 0);
        let c = rgb(&space, &[0.5]);
        assert!((c[0] - 0.4).abs() < 1e-6 && (c[1] - 0.4).abs() < 1e-6 && (c[2] - 0.4).abs() < 1e-6, "{c:?}");

        tint.set(
            b"Range".to_vec(),
            Object::Array(vec![Object::Real(0.0), Object::Real(0.3), Object::Real(0.0), Object::Real(1.0), Object::Real(0.0), Object::Real(1.0)]),
        );
        let ranged = space_of(
            &doc,
            &Object::Array(vec![Object::name("Separation"), Object::name("Spot"), Object::name("DeviceRGB"), Object::Dict(tint)]),
            &cs_res,
            0,
        );
        let rc = rgb(&ranged, &[0.5]);
        assert!((rc[0] - 0.3).abs() < 1e-6 && (rc[1] - 0.4).abs() < 1e-6 && (rc[2] - 0.4).abs() < 1e-6, "{rc:?}");
    }

    #[test]
    fn zero_type2_exponent_over_default_domain_gives_c1() {
        let doc = Document::new_empty();
        let cs_res = Dict::new();
        let mut tint = Dict::new();
        tint.set(b"FunctionType".to_vec(), Object::Int(2));
        tint.set(b"Domain".to_vec(), Object::Array(vec![Object::Real(0.0), Object::Real(1.0)]));
        tint.set(b"C0".to_vec(), Object::Array(vec![Object::Real(0.0), Object::Real(0.0), Object::Real(0.0)]));
        tint.set(b"C1".to_vec(), Object::Array(vec![Object::Real(1.0), Object::Real(0.5), Object::Real(0.25)]));
        tint.set(b"N".to_vec(), Object::Int(0));
        let sep = Object::Array(vec![Object::name("Separation"), Object::name("Spot"), Object::name("DeviceRGB"), Object::Dict(tint)]);
        let space = space_of(&doc, &sep, &cs_res, 0);
        for t in [0.0, 0.25, 1.0] {
            let c = rgb(&space, &[t]);
            assert!((c[0] - 1.0).abs() < 1e-6 && (c[1] - 0.5).abs() < 1e-6 && (c[2] - 0.25).abs() < 1e-6, "{t}: {c:?}");
        }
    }

    #[test]
    fn resolves_nested_resource_colour_spaces_and_type2_tint_defaults() {
        let doc = Document::new_empty();
        let mut cs_res = Dict::new();
        cs_res.set(b"CSBase".to_vec(), Object::name("DeviceRGB"));
        cs_res.set(
            b"CSIdx".to_vec(),
            Object::Array(vec![
                Object::name("Indexed"),
                Object::name("CSBase"),
                Object::Int(1),
                Object::String(PdfString::literal(vec![0, 0, 0, 255, 0, 0])),
            ]),
        );
        let space = space_of(&doc, &Object::name("CSIdx"), &cs_res, 0);
        assert_eq!(rgb(&space, &[1.0]), [1.0, 0.0, 0.0]);

        let mut tint = Dict::new();
        tint.set(b"FunctionType".to_vec(), Object::Int(2));
        tint.set(b"C0".to_vec(), Object::Array(vec![Object::Real(0.0)]));
        tint.set(b"C1".to_vec(), Object::Array(vec![Object::Real(0.2), Object::Real(0.4), Object::Real(0.8)]));
        tint.set(b"N".to_vec(), Object::Real(-2.0));
        let sep = Object::Array(vec![Object::name("Separation"), Object::name("Spot"), Object::name("CSBase"), Object::Dict(tint)]);
        let sep_space = space_of(&doc, &sep, &cs_res, 0);
        let c = rgb(&sep_space, &[0.5]);
        assert!((c[0] - 0.1).abs() < 1e-6 && (c[1] - 0.2).abs() < 1e-6 && (c[2] - 0.4).abs() < 1e-6, "{c:?}");

        cs_res.set(b"CycleA".to_vec(), Object::name("CycleB"));
        cs_res.set(b"CycleB".to_vec(), Object::name("CycleA"));
        assert_eq!(space_of(&doc, &Object::name("CycleA"), &cs_res, 0), Space::Gray);

        let lab = Space::Lab { white: [0.9505, 1.0, 1.089], range: [-100.0, 100.0, -100.0, 100.0] };
        assert!(rgb(&lab, &[f64::NAN, f64::NAN, f64::NAN]).iter().all(|v| v.is_finite()));
        assert!(rgb(&sep_space, &[f64::NAN]).iter().all(|v| v.is_finite()));
    }

    #[test]
    fn type2_non_finite_range_entry_does_not_shift_later_channel_bounds() {
        let doc = Document::new_empty();
        let cs_res = Dict::new();
        let mut tint = Dict::new();
        tint.set(b"FunctionType".to_vec(), Object::Int(2));
        tint.set(b"C0".to_vec(), Object::Array(vec![Object::Real(0.0), Object::Real(0.0), Object::Real(0.0)]));
        tint.set(b"C1".to_vec(), Object::Array(vec![Object::Real(1.0), Object::Real(1.0), Object::Real(1.0)]));
        tint.set(b"N".to_vec(), Object::Real(1.0));
        tint.set(
            b"Range".to_vec(),
            Object::Array(vec![
                Object::Real(0.0),
                Object::Real(f64::INFINITY),
                Object::Real(0.2),
                Object::Real(0.3),
                Object::Real(0.6),
                Object::Real(0.7),
            ]),
        );
        let sep = Object::Array(vec![Object::name("Separation"), Object::name("Spot"), Object::name("DeviceRGB"), Object::Dict(tint)]);
        let space = space_of(&doc, &sep, &cs_res, 0);
        let c = rgb(&space, &[0.5]);
        assert!((c[0] - 0.5).abs() < 1e-6 && (c[1] - 0.3).abs() < 1e-6 && (c[2] - 0.6).abs() < 1e-6, "{c:?}");
    }
}
