//! Optional regression tests against Apache POI's test-data/document directory.
//! See engines/docs/README.md for the pinned revision. No network access.
use skaf_docs_docbin::{DocbinError, read};
use skaf_docs_model::StoryRef;
use std::path::PathBuf;

#[test]
#[ignore = "requires SKAF_DOCBIN_EXTENDED_CORPUS"]
fn binary_documents_and_damaged_inputs() {
    let root = PathBuf::from(std::env::var_os("SKAF_DOCBIN_EXTENDED_CORPUS").unwrap());
    let mut failures = Vec::new();
    let (mut opened, mut encrypted, mut invalid) = (0, 0, 0);
    for name in include_str!("poi.txt").lines() {
        let data = std::fs::read(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let result = read(&data);
        match name {
            "PasswordProtected.doc" | "password_password_cryptoapi.doc" | "password_tika_binaryrc4.doc" => {
                assert!(matches!(result, Err(DocbinError::PasswordRequired)), "{name}");
                encrypted += 1;
            }
            "47950_lower.doc" | "47950_normal.doc" | "47950_upper.doc" | "Bug51944.doc" | "Fuzzed.doc" => {
                assert!(result.is_err(), "unexpectedly opened damaged {name}");
                invalid += 1;
            }
            _ if name.starts_with("clusterfuzz-") => {
                assert!(result.is_err(), "unexpectedly opened corrupt container or formatting data in {name}");
                invalid += 1;
            }
            _ => {
                let doc = match result {
                    Ok(model) => model,
                    Err(e) => {
                        failures.push(format!("{name} import: {e}"));
                        continue;
                    }
                };
                assert!(!doc.body.is_empty(), "{name}");
                let text = doc.plain_text(StoryRef::Body);
                match name {
                    "Bug50955.doc" => assert!(text.contains("ОПЕРАЦИЯ"), "{name}"),
                    "Word95.doc" => assert!(text.contains("quick brown fox"), "{name}"),
                    "Word6_sections.doc" => assert!(text.contains("new section"), "{name}"),
                    "59322.doc" => assert!(doc.body.iter().any(|b| b.as_table().is_some())),
                    "testPictures.doc" => assert_eq!(doc.media.len(), 6),
                    "word_with_embeded.doc" => assert!(doc.passthrough.keys().any(|part| part.starts_with("word/embeddings/"))),
                    _ => (),
                }
                match skaf_docs_docx::write(&doc).and_then(|bytes| skaf_docs_docx::read(&bytes)) {
                    Ok(roundtrip) => {
                        if let Some(count) = match name {
                            "Bug50936_1.doc" => Some(25),
                            "Bug50936_3.doc" => Some(1),
                            _ => None,
                        } {
                            // Compare the borrowed payloads, since DOCX assigns new part names.
                            let original = embedded(&doc);
                            assert_eq!(original.len(), count, "{name}");
                            let saved = embedded(&roundtrip);
                            assert!(original == saved, "changed embedded object bytes in {name}");
                            if name == "Bug50936_1.doc" {
                                assert!(roundtrip.bookmarks().iter().any(|(key, _)| key == "OLE_LINK1"));
                            } else {
                                assert!(
                                    roundtrip.parts.values().any(|part| part.blocks.iter().any(|block| {
                                        block.as_para().is_some_and(|para| {
                                            para.objects.iter().any(|obj| matches!(obj, skaf_docs_model::InlineObject::Image { ole: Some(_), .. }))
                                        })
                                    })),
                                    "embedded object disappeared from the header story"
                                );
                            }
                        }
                        let after = roundtrip.plain_text(StoryRef::Body);
                        if text != after {
                            let first = text.bytes().zip(after.bytes()).position(|(a, b)| a != b).unwrap_or(text.len().min(after.len()));
                            failures.push(format!("{name} text differs at byte {first} ({} vs {})", text.len(), after.len()));
                        }
                    }
                    Err(e) => failures.push(format!("{name} DOCX conversion: {e}")),
                }
                opened += 1;
            }
        }
    }
    eprintln!("{opened} opened, {encrypted} password protected, {invalid} rejected as damaged");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!((opened, encrypted, invalid), (139, 3, 16));
}

fn embedded(document: &skaf_docs_model::Document) -> Vec<&[u8]> {
    let mut contents: Vec<_> =
        document.passthrough.iter().filter(|(part, _)| part.starts_with("word/embeddings/")).map(|(_, data)| data.as_slice()).collect();
    contents.sort_unstable();
    contents
}
