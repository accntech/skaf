use super::build::{MAX_INDEX, build_children, fresh_datasets};
use super::merge::{Op, Within, merge_all, readable};
use super::path::path_som;
use super::values::{FieldDatum, Want, wanted, with_template};
use super::{DataOp, DataPath, Dict, Document, Encoding, HashMap, ObjRef, Object, PdfString, Stream, Template, XfaError, encode};

/// What [`write_datasets`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DatasetsWrite {
    /// The datasets packet changed (a new revision of it was added to the document).
    pub written: bool,
    /// Values that could not be written, and why.
    pub warnings: Vec<String>,
    /// The datasets stream written, when one was.
    pub stream: Option<ObjRef>,
}

/// A packet stream's text and encoding; `None` (with a warning) when it can't be read exactly.
fn packet_text(doc: &Document, o: &Object, warnings: &mut Vec<String>) -> Option<(String, Encoding)> {
    let packet = doc.resolve(o);
    let result = (|| -> Result<_, String> {
        let Object::Stream(stream) = packet.as_ref() else {
            return Err("The XFA data packet is not a stream; the field values were not written to it".into());
        };
        let bytes = stream
            .decoded_within(64 << 20)
            .map_err(|err| format!("The XFA data could not be decoded ({err}); the field values were not written to it"))?;
        crate::packets::decode(&bytes)
            .ok_or_else(|| "The XFA data is neither UTF-8 nor UTF-16; the field values were not written to it, so it stays as it was".into())
    })();
    result.map_err(|reason| warnings.push(reason)).ok()
}

/// Write the fields' values into the datasets packet, keeping all the data no field binds to.
/// Nothing is written when the document has no XFA entry or the data already holds the values;
/// values that can't be written are reported, never silently dropped.
pub fn write_datasets(doc: &mut Document, fields: &[FieldDatum]) -> Result<DatasetsWrite, XfaError> {
    write_datasets_reusing(doc, fields, None)
}

/// [`write_datasets`], replacing the stream `reuse` in place when the packet is that stream
/// (written earlier in the same edit) rather than adding another.
pub fn write_datasets_reusing(doc: &mut Document, fields: &[FieldDatum], reuse: Option<ObjRef>) -> Result<DatasetsWrite, XfaError> {
    write_datasets_with(doc, None, fields, reuse)
}

/// [`write_datasets_reusing`] with the form's parsed template when the caller has it (it says
/// which SOM segments are areas, see [`data_path`]); `None` parses the document's.
pub fn write_datasets_with(
    doc: &mut Document,
    tpl: Option<&Template>,
    fields: &[FieldDatum],
    reuse: Option<ObjRef>,
) -> Result<DatasetsWrite, XfaError> {
    let wants = with_template(doc, tpl, |t| wanted(doc, fields, t));
    rewrite(doc, &[Op::Values(&wants)], reuse)
}

/// Make sure the data has at least `count` instances of `name` under `parent` (a script added
/// rows: the layout repeats the subform once per data instance).
pub fn add_data_instances(doc: &mut Document, parent: &DataPath, name: &str, count: usize) -> Result<DatasetsWrite, XfaError> {
    write_data_ops(doc, &[DataOp::Instances { parent: parent.clone(), name: name.to_string(), count }], None)
}

/// Put `text` at the data node `path` (a field with no widget, a hidden one or a draw, that a
/// script gave a value), adding the node as needed.
pub fn write_data_value(doc: &mut Document, path: &DataPath, text: &str) -> Result<DatasetsWrite, XfaError> {
    write_data_ops(doc, &[DataOp::Value { path: path.clone(), text: text.to_string() }], None)
}

/// Remove the data node at `path` (a script removed a row).
pub fn remove_data_instance(doc: &mut Document, path: &DataPath) -> Result<DatasetsWrite, XfaError> {
    write_data_ops(doc, &[DataOp::Remove(path.clone())], None)
}

/// Most instance nodes one [`write_data_ops`] queues over all its passes (a removal starts a new
/// pass, which asks for the instances again).
const MAX_ENSURED: usize = 200_000;

/// Most bytes of path those queued instances hold together: each one owns a copy of its parent
/// path (segment buffers included, twice while duplicates are dropped) and its name, so a long
/// ancestor would otherwise be multiplied by the instance count. Ordinary paths are tens of bytes.
const MAX_ENSURED_BYTES: usize = 128 << 20;

