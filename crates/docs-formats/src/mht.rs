//! Read MIME web archives without fetching external resources.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Weak};

use skaf_docs_model::{Document, SectionProps};

mod locations;
mod mime;
mod transfer;

use locations::{Resources, resolve};
use mime::{Archive, Part};
use transfer::Encoding;

const PICTURE_BUDGET: usize = 1 << 30;
const TRANSFER_WORK_BUDGET: usize = 1 << 30;
const SNIFF_BYTES: usize = 4096;

/// Recognize a MIME web archive using only the beginning of the file.
pub fn is_mht(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(SNIFF_BYTES)];
    let starts_with = |prefix: &[u8]| head.get(..prefix.len()).is_some_and(|s| s.eq_ignore_ascii_case(prefix));
    let related_header = b"\ncontent-type: multipart/related";
    starts_with(b"mime-version:")
        || starts_with(b"content-type: multipart/")
        || head.windows(related_header.len()).any(|window| window.eq_ignore_ascii_case(related_header))
}

/// Import an MHTML file using the default page setup.
pub fn import(bytes: &[u8]) -> Result<Document, String> {
    static DEFAULT_PAGE: std::sync::LazyLock<SectionProps> = std::sync::LazyLock::new(SectionProps::default);
    import_on(bytes, &DEFAULT_PAGE)
}

/// Import an MHTML file using the supplied page setup.
pub fn import_on(bytes: &[u8], page: &SectionProps) -> Result<Document, String> {
    let archive = Archive::parse(bytes);
    let Some(main) = archive.main().and_then(|main| archive.leaves.get(main)) else {
        return Ok(crate::txt::import_on(b"", page));
    };
    let headers = &main.headers;
    let body = headers.encoding.decode(main.wire, PICTURE_BUDGET).unwrap_or_default();
    let markup = crate::html::decode_as(&body, headers.charset.as_deref());
    if headers.media_type == "text/plain" {
        let mut document = crate::txt::from_text(&markup);
        document.last_section = page.clone();
        return Ok(document);
    }

    let archive_base = archive.base.as_deref().or(archive.location.as_deref()).unwrap_or("");
    let base = if let Some(base) = headers.base.as_deref() {
        resolve(archive_base, base)
    } else if let Some(location) = headers.location.as_deref() {
        resolve(archive_base, location)
    } else {
        archive_base.to_owned()
    };
    let remaining = PICTURE_BUDGET.saturating_sub(body.len());
    let pictures = Pictures::new(&archive.leaves, &base, remaining);
    crate::html::import_on(&markup, &|src| pictures.load(src), page)
}

struct Pictures<'a> {
    parts: &'a [Part<'a>],
    resources: Resources<'a>,
    base: &'a str,
    remaining: Cell<usize>,
    transfer_work: Cell<usize>,
    // Invalid picture data may be dropped immediately by the HTML importer.
    loaded: RefCell<HashMap<usize, Weak<Vec<u8>>>>,
}

impl<'a> Pictures<'a> {
    fn new(parts: &'a [Part<'a>], base: &'a str, budget: usize) -> Self {
        Self {
            parts,
            resources: Resources::new(parts),
            base,
            remaining: Cell::new(budget),
            transfer_work: Cell::new(TRANSFER_WORK_BUDGET),
            loaded: RefCell::new(HashMap::new()),
        }
    }

    fn load(&self, src: &str) -> Option<Arc<Vec<u8>>> {
        let id = self.resources.find(src, self.base)?;
        if let Some(bytes) = self.loaded.borrow().get(&id).and_then(Weak::upgrade) {
            self.remaining.set(self.remaining.get().checked_sub(bytes.len())?);
            return Some(bytes);
        }

        let part = self.parts.get(id)?;
        if part.headers.encoding != Encoding::Identity {
            // Even a resource that produced no usable image must count toward parse work.
            self.transfer_work.set(self.transfer_work.get().checked_sub(part.wire.len())?);
        }
        let decoded = part.headers.encoding.decode(part.wire, self.remaining.get())?;
        self.remaining.set(self.remaining.get().checked_sub(decoded.len())?);
        let bytes = Arc::new(decoded.into_owned());
        self.loaded.borrow_mut().insert(id, Arc::downgrade(&bytes));
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "file:///docs/report.htm";

    fn repeated_image() -> Vec<u8> {
        format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=asset\r\n\r\n\
        --asset\r\nContent-Location: {ROOT}\r\nContent-Type: text/html\r\n\r\n\
        <img src='tile.png'><img src='tile.png'>\r\n--asset\r\n\
        Content-Location: file:///docs/tile.png\r\nContent-Type: image/png\r\n\r\n\
        abcdef\r\n--asset--\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn references_share_a_live_buffer_without_pin_after_release() {
        let data = repeated_image();
        let parts = Archive::parse(&data);
        let images = Pictures::new(&parts.leaves, ROOT, PICTURE_BUDGET);
        let weak = {
            let refs = ["tile.png", " tile.png "].map(|name| images.load(name).unwrap());
            assert_eq!(&refs[0][..], b"abcdef");
            assert!(Arc::ptr_eq(&refs[0], &refs[1]));
            Arc::downgrade(&refs[0])
        };
        assert!(weak.upgrade().is_none());
        assert_eq!(&images.load("tile.png").unwrap()[..], b"abcdef");
    }

    #[test]
    fn imports_a_non_utf8_start_document_with_an_inline_content_id_picture() {
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let input = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=b; start=\"<selected>\"\r\n\r\n\
             --b\r\nContent-Type: text/html\r\n\r\n<p>wrong root</p>\r\n\
             --b\r\nContent-Type: text/html; charset=windows-1252\r\nContent-ID: <selected>\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n\
             <p>caf=E9</p><img src=3D\"CID:picture%40doc\">\r\n\
             --b\r\nContent-Type: image/png\r\nContent-ID: <picture@doc>\r\nContent-Transfer-Encoding: base64\r\n\r\n{png}\r\n--b--\r\n"
        );
        let document = import(input.as_bytes()).unwrap();
        let text = document.plain_text(skaf_docs_model::StoryRef::Body);
        assert!(text.contains("café") && !text.contains("wrong root"));
        assert_eq!(document.media.len(), 1);
    }

    #[test]
    fn a_cache_hit_still_consumes_the_remaining_quota() {
        let data = repeated_image();
        let parts = Archive::parse(&data);
        for quota in [5, 6, 10, 11, 12] {
            let images = Pictures::new(&parts.leaves, ROOT, quota);
            let retained: Vec<_> = (0..3).filter_map(|_| images.load("tile.png")).collect();
            assert_eq!(retained.len(), quota as usize / 6);
        }
    }
}
