use super::*;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

fn compressed(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for &(name, raw) in files {
        let mut header = tar::Header::new_ustar();
        header.set_size(raw.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        tar.append_data(&mut header, name, raw).unwrap();
    }
    let bytes = tar.into_inner().unwrap();
    ruzstd::encoding::compress_to_vec(bytes.as_slice(), ruzstd::encoding::CompressionLevel::Fastest)
}

fn package(locale: &str, word: &str) -> Vec<u8> {
    let manifest = format!("name='Test'\nlocale='{locale}'\nlicence='MIT'\n");
    compressed(&[
        ("pack.toml", manifest.as_bytes()),
        ("spelling.aff", b"SET UTF-8"),
        ("spelling.dic", word.as_bytes()),
        ("LICENCES/about.txt", b"Example"),
    ])
}
fn fixture(root: &Path, data: &[u8]) -> LocalStore {
    let archive = root.join("demo.tar.zst");
    fs::write(&archive, data).unwrap();
    let index = root.join("index.json");
    let catalog = json!({"format":1,"release":"test", "packs":[{
        "locale":"de","name":"Test","licence":"MIT","spelling":true,"source":"https://example.org/source",
        "url":archive,"size":data.len(),"sha256":download::digest(data)
    }]});
    fs::write(&index, catalog.to_string()).unwrap();
    let mut store = LocalStore::in_dir(root.join("profile"), true);
    store.testing = Some(index.to_str().unwrap().to_owned());
    store
}

#[test]
fn consent_and_cache_do_not_cross_profiles_or_change_other_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = fixture(dir.path(), &package("de", "beispiel"));
    let token = Cancel::new();
    assert!(!store.network_on());
    assert!(store.fetch_index(&token).is_err());
    store.allow_enable = false;
    assert!(store.enable_network().is_err());
    store.allow_enable = true;
    fs::create_dir(&store.root).unwrap();
    fs::write(store.settings(), r#"{"network":"off","other":[1]}"#).unwrap();
    store.enable_network().unwrap();
    assert_eq!(files::object(&store.settings(), MAX_SETTINGS).unwrap()["other"], json!([1]));
    let choices = store.fetch_index(&token).unwrap();
    let mut agent = LocalStore::in_dir(store.root.clone(), false);
    agent.testing = store.testing.clone();
    assert!(agent.network_on());
    assert_eq!(agent.index().unwrap(), choices);
    agent.testing = None;
    let mut production = LocalStore::in_dir(store.root.clone(), false);
    production.testing = None;
    assert!(production.index().unwrap().is_empty());
    assert!(Catalog::decode(&fs::read(store.cache()).unwrap(), false).is_err());
}

#[test]
fn install_upgrade_and_remove_are_transactional() {
    let dir = tempfile::tempdir().unwrap();
    let store = fixture(dir.path(), &package("de", "eins"));
    store.enable_network().unwrap();
    let first = store.fetch_index(&Cancel::new()).unwrap().remove(0);
    let mut bytes = 0;
    store.install(&first, &Cancel::new(), &mut |n, _| bytes = n).unwrap();
    assert_eq!(bytes, first.size);
    let installed = store.packs_dir().unwrap().join("de");
    let dictionary = installed.join("spelling.dic");
    assert_eq!(fs::read(&dictionary).unwrap(), b"eins");
    let record = store.root.join("language-packs.json");
    let committed = fs::read(&record).unwrap();
    assert_eq!(files::object(&record, MAX_SETTINGS).unwrap()["packs"][0]["locale"], "de");
    let mut changed = first.clone();
    changed.licence = "other".into();
    assert!(store.install(&changed, &Cancel::new(), &mut |_, _| {}).is_err());
    let cancel = Cancel::new();
    assert!(store.install(&first, &cancel, &mut |_, _| cancel.cancel()).is_err());
    fs::write(&first.url, vec![0; first.size as usize]).unwrap();
    assert!(store.install(&first, &Cancel::new(), &mut |_, _| {}).is_err());
    assert_eq!(fs::read(&dictionary).unwrap(), b"eins");
    assert_eq!(fs::read(&record).unwrap(), committed);
    let updated = fixture(dir.path(), &package("de", "zwei"));
    let second = updated.fetch_index(&Cancel::new()).unwrap().remove(0);
    fs::write(&record, b"broken").unwrap();
    assert!(updated.install(&second, &Cancel::new(), &mut |_, _| {}).is_err());
    assert_eq!(fs::read(&dictionary).unwrap(), b"eins");
    fs::write(&record, committed).unwrap();
    updated.install(&second, &Cancel::new(), &mut |_, _| {}).unwrap();
    assert_eq!(fs::read(&dictionary).unwrap(), b"zwei");
    assert!(updated.remove("../de").is_err());
    updated.remove("de").unwrap();
    assert!(!installed.exists());
    assert_eq!(files::object(&record, MAX_SETTINGS).unwrap()["packs"], json!([]));
}

#[test]
fn reject_mismatched_or_ambiguous_archives() {
    let valid = package("de", "ein");
    let mut two = valid.clone();
    two.extend(&valid);
    for bad in [
        two,
        valid[..valid.len() / 2].to_vec(),
        package("fr", "un"),
        compressed(&[("LICENCES/A.txt", b"1"), ("LICENCES/a.txt", b"2")]),
        compressed(&[("LICENCES/aux.txt", b"x")]),
        compressed(&[("other.txt", b"unexpected")]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = fixture(dir.path(), &bad);
        store.enable_network().unwrap();
        let pack = store.fetch_index(&Cancel::new()).unwrap().remove(0);
        assert!(store.install(&pack, &Cancel::new(), &mut |_, _| {}).is_err());
        assert!(!store.packs_dir().unwrap().join("de").exists());
    }
}

#[test]
fn only_explicit_test_sources_allow_cleartext_loopback() {
    for address in ["http://127.0.0.1:6789/sample", "http://localhost/sample", "http://[::1]/test"] {
        assert!(!download::valid(address, false));
        assert!(download::valid(address, true));
    }
    for address in ["http://example.org", "http://localhost@invalid.org/a", "file:///etc/hosts", "https://name:pass@example.org/a"] {
        assert!(!download::valid(address, true));
    }
    assert!(download::valid(INDEX, false));
}

#[test]
fn stalled_read_releases_the_caller_on_cancellation() {
    use std::time::Duration;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/archive", listener.local_addr().unwrap());
    let cancel = Cancel::new();
    let token = cancel.clone();
    let (finish, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let _ = socket.read(&mut [0; 1024]);
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2000\r\n\r\na").unwrap();
        token.cancel();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
    });
    let result = download::copy(&url, true, 4096, &cancel, Vec::new(), |_| {});
    finish.send(()).unwrap();
    server.join().unwrap();
    assert!(result.unwrap_err().contains("cancelled"));
}

#[test]
fn extra_files_survive_attempts_to_replace_or_remove_a_pack() {
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path(), &package("de", "beispiel"));
    let token = Cancel::new();
    store.enable_network().unwrap();
    let item = store.fetch_index(&token).unwrap().remove(0);
    let install = || store.install(&item, &token, &mut |_, _| {});
    install().unwrap();
    let note = store.packs_dir().unwrap().join("de/notes.txt");
    fs::write(&note, "mine").unwrap();
    assert!(store.remove("de").is_err());
    assert!(install().is_err());
    assert_eq!(fs::read_to_string(note).unwrap(), "mine");
}