// Instance nodes write_data_ops has queued on this thread, for tests that bound its work.
#[cfg(test)]
thread_local! {
    pub(crate) static ENSURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Apply `ops` to the datasets packet, in order, as one rewrite of it: everything one script
/// event changed becomes a single new datasets stream. When the packet is already the stream
/// `reuse` (written earlier for the same event), that stream is replaced in place instead of
/// a new one being added. The stream written is in the report.
pub fn write_data_ops(doc: &mut Document, ops: &[DataOp], reuse: Option<ObjRef>) -> Result<DatasetsWrite, XfaError> {
    enum Step<'a> {
        Batch(Vec<Want>),
        Remove(&'a DataPath),
    }
    let mut steps = Vec::new();
    let mut instances_left = MAX_ENSURED;
    let mut bytes_left = MAX_ENSURED_BYTES;
    let (mut capped, mut oversized) = (false, false);
    let mut first = 0;
    for end in (0..ops.len()).filter(|&i| matches!(&ops[i],DataOp::Remove(path) if !path.is_empty())).chain(std::iter::once(ops.len())) {
        let batch = &ops[first..end];
        // Remember only the final assignment to each path, retaining its position
        // relative to instance operations. The map borrows the caller's paths.
        let mut last = HashMap::new();
        for (at, op) in batch.iter().enumerate() {
            if let DataOp::Value { path, .. } = op
                && !path.is_empty()
            {
                last.insert(path, at);
            }
        }
        let mut queued = HashMap::new();
        let mut wants = Vec::new();
        for (at, op) in batch.iter().enumerate() {
            match op {
                DataOp::Value { path, text } if last.get(path) == Some(&at) => {
                    wants.push(Want { som: path_som(path), path: path.clone(), text: text.clone(), ensure: false });
                }
                DataOp::Instances { parent, name, count } => {
                    let written = queued.entry((parent, name)).or_insert(0usize);
                    let requested = count.min(&MAX_INDEX).saturating_sub(*written);
                    if requested == 0 {
                        continue;
                    }
                    let segment = std::mem::size_of::<(String, usize)>();
                    let path_bytes =
                        parent.iter().fold(segment.saturating_add(name.len()), |sum, (key, _)| sum.saturating_add(segment).saturating_add(key.len()));
                    let cost = path_bytes.saturating_mul(3).saturating_add(name.len()).saturating_add(16 + std::mem::size_of::<Want>());
                    let allowed = requested.min(instances_left).min(bytes_left / cost);
                    instances_left -= allowed;
                    bytes_left -= allowed * cost;
                    if allowed < requested {
                        if instances_left == 0 { capped = true } else { oversized = true }
                    }
                    #[cfg(test)]
                    ENSURED.with(|n| n.set(n.get() + allowed));
                    for index in *written..*written + allowed {
                        let mut path = Vec::with_capacity(parent.len() + 1);
                        path.extend_from_slice(parent);
                        path.push((name.clone(), index));
                        wants.push(Want { som: format!("{name}[{index}]"), path, text: String::new(), ensure: true });
                    }
                    *written += allowed;
                }
                _ => {}
            }
        }
        if !wants.is_empty() {
            steps.push(Step::Batch(wants));
        }
        if let Some(DataOp::Remove(path)) = ops.get(end) {
            steps.push(Step::Remove(path));
        }
        first = end.saturating_add(1);
    }
    let operations = steps
        .iter()
        .map(|step| match step {
            Step::Batch(wants) => Op::Values(wants),
            Step::Remove(path) => Op::Remove(path),
        })
        .collect::<Vec<_>>();
    let mut result = rewrite(doc, &operations, reuse)?;
    if capped {
        result.warnings.push(format!("XFA data instances not written past {MAX_ENSURED}: the rows were added and removed too often"));
    }
    if oversized {
        result
            .warnings
            .push(format!("XFA data instances not written past {MAX_ENSURED_BYTES} bytes of names: the rows were added and removed too often"));
    }
    Ok(result)
}

/// Put `bytes` in the document as a datasets stream: in place of `old` when that is the stream
/// `reuse` or already an unsaved overlay stream of `doc`, else as a new object.
fn put_stream(doc: &mut Document, old: Option<&Object>, reuse: Option<ObjRef>, bytes: &[u8]) -> ObjRef {
    let slot = old.and_then(Object::as_ref).filter(|&id| reuse == Some(id) || doc.is_edited(id.num));
    let next = Object::Stream(Stream::flate(Dict::new(), bytes));
    if let Some(id) = slot {
        doc.set(id, next);
        id
    } else {
        doc.add(next)
    }
}

/// Longest packet text written (the packets together are read up to 64 MB).
pub(super) const MAX_PACKET_WRITE: usize = 48 << 20;

fn packet_slot(items: &[Object], name: &str) -> Option<usize> {
    items.as_chunks::<2>().0.iter().position(|pair| pair[0].as_string().is_some_and(|key| key.to_text() == name)).map(|index| index * 2)
}

fn update_packet(doc: &mut Document, old: &Object, scope: Within, ops: &[Op], reuse: Option<ObjRef>, warnings: &mut Vec<String>) -> Option<ObjRef> {
    let (source, encoding) = packet_text(doc, old, warnings)?;
    let replacement = merge_all(&source, scope, ops, warnings)?;
    if !readable(&replacement, scope, warnings) {
        return None;
    }
    Some(put_stream(doc, Some(old), reuse, &encode(&replacement, encoding)))
}

pub(super) fn rewrite(doc: &mut Document, ops: &[Op], reuse: Option<ObjRef>) -> Result<DatasetsWrite, XfaError> {
    let mut report = DatasetsWrite::default();
    let Some(root) = doc.root().filter(|_| !ops.is_empty()) else { return Ok(report) };
    let catalog = doc.get(root);
    let Some(form) = catalog.as_dict().and_then(|d| d.get(b"AcroForm")) else { return Ok(report) };
    let object = doc.resolve(form);
    let Some(dict) = object.as_dict() else { return Ok(report) };
    let Some(xfa) = dict.get(b"XFA") else { return Ok(report) };
    let packet = doc.resolve(xfa);
    let (replacement, stream) = match packet.as_ref() {
        Object::Stream(_) => {
            let Some(id) = update_packet(doc, xfa, Within::Xdp, ops, reuse, &mut report.warnings) else { return Ok(report) };
            (Object::Ref(id), id)
        }
        Object::Array(items) => {
            let (at, id, insert) = match packet_slot(items, "datasets") {
                Some(key) => {
                    let Some(id) = update_packet(doc, &items[key + 1], Within::Packet, ops, reuse, &mut report.warnings) else { return Ok(report) };
                    (key + 1, id, false)
                }
                None => {
                    let mut ops = ops.iter();
                    let Some(wants) = ops.find_map(|op| if let Op::Values(wants) = op { Some(wants) } else { None }) else { return Ok(report) };
                    let start = fresh_datasets(&build_children(wants, &mut report.warnings));
                    let text = merge_all(&start, Within::Packet, ops.as_slice(), &mut report.warnings).unwrap_or(start);
                    if !readable(&text, Within::Packet, &mut report.warnings) {
                        return Ok(report);
                    }
                    let id = put_stream(doc, None, None, text.as_bytes());
                    let place = packet_slot(items, "postamble").unwrap_or(items.len());
                    (place, id, true)
                }
            };
            let mut revised = items.clone();
            if insert {
                revised.splice(at..at, [Object::String(PdfString::text("datasets")), Object::Ref(id)]);
            } else {
                revised[at] = Object::Ref(id);
            }
            (Object::Array(revised), id)
        }
        _ => return Ok(report),
    };
    let mut revised = dict.clone();
    revised.set(b"XFA".to_vec(), replacement);
    if let Some(id) = form.as_ref() {
        doc.set(id, Object::Dict(revised));
    } else {
        doc.update_dict(root, |catalog| catalog.set(b"AcroForm".to_vec(), Object::Dict(revised)))?;
    }
    report.written = true;
    report.stream = Some(stream);
    Ok(report)
}

/// The datasets stream's object reference in `doc` (the `datasets` item in the `/XFA` array, or
/// the single `/XFA` stream), when `doc` has one.
pub(super) fn datasets_stream_ref(doc: &Document) -> Option<ObjRef> {
    let root = doc.root()?;
    let catalog = doc.get(root);
    let acro = catalog.as_dict()?.get(b"AcroForm").map(|a| doc.resolve(a))?;
    let xfa = acro.as_dict()?.get(b"XFA")?;
    match &*doc.resolve(xfa) {
        Object::Array(items) => items[packet_slot(items, "datasets")? + 1].as_ref(),
        Object::Stream(_) => xfa.as_ref(),
        _ => None,
    }
}
