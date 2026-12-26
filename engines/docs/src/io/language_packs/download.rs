//! Verified transfers write to the caller's buffer or temporary file. A small
//! channel bounds queued data and lets the caller stop during a blocked read.
use super::{Cancel, Result, error, files};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use ureq::http::Uri;

const BLOCK: usize = 64 * 1024;
const POLL: Duration = Duration::from_millis(80);
const TIMEOUT: Duration = Duration::from_secs(25);
const MAX_WORKERS: usize = 8;

enum Location {
    Disk,
    Remote { tls: bool },
}

fn classify(address: &str, development: bool) -> Result<Location> {
    if address.trim() != address || address.is_empty() || address.len() > 8192 || address.chars().any(char::is_control) {
        return Err("Invalid language resource address".into());
    }
    if !address.contains("://") && development && !address.starts_with("//") && !address.starts_with(r"\\") {
        return Ok(Location::Disk);
    }
    let uri = address.parse::<Uri>().map_err(error)?;
    if uri.authority().is_none_or(|a| a.as_str().contains('@')) || uri.host().is_none_or(str::is_empty) {
        return Err("Missing or ambiguous language resource host".into());
    }
    match uri.scheme_str() {
        Some("https") => Ok(Location::Remote { tls: true }),
        Some("http") if development && matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]")) => Ok(Location::Remote { tls: false }),
        _ => Err("Language packs require HTTPS".into()),
    }
}

pub(super) fn valid(address: &str, development: bool) -> bool {
    classify(address, development).is_ok()
}

fn open(source: &str, development: bool) -> Result<Box<dyn Read>> {
    let tls = match classify(source, development)? {
        Location::Disk => return files::regular(Path::new(source)).map(|file| Box::new(file) as Box<dyn Read>),
        Location::Remote { tls } => tls,
    };
    // Only TLS requests can follow redirects. Never send an override's
    // loopback requests through a proxy.
    let mut config = ureq::Agent::config_builder()
        .user_agent("Skaf-Docs/1")
        .https_only(tls)
        .max_redirects(if tls { 6 } else { 0 })
        .timeout_global(Some(Duration::from_secs(180)))
        .timeout_connect(Some(TIMEOUT))
        .timeout_per_read(Some(TIMEOUT))
        .timeout_recv_response(Some(TIMEOUT))
        .max_response_header_size(64 * 1024);
    if !tls {
        config = config.proxy(None);
    }
    let agent: ureq::Agent = config.build().into();
    let response = agent.get(source).call().map_err(error)?;
    if response.status().as_u16() != 200 {
        return Err(format!("Download returned {}", response.status()));
    }
    Ok(Box::new(response.into_body().into_reader()))
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Release);
    }
}

enum Chunk {
    Bytes(Vec<u8>),
    End(Result<()>),
}

struct Transfer {
    inbox: mpsc::Receiver<Chunk>,
    recycle: mpsc::SyncSender<Vec<u8>>,
}

fn reader(address: &str, development: bool) -> Result<Transfer> {
    ACTIVE.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_WORKERS).then_some(n + 1)).map_err(|_| "Too many language pack transfers")?;
    let permit = Permit;
    let roots = crate::file_access::current();
    let source = address.to_owned();
    let (send, inbox) = mpsc::sync_channel(2);
    // Two messages may be queued while the reader and writer each hold one.
    let (recycle, spare) = mpsc::sync_channel::<Vec<u8>>(4);
    std::thread::Builder::new()
        .name("docs-pack-reader".into())
        .spawn(move || {
            let _permit = permit;
            let run = || -> Result<()> {
                let mut input = crate::file_access::confine(roots.as_ref(), || open(&source, development))?;
                loop {
                    let mut block = match spare.try_recv() {
                        Ok(buf) => buf,
                        Err(mpsc::TryRecvError::Empty) => vec![0; BLOCK],
                        Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                    };
                    let count = input.read(&mut block).map_err(error)?;
                    block.truncate(count);
                    if count == 0 || send.send(Chunk::Bytes(block)).is_err() {
                        return Ok(());
                    }
                }
            };
            let _ = send.send(Chunk::End(run()));
        })
        .map_err(error)?;
    Ok(Transfer { inbox, recycle })
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn copy(
    address: &str,
    development: bool,
    limit: u64,
    cancel: &Cancel,
    mut writer: impl Write,
    mut progress: impl FnMut(u64),
) -> Result<(u64, String)> {
    cancel.check()?;
    let Transfer { inbox, recycle } = reader(address, development)?;
    let mut hash = Sha256::new();
    let mut total = 0;
    loop {
        cancel.check()?;
        match inbox.recv_timeout(POLL) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => return Err("Transfer ended unexpectedly".into()),
            Ok(Chunk::End(done)) => {
                done?;
                break;
            }
            Ok(Chunk::Bytes(mut data)) => {
                total += data.len() as u64;
                if total > limit {
                    return Err("Language pack download exceeded its size limit".into());
                }
                writer.write_all(&data).map_err(error)?;
                hash.update(&data);
                data.resize(BLOCK, 0);
                let _ = recycle.try_send(data);
                progress(total);
            }
        }
    }
    cancel.check()?;
    Ok((total, format!("{:x}", hash.finalize())))
}