#[test]
fn multiple_blocks_preserve_exact_bytes_and_enforce_the_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("test.dat");
    let data: Vec<u8> = (0..1_048_705).map(|i| (i % 251) as u8).collect();
    fs::write(&path, &data).unwrap();
    for limit in [data.len(), data.len() - 1] {
        let mut output = Vec::new();
        let result = download::copy(path.to_str().unwrap(), true, limit as u64, &Cancel::new(), &mut output, |_| {});
        if limit == data.len() {
            assert_eq!(result.unwrap(), (data.len() as u64, download::digest(&data)));
            assert_eq!(data, output);
        } else {
            assert!(result.is_err());
            assert!(output.len() <= limit);
        }
    }
}

#[test]
fn a_local_index_cannot_read_files_outside_the_callers_scope() {
    use crate::file_access::{AutomationRoots, confine};
    let root = tempfile::tempdir().unwrap();
    let store = fixture(root.path(), &package("de", "example"));
    store.enable_network().unwrap();
    let confined = AutomationRoots::new(Some(&store.root), Some(&store.root)).unwrap();
    confine(confined.as_ref(), || {
        assert!(store.network_on());
        assert!(store.fetch_index(&Cancel::new()).is_err());
        assert!(!store.cache().exists());
    });
    let index = store.fetch_index(&Cancel::new()).unwrap();
    confine(confined.as_ref(), || {
        assert!(store.install(&index[0], &Cancel::new(), &mut |_, _| {}).is_err());
    });
    assert!(!store.packs_dir().unwrap().join("de").exists());
}
