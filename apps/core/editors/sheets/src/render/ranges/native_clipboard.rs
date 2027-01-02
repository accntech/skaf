//! Native table formats alongside GPUI's text and private metadata.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{App, ClipboardItem};
use serde::{Deserialize, Serialize};

const TABLE_FORMAT: &str = "skaf-external-table-v1";
const WORD_FORMAT: &str = "skaf-word-clipboard-v1";
const MAX_FORMAT_BYTES: usize = 8 << 20;
const MAX_METADATA_BYTES: usize = 32 << 20;

#[derive(Default, Deserialize, Serialize)]
struct Formats {
    html: Option<String>,
    rtf: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct RichItem {
    format: String,
    data: Formats,
}

pub(super) fn read(cx: &App) -> Option<ClipboardItem> {
    let item = cx.read_from_clipboard();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if supports_html(cx) && item.as_ref().and_then(ClipboardItem::metadata).is_none() {
        let data = read_formats();
        if data.html.is_some() || data.rtf.is_some() {
            let metadata = RichItem {
                format: TABLE_FORMAT.into(),
                data,
            };
            let text = item
                .as_ref()
                .and_then(ClipboardItem::text)
                .unwrap_or_default();
            return Some(ClipboardItem::new_string_with_json_metadata(text, metadata));
        }
    }
    item
}

pub(super) fn table_formats(item: &ClipboardItem) -> Option<(Option<String>, Option<Vec<u8>>)> {
    let metadata = item
        .metadata()
        .filter(|data| data.len() <= MAX_METADATA_BYTES)?;
    let item: RichItem = serde_json::from_str(metadata).ok()?;
    let html = item.data.html.filter(|html| html.len() <= MAX_FORMAT_BYTES);
    let rtf = match item.format.as_str() {
        TABLE_FORMAT => item.data.rtf.and_then(|rtf| STANDARD.decode(rtf).ok()),
        WORD_FORMAT => item.data.rtf.map(String::into_bytes),
        _ => return None,
    }
    .filter(|rtf| rtf.len() <= MAX_FORMAT_BYTES);
    (html.is_some() || rtf.is_some()).then_some((html, rtf))
}

pub(super) fn supports_html(cx: &App) -> bool {
    cfg!(any(target_os = "macos", target_os = "windows")) && !cx.is_test()
}

#[cfg(target_os = "macos")]
fn read_formats() -> Formats {
    use objc2_app_kit::NSPasteboard;

    read_macos_formats(&NSPasteboard::generalPasteboard())
}

#[cfg(target_os = "macos")]
fn read_macos_formats(board: &objc2_app_kit::NSPasteboard) -> Formats {
    use objc2_foundation::NSString;

    let generation = board.changeCount();
    let read = |kind| {
        board
            .dataForType(&NSString::from_str(kind))
            .filter(|data| data.len() <= MAX_FORMAT_BYTES)
            .map(|data| data.to_vec())
    };
    let rtf = read("public.rtf").map(|rtf| STANDARD.encode(rtf));
    let html = read("public.html").and_then(|html| String::from_utf8(html).ok());
    if board.changeCount() == generation {
        Formats { html, rtf }
    } else {
        Formats::default()
    }
}

#[cfg(target_os = "windows")]
fn read_formats() -> Formats {
    use clipboard_win::{Clipboard, Getter, formats, raw};

    let Ok(_clipboard) = Clipboard::new() else {
        return Formats::default();
    };
    let bounded = |id| raw::size(id).is_some_and(|size| size.get() <= MAX_FORMAT_BYTES);
    let rtf = raw::register_format("Rich Text Format")
        .filter(|id| bounded(id.get()))
        .and_then(|id| {
            let mut rtf = Vec::new();
            raw::get_vec(id.get(), &mut rtf).ok()?;
            Some(STANDARD.encode(rtf.strip_suffix(b"\0").unwrap_or(&rtf)))
        });
    let html = formats::Html::new()
        .filter(|format| bounded(format.code()))
        .and_then(|format| {
            let mut html = Vec::new();
            format.read_clipboard(&mut html).ok()?;
            String::from_utf8(html).ok()
        });
    Formats { html, rtf }
}

pub(super) fn write(cx: &App, item: ClipboardItem, html: Option<&str>) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(html) = html
        && supports_html(cx)
        && let Some(text) = item.text()
    {
        write_html(cx, item, &text, html);
        return;
    }

