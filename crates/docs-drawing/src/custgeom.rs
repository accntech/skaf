//! Evaluate DrawingML guides in path coordinates. Keep numeric commands so
//! the importer can consume curves without allocating or reparsing SVG.
use crate::preset::FillMode;
use skaf_docs_xml::{El, Local};
use std::{
    collections::HashMap,
    f64::consts::{FRAC_PI_2, TAU},
};

const TURN: f64 = 21_600_000.;
const PATH_LIMIT: usize = 256;
const MAX_GUIDES: usize = 65_536;
const MAX_STEPS: usize = 1_280_000;
const MAX_FORMULA_BYTES: usize = 8 << 20;
fn safe(n: f64) -> f64 {
    if n.is_finite() { n.clamp(-1e30, 1e30) } else { 0. }
}
fn radians(value: f64) -> f64 {
    value * TAU / TURN
}
struct Space<'a> {
    size: [f64; 2],
    values: HashMap<&'a str, f64>,
}
impl Space<'_> {
    fn lookup(&self, s: &str) -> f64 {
        let key = s.trim();
        if let Some(v) = self.values.get(key) {
            return *v;
        }
        let [w, h] = self.size;
        match key {
            "w" | "r" => w,
            "h" | "b" => h,
            "hc" => w / 2.,
            "vc" => h / 2.,
            "ss" => w.min(h),
            "ls" => w.max(h),
            "t" | "l" | "" => 0.,
            _ => {
                for (prefix, v) in [("wd", w), ("hd", h), ("ssd", w.min(h))] {
                    if let Some(div) = key.strip_prefix(prefix) {
                        return safe(v / div.parse::<f64>().unwrap_or(0.));
                    }
                }
                if let Some((n, d)) = key.split_once("cd") {
                    return safe(TURN * n.parse::<f64>().unwrap_or(1.) / d.parse::<f64>().unwrap_or(0.));
                }
                safe(key.parse().unwrap_or_default())
            }
        }
    }
    fn attr(&self, e: &El, key: &str) -> f64 {
        e.attr(key).map_or(0., |v| self.lookup(v))
    }
    fn eval(&self, s: &str) -> f64 {
        let mut words = s.split_ascii_whitespace();
        let op = words.next().unwrap_or_default();
        let [x, y, z] = std::array::from_fn(|_| self.lookup(words.next().unwrap_or_default()));
        safe(match op {
            "val" => x,
            "min" => x.min(y),
            "max" => x.max(y),
            "abs" => x.abs(),
            "sqrt" => x.sqrt(),
            "*/" => x * y / z,
            "+-" => x + y - z,
            "+/" => (x + y) / z,
            "?:" => {
                if x > 0. {
                    y
                } else {
                    z
                }
            }
            "mod" => x.hypot(y).hypot(z),
            "pin" => y.max(x).min(z),
            "sin" => x * radians(y).sin(),
            "cos" => x * radians(y).cos(),
            "tan" => x * radians(y).tan(),
            "at2" => y.atan2(x) * TURN / TAU,
            "cat2" => x * z.atan2(y).cos(),
            "sat2" => x * z.atan2(y).sin(),
            _ => 0.,
        })
    }
}
#[derive(Debug)]
pub struct Commands(Vec<(char, [f64; 6])>);
#[derive(Debug)]
pub struct CustomPath {
    pub w: f64,
    pub h: f64,
    pub d: Commands,
    pub fill: FillMode,
    pub stroke: bool,
}
pub fn parse_path(d: &Commands) -> impl Iterator<Item = (char, &[f64])> {
    d.0.iter().map(|(op, args)| {
        (
            *op,
            &args[..match op {
                'M' | 'L' => 2,
                'Q' => 4,
                'C' => 6,
                _ => 0,
            }],
        )
    })
}
fn arc(commands: &mut Commands, pos: &mut [f64; 2], [rx, ry, start, sweep]: [f64; 4]) {
    if rx.abs() < 1e-9 || ry.abs() < 1e-9 || sweep == 0. {
        return;
    }
    let param = |angle: f64| {
        let (s, c) = radians(angle).sin_cos();
        (s * rx).atan2(c * ry)
    };
    let a = param(start);
    let sign = sweep.signum();
    let span = if sweep.abs() >= TURN - 0.001 { TAU } else { ((param(start + sweep) - a) * sign).rem_euclid(TAU) };
    let count = (span / FRAC_PI_2).ceil().clamp(1., 4.) as u32;
    let step = sign * span / f64::from(count);
    let tangent = (step / 4.).tan() * 4. / 3.;
    let origin = [pos[0] - rx * a.cos(), pos[1] - ry * a.sin()];
    for i in 1..=count {
        let (s, c) = (a + step * f64::from(i)).sin_cos();
        let (s0, c0) = (a + step * f64::from(i - 1)).sin_cos();
        let x = origin[0] + rx * c;
        let y = origin[1] + ry * s;
        commands.0.push(('C', [pos[0] - rx * s0 * tangent, pos[1] + ry * c0 * tangent, x + rx * s * tangent, y - ry * c * tangent, x, y]));
        *pos = [x, y];
    }
}
fn commands(path: &El, space: &Space<'_>, budget: &mut usize) -> Commands {
    let mut result = Commands(Vec::new());
    let mut pos = [0.; 2];
    let mut start = pos;
    for e in path.elements() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let (op, len) = match e.local() {
            "moveTo" => ('M', 1),
            "lnTo" => ('L', 1),
            "quadBezTo" => ('Q', 2),
            "cubicBezTo" => ('C', 3),
            "close" => {
                pos = start;
                ('Z', 0)
            }
            "arcTo" => {
                arc(&mut result, &mut pos, ["wR", "hR", "stAng", "swAng"].map(|k| space.attr(e, k)));
                continue;
            }
            _ => continue,
        };
        let mut args = [0.; 6];
        let mut points = e.children(Local("pt")).take(len);
        let mut complete = true;
        for pair in args[..2 * len].as_chunks_mut::<2>().0 {
            let Some(p) = points.next() else {
                complete = false;
                break;
            };
            pair[0] = space.attr(p, "x");
            pair[1] = space.attr(p, "y");
        }
        if complete {
            if len > 0 {
                pos = [args[2 * len - 2], args[2 * len - 1]];
            }
            if op == 'M' {
                start = pos;
            }
            result.0.push((op, args));
        }
    }
    result
}
pub fn read_cust_geom(cg: &El, w: f64, h: f64) -> impl Iterator<Item = CustomPath> + '_ {
    let guidelists = ["avLst", "gdLst"].into_iter().filter_map(|name| cg.child(Local(name)));
    let mut guides = Vec::new();
    let mut bytes = 0;
    for entry in guidelists.flat_map(|g| g.children(Local("gd"))).take(MAX_GUIDES) {
        if let (Some(key), Some(expr)) = (entry.attr("name"), entry.attr("fmla")) {
            bytes += key.len() + expr.len();
            if bytes > MAX_FORMULA_BYTES {
                break;
            }
            guides.push((key, expr));
        }
    }
    let mut cache = HashMap::new();
    let mut remaining = MAX_STEPS;
    let max_spaces = if guides.is_empty() { PATH_LIMIT } else { (262_144 / guides.len()).min(64) };
    cg.child(Local("pathLst")).into_iter().flat_map(|list| list.children(Local("path"))).take(PATH_LIMIT).filter_map(move |p| {
        if remaining == 0 {
            return None;
        }
        let [pw, ph] = ["w", "h"].map(|k| safe(p.attr_f64(k).unwrap_or(0.)));
        let size = if pw > 0. || ph > 0. { [pw, ph] } else { [safe(w), safe(h)] };
        let key = size.map(f64::to_bits);
        if cache.len() >= max_spaces && !cache.contains_key(&key) {
            return None;
        }
        let space = cache.entry(key).or_insert_with(|| {
            let mut s = Space { size, values: HashMap::with_capacity(guides.len()) };
            for &(key, formula) in &guides {
                let value = s.eval(formula);
                s.values.insert(key, value);
            }
            s
        });
        let fill = if p.attr("fill") == Some("none") { FillMode::None } else { FillMode::Filled };
        Some(CustomPath { w: pw, h: ph, fill, stroke: p.flag("stroke", true), d: commands(p, space, &mut remaining) })
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guide_coordinates_and_arc_endpoints() {
        let doc=skaf_docs_xml::parse(br#"<custGeom><avLst><gd name="x" fmla="*/ w 1 3"/></avLst><gdLst><gd name="y" fmla="+- h 0 hd4"/></gdLst><pathLst><path w="60" h="80" fill="none"><moveTo><pt x="x" y="y"/></moveTo><arcTo wR="10" hR="20" stAng="0" swAng="cd4"/><close/></path></pathLst></custGeom>"#).unwrap();
        let path = read_cust_geom(&doc, 0., 0.).next().unwrap();
        let cmds: Vec<_> = parse_path(&path.d).collect();
        assert_eq!(cmds[0], ('M', &[20., 60.][..]));
        assert_eq!(cmds[1].0, 'C');
        assert!((cmds[1].1[4] - 10.).abs() < 1e-8);
        assert!((cmds[1].1[5] - 80.).abs() < 1e-8);
        assert_eq!(cmds[2].0, 'Z');
        assert_eq!(path.fill, FillMode::None);
    }
    #[test]
    fn malformed_guides_are_finite() {
        let scope = Space { size: [100., 40.], values: HashMap::new() };
        for expr in ["val NaN", "*/ 1 2 0", "sqrt -5", "pin 10 4 2", "+/ inf 0 0", "val ssd0"] {
            assert!(scope.eval(expr).is_finite());
        }
        assert_eq!(scope.eval("mod 3 4 0"), 5.);
        assert_eq!(scope.eval("?: -1 wd2 hd2"), 20.);
    }
}
