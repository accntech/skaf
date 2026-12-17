//! `model_render`: a page's 3D model (ISO 32000-2 §13.6) drawn to a PNG, without a viewer.

use baya_pdf_engine::model3d::Model3dKind;
use baya_pdf_prc_render::nav::{Axis, NamedView, Orbit, Upright, reach};
use baya_pdf_prc_render::{Bounds, Camera, RenderOptions, WorldMesh, assemble, render};
use craft_prc::PrcFile;
use serde_json::Value;

use super::Automation;
use super::dispatch::Content;
use super::error::{Result, ToolError, failed};
use super::json::Args;
use super::pages::encode_png;

/// Default and largest side of the image, in pixels.
pub(crate) const DEFAULT_SIDE: u32 = 512;
pub(crate) const MAX_SIDE: u32 = 4096;

/// The default view: from the front, right and above, as an isometric view looks.
const DEFAULT_DIRECTION: [f64; 3] = [-1.0, 1.0, -1.0];

impl Automation {
    pub(crate) fn model_render(&mut self, a: &Args) -> Result<Vec<Content>> {
        let p = self.page(a)?;
        let dimension = |key| {
            let value = a.opt_int(key)?.unwrap_or(DEFAULT_SIDE.into());
            u32::try_from(value).ok().filter(|n| (1..=MAX_SIDE).contains(n)).ok_or_else(|| Args::wrong(key, &format!("between 1 and {MAX_SIDE}")))
        };
        let (width, height) = (dimension("width")?, dimension("height")?);
        let perspective = a.opt_bool("perspective")? != Some(false);
        let doc = self.doc_to_copy(a)?;
        let ids = doc.model_3d_annotations(p).map_err(failed)?;
        let requested = a.opt_int("model")?;
        let n = requested.unwrap_or(1);
        let at = usize::try_from(n).ok().and_then(|n| n.checked_sub(1)).ok_or_else(|| Args::wrong("model", "a positive integer"))?;
        let Some(&id) = ids.get(at) else {
            if requested.is_none() {
                return Err(failed(format!("page {} has no 3D model", p + 1)));
            }
            return Err(ToolError::InvalidArgs(format!("page {} has {} 3D models, not {n}", p + 1, ids.len())));
        };
        let model = doc.model_3d(p, id).map_err(failed)?;
        if matches!(model.kind, Model3dKind::U3d) {
            return Err(failed("this 3D model is in U3D, which can't be drawn yet; only PRC models can"));
        }
        let raw = PrcFile::parse(&model.data).map_err(|why| failed(format!("the 3D model could not be read: {why}")))?;
        let scene = assemble(&raw).map_err(failed)?;
        let aspect = f64::from(width) / f64::from(height);
        let camera = if let Some(opts) = a.get("orbit") {
            if a.get("direction").is_some() {
                return Err(Args::wrong("orbit", "left out when direction is given"));
            }
            orbit_camera(opts, &scene, perspective, aspect)?
        } else {
            let err = || Args::wrong("direction", "three numbers [x, y, z], not all zero");
            let axis = a.nums::<3>("direction").map_err(|_| err())?.unwrap_or(DEFAULT_DIRECTION);
            if axis == [0.; 3] {
                return Err(err());
            }
            Camera::fit_meshes(&scene, axis, up_for(axis), perspective, aspect).map_err(failed)?
        };
        let opts = RenderOptions { width, height, ..Default::default() };
        let frame = render(&scene, &camera, &opts).map_err(failed)?;
        let data = encode_png(frame.width, frame.height, &premultiplied(frame.rgba))?;
        Ok(vec![Content::Png { width: frame.width, height: frame.height, data }])
    }
}
fn orbit_camera(config: &Value, meshes: &[WorldMesh], perspective: bool, aspect: f64) -> Result<Camera> {
    const KEYS: [&str; 7] = ["view", "up", "front", "turn", "zoom", "zoom_at", "pan"];
    let bad = |why: &str| Args::wrong("orbit", why);
    let fields = config.as_object().ok_or_else(|| bad("an object"))?;
    for k in fields.keys() {
        if !KEYS.contains(&k.as_str()) {
            return Err(bad(&format!("an object without {k}; its keys are {}", KEYS.join(", "))));
        }
    }
    let token = |k: &str| fields.get(k).map(|v| v.as_str().ok_or_else(|| bad(&format!("{k} as a string")))).transpose();
    let mut frame = Upright::default();
    for key in ["up", "front"] {
        let Some(word) = token(key)? else { continue };
        let axis = Axis::from_token(word).ok_or_else(|| bad(&format!("{key} as one of +x, +y, +z, -x, -y, -z")))?;
        if key == "up" {
            frame = frame.with_up(axis)
        } else if frame.up().perpendicular(axis) {
            frame = frame.with_front(axis)
        } else {
            return Err(bad("front perpendicular to up"));
        }
    }
    let view = token("view")?
        .map(|name| NamedView::from_token(name).ok_or_else(|| bad("view as one of iso, front, right, top, back")))
        .transpose()?
        .unwrap_or(NamedView::Isometric);
    let mut cam = Orbit::named(view, perspective, frame);
    let b = Bounds::of(meshes).ok_or_else(|| failed("the model has no vertex"))?;
    let dist = reach(meshes, &b);
    let pair = |k: &str, msg: &str| -> Result<Option<[f64; 2]>> {
        if !fields.contains_key(k) {
            return Ok(None);
        }
        Args(config).nums::<2>(k).ok().flatten().map(Some).ok_or_else(|| bad(msg))
    };
    if let Some(turn) = pair("turn", "turn as [yaw, pitch] in degrees")? {
        let [x, y] = turn.map(f64::to_radians);
        cam.turn(x, y)
    }
    if let Some(zoom) = fields.get("zoom") {
        let scale = zoom.as_f64().filter(|&n| n > 0. && n.is_finite()).ok_or_else(|| bad("zoom as a positive number"))?;
        let center = pair("zoom_at", "zoom_at as [right, up] in picture heights")?.unwrap_or_default();
        cam.zoom_at(&b, dist, aspect, scale, center)
    } else if fields.contains_key("zoom_at") {
        return Err(bad("an object with zoom when it has zoom_at"));
    }
    if let Some(delta) = pair("pan", "pan as [right, up] in model radii")? {
        cam.pan_by(delta)
    }
    cam.camera(&b, dist, aspect).map_err(failed)
}
fn up_for([x, y, z]: [f64; 3]) -> [f64; 3] {
    let mut axis = [0.; 3];
    axis[if x.hypot(y) > z.abs() * 1e-6 { 2 } else { 1 }] = 1.;
    axis
}
fn premultiplied(mut data: Vec<u8>) -> Vec<u8> {
    for pixel in data.as_chunks_mut::<4>().0 {
        let a = u16::from(pixel[3]);
        if a == 255 {
            continue;
        }
        for component in &mut pixel[..3] {
            *component = ((a * u16::from(*component) + 127) / 255) as u8;
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplying_scales_colour_by_alpha() {
        assert_eq!(premultiplied(vec![200, 100, 0, 255, 200, 100, 0, 128, 9, 9, 9, 0]), vec![200, 100, 0, 255, 100, 50, 0, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn a_view_along_z_keeps_y_up() {
        assert_eq!(up_for([0.0, 0.0, -1.0]), [0.0, 1.0, 0.0]);
        assert_eq!(up_for(DEFAULT_DIRECTION), [0.0, 0.0, 1.0]);
    }
}
