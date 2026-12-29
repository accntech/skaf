use lopdf::{
    Dictionary, Document, Object, Stream,
    content::{Content, Operation},
    dictionary,
};

use super::{member, name};

const PIXEL_LIMIT: u64 = 16_000_000;

#[derive(Clone, Copy)]
struct Strip<'a> {
    image: &'a Stream,
    position: [f32; 4],
    samples: [u32; 2],
}

impl<'a> Strip<'a> {
    fn read(pdf: &'a Document, xobjects: &'a Dictionary, operations: &[Operation]) -> Option<Self> {
        let [push, matrix, paint, pop] = operations else {
            return None;
        };
        if push.operator != "q"
            || pop.operator != "Q"
            || matrix.operator != "cm"
            || paint.operator != "Do"
        {
            return None;
        }
        let [width, b, c, height, x, y] = matrix.operands.as_slice() else {
            return None;
        };
        if b.as_float().ok()? != 0. || c.as_float().ok()? != 0. {
            return None;
        }
        let position = [
            width.as_float().ok()?,
            height.as_float().ok()?,
            x.as_float().ok()?,
            y.as_float().ok()?,
        ];
        if !position.iter().all(|v| v.is_finite()) || position[0] <= 0. || position[1] <= 0. {
            return None;
        }
        let [resource] = paint.operands.as_slice() else {
            return None;
        };
        let image = member(pdf, xobjects, resource.as_name().ok()?)?
            .as_stream()
            .ok()?;
        let dict = &image.dict;
        if name(dict, b"Subtype") != b"Image"
            || !matches!(name(dict, b"ColorSpace"), b"DeviceRGB" | b"DeviceGray")
            || dict.get(b"BitsPerComponent").and_then(Object::as_i64).ok() != Some(8)
            || [
                b"Mask".as_slice(),
                b"SMask",
                b"SMaskInData",
                b"Alternates",
                b"ImageMask",
                b"Decode",
                b"OC",
                b"Intent",
            ]
            .into_iter()
            .any(|key| dict.has(key))
            || dict
                .get(b"Interpolate")
                .and_then(Object::as_bool)
                .unwrap_or(false)
        {
            return None;
        }
        let pixels = |key: &[u8]| {
            u32::try_from(dict.get(key).ok()?.as_i64().ok()?)
                .ok()
                .filter(|&n| n > 0)
        };
        let samples = [pixels(b"Width")?, pixels(b"Height")?];
        (samples[1] <= samples[0] / 4).then_some(Self {
            image,
            position,
            samples,
        })
    }

    fn directly_above(self, lower: Strip<'_>) -> bool {
        let [width, height, x, y] = self.position;
        let [other_width, other_height, other_x, other_y] = lower.position;
        // Exact joins avoid changing a gap or existing overlap.
        width == other_width
            && x == other_x
            && y == other_y + other_height
            && height / self.samples[1] as f32 == other_height / lower.samples[1] as f32
            && self.samples[0] == lower.samples[0]
            && name(&self.image.dict, b"ColorSpace") == name(&lower.image.dict, b"ColorSpace")
    }
}

pub(super) fn merge(pdf: &mut Document) -> Result<(usize, usize), String> {
    let mut groups = 0;
    let mut fragments = 0;
    let mut remaining = PIXEL_LIMIT;
    for page in pdf.get_pages().into_values() {
        if remaining == 0 {
            break;
        }
        let summary = crate::pdf::Summary { document: pdf };
        let Some(resources) = summary
            .inherited(page, b"Resources")
            .and_then(|value| pdf.dereference(value).ok()?.1.as_dict().ok())
            .cloned()
        else {
            continue;
        };
        let Some(mut xobjects) = member(pdf, &resources, b"XObject")
            .and_then(|value| value.as_dict().ok())
            .cloned()
        else {
            continue;
        };
        let Ok(data) = pdf.get_page_content_with_limit(page, 16 * 1024 * 1024) else {
            continue;
        };
        let Ok(content) = Content::decode(&data) else {
            continue;
        };
        let mut revised = Vec::with_capacity(content.operations.len());
        let mut offset = 0;
        let mut changed = false;
        while offset < content.operations.len() {
            let ops = &content.operations[offset..];
            let strips = ops
                .as_chunks::<4>()
                .0
                .iter()
                .map_while(|ops| Strip::read(pdf, &xobjects, ops));
            if let Some((stream, position, count, samples)) = join(strips, remaining) {
                remaining -= samples;
                let index = xobjects.len();
                let key = (index..)
                    .map(|i| format!("PrintStrip{i}"))
                    .find(|key| !xobjects.has(key.as_bytes()))
                    .ok_or("no resource name available for the print strip")?;
                let image = pdf.add_object(stream);
                xobjects.set(key.as_bytes(), image);
                let [width, height, x, y] = position;
                revised.extend([
                    Operation::new("q", vec![]),
                    Operation::new(
                        "cm",
                        vec![
                            width.into(),
                            0.into(),
                            0.into(),
                            height.into(),
                            x.into(),
                            y.into(),
                        ],
                    ),
                    Operation::new("Do", vec![Object::Name(key.into_bytes())]),
                    Operation::new("Q", vec![]),
                ]);
                offset += 4 * count;
                changed = true;
                fragments += count;
                groups += 1;
            } else {
                revised.push(ops[0].clone());
                offset += 1;
            }
        }
        if changed {
            let bytes = Content {
                operations: revised,
            }
            .encode()
            .map_err(super::explain)?;
            let content = pdf.add_object(Stream::new(Dictionary::new(), bytes));
            let mut resources = resources;
            resources.set("XObject", xobjects);
            let dict = pdf.get_dictionary_mut(page).map_err(super::explain)?;
            dict.set("Resources", resources);
            dict.set("Contents", content);
        }
    }
    Ok((groups, fragments))
}

fn join<'a>(
    pieces: impl Iterator<Item = Strip<'a>>,
    pixel_budget: u64,
) -> Option<(Stream, [f32; 4], usize, u64)> {
    let mut pieces = pieces.peekable();
    let first = pieces.next()?;
    let [width, _] = first.samples;
    let mut strips = vec![first];
    let mut height = first.samples[1];
    while let Some(&next) = pieces.peek() {
        if !strips.last()?.directly_above(next) {
            break;
        }
        let next_height = height.checked_add(next.samples[1])?;
        if u64::from(width) * u64::from(next_height) > pixel_budget {
            return None;
        }
        strips.push(pieces.next()?);
        height = next_height;
    }
    if strips.len() < 8 {
        return None;
    }
    let grayscale = name(&first.image.dict, b"ColorSpace") == b"DeviceGray";
    let mut samples =
        Vec::with_capacity(width as usize * height as usize * if grayscale { 1 } else { 3 });
    for strip in &strips {
        let raster = crate::automation::content::images::raster(strip.image).ok()?;
        if grayscale {
            samples.extend(raster.into_luma8().into_raw());
        } else {
            samples.extend(raster.into_rgb8().into_raw());
        }
    }
    let stream = Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>if grayscale {"DeviceGray"} else {"DeviceRGB"},
            "BitsPerComponent"=>8,"Width"=>width,"Height"=>height
        },
        samples,
    );
    let lower = strips.last()?.position[3];
    let [w, h, x, y] = first.position;
    Some((
        stream,
        [w, y + h - lower, x, lower],
        strips.len(),
        u64::from(width) * u64::from(height),
    ))
}
