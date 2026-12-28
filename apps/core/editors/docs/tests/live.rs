use anyhow::{Context, Result};
use serde_json::json;
use skaf_docs::{
    Session, Storage,
    doc::{Document, StoryRef},
    live::Peer,
};
use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
};

const ORIGINAL_INTRO: &str = "Original introduction.";
const ORIGINAL_CONCLUSION: &str = "Original conclusion.";
const ALICE_INTRO: &str = "Alice revised the introduction — Café.";
const BOB_CONCLUSION: &str = "Bob updated the conclusion — 東京.";

fn original_document() -> Result<Document> {
    let mut session = Session::new(Document::new());
    session.run("text.insert", &json!({"text": ORIGINAL_INTRO, "raw": true}))?;
    session.run("text.newParagraph", &json!({}))?;
    session.run(
        "text.insert",
        &json!({"text": ORIGINAL_CONCLUSION, "raw": true}),
    )?;
    Ok(session.doc)
}

fn replace_text(session: &mut Session, original: &str, replacement: &str) -> Result<()> {
    session.run("select.text", &json!({"text": original}))?;
    session.run("text.insert", &json!({"text": replacement, "raw": true}))?;
    Ok(())
}

fn assert_paragraphs(document: &Document, first: &str, second: &str) {
    assert_eq!(
        document.plain_text(StoryRef::Body),
        format!("{first}\n{second}")
    );
}

#[test]
fn independent_authors_merge_concurrent_paragraph_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("Review.skaflive");
    let working = folder.join("Working.docx");
    let (mut alice, alice_doc) = Peer::create(&folder, &original_document()?)?;
    let (mut bob, bob_doc) = Peer::join(&folder)?;
    let mut alice_editor = Session::new(alice_doc);
    let mut bob_editor = Session::new(bob_doc);
    assert_paragraphs(&alice_editor.doc, ORIGINAL_INTRO, ORIGINAL_CONCLUSION);
    assert_paragraphs(&bob_editor.doc, ORIGINAL_INTRO, ORIGINAL_CONCLUSION);
    assert!(alice.poll()?.is_none());
    assert!(bob.poll()?.is_none());

    // Both edits are based on the initial shared version.
    replace_text(&mut alice_editor, ORIGINAL_INTRO, ALICE_INTRO)?;
    replace_text(&mut bob_editor, ORIGINAL_CONCLUSION, BOB_CONCLUSION)?;
    assert_paragraphs(&alice_editor.doc, ALICE_INTRO, ORIGINAL_CONCLUSION);
    assert_paragraphs(&bob_editor.doc, ORIGINAL_INTRO, BOB_CONCLUSION);

    assert!(alice.sync(&alice_editor.doc)?.is_none());
    let bob_merged = bob
        .sync(&bob_editor.doc)?
        .context("Bob should receive the merged document")?;
    assert_paragraphs(&bob_merged, ALICE_INTRO, BOB_CONCLUSION);
    let alice_merged = alice
        .poll()?
        .context("Alice should receive Bob's published edit")?;
    assert_paragraphs(&alice_merged, ALICE_INTRO, BOB_CONCLUSION);
    assert!(alice.poll()?.is_none());
    assert!(bob.poll()?.is_none());

    let bytes = fs::read(&working)?;
    let (_, reopened) = Storage::open(&working, bytes.clone())?;
    assert_paragraphs(&reopened, ALICE_INTRO, BOB_CONCLUSION);
    let (_, new_peer_doc) = Peer::join(&folder)?;
    assert_paragraphs(&new_peer_doc, ALICE_INTRO, BOB_CONCLUSION);

    if let Some(output) = env::var_os("SKAF_LIVE_OUTPUT") {
        let path = PathBuf::from(output).join("live-merged.docx");
        let mut copy = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("create {}", path.display()))?;
        copy.write_all(&bytes)?;
    }
    Ok(())
}

