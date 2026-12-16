//! Common colour and image conversions and the Word package entry point.
use crate::{Page, as_word};

pub(crate) fn image_mime(ext: &str) -> &'static str {
    const TYPES: [(&str, &str); 9] = [
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("jpe", "image/jpeg"),
        ("png", "image/png"),
        ("gif", "image/gif"),
        ("bmp", "image/bmp"),
        ("tiff", "image/tiff"),
        ("tif", "image/tiff"),
        ("webp", "image/webp"),
    ];
    TYPES.iter().find(|(suffix, _)| ext.eq_ignore_ascii_case(suffix)).map_or("application/octet-stream", |x| x.1)
}
pub(crate) fn rgb8(rgb: [f64; 3]) -> [u8; 3] {
    rgb.map(|x| if x.is_finite() { (x * 255.).round() as u8 } else { 0 })
}
pub(crate) fn hex(rgb: [f64; 3]) -> Option<String> {
    let [r, g, b] = rgb8(rgb);
    (r | g | b != 0).then(|| format!("{r:02X}{g:02X}{b:02X}"))
}
pub fn docx(pages: &[Page], title: &str) -> Vec<u8> {
    docx_with_language(pages, title, None)
}
pub fn docx_with_language(pages: &[Page], title: &str, language: Option<&str>) -> Vec<u8> {
    let settings = as_word::Meta { title, language, font: "Arial" };
    let document = as_word::word_doc(pages, &settings);
    craft_docx::set_application_name("Baya PDF");
    craft_docx::write(&document).unwrap_or_default()
}
#[cfg(test)]
pub(crate) use crate::MAX_MEDIA;