    let _ = html;
    cx.write_to_clipboard(item);
}

#[cfg(target_os = "macos")]
fn write_html(cx: &App, item: ClipboardItem, text: &str, html: &str) {
    use objc2_app_kit::NSPasteboard;

    let board = NSPasteboard::generalPasteboard();
    let previous = board.changeCount();
    cx.write_to_clipboard(item);
    if board.changeCount() != previous {
        append_macos_html(&board, text, html);
    }
}

#[cfg(target_os = "macos")]
fn append_macos_html(board: &objc2_app_kit::NSPasteboard, text: &str, html: &str) -> bool {
    use objc2_foundation::{NSData, NSString};

    board
        .dataForType(&NSString::from_str("public.utf8-plain-text"))
        .is_some_and(|data| data.to_vec() == text.as_bytes())
        && board.setData_forType(
            Some(&NSData::with_bytes(html.as_bytes())),
            &NSString::from_str("public.html"),
        )
}

#[cfg(target_os = "windows")]
fn write_html(cx: &App, item: ClipboardItem, text: &str, html: &str) {
    use clipboard_win::{Clipboard, Getter, formats, raw};

    let previous = raw::seq_num();
    cx.write_to_clipboard(item);
    let Ok(_clipboard) = Clipboard::new() else {
        return;
    };
    if raw::seq_num() == previous {
        return;
    }
    let mut current = String::new();
    // Match the line endings and embedded-NUL treatment of GPUI's Windows writer.
    if formats::Unicode.read_clipboard(&mut current).is_ok()
        && current.replace("\r\n", "\n") == text.replace('\0', " ").replace("\r\n", "\n")
        && let Some(format) = formats::Html::new()
    {
        let _ = raw::set_html(format.code(), html);
    }
}

#[cfg(all(target_os = "macos", test))]
mod tests {
    use super::*;
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSData, NSString};

    #[test]
    fn reads_word_rtf_and_html_from_the_pasteboard() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        let rtf = br"{\rtf1 Word table}";
        let html = "<table><tr><td>Word table</td></tr></table>";
        for (kind, data) in [("public.rtf", rtf.as_slice()), ("public.html", html.as_bytes())] {
            assert!(board.setData_forType(Some(&NSData::with_bytes(data)), &NSString::from_str(kind)));
        }
        let metadata = RichItem {
            format: TABLE_FORMAT.into(),
            data: read_macos_formats(&board),
        };
        let item = ClipboardItem::new_string_with_json_metadata("Word table".into(), metadata);
        let (copied_html, copied_rtf) = table_formats(&item).unwrap();
        assert_eq!(copied_html.as_deref(), Some(html));
        assert_eq!(copied_rtf.as_deref(), Some(rtf.as_slice()));
        board.clearContents();
    }

    #[test]
    fn html_pasteboard_preserves_text_and_private_metadata() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        let plain = NSString::from_str("public.utf8-plain-text");
        let private = NSString::from_str("zed-metadata");
        let html_type = NSString::from_str("public.html");
        board.clearContents();
        board.setData_forType(Some(&NSData::with_bytes(b"A\tB")), &plain);
        board.setData_forType(Some(&NSData::with_bytes(b"sheet metadata")), &private);

        assert!(!append_macos_html(
            &board,
            "Different text",
            "<table></table>"
        ));
        assert!(board.dataForType(&html_type).is_none());
        let html = "<table><tr><td>A</td><td>B</td></tr></table>";
        assert!(append_macos_html(&board, "A\tB", html));
        let contents = |kind| board.dataForType(kind).map(|data| data.to_vec());
        assert_eq!(contents(&plain).as_deref(), Some(b"A\tB".as_slice()));
        assert_eq!(
            contents(&private).as_deref(),
            Some(b"sheet metadata".as_slice())
        );
        assert_eq!(contents(&html_type).as_deref(), Some(html.as_bytes()));
        board.clearContents();
    }
}
