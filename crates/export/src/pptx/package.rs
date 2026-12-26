//! Minimal PresentationML package with one shared blank layout.
use super::{Zip, emu, image_mime};
use skaf_docs_xml::{DECL, esc};
use std::fmt::Write;
pub(super) const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
pub(super) const TREE: &str = r#"<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub(super) struct Relationships(String);
impl Relationships {
    pub(super) fn new() -> Self {
        Self(format!(r#"{DECL}<Relationships xmlns="{PACKAGE}">"#))
    }
    pub(super) fn add(&mut self, id: usize, kind: &str, target: &str) {
        let base = if kind == "metadata/core-properties" { PACKAGE } else { OFFICE };
        let _ = write!(self.0, r#"<Relationship Id="rId{id}" Type="{base}/{kind}" Target="{target}"/>"#);
    }
    pub(super) fn save(mut self, zip: &mut Zip, name: &str) {
        self.0.push_str("</Relationships>");
        zip.add(name, self.0.as_bytes(), true);
    }
}
fn theme() -> String {
    let mut s = format!(r#"{DECL}<a:theme {NS} name="Skaf"><a:themeElements><a:clrScheme name="Skaf">"#);
    for (role, color) in [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "273648"),
        ("lt2", "EEEEEE"),
        ("accent1", "315A95"),
        ("accent2", "DA6337"),
        ("accent3", "609D90"),
        ("accent4", "CA9137"),
        ("accent5", "615897"),
        ("accent6", "B44261"),
        ("hlink", "0000FF"),
        ("folHlink", "800080"),
    ] {
        let _ = write!(s, r#"<a:{role}><a:srgbClr val="{color}"/></a:{role}>"#);
    }
    s.push_str(r#"</a:clrScheme><a:fontScheme name="Skaf">"#);
    for font in ["majorFont", "minorFont"] {
        let _ = write!(s, r#"<a:{font}><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:{font}>"#);
    }
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#.repeat(3);
    let _ = write!(s, r#"</a:fontScheme><a:fmtScheme name="Skaf"><a:fillStyleLst>{fill}</a:fillStyleLst><a:lnStyleLst>"#);
    for width in [6350, 12700, 19050] {
        let _ = write!(s, r#"<a:ln w="{width}"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#);
    }
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    let _ = write!(
        s,
        "</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"
    );
    s
}
pub(super) fn write(zip: &mut Zip, count: usize, [w, h]: [f64; 2], title: &str) {
    let mut types = format!(
        r#"{DECL}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#
    );
    for ext in ["png", "jpg", "jpeg", "jpe", "gif", "bmp", "tif", "tiff", "webp"] {
        let _ = write!(types, r#"<Default Extension="{ext}" ContentType="{}"/>"#, image_mime(ext));
    }
    let mut declare = |path: &str, kind: &str| {
        let _ = write!(types, r#"<Override PartName="/ppt/{path}.xml" ContentType="application/vnd.openxmlformats-officedocument.{kind}+xml"/>"#);
    };
    declare("theme/theme1", "theme");
    declare("presentation", "presentationml.presentation.main");
    declare("slideLayouts/slideLayout1", "presentationml.slideLayout");
    declare("slideMasters/slideMaster1", "presentationml.slideMaster");
    let mut pres =
        format!(r#"{DECL}<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>"#);
    let mut deck = Relationships::new();
    deck.add(1, "slideMaster", "slideMasters/slideMaster1.xml");
    for i in 1..=count {
        let path = format!("slides/slide{i}");
        declare(&path, "presentationml.slide");
        deck.add(i + 1, "slide", &format!("{path}.xml"));
        let _ = write!(pres, r#"<p:sldId id="{}" r:id="rId{}"/>"#, i + 255, i + 1);
    }
    types.push_str("</Types>");
    zip.add("[Content_Types].xml", types.as_bytes(), true);
    let _ = write!(pres, r#"</p:sldIdLst><p:sldSz cx="{}" cy="{}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#, emu(w), emu(h));
    zip.add("ppt/presentation.xml", pres.as_bytes(), true);
    deck.save(zip, "ppt/_rels/presentation.xml.rels");
    let mut root = Relationships::new();
    root.add(1, "officeDocument", "ppt/presentation.xml");
    root.add(2, "metadata/core-properties", "docProps/core.xml");
    root.save(zip, "_rels/.rels");
    let props = format!(
        r#"{DECL}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{}</dc:title></cp:coreProperties>"#,
        esc(title)
    );
    zip.add("docProps/core.xml", props.as_bytes(), true);
    let layout = format!(r#"{DECL}<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="Blank">{TREE}</p:spTree></p:cSld></p:sldLayout>"#);
    zip.add("ppt/slideLayouts/slideLayout1.xml", layout.as_bytes(), true);
    let mut rels = Relationships::new();
    rels.add(1, "slideMaster", "../slideMasters/slideMaster1.xml");
    rels.save(zip, "ppt/slideLayouts/_rels/slideLayout1.xml.rels");
    let master = format!(
        r#"{DECL}<p:sldMaster {NS}><p:cSld>{TREE}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#
    );
    zip.add("ppt/slideMasters/slideMaster1.xml", master.as_bytes(), true);
    let mut rels = Relationships::new();
    rels.add(1, "slideLayout", "../slideLayouts/slideLayout1.xml");
    rels.add(2, "theme", "../theme/theme1.xml");
    rels.save(zip, "ppt/slideMasters/_rels/slideMaster1.xml.rels");
    zip.add("ppt/theme/theme1.xml", theme().as_bytes(), true);
}
