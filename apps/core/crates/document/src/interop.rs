//! Identifiers shared with the pinned Craft readers and writers. These keys are
//! part of the document model contract. Changing them loses preserved package
//! parts, original settings and font mappings on round trips.

pub const THEME_FONTS: &str = "wordcraft:theme.fonts";
pub const GLOSSARY_READ: &str = "wordcraft:glossary.read";
pub const VBA_RELATED: &str = "wordcraft:vbaProject.related";
pub const EMBEDDED_PARTS: &str = "wordcraft:embedded.parts";
pub const CUSTOM_XML_ROOTS: &str = "wordcraft:customXml.roots";
pub const SETTINGS_ORIG: &str = "wordcraft:settings.orig";
pub const APP_KEPT: &str = "wordcraft:app.kept";
pub const UNMODELLED_ROOTS: &str = "wordcraft:unmodelled.roots";
pub const ODF_OBJECT: &str = "<wordcraft:odf-object";
pub const CANVAS_TRANSFORM: &str = "urn:wordcraft:canvas-xfrm";

/// Read-only aliases for documents and commands from earlier releases.
pub const LEGACY_NORMAL_PARTS: &str = "WordCraftNormalParts";
pub const LEGACY_FIT_PART: &str = "customxml/wordcraftfit.xml";
pub const LEGACY_FIT_ROOT: &str = "wordcraftFit";
pub const LEGACY_FIT_KIND: &str = "wordcraft-fit-v1";
pub const LEGACY_PASTE_FORMAT: &str = "wordcraft";
