use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use lopdf::{Document, Object, ObjectId, Stream, dictionary, text_string};
use pdfcer_3d::{
    self as engine, Bounds, Camera,
    vec3::{add, dot, normalize, scale, unit_cross},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn tools() -> Vec<Value> {
    let id = json!({"type":"integer","minimum":1});
    let pair = |n| json!({"type":"array","minItems":n,"maxItems":n,"items":{"type":"number"}});
    let string = json!({"type":"string"});
    let axis = json!({"type":"string","enum":["+x","+y","+z","-x","-y","-z"]});
    let side = json!({"type":"integer","minimum":1,"maximum":4096});
    let orbit = json!({"type":"object","additionalProperties":false,"properties":{"front":axis,"up":axis,"view":{"type":"string","enum":["iso","front","right","top","back"]},"turn":pair(2),"pan":pair(2),"zoom_at":pair(2),"zoom":{"type":"number","exclusiveMinimum":0}}});
    [
      ("model_add","Embed a PRC or U3D annotation with a printable poster.",false,json!(["doc","page","path","rect"]),json!({"doc":id,"page":id,"path":string,"rect":pair(4),"name":string,"poster":string,"poster_page":id,"activation":{"type":"string","enum":["click","page_open","page_visible"]}})),
      ("model_render","Render the selected PRC model using a fitted virtual camera.",true,json!(["doc","page"]),json!({"doc":id,"page":id,"model":id,"width":side,"height":side,"orbit":orbit,"direction":pair(3),"perspective":{"type":"boolean"}}))
    ].into_iter().map(|(name,description,read_only,required,properties)|json!({"name":name,"description":description,"read_only":read_only,"command":null,"input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}})).collect()
}
fn explain(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub(crate) struct Change {
    page: ObjectId,
    old: Option<Object>,
    new: Vec<Object>,
}
impl Change {
    pub(crate) fn label(&self) -> &str {
        "Add 3D model"
    }
    pub(crate) fn apply(&self, pdf: &mut Document, forward: bool) -> Result<(), String> {
        let page = pdf.get_dictionary_mut(self.page).map_err(explain)?;
        if forward {
            page.set("Annots", self.new.clone())
        } else if let Some(v) = &self.old {
            page.set("Annots", v.clone())
        } else {
            page.remove(b"Annots");
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    path: String,
    rect: [f32; 4],
    name: Option<String>,
    poster: Option<String>,
    poster_page: Option<u32>,
    activation: Option<String>,
}
fn poster(
    pdf: &mut Document,
    picture: Option<Vec<u8>>,
    w: f32,
    h: f32,
) -> Result<ObjectId, String> {
    let (resources, draw) = if let Some(data) = picture {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
            .with_guessed_format()
            .map_err(explain)?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(80 * 1024 * 1024);
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        reader.limits(limits);
        let rgb = reader.decode().map_err(explain)?.to_rgb8();
        let (iw, ih) = (rgb.width(), rgb.height());
        let factor = (w / iw as f32).min(h / ih as f32);
        let (x, y) = (iw as f32 * factor, ih as f32 * factor);
        let mut image = Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>iw,"Height"=>ih,"ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8},
            rgb.into_raw(),
        );
        image.compress().map_err(explain)?;
        let image = pdf.add_object(image);
        (
            dictionary! {"XObject"=>dictionary!{"Cover"=>image}},
            format!(
                "q {x} 0 0 {y} {} {} cm /Cover Do Q",
                (w - x) / 2.,
                (h - y) / 2.
            ),
        )
    } else {
        let font = dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"};
        (
            dictionary! {"Font"=>dictionary!{"Label"=>font}},
            format!("q 0.5 G 0 0 {w} {h} re S BT /Label 10 Tf 4 4 Td (3D model) Tj ET Q"),
        )
    };
    Ok(pdf.add_object(Stream::new(dictionary!{"Type"=>"XObject","Subtype"=>"Form","Resources"=>resources,"BBox"=>vec![0.into(),0.into(),w.into(),h.into()]},draw.into_bytes())))
}
pub(crate) fn place(
    pdf: &mut Document,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
) -> Result<Change, String> {
    let options: Place = serde_json::from_value(args).map_err(explain)?;
    let id = *pdf.get_pages().get(&options.page).ok_or("unknown page")?;
    let [left, top, right, bottom] = options.rect;
    let (w, h) = (right - left, bottom - top);
    if ![w, h].iter().all(|n| (1.0..=14400.).contains(n)) {
        return Err("invalid model rectangle".into());
    }
    let inspect = crate::pdf::Summary { document: pdf };
    let [_, height] = inspect.dimensions(id).ok_or("page has no dimensions")?;
    if inspect
        .inherited(id, b"Rotate")
        .and_then(|v| v.as_i64().ok())
        .unwrap_or_default()
        .rem_euclid(360)
        != 0
    {
        return Err("model placement requires an unrotated page".into());
    }
    let active = match options.activation.as_deref().unwrap_or("click") {
        "click" => "XA",
        "page_open" => "PO",
        "page_visible" => "PV",
        _ => return Err("invalid activation".into()),
    };
    let old = pdf
        .get_dictionary(id)
        .map_err(explain)?
        .get(b"Annots")
        .ok()
        .cloned();
    let mut new = old
        .as_ref()
        .map(|v| {
            pdf.dereference(v)
                .and_then(|(_, v)| v.as_array())
                .cloned()
                .map_err(explain)
        })
        .transpose()?
        .unwrap_or_default();
    let path = Path::new(&options.path);
    let bytes = read(path)?;
    let subtype = match bytes.get(..3) {
        Some(b"PRC") => "PRC",
        Some(b"U3D") => "U3D",
        _ => return Err("expected PRC or U3D data".into()),
    };
    let label = options.name.unwrap_or_else(|| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    let image = if let Some(path) = options.poster {
        let data = read(Path::new(&path))?;
        if data.starts_with(b"%PDF") {
            let source = crate::pdf::parse_unencrypted(&data, &path)?;
            Some(
                crate::automation::recognition_image(
                    &source,
                    options.poster_page.unwrap_or(1),
                    96.,
                )?
                .0,
            )
        } else {
            Some(data)
        }
    } else {
        None
    };
    let cover = poster(pdf, image, w, h)?;
    let model = pdf.add_object(Stream::new(
        dictionary! {"Type"=>"3D","Subtype"=>subtype},
        bytes,
    ));
    let rect = vec![
        left.into(),
        (height - bottom).into(),
        right.into(),
        (height - top).into(),
    ];
    let annotation=pdf.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"3D","P"=>id,"Rect"=>rect,"F"=>4,"Contents"=>text_string(&label),"3DD"=>model,"3DA"=>dictionary!{"A"=>active},"AP"=>dictionary!{"N"=>cover}});
    new.push(annotation.into());
    let change = Change { page: id, old, new };
    change.apply(pdf, true)?;
    Ok(change)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Render {
    #[serde(rename = "doc")]
    _doc: usize,
    page: u32,
    model: Option<usize>,
    width: Option<u32>,
    height: Option<u32>,
    direction: Option<[f64; 3]>,
    perspective: Option<bool>,
    orbit: Option<Orbit>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Orbit {
    front: Option<String>,
    up: Option<String>,
    view: Option<String>,
    turn: Option<[f64; 2]>,
    zoom: Option<f64>,
    zoom_at: Option<[f64; 2]>,
    pan: Option<[f64; 2]>,
}
fn axis(label: &str) -> Result<[f64; 3], String> {
    let mut v = [0.; 3];
    let [sign, coordinate] = label.as_bytes() else {
        return Err("invalid axis".into());
    };
    if !matches!(sign, b'+' | b'-') || !(b'x'..=b'z').contains(coordinate) {
        return Err("invalid axis".into());
    }
    v[usize::from(*coordinate - b'x')] = if *sign == b'+' { 1. } else { -1. };
    Ok(v)
}
fn camera(model: &engine::AssembledModel, args: &Render, aspect: f64) -> Result<Camera, String> {
    let perspective = args.perspective.unwrap_or(true);
    let Some(orbit) = &args.orbit else {
        let direction =
            normalize(args.direction.unwrap_or([-1., 1., -1.])).ok_or("invalid direction")?;
        let up = if direction[2].abs() > 0.999999 {
            [0., 1., 0.]
        } else {
            [0., 0., 1.]
        };
        return Camera::fit_meshes(&model.meshes, direction, up, perspective, aspect)
            .map_err(explain);
    };
    if args.direction.is_some() {
        return Err("choose direction or orbit".into());
    }
    let bounds = Bounds::of(&model.meshes).ok_or("empty model")?;
    let up = axis(orbit.up.as_deref().unwrap_or("+z"))?;
    let front = axis(
        orbit
            .front
            .as_deref()
            .unwrap_or(if up[1] != 0. { "-z" } else { "+y" }),
    )?;
    if dot(up, front) != 0. {
        return Err("front and up must be perpendicular".into());
    }
    let right = unit_cross(front, up).ok_or("invalid axes")?;
    let (yaw, pitch) = match orbit.view.as_deref().unwrap_or("iso") {
        "front" => (0., 0.),
        "right" => (90., 0.),
        "back" => (180., 0.),
        "top" => (0., 90.),
        "iso" => (45., 35.26438968),
        _ => return Err("unknown view".into()),
    };
    let [a, b] = orbit.turn.unwrap_or_default();
    let (s, c) = (yaw + a).to_radians().sin_cos();
    let (u, v) = (pitch + b).clamp(-89.999, 89.999).to_radians().sin_cos();
    let direction = add(
        scale(up, -u),
        scale(add(scale(front, c), scale(right, -s)), v),
    );
    let right = unit_cross(direction, up).ok_or("invalid orbit")?;
    let vertical = unit_cross(right, direction).ok_or("invalid orbit")?;
    let radius = bounds.radius();
    let zoom = orbit.zoom.unwrap_or(1.);
    if zoom <= 0. {
        return Err("zoom must be positive".into());
    }
    let zoom = zoom.clamp(0.05, 50.);
    let [x, y] = orbit.pan.unwrap_or_default();
    let [zx, zy] = orbit.zoom_at.unwrap_or_default();
    let shift = |n: f64, anchor: f64| radius * (n + 2. * anchor * (1. - 1. / zoom));
    let target = add(
        bounds.centre(),
        add(scale(right, shift(x, zx)), scale(vertical, shift(y, zy))),
    );
    Camera::fit_sphere(target, radius / zoom, direction, up, perspective, aspect).map_err(explain)
}
pub(crate) fn render(pdf: &Document, value: Value) -> Result<(Vec<u8>, u32, u32), String> {
    let args: Render = serde_json::from_value(value).map_err(explain)?;
    let width = args.width.unwrap_or(800);
    let height = args.height.unwrap_or(600);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return Err("invalid model image dimensions".into());
    }
    let index = args
        .model
        .unwrap_or(1)
        .checked_sub(1)
        .ok_or("invalid model index")?;
    let page = *pdf.get_pages().get(&args.page).ok_or("unknown page")?;
    let d = pdf
        .get_page_annotations(page)
        .map_err(explain)?
        .into_iter()
        .filter(|d| d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"3D"))
        .nth(index)
        .ok_or("model not found")?;
    let stream = d
        .get_deref(b"3DD", pdf)
        .and_then(Object::as_stream)
        .map_err(explain)?;
    if stream.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"PRC") {
        return Err("rendering requires a PRC model".into());
    }
    let bytes = stream
        .get_plain_content_with_limit(64 * 1024 * 1024)
        .map_err(explain)?;
    let model = engine::assemble(&bytes).map_err(explain)?;
    let camera = camera(&model, &args, f64::from(width) / f64::from(height))?;
    let pixels = engine::render_model(
        &model,
        &camera,
        &engine::RenderOptions {
            width,
            height,
            background: [255; 4],
            ..Default::default()
        },
    )
    .map_err(explain)?;
    let mut bytes = vec![];
    PngEncoder::new(&mut bytes)
        .write_image(&pixels.rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(explain)?;
    Ok((bytes, width, height))
}