#[test]
fn overlapping_edits_preserve_the_published_working_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("Conflict.skaflive");
    let working = folder.join("Working.docx");
    let (mut alice, alice_doc) = Peer::create(&folder, &original_document()?)?;
    let (mut bob, bob_doc) = Peer::join(&folder)?;
    let mut alice_editor = Session::new(alice_doc);
    let mut bob_editor = Session::new(bob_doc);
    let bob_intro = "Bob rewrote the same introduction.";
    replace_text(&mut alice_editor, ORIGINAL_INTRO, ALICE_INTRO)?;
    replace_text(&mut bob_editor, ORIGINAL_INTRO, bob_intro)?;

    assert!(alice.sync(&alice_editor.doc)?.is_none());
    let published = fs::read(&working)?;
    assert!(bob.sync(&bob_editor.doc).is_err());
    assert_paragraphs(&bob_editor.doc, bob_intro, ORIGINAL_CONCLUSION);
    assert_eq!(fs::read(&working)?, published);
    let (_, reopened) = Peer::join(&folder)?;
    assert_paragraphs(&reopened, ALICE_INTRO, ORIGINAL_CONCLUSION);
    Ok(())
}

#[test]
fn create_requires_a_new_live_folder() -> Result<()> {
    let root = tempfile::tempdir()?;
    let doc = original_document()?;
    let wrong_extension = root.path().join("Review");
    assert!(Peer::create(&wrong_extension, &doc).is_err());
    assert!(!wrong_extension.exists());

    let existing = root.path().join("Existing.skaflive");
    fs::create_dir(&existing)?;
    let sentinel = existing.join("keep.txt");
    fs::write(&sentinel, b"existing content")?;
    assert!(Peer::create(&existing, &doc).is_err());
    assert_eq!(fs::read(&sentinel)?, b"existing content");
    assert!(!existing.join("Working.docx").exists());
    assert!(Peer::join(&existing).is_err());

    let folder = root.path().join("Review.skaflive");
    assert!(Peer::join(&folder).is_err());
    assert!(!folder.exists());
    let (_, created_doc) = Peer::create(&folder, &doc)?;
    assert_paragraphs(&created_doc, ORIGINAL_INTRO, ORIGINAL_CONCLUSION);
    let working = folder.join("Working.docx");
    let original = fs::read(&working)?;
    assert!(Peer::create(&folder, &Document::new()).is_err());
    assert_eq!(fs::read(&working)?, original);
    Ok(())
}

#[test]
fn busy_session_can_retry_and_invalid_remote_is_never_replaced() -> Result<()> {
    let root = tempfile::tempdir()?;
    let folder = root.path().join("Shared.skaflive");
    let (mut peer, doc) = Peer::create(&folder, &original_document()?)?;
    let working = folder.join("Working.docx");
    let mut editor = Session::new(doc);
    replace_text(&mut editor, ORIGINAL_INTRO, ALICE_INTRO)?;
    let before = fs::read(&working)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(folder.join(".skaf-live-v1"))?;
    lock.try_lock()?;
    let error = peer.sync(&editor.doc).err().context("lock ignored")?;
    assert_eq!(
        error.downcast::<std::io::Error>()?.kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read(&working)?, before);
    drop(lock);
    peer.sync(&editor.doc)?;
    assert_paragraphs(&Peer::join(&folder)?.1, ALICE_INTRO, ORIGINAL_CONCLUSION);
    fs::write(&working, b"invalid remote")?;
    replace_text(&mut editor, ORIGINAL_CONCLUSION, BOB_CONCLUSION)?;
    assert!(peer.sync(&editor.doc).is_err());
    assert_eq!(fs::read(&working)?, b"invalid remote");
    assert_paragraphs(&editor.doc, ALICE_INTRO, BOB_CONCLUSION);
    Ok(())
}

#[cfg(unix)]
#[test]
fn detects_same_size_remote_replacement_with_original_mtime() -> Result<()> {
    use std::fs::FileTimes;

    let root = tempfile::tempdir()?;
    let folder = root.path().join("Replaced.skaflive");
    let (mut peer, _) = Peer::create(&folder, &original_document()?)?;
    let working = folder.join("Working.docx");
    let meta = fs::metadata(&working)?;
    assert!(peer.poll()?.is_none());
    assert!(peer.poll()?.is_none());

    let replacement = root.path().join("Replacement.docx");
    fs::write(&replacement, vec![0; usize::try_from(meta.len())?])?;
    OpenOptions::new()
        .write(true)
        .open(&replacement)?
        .set_times(FileTimes::new().set_modified(meta.modified()?))?;
    fs::rename(&replacement, &working)?;
    assert_eq!(fs::metadata(&working)?.modified()?, meta.modified()?);
    assert!(peer.poll().is_err());
    Ok(())
}
