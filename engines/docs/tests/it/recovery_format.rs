//! Exercise both encodings used to persist editor state. A recovered document
//! needs its opaque attachments as well as the visible content of each story.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use skaf_docs_engine::{
    io::{open_bytes, save_bytes},
    sample::sample_document,
};
use skaf_docs_model::{
    Document, InlineObject, Path, StoryRef,
    graphic::{Embedded, EmbeddedRef, Graphic},
};
use std::{sync::Arc, time::Instant};

const FILE: &str = "draft.json";
const IMAGE: &str = "assets/preview.png";
const PART: &str = "word/embeddings/data.bin";

fn populated() -> Document {
    let mut file = sample_document();
    file.media.insert(IMAGE.to_owned(), Arc::new((0..=u8::MAX).rev().collect()));
    file.passthrough.insert(PART.to_owned(), Arc::new(vec![0, 0, 0x80, 0xfe, 0xff, 0, 1]));
    let link = EmbeddedRef::new("item7".into(), "urn:test:data".into(), PART.to_owned(), false);
    let embedding = Arc::new(Embedded::new(r#"<object r:id="item7"/>"#.into(), vec![link]));
    let chart = Graphic { source: Some(embedding.clone()), ..Default::default() };
    let objects = [
        InlineObject::Graphic { graphic: Arc::new(chart), w: 62., h: 31., alt: "Quarterly totals".into(), float: Default::default() },
        InlineObject::Image {
            media: IMAGE.into(),
            ole: Some(embedding),
            alt: "Embedded sheet preview".into(),
            w: 34.,
            h: 22.,
            float: Default::default(),
            fx: Default::default(),
            crop: Default::default(),
        },
    ];
    let first = file.para_mut(StoryRef::Body, &Path::top(0)).unwrap();
    for item in objects {
        first.insert_object(0, item, &Default::default()).unwrap();
    }
    file
}

#[test]
fn native_json_preserves_the_entire_document() {
    let before = populated();
    let mut current = before.clone();
    for _ in 0..2 {
        current = open_bytes(FILE, &save_bytes(FILE, &current).unwrap()).unwrap();
        assert_eq!(current.media, before.media);
        assert_eq!(current.passthrough, before.passthrough);
        assert_eq!(current, before);
    }
}

#[test]
fn existing_native_json_without_byte_stores_still_opens() {
    let original = Document::from_text("Résumé of the year — 年度");
    let mut tree = serde_json::to_value(&original).unwrap();
    tree.as_object_mut().unwrap().retain(|k, _| !matches!(k.as_str(), "media" | "passthrough"));
    assert_eq!(open_bytes(FILE, tree.to_string().as_bytes()).unwrap(), original);
}

fn encode(model: &Document, pretty: bool) -> Vec<u8> {
    if pretty { save_bytes(FILE, model).unwrap() } else { serde_json::to_vec(model).unwrap() }
}

#[test]
fn native_json_stores_bytes_as_base64() {
    let empty = Document::from_text("Attachment size");
    let mut edited = empty.clone();
    let pixels: Vec<_> = (0..=255u8).cycle().take(300_001).collect();
    let bytes = pixels.len();
    edited.media.insert(IMAGE.into(), Arc::new(pixels));
    edited.passthrough.insert(PART.into(), Arc::new(b"<synthetic/>".to_vec()));
    for pretty in [false, true] {
        let data = encode(&edited, pretty);
        let delta = data.len() - encode(&empty, pretty).len();
        assert!(delta < bytes * 14 / 10, "stored {bytes} bytes in {delta} bytes");
        let obj: Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(obj["media"][IMAGE], STANDARD.encode(edited.media[IMAGE].as_slice()));
        assert_eq!(obj["passthrough"][PART], "PHN5bnRoZXRpYy8+");
        assert_eq!(open_bytes(FILE, &data).unwrap(), edited);
    }
}

#[test]
fn native_json_with_byte_arrays_still_opens() {
    let previous = populated();
    for arrays in [1, 2, 3] {
        let mut tree = serde_json::to_value(&previous).unwrap();
        for (bit, key, store) in [(1, "media", &previous.media), (2, "passthrough", &previous.passthrough)] {
            if arrays & bit == 0 {
                continue;
            }
            for (path, raw) in store {
                let legacy = json!(raw.as_slice());
                assert!(legacy.is_array());
                tree[key][path] = legacy;
            }
        }
        let serialized = serde_json::to_vec_pretty(&tree).unwrap();
        assert_eq!(open_bytes(FILE, &serialized).unwrap(), previous);
    }
}

#[test]
fn native_json_with_bad_bytes_is_an_error() {
    let pristine = encode(&populated(), true);
    for (store, path) in [("media", IMAGE), ("passthrough", PART)] {
        for invalid in [json!("not base64!"), json!([1, 2, 300]), json!([-1]), json!([0.75]), json!({"data":1}), json!(7)] {
            let mut value: Value = serde_json::from_slice(&pristine).unwrap();
            value[store][path] = invalid;
            let result = open_bytes(FILE, value.to_string().as_bytes());
            assert!(result.is_err(), "accepted invalid bytes in {store}");
        }
    }
}

#[test]
#[ignore = "measures encoding and decoding a 27 MiB image"]
fn native_json_size_with_a_large_picture() {
    const MIB: usize = 1024 * 1024;
    let mut model = Document::from_text("Picture stress test");
    let mut state = 117_u32;
    let content = (0..27 * MIB)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 24) as u8
        })
        .collect();
    model.media.insert(IMAGE.into(), Arc::new(content));
    // Drop each decoded document and buffer before measuring the other format.
    for pretty in [false, true] {
        let start = Instant::now();
        let encoded = encode(&model, pretty);
        let written = start.elapsed();
        let start = Instant::now();
        let loaded: Document = if pretty { open_bytes(FILE, &encoded).unwrap() } else { serde_json::from_slice(&encoded).unwrap() };
        let elapsed = start.elapsed();
        let size = encoded.len() as f64 / MIB as f64;
        let variant = if pretty { "formatted" } else { "compact" };
        println!("27 MiB image in {variant} JSON, {size:.2} MiB, write {written:?}, read {elapsed:?}");
        assert_eq!(loaded, model);
    }
}
