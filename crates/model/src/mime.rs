//! Embedded-file media types recognized by Baya PDF.

pub fn mime_for_name(name: &str) -> Option<&'static str> {
    let (_, suffix) = name.trim().rsplit_once('.')?;
    let mut folded = [0; 4];
    let length = suffix.len();
    let ext = folded.get_mut(..length)?;
    ext.copy_from_slice(suffix.as_bytes());
    ext.make_ascii_lowercase();
    let media = match &*ext {
        b"pdf" => "application/pdf",
        b"txt" | b"log" | b"md" => "text/plain",
        b"csv" => "text/csv",
        b"htm" | b"html" => "text/html",
        b"xml" => "text/xml",
        b"json" => "application/json",
        b"zip" => "application/zip",
        b"png" => "image/png",
        b"jpg" | b"jpeg" => "image/jpeg",
        b"gif" => "image/gif",
        b"tif" | b"tiff" => "image/tiff",
        b"svg" => "image/svg+xml",
        b"doc" => "application/msword",
        b"docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        b"xls" => "application/vnd.ms-excel",
        b"xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        b"ppt" => "application/vnd.ms-powerpoint",
        b"pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        b"rtf" => "application/rtf",
        b"eml" => "message/rfc822",
        b"msg" => "application/vnd.ms-outlook",
        _ => return None,
    };
    Some(media)
}

#[cfg(test)]
mod tests {
    use super::mime_for_name;

    #[test]
    fn compares_attachment_suffixes_without_unicode_case_folding() {
        assert_eq!(mime_for_name("  data.report.JpEg "), Some("image/jpeg"));
        assert_eq!(mime_for_name("archive."), None);
        assert_eq!(mime_for_name("image.PŅG"), None);
    }
}
