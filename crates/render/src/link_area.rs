//! Baya PDF hit tests for both clockwise and crossed PDF QuadPoints.
pub const MAX_LINK_QUADS: usize = 1024;
pub const MAX_URI_BASE_BYTES: usize = 8192;
pub(crate) const RECT_SLACK: f32 = 0.01;

type Point = [f64; 2];
fn cross(a: Point, b: Point, c: Point) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}
fn triangles(q: &[f32; 8]) -> [[Point; 3]; 4] {
    let [x, y, u, v, j, k, r, s] = q.map(f64::from);
    let (a, b, c, d) = ([x, y], [u, v], [j, k], [r, s]);
    [[a, b, c], [a, b, d], [a, c, d], [b, c, d]]
}
fn usable([a, b, c]: [Point; 3]) -> bool {
    let area = cross(a, b, c);
    let limit = f64::from(RECT_SLACK).powi(2);
    [(a, b), (a, c), (b, c)].iter().all(|(x, y)| area * area > limit * ((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2)))
}
pub fn link_quads(values: &[Option<f32>], rect: [f32; 4]) -> Vec<[f32; 8]> {
    let (groups, extra) = values.as_chunks::<8>();
    if groups.len() > MAX_LINK_QUADS || !extra.is_empty() {
        return Vec::new();
    }
    let mut valid = Vec::with_capacity(groups.len());
    for group in groups {
        let mut points = [0.; 8];
        for (i, slot) in points.iter_mut().enumerate() {
            let axis = i % 2;
            let ok = rect[axis] - RECT_SLACK..=rect[axis + 2] + RECT_SLACK;
            let Some(v) = group[i].filter(|x| x.is_finite() && ok.contains(x)) else { return vec![] };
            *slot = v;
        }
        if triangles(&points).into_iter().any(usable) {
            valid.push(points);
        }
    }
    valid
}
pub fn quad_contains(q: &[f32; 8], x: f32, y: f32) -> bool {
    if !x.is_finite() || !y.is_finite() || q.iter().any(|v| !v.is_finite()) {
        return false;
    }
    let p = [f64::from(x), f64::from(y)];
    triangles(q).into_iter().any(|[a, b, c]| {
        let dir = cross(a, b, c);
        dir != 0. && [(a, b), (b, c), (c, a)].iter().all(|&(u, v)| cross(u, v, p) * dir >= 0.)
    })
}
fn scheme(value: &str) -> bool {
    let Some((prefix, _)) = value.split_once(':') else { return false };
    let mut bytes = prefix.bytes();
    bytes.next().is_some_and(|c| c.is_ascii_alphabetic()) && bytes.all(|c| c.is_ascii_alphanumeric() || b"+.-".contains(&c))
}
pub fn resolve_uri(base: Option<&str>, raw: &str) -> Option<String> {
    let (base, reference) = (base?.trim(), raw.trim());
    if base.len() > MAX_URI_BASE_BYTES || reference.is_empty() || scheme(reference) {
        return None;
    }
    let (_, authority) = base.split_once("://")?;
    if authority.starts_with(['/', '\\']) || reference.chars().chain(base.chars()).any(|c| c != ' ' && (c.is_whitespace() || c.is_control())) {
        return None;
    }
    let origin = url::Url::parse(base).ok()?;
    if !matches!(origin.scheme(), "http" | "https") || !origin.has_host() {
        return None;
    }
    let target = origin.join(reference).ok()?;
    if target.scheme() != origin.scheme() || !target.has_host() {
        return None;
    }
    Some(target.into())
}
#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://example.com/base/";

    #[test]
    fn relative_references_resolve_against_the_base() {
        let r = |raw: &str| resolve_uri(Some(BASE), raw);
        assert_eq!(r("page.html").as_deref(), Some("https://example.com/base/page.html"));
        assert_eq!(r("  page.html ").as_deref(), Some("https://example.com/base/page.html"), "trimmed like any link");
        assert_eq!(r("../up.html").as_deref(), Some("https://example.com/up.html"));
        assert_eq!(r("/root.html").as_deref(), Some("https://example.com/root.html"));
        assert_eq!(r("?q=1").as_deref(), Some("https://example.com/base/?q=1"));
        assert_eq!(r("#part").as_deref(), Some("https://example.com/base/#part"));
        assert_eq!(r("a/b:c").as_deref(), Some("https://example.com/base/a/b:c"), "a colon after a slash is no scheme");
        // A network-path reference names its own host; the confirmation shows that host.
        assert_eq!(r("//other.example/x").as_deref(), Some("https://other.example/x"));
        assert_eq!(resolve_uri(Some("http://example.com/dir/file.pdf"), "next.pdf").as_deref(), Some("http://example.com/dir/next.pdf"));
    }

    #[test]
    fn absolute_addresses_and_missing_bases_are_used_as_written() {
        for raw in ["https://example.org/x", "HTTP://example.org", "mailto:a@example.org", "javascript:alert(1)", "file:///etc/passwd", "C:\\x.pdf"] {
            assert_eq!(resolve_uri(Some(BASE), raw), None, "{raw}");
        }
        assert_eq!(resolve_uri(None, "page.html"), None);
        assert_eq!(resolve_uri(Some(BASE), ""), None);
        assert_eq!(resolve_uri(Some(BASE), "   "), None);
    }

    #[test]
    fn a_base_that_is_not_a_web_address_is_not_used() {
        for base in [
            "file:///C:/docs/",
            "javascript:alert(1)//",
            "data:text/html,x/",
            "mailto:a@example.org",
            "smb://server/share/",
            "relative/base/",
            "",
            "https://",
            "https:///nohost/",
            "https:nohost/",
            "https:\\\\nohost/",
            "https://exa\nmple.com/",
        ] {
            assert_eq!(resolve_uri(Some(base), "page.html"), None, "{base:?}");
        }
        let long = format!("https://example.com/{}/", "a".repeat(MAX_URI_BASE_BYTES));
        assert_eq!(resolve_uri(Some(&long), "page.html"), None);
    }

    #[test]
    fn hidden_characters_never_make_a_scheme() {
        // The URL rules drop tabs and newlines, which would read these as `javascript:`.
        for raw in ["java\nscript:alert(1)", "java\tscript:alert(1)", "\u{0}javascript:alert(1)", "page\u{2028}.html"] {
            assert_eq!(resolve_uri(Some(BASE), raw), None, "{raw:?}");
        }
    }

    #[test]
    fn quads_inside_the_rect_are_used() {
        let rect = [10.0, 10.0, 200.0, 30.0];
        let q = [10.0, 10.0, 60.0, 10.0, 60.0, 30.0, 10.0, 30.0].map(Some);
        assert_eq!(link_quads(&q, rect), vec![[10.0, 10.0, 60.0, 10.0, 60.0, 30.0, 10.0, 30.0]]);
        let two: Vec<Option<f32>> = q.iter().chain(q.iter()).copied().collect();
        assert_eq!(link_quads(&two, rect).len(), 2);
    }

    #[test]
    fn quads_that_are_not_understood_fall_back_to_the_rect() {
        let rect = [10.0, 10.0, 200.0, 30.0];
        let good = [10.0, 10.0, 60.0, 10.0, 60.0, 30.0, 10.0, 30.0];
        assert!(link_quads(&[], rect).is_empty());
        assert!(link_quads(&good[..7].iter().copied().map(Some).collect::<Vec<_>>(), rect).is_empty(), "not a multiple of 8");
        let mut odd: Vec<Option<f32>> = good.map(Some).to_vec();
        odd.push(Some(1.0));
        assert!(link_quads(&odd, rect).is_empty());
        let mut not_number = good.map(Some);
        not_number[3] = None;
        assert!(link_quads(&not_number, rect).is_empty());
        let mut nan = good.map(Some);
        nan[0] = Some(f32::NAN);
        assert!(link_quads(&nan, rect).is_empty());
        // A /Rect too large for f32 would hold an infinite corner.
        let mut infinite = good.map(Some);
        infinite[2] = Some(f32::INFINITY);
        assert!(link_quads(&infinite, [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY]).is_empty());
        let mut outside = good.map(Some);
        outside[2] = Some(250.0);
        assert!(link_quads(&outside, rect).is_empty(), "a corner outside /Rect");
        let mut below = good.map(Some);
        below[1] = Some(9.0);
        assert!(link_quads(&below, rect).is_empty(), "a corner below /Rect");
        let too_many: Vec<Option<f32>> = std::iter::repeat_n(good.map(Some), MAX_LINK_QUADS + 1).flatten().collect();
        assert!(link_quads(&too_many, rect).is_empty());
        let most: Vec<Option<f32>> = std::iter::repeat_n(good.map(Some), MAX_LINK_QUADS).flatten().collect();
        assert_eq!(link_quads(&most, rect).len(), MAX_LINK_QUADS);
    }

    #[test]
    fn quads_with_no_area_are_left_out() {
        let rect = [10.0, 10.0, 200.0, 30.0];
        let good = [10.0, 10.0, 60.0, 10.0, 60.0, 30.0, 10.0, 30.0];
        // Corners on one line, all at one point, and a sliver thinner than the slack.
        let line = [10.0, 20.0, 60.0, 20.0, 60.0, 20.0, 10.0, 20.0];
        let point = [30.0, 20.0, 30.0, 20.0, 30.0, 20.0, 30.0, 20.0];
        let sliver = [10.0, 20.0, 60.0, 20.0, 60.0, 20.005, 10.0, 20.005];
        for flat in [line, point, sliver] {
            assert!(link_quads(&flat.map(Some), rect).is_empty(), "{flat:?} alone: active over /Rect");
            let mixed: Vec<Option<f32>> = flat.iter().chain(good.iter()).map(|v| Some(*v)).collect();
            assert_eq!(link_quads(&mixed, rect), vec![good], "{flat:?} beside a usable quad");
        }
        // Thicker than the slack is a region, however thin.
        let thin = [10.0, 20.0, 60.0, 20.0, 60.0, 20.05, 10.0, 20.05];
        assert_eq!(link_quads(&thin.map(Some), rect), vec![thin]);
        // A triangle (two corners shared) still encloses an area.
        let triangle = [10.0, 10.0, 60.0, 10.0, 60.0, 30.0, 60.0, 30.0];
        assert_eq!(link_quads(&triangle.map(Some), rect), vec![triangle]);
        // The largest finite values neither overflow nor turn to NaN.
        let all = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
        let huge = [f32::MIN, f32::MIN, f32::MAX, f32::MIN, f32::MAX, f32::MAX, f32::MIN, f32::MAX];
        assert_eq!(link_quads(&huge.map(Some), all), vec![huge]);
        let huge_line = [f32::MIN, f32::MIN, f32::MAX, f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        assert!(link_quads(&huge_line.map(Some), all).is_empty());
    }

    #[test]
    fn a_quad_holds_its_area_in_any_corner_order() {
        // Counterclockwise from the bottom left, as the specification writes them.
        let ccw = [10.0, 10.0, 60.0, 10.0, 60.0, 30.0, 10.0, 30.0];
        // Top-left, top-right, bottom-left, bottom-right, as text-markup writers often do.
        let z = [10.0, 30.0, 60.0, 30.0, 10.0, 10.0, 60.0, 10.0];
        for q in [ccw, z] {
            assert!(quad_contains(&q, 30.0, 20.0));
            assert!(quad_contains(&q, 10.0, 10.0), "corners count");
            assert!(quad_contains(&q, 60.0, 20.0), "edges count");
            assert!(!quad_contains(&q, 100.0, 20.0), "right of the quad");
            assert!(!quad_contains(&q, 30.0, 31.0), "above the quad");
            assert!(!quad_contains(&q, 9.0, 20.0), "left of the quad");
            assert!(!quad_contains(&q, 30.0, 9.0), "below the quad");
        }
        // A tilted quad: the corner of its bounding box is outside it.
        let diamond = [50.0, 0.0, 100.0, 50.0, 50.0, 100.0, 0.0, 50.0];
        assert!(quad_contains(&diamond, 50.0, 50.0));
        assert!(!quad_contains(&diamond, 5.0, 5.0));
        // A quad with no area holds nothing.
        let flat = [0.0, 0.0, 10.0, 0.0, 20.0, 0.0, 30.0, 0.0];
        assert!(!quad_contains(&flat, 5.0, 0.0));
        assert!(!quad_contains(&ccw, f32::NAN, 20.0), "a point that isn't a number is nowhere");
    }

    #[test]
    fn a_quad_with_extreme_corners_holds_only_its_area() {
        // In f32 the cross products overflow (inf, and inf - inf = NaN), which passed every sign
        // test and put (1.5e20, 1.5e20), outside the triangle, inside it.
        let q = [0.0, 0.0, 2e20, 0.0, 0.0, 2e20, 0.0, 0.0];
        assert_eq!(link_quads(&q.map(Some), [0.0, 0.0, 3e20, 3e20]), vec![q], "kept by the area check");
        assert!(!quad_contains(&q, 1.5e20, 1.5e20), "beyond the long edge");
        assert!(!quad_contains(&q, 3e20, 1.0), "right of the triangle");
        assert!(quad_contains(&q, 0.5e20, 0.5e20));
        assert!(quad_contains(&q, 1.0, 1.0));
        let max = [0.0, 0.0, f32::MAX, 0.0, 0.0, f32::MAX, 0.0, 0.0];
        assert!(!quad_contains(&max, f32::MAX, f32::MAX));
        assert!(quad_contains(&max, 1.0, 1.0));
    }
}
