//! Coordinates chosen in a document are selections on a registered face.
//! They must not turn into installed families or keep a removed font alive.
use super::{FontDb, FontFace, MetadataProvider, names::Found};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, PoisonError, atomic::Ordering};

const RETAINED: usize = 64;
const CACHEABLE_STYLE_BYTES: usize = 4096;

#[derive(Default)]
pub(super) struct Variations(VecDeque<(u32, Arc<FontFace>)>);

impl Variations {
    fn get(&self, parent: u32, request: &str) -> Option<Arc<FontFace>> {
        self.0.iter().rev().find_map(|(id, instance)| (*id == parent && instance.style == request).then(|| Arc::clone(instance)))
    }

    pub(super) fn release(&mut self, removed: &HashSet<u32>) -> Vec<Arc<FontFace>> {
        let mut retired = Vec::new();
        self.0.retain(|(id, face)| {
            if !removed.contains(id) {
                return true;
            }
            face.retired.store(true, Ordering::Release);
            retired.push(Arc::clone(face));
            false
        });
        retired
    }
}

fn configure(base: &FontFace, request: &str, settings: &str) -> Option<Found> {
    let mut coords = base.coords.clone();
    // A font defines its axes. Ignore unknown coordinates only after parsing
    // them, so a malformed request never partially updates a selection.
    let font = base.skrifa()?;
    let recognized: HashSet<_> = font.axes().iter().map(|axis| axis.tag().to_be_bytes()).collect();
    let mut slots = std::collections::HashMap::new();
    for (index, (tag, _)) in coords.iter().enumerate() {
        slots.entry(*tag).or_insert(index);
    }
    for argument in settings.trim_end_matches('}').split(',') {
        let (key, raw) = argument.split_once(':')?;
        let tag: [u8; 4] = key.trim().as_bytes().try_into().ok()?;
        let value = raw.trim().parse::<f32>().ok().filter(|n| n.is_finite())?;
        if let Some(&i) = slots.get(&tag) {
            coords[i].1 = value;
        } else if recognized.contains(&tag) {
            slots.insert(tag, coords.len());
            coords.push((tag, value));
        }
    }
    Some(Found {
        coords,
        index: base.index,
        family: base.family.clone(),
        legacy: base.legacy_family.clone(),
        local: base.local_names.clone(),
        style: request.into(),
        ..Found::default()
    })
}

impl FontDb {
    pub(super) fn variation(&self, family: &str, request: &str, label: &str, settings: &str) -> Option<Arc<FontFace>> {
        let base = self.find(family, label.trim())?;
        let parent = base.id();
        let cacheable = request.len() <= CACHEABLE_STYLE_BYTES;
        if cacheable && let Some(face) = self.instances.lock().unwrap_or_else(PoisonError::into_inner).get(parent, request) {
            return Some(face);
        }
        if base.skrifa().is_none_or(|font| font.axes().is_empty()) {
            return Some(base);
        }
        // Parsing a large font must not hold up an unrelated lookup.
        let chosen = configure(&base, request, settings)?;
        let created = Arc::new(chosen.open(base.bytes.clone())?);
        if !cacheable {
            return Some(created);
        }
        let mut cache = self.instances.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = cache.get(parent, request) {
            return Some(existing);
        }
        if base.retired.load(Ordering::Acquire) {
            return Some(created);
        }
        let evicted = (cache.0.len() == RETAINED).then(|| cache.0.pop_front());
        cache.0.push_back((parent, Arc::clone(&created)));
        drop(cache);
        drop(evicted);
        Some(created)
    }
}
