//! PDF/A-2 6.6.2.3.1: a property of a predefined XMP schema has the value type the XMP
//! Specification gives it.
//!
//! The types come from ISO 16684-1:2011 (XMP Part 1) clause 8 for the Dublin Core, XMP Basic and
//! XMP Rights Management namespaces, and from XMP Specification Part 2 (Additional Properties) for
//! the Media Management, Basic Job Ticket, Paged-Text, Dynamic Media, Adobe PDF, Photoshop and
//! Camera Raw namespaces, with the structures they use. The TIFF, EXIF and Additional EXIF (`aux`)
//! namespaces, which the current Part 2 leaves to CIPA DC-010, come from the September 2005 XMP
//! Specification that PDF/A-2 cites: "EXIF Schemas" (pages 58–70) and "EXIF Schema Value Types"
//! (pages 83–87). A value is read as RDF/XML serializes it
//! (ISO 16684-1 7.9): a simple value as text or an attribute, an array as `rdf:Seq`, `rdf:Bag` or
//! `rdf:Alt`, a structure as `rdf:parseType="Resource"`, an `rdf:Description` or attributes, and a
//! qualified value through its `rdf:value` (element or attribute). Every metadata stream of the
//! document is read, not only the catalog's, within one decode allowance.
//!
//! The simple types are checked by their lexical form (ISO 16684-1 8.2.1): Boolean is `True` or
//! `False`; Integer an optionally signed run of digits; Real a decimal; Date one of the six forms
//! of 8.2.1.2; Rational two integers around a `/`, as Part 2's `xmpDM:scale` example writes it and
//! the 2005 edition defines it (page 84); GPSCoordinate `DDD,MM,SSk` or `DDD,MM.mmk` (page 85).
//! The other simple types are text. A field a structure doesn't define, and a property a
//! namespace doesn't define, are left to the clauses about them.

use std::collections::BTreeMap;

use crate::xmp::NsScope;
use craft_pdf::cos::{DecodeBudget, ObjRef, Object};
use craft_xml::El;

/// How deep arrays, structures and qualifiers are followed. No type nests nearly this deep, so a
/// value nested deeper doesn't have its type.
const MAX_DEPTH: usize = 32;
/// The decoded bytes all metadata streams of a document may take together.
const MAX_METADATA_BYTES: usize = 64 << 20;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// A value type.
#[derive(Debug, Clone, Copy)]
enum Ty {
    /// Any simple value: Text and the types derived from it (AgentName, Choice of Text, Locale,
    /// MIMEType, ProperName, RenditionClass, URI, URL, XPath, and the like).
    Text,
    /// A GUID: any simple value, but not a URI (ISO 16684-1 8.2.2.3), so not an `rdf:resource`.
    Guid,
    Integer,
    Real,
    Boolean,
    Date,
    Rational,
    /// `DDD,MM,SSk` or `DDD,MM.mmk`, `k` one of N, S, E, W (2005 edition, page 85).
    GpsCoordinate,
    /// An alternative array of text items, each with an `xml:lang` (ISO 16684-1 8.2.2.4).
    LangAlt,
    Seq(&'static Ty),
    Bag(&'static Ty),
    Alt(&'static Ty),
    /// A structure: the name the specification gives its type, and its fields.
    Struct(&'static str, &'static [Field]),
    /// A structure whose fields aren't given (`xmpMM:Pantry`).
    AnyStruct,
    /// Any of these: where editions of the specification differ.
    OneOf(&'static [Ty]),
}

/// A structure field: namespace, local name, type.
type Field = (&'static str, &'static str, Ty);

/// A predefined namespace: URI, preferred prefix, properties.
struct Schema {
    uri: &'static str,
    prefix: &'static str,
    properties: &'static [(&'static str, Ty)],
}

use Ty::{Boolean, Date, Integer, LangAlt, Rational, Real, Text};

const ST_DIM: &str = "http://ns.adobe.com/xap/1.0/sType/Dimensions#";
// Part 2 1.2.2.3 prints the Font field namespace as "http:ns.adobe.com/xap/1.0/sType/Font#"; the
// other sType namespaces show the intended form.
const ST_FNT: &str = "http://ns.adobe.com/xap/1.0/sType/Font#";
const XMP_G: &str = "http://ns.adobe.com/xap/1.0/g/";
const XMP_G_IMG: &str = "http://ns.adobe.com/xap/1.0/g/img/";
const ST_EVT: &str = "http://ns.adobe.com/xap/1.0/sType/ResourceEvent#";
const ST_REF: &str = "http://ns.adobe.com/xap/1.0/sType/ResourceRef#";
const ST_VER: &str = "http://ns.adobe.com/xap/1.0/sType/Version#";
const ST_JOB: &str = "http://ns.adobe.com/xap/1.0/sType/Job#";
const XMP_DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
const PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";

/// Part 2 Table 3.
const COLORANT: &[Field] = &[
    (XMP_G, "A", Integer),
    (XMP_G, "B", Integer),
    (XMP_G, "L", Real),
    (XMP_G, "black", Real),
    (XMP_G, "cyan", Real),
    (XMP_G, "magenta", Real),
    (XMP_G, "yellow", Real),
    (XMP_G, "blue", Integer),
    (XMP_G, "green", Integer),
    (XMP_G, "red", Integer),
    (XMP_G, "mode", Text),
    (XMP_G, "swatchName", Text),
    (XMP_G, "type", Text),
];
/// Part 2 Table 4.
const DIMENSIONS: &[Field] = &[(ST_DIM, "h", Real), (ST_DIM, "w", Real), (ST_DIM, "unit", Text)];
/// Part 2 Table 5.
const FONT: &[Field] = &[
    (ST_FNT, "childFontFiles", Ty::Seq(&Text)),
    (ST_FNT, "composite", Boolean),
    (ST_FNT, "fontFace", Text),
    (ST_FNT, "fontFamily", Text),
    (ST_FNT, "fontFileName", Text),
    (ST_FNT, "fontName", Text),
    (ST_FNT, "fontType", Text),
    (ST_FNT, "versionString", Text),
];
/// Part 2 Table 6.
const THUMBNAIL: &[Field] = &[(XMP_G_IMG, "format", Text), (XMP_G_IMG, "height", Integer), (XMP_G_IMG, "width", Integer), (XMP_G_IMG, "image", Text)];
/// Part 2 Table 8.
const RESOURCE_EVENT: &[Field] = &[
    (ST_EVT, "action", Text),
    (ST_EVT, "changed", Text),
    (ST_EVT, "instanceID", Ty::Guid),
    (ST_EVT, "parameters", Text),
    (ST_EVT, "softwareAgent", Text),
    (ST_EVT, "when", Date),
];
/// ISO 16684-1 Table 3 and Part 2 Table 9.
const RESOURCE_REF: &[Field] = &[
    (ST_REF, "alternatePaths", Ty::Seq(&Text)),
    (ST_REF, "documentID", Ty::Guid),
    (ST_REF, "filePath", Text),
    (ST_REF, "fromPart", Text),
    (ST_REF, "instanceID", Ty::Guid),
    (ST_REF, "lastModifyDate", Date),
    (ST_REF, "manager", Text),
    (ST_REF, "managerVariant", Text),
    (ST_REF, "manageTo", Text),
    (ST_REF, "manageUI", Text),
    (ST_REF, "maskMarkers", Text),
    (ST_REF, "partMapping", Text),
    (ST_REF, "renditionClass", Text),
    (ST_REF, "renditionParams", Text),
    (ST_REF, "toPart", Text),
    (ST_REF, "versionID", Text),
];
/// Part 2 Table 10.
const VERSION: &[Field] = &[
    (ST_VER, "comments", Text),
    (ST_VER, "event", Ty::Struct("ResourceEvent", RESOURCE_EVENT)),
    (ST_VER, "modifier", Text),
    (ST_VER, "modifyDate", Date),
    (ST_VER, "version", Text),
];
/// Part 2 Table 11.
const JOB: &[Field] = &[(ST_JOB, "id", Text), (ST_JOB, "name", Text), (ST_JOB, "url", Text)];
/// Part 2 Table 12.
const BEAT_SPLICE_STRETCH: &[Field] =
    &[(XMP_DM, "riseInDecibel", Real), (XMP_DM, "riseInTimeDuration", Ty::Struct("Time", TIME)), (XMP_DM, "useFileBeatsMarker", Boolean)];
/// Part 2 Table 13.
const CUE_POINT_PARAM: &[Field] = &[(XMP_DM, "key", Text), (XMP_DM, "value", Text)];
/// A marker's start and duration: FrameCount (text) in Part 2 Table 16, a Time structure in the
/// September 2005 edition that PDF/A-2 cites. Either is taken.
const FRAME_COUNT_OR_TIME: Ty = Ty::OneOf(&[Text, Ty::Struct("Time", TIME)]);
/// Part 2 Table 16.
const MARKER: &[Field] = &[
    (XMP_DM, "comment", Text),
    (XMP_DM, "cuePointParams", Ty::Seq(&Ty::Struct("CuePointParam", CUE_POINT_PARAM))),
    (XMP_DM, "cuePointType", Text),
    (XMP_DM, "duration", FRAME_COUNT_OR_TIME),
    (XMP_DM, "location", Text),
    (XMP_DM, "name", Text),
    (XMP_DM, "probability", Real),
    (XMP_DM, "speaker", Text),
    (XMP_DM, "startTime", FRAME_COUNT_OR_TIME),
    (XMP_DM, "target", Text),
    (XMP_DM, "type", Text),
];
/// Part 2 Table 17.
const MEDIA: &[Field] = &[
    (XMP_DM, "duration", Ty::Struct("Time", TIME)),
    (XMP_DM, "managed", Boolean),
    (XMP_DM, "path", Text),
    (XMP_DM, "startTime", Ty::Struct("Time", TIME)),
    (XMP_DM, "track", Text),
    (XMP_DM, "webStatement", Text),
];
/// Part 2 Table 18.
const PROJECT_LINK: &[Field] = &[(XMP_DM, "path", Text), (XMP_DM, "type", Text)];
/// Part 2 Table 19.
const RESAMPLE_STRETCH: &[Field] = &[(XMP_DM, "quality", Text)];
/// Part 2 Table 20.
const TIME: &[Field] = &[(XMP_DM, "scale", Rational), (XMP_DM, "value", Integer)];
/// Part 2 Table 21.
const TIMECODE: &[Field] = &[(XMP_DM, "timeFormat", Text), (XMP_DM, "timeValue", Text)];
/// Part 2 Table 22.
const TIME_SCALE_STRETCH: &[Field] = &[(XMP_DM, "frameOverlappingPercentage", Real), (XMP_DM, "frameSize", Real), (XMP_DM, "quality", Text)];
/// Part 2 Table 23.
const TRACK: &[Field] = &[
    (XMP_DM, "frameRate", Text),
    (XMP_DM, "markers", Ty::Seq(&Ty::Struct("Marker", MARKER))),
    (XMP_DM, "trackName", Text),
    (XMP_DM, "trackType", Text),
];
/// Part 2 Table 31.
const ANCESTOR: &[Field] = &[(PHOTOSHOP, "AncestorID", Text)];
/// Part 2 Table 32.
const LAYER: &[Field] = &[(PHOTOSHOP, "LayerName", Text), (PHOTOSHOP, "LayerText", Text)];

const EXIF: &str = "http://ns.adobe.com/exif/1.0/";

/// Flash (2005 edition, page 85).
const FLASH: &[Field] =
    &[(EXIF, "Fired", Boolean), (EXIF, "Return", Integer), (EXIF, "Mode", Integer), (EXIF, "Function", Boolean), (EXIF, "RedEyeMode", Boolean)];
/// OECF/SFR (2005 edition, page 86).
const OECF_SFR: &[Field] =
    &[(EXIF, "Columns", Integer), (EXIF, "Rows", Integer), (EXIF, "Names", Ty::Seq(&Text)), (EXIF, "Values", Ty::Seq(&Rational))];
/// CFAPattern (2005 edition, page 87).
const CFA_PATTERN: &[Field] = &[(EXIF, "Columns", Integer), (EXIF, "Rows", Integer), (EXIF, "Values", Ty::Seq(&Integer))];
/// DeviceSettings (2005 edition, page 87).
const DEVICE_SETTINGS: &[Field] = &[(EXIF, "Columns", Integer), (EXIF, "Rows", Integer), (EXIF, "Settings", Ty::Seq(&Text))];

const SCHEMAS: &[Schema] = &[
    // ISO 16684-1 Table 4.
    Schema {
        uri: "http://purl.org/dc/elements/1.1/",
        prefix: "dc",
        properties: &[
            ("contributor", Ty::Bag(&Text)),
            ("coverage", Text),
            ("creator", Ty::Seq(&Text)),
            ("date", Ty::Seq(&Date)),
            ("description", LangAlt),
            ("format", Text),
            ("identifier", Text),
            ("language", Ty::Bag(&Text)),
            ("publisher", Ty::Bag(&Text)),
            ("relation", Ty::Bag(&Text)),
            ("rights", LangAlt),
            ("source", Text),
            ("subject", Ty::Bag(&Text)),
            ("title", LangAlt),
            ("type", Ty::Bag(&Text)),
        ],
    },
    // ISO 16684-1 Table 5, with Part 2 Table 24.
    Schema {
        uri: "http://ns.adobe.com/xap/1.0/",
        prefix: "xmp",
        properties: &[
            ("Advisory", Ty::Bag(&Text)),
            ("BaseURL", Text),
            ("CreateDate", Date),
            ("CreatorTool", Text),
            ("Identifier", Ty::Bag(&Text)),
            ("Label", Text),
            ("MetadataDate", Date),
            ("ModifyDate", Date),
            ("Nickname", Text),
            ("Rating", Real),
            ("Thumbnails", Ty::Alt(&Ty::Struct("Thumbnail", THUMBNAIL))),
        ],
    },
    // ISO 16684-1 Table 6.
    Schema {
        uri: "http://ns.adobe.com/xap/1.0/rights/",
        prefix: "xmpRights",
        properties: &[("Certificate", Text), ("Marked", Boolean), ("Owner", Ty::Bag(&Text)), ("UsageTerms", LangAlt), ("WebStatement", Text)],
    },
    // ISO 16684-1 Table 7, with Part 2 Tables 25 and 26.
    Schema {
        uri: "http://ns.adobe.com/xap/1.0/mm/",
        prefix: "xmpMM",
        properties: &[
            ("DerivedFrom", Ty::Struct("ResourceRef", RESOURCE_REF)),
            ("DocumentID", Ty::Guid),
            ("History", Ty::Seq(&Ty::Struct("ResourceEvent", RESOURCE_EVENT))),
            ("Ingredients", Ty::Bag(&Ty::Struct("ResourceRef", RESOURCE_REF))),
            ("InstanceID", Ty::Guid),
            ("ManagedFrom", Ty::Struct("ResourceRef", RESOURCE_REF)),
            ("Manager", Text),
            ("ManageTo", Text),
            ("ManageUI", Text),
            ("ManagerVariant", Text),
            ("OriginalDocumentID", Ty::Guid),
            ("Pantry", Ty::Bag(&Ty::AnyStruct)),
            ("RenditionClass", Text),
            ("RenditionParams", Text),
            ("VersionID", Text),
            ("Versions", Ty::Seq(&Ty::Struct("Version", VERSION))),
            ("LastURL", Text),
            ("RenditionOf", Ty::Struct("ResourceRef", RESOURCE_REF)),
            ("SaveID", Integer),
        ],
    },
    // Part 2 Table 27.
    Schema { uri: "http://ns.adobe.com/xap/1.0/bj/", prefix: "xmpBJ", properties: &[("JobRef", Ty::Bag(&Ty::Struct("Job", JOB)))] },
    // Part 2 Table 28.
    Schema {
        uri: "http://ns.adobe.com/xap/1.0/t/pg/",
        prefix: "xmpTPg",
        properties: &[
            ("Colorants", Ty::Seq(&Ty::Struct("Colorant", COLORANT))),
            ("Fonts", Ty::Bag(&Ty::Struct("Font", FONT))),
            ("MaxPageSize", Ty::Struct("Dimensions", DIMENSIONS)),
            ("NPages", Integer),
            ("PlateNames", Ty::Seq(&Text)),
        ],
    },
    // Part 2 Table 29.
    Schema {
        uri: XMP_DM,
        prefix: "xmpDM",
        properties: &[
            ("absPeakAudioFilePath", Text),
            ("album", Text),
            ("altTapeName", Text),
            ("altTimecode", Ty::Struct("Timecode", TIMECODE)),
            ("artist", Text),
            ("audioModDate", Date),
            ("audioChannelType", Text),
            ("audioCompressor", Text),
            ("audioSampleRate", Integer),
            ("audioSampleType", Text),
            ("beatSpliceParams", Ty::Struct("BeatSpliceStretch", BEAT_SPLICE_STRETCH)),
            ("cameraAngle", Text),
            ("cameraLabel", Text),
            ("cameraModel", Text),
            ("cameraMove", Text),
            ("client", Text),
            ("comment", Text),
            ("composer", Text),
            ("contributedMedia", Ty::Bag(&Ty::Struct("Media", MEDIA))),
            ("copyright", Text),
            ("director", Text),
            ("directorPhotography", Text),
            ("duration", Ty::Struct("Time", TIME)),
            ("engineer", Text),
            ("fileDataRate", Rational),
            ("genre", Text),
            ("good", Boolean),
            ("instrument", Text),
            ("introTime", Ty::Struct("Time", TIME)),
            ("key", Text),
            ("logComment", Text),
            ("loop", Boolean),
            ("numberOfBeats", Real),
            ("markers", Ty::Seq(&Ty::Struct("Marker", MARKER))),
            ("metadataModDate", Date),
            ("outCue", Ty::Struct("Time", TIME)),
            ("projectName", Text),
            ("projectRef", Ty::Struct("ProjectLink", PROJECT_LINK)),
            ("pullDown", Text),
            ("relativePeakAudioFilePath", Text),
            ("relativeTimestamp", Ty::Struct("Time", TIME)),
            ("releaseDate", Date),
            ("resampleParams", Ty::Struct("ResampleStretch", RESAMPLE_STRETCH)),
            ("scaleType", Text),
            ("scene", Text),
            ("shotDate", Date),
            ("shotDay", Text),
            ("shotLocation", Text),
            ("shotName", Text),
            ("shotNumber", Text),
            ("shotSize", Text),
            ("speakerPlacement", Text),
            ("startTimecode", Ty::Struct("Timecode", TIMECODE)),
            ("stretchMode", Text),
            ("takeNumber", Integer),
            ("tapeName", Text),
            ("tempo", Real),
            ("timeScaleParams", Ty::Struct("TimeScaleStretch", TIME_SCALE_STRETCH)),
            ("timeSignature", Text),
            ("trackNumber", Integer),
            ("Tracks", Ty::Bag(&Ty::Struct("Track", TRACK))),
            ("videoAlphaMode", Text),
            ("videoAlphaPremultipleColor", Ty::Struct("Colorant", COLORANT)),
            ("videoAlphaUnityIsTransparent", Boolean),
            ("videoColorSpace", Text),
            ("videoCompressor", Text),
            ("videoFieldOrder", Text),
            ("videoFrameRate", Text),
            ("videoFrameSize", Ty::Struct("Dimensions", DIMENSIONS)),
            ("videoModDate", Date),
            ("videoPixelDepth", Text),
            ("videoPixelAspectRatio", Rational),
            ("partOfCompilation", Boolean),
            ("lyrics", Text),
            ("discNumber", Text),
        ],
    },
    // Part 2 Table 30.
    Schema {
        uri: "http://ns.adobe.com/pdf/1.3/",
        prefix: "pdf",
        properties: &[("Keywords", Text), ("PDFVersion", Text), ("Producer", Text), ("Trapped", Boolean)],
    },
    // Part 2 Table 33.
    Schema {
        uri: PHOTOSHOP,
        prefix: "photoshop",
        properties: &[
            ("AuthorsPosition", Text),
            ("CaptionWriter", Text),
            ("Category", Text),
            ("City", Text),
            ("ColorMode", Integer),
            ("Country", Text),
            ("Credit", Text),
            ("DateCreated", Date),
            ("DocumentAncestors", Ty::Bag(&Ty::Struct("Ancestor", ANCESTOR))),
            ("Headline", Text),
            ("History", Text),
            ("ICCProfile", Text),
            ("Instructions", Text),
            ("Source", Text),
            ("State", Text),
            ("SupplementalCategories", Ty::Bag(&Text)),
            ("TextLayers", Ty::Seq(&Ty::Struct("Layer", LAYER))),
            ("TransmissionReference", Text),
            ("Urgency", Integer),
        ],
    },
    // Part 2 Table 34.
    Schema {
        uri: "http://ns.adobe.com/camera-raw-settings/1.0/",
        prefix: "crs",
        properties: &[
            ("AutoBrightness", Boolean),
            ("AutoContrast", Boolean),
            ("AutoExposure", Boolean),
            ("AutoShadows", Boolean),
            ("BlueHue", Integer),
            ("BlueSaturation", Integer),
            ("Brightness", Integer),
            ("CameraProfile", Text),
            ("ChromaticAberrationB", Integer),
            ("ChromaticAberrationR", Integer),
            ("ColorNoiseReduction", Integer),
            ("Contrast", Integer),
            ("CropTop", Real),
            ("CropLeft", Real),
            ("CropBottom", Real),
            ("CropRight", Real),
            ("CropAngle", Real),
            ("CropWidth", Real),
            ("CropHeight", Real),
            ("CropUnits", Integer),
            ("Exposure", Real),
            ("GreenHue", Integer),
            ("GreenSaturation", Integer),
            ("HasCrop", Boolean),
            ("HasSettings", Boolean),
            ("LuminanceSmoothing", Integer),
            ("RawFileName", Text),
            ("RedHue", Integer),
            ("RedSaturation", Integer),
            ("Saturation", Integer),
            ("Shadows", Integer),
            ("ShadowTint", Integer),
            ("Sharpness", Integer),
            ("Temperature", Integer),
            ("Tint", Integer),
            ("ToneCurve", Ty::Seq(&Text)),
            ("ToneCurveName", Text),
            ("Version", Text),
            ("VignetteAmount", Integer),
            ("VignetteMidpoint", Integer),
            ("WhiteBalance", Text),
        ],
    },
    // 2005 edition, "EXIF Schema for TIFF Properties", pages 58–60. A Closed Choice of Integer is an
    // Integer.
    Schema {
        uri: "http://ns.adobe.com/tiff/1.0/",
        prefix: "tiff",
        properties: &[
            ("ImageWidth", Integer),
            ("ImageLength", Integer),
            ("BitsPerSample", Ty::Seq(&Integer)),
            ("Compression", Integer),
            ("PhotometricInterpretation", Integer),
            ("Orientation", Integer),
            ("SamplesPerPixel", Integer),
            ("PlanarConfiguration", Integer),
            ("YCbCrSubSampling", Ty::Seq(&Integer)),
            ("YCbCrPositioning", Integer),
            ("XResolution", Rational),
            ("YResolution", Rational),
            ("ResolutionUnit", Integer),
            ("TransferFunction", Ty::Seq(&Integer)),
            ("WhitePoint", Ty::Seq(&Rational)),
            ("PrimaryChromaticities", Ty::Seq(&Rational)),
            ("YCbCrCoefficients", Ty::Seq(&Rational)),
            ("ReferenceBlackWhite", Ty::Seq(&Rational)),
            ("DateTime", Date),
            ("ImageDescription", LangAlt),
            ("Make", Text),
            ("Model", Text),
            ("Software", Text),
            ("Artist", Text),
            ("Copyright", LangAlt),
        ],
    },
    // 2005 edition, "EXIF Schema for EXIF-specific Properties", pages 60–69.
    Schema {
        uri: EXIF,
        prefix: "exif",
        properties: &[
            ("ExifVersion", Text),
            ("FlashpixVersion", Text),
            ("ColorSpace", Integer),
            ("ComponentsConfiguration", Ty::Seq(&Integer)),
            ("CompressedBitsPerPixel", Rational),
            ("PixelXDimension", Integer),
            ("PixelYDimension", Integer),
            ("UserComment", LangAlt),
            ("RelatedSoundFile", Text),
            ("DateTimeOriginal", Date),
            ("DateTimeDigitized", Date),
            ("ExposureTime", Rational),
            ("FNumber", Rational),
            ("ExposureProgram", Integer),
            ("SpectralSensitivity", Text),
            ("ISOSpeedRatings", Ty::Seq(&Integer)),
            ("OECF", Ty::Struct("OECF/SFR", OECF_SFR)),
            ("ShutterSpeedValue", Rational),
            ("ApertureValue", Rational),
            ("BrightnessValue", Rational),
            ("ExposureBiasValue", Rational),
            ("MaxApertureValue", Rational),
            ("SubjectDistance", Rational),
            ("MeteringMode", Integer),
            ("LightSource", Integer),
            ("Flash", Ty::Struct("Flash", FLASH)),
            ("FocalLength", Rational),
            ("SubjectArea", Ty::Seq(&Integer)),
            ("FlashEnergy", Rational),
            ("SpatialFrequencyResponse", Ty::Struct("OECF/SFR", OECF_SFR)),
            ("FocalPlaneXResolution", Rational),
            ("FocalPlaneYResolution", Rational),
            ("FocalPlaneResolutionUnit", Integer),
            ("SubjectLocation", Ty::Seq(&Integer)),
            ("ExposureIndex", Rational),
            ("SensingMethod", Integer),
            ("FileSource", Integer),
            ("SceneType", Integer),
            ("CFAPattern", Ty::Struct("CFAPattern", CFA_PATTERN)),
            ("CustomRendered", Integer),
            ("ExposureMode", Integer),
            ("WhiteBalance", Integer),
            ("DigitalZoomRatio", Rational),
            ("FocalLengthIn35mmFilm", Integer),
            ("SceneCaptureType", Integer),
            ("GainControl", Integer),
            ("Contrast", Integer),
            ("Saturation", Integer),
            ("Sharpness", Integer),
            ("DeviceSettingDescription", Ty::Struct("DeviceSettings", DEVICE_SETTINGS)),
            ("SubjectDistanceRange", Integer),
            ("ImageUniqueID", Text),
            ("GPSVersionID", Text),
            ("GPSLatitude", Ty::GpsCoordinate),
            ("GPSLongitude", Ty::GpsCoordinate),
            ("GPSAltitudeRef", Integer),
            ("GPSAltitude", Rational),
            ("GPSTimeStamp", Date),
            ("GPSSatellites", Text),
            ("GPSStatus", Text),
            ("GPSMeasureMode", Text),
            ("GPSDOP", Rational),
            ("GPSSpeedRef", Text),
            ("GPSSpeed", Rational),
            ("GPSTrackRef", Text),
            ("GPSTrack", Rational),
            ("GPSImgDirectionRef", Text),
            ("GPSImgDirection", Rational),
            ("GPSMapDatum", Text),
            ("GPSDestLatitude", Ty::GpsCoordinate),
            ("GPSDestLongitude", Ty::GpsCoordinate),
            ("GPSDestBearingRef", Text),
            ("GPSDestBearing", Rational),
            ("GPSDestDistanceRef", Text),
            ("GPSDestDistance", Rational),
            ("GPSProcessingMethod", Text),
            ("GPSAreaInformation", Text),
            ("GPSDifferential", Integer),
        ],
    },
    // 2005 edition, "EXIF Schema for Additional EXIF Properties", page 69.
    Schema { uri: "http://ns.adobe.com/exif/1.0/aux/", prefix: "aux", properties: &[("Lens", Text), ("SerialNumber", Text)] },
];

pub(crate) fn for_each_packet(objects: &[(ObjRef, std::sync::Arc<Object>)], mut consume: impl FnMut(ObjRef, &El)) {
    let mut budget = DecodeBudget::new(MAX_METADATA_BYTES, 0);
    let packets = objects.iter().filter_map(|(reference, value)| match &**value {
        Object::Stream(stream) if stream.dict.name(b"Type") == Some(b"Metadata") => Some((*reference, stream)),
        _ => None,
    });
    for (reference, stream) in packets {
        if budget.remaining() == 0 {
            break;
        }
        if let Ok(bytes) = budget.decode_within(stream, super::xmp::MAX_XMP_BYTES)
            && let Some(packet) = super::xmp::parse(&as_unicode(&bytes))
        {
            consume(reference, &packet);
        }
    }
}

fn as_unicode(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let endian: fn([u8; 2]) -> u16;
    let payload;
    if let Some(utf16) = bytes.strip_prefix(b"\xfe\xff") {
        endian = u16::from_be_bytes;
        payload = utf16;
    } else if let Some(utf16) = bytes.strip_prefix(b"\xff\xfe") {
        endian = u16::from_le_bytes;
        payload = utf16;
    } else {
        return String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
    }
    let units = payload.as_chunks::<2>().0.iter().copied().map(endian);
    char::decode_utf16(units).map(|scalar| scalar.unwrap_or(char::REPLACEMENT_CHARACTER)).collect::<String>().into()
}

#[derive(Clone)]
struct Node<'a> {
    xml: &'a El,
    scope: NsScope<'a>,
}

impl<'a> Node<'a> {
    fn children(&self) -> impl Iterator<Item = Node<'a>> {
        let parent = self.scope.clone();
        self.xml.elements().map(move |xml| Self { xml, scope: parent.child(xml) })
    }

    fn syntax(&self, local: &str) -> bool {
        self.scope.is(self.xml, RDF, local)
    }

    fn rdf(&self, local: &str) -> Option<&'a str> {
        self.scope.attr(self.xml, RDF, local)
    }

    fn blank(&self) -> bool {
        self.xml.children.iter().all(|item| match item {
            craft_xml::Node::Text(value) | craft_xml::Node::CData(value) => value.trim().is_empty(),
            _ => true,
        })
    }

    fn attributes(&self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let scope = self.scope.clone();
        self.xml
            .attrs
            .iter()
            .filter(move |(name, _)| !matches!(scope.attr_ns(name), None | Some(RDF | XML)))
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

pub(crate) fn mistyped(xml: &El) -> BTreeMap<(String, String), String> {
    let root = Node { xml, scope: NsScope::root().child(xml) };
    let mut errors = BTreeMap::new();
    let mut queue = vec![(root, false)];
    while let Some((node, parent_rdf)) = queue.pop() {
        if parent_rdf && node.syntax("Description") {
            let mut remember = |namespace, qualified: &str, local, valid: &dyn Fn(Ty) -> bool| {
                if let Some((schema, ty)) = property(namespace, local)
                    && !valid(ty)
                {
                    let prefix = qualified.split_once(':').map(|(p, _)| p);
                    let written = match prefix {
                        Some(prefix) => {
                            let limited: String = prefix.chars().take(64).collect();
                            let suffix = if limited.len() < prefix.len() { "…" } else { "" };
                            format!("{limited}{suffix}:{local}")
                        }
                        None => local.to_string(),
                    };
                    errors.insert((format!("{}:{local}", schema.prefix), written), name_for(ty));
                }
            };
            for (name, value) in &node.xml.attrs {
                if let Some(ns) = node.scope.attr_ns(name) {
                    let local = name.split_once(':').map_or(name.as_str(), |(_, local)| local);
                    remember(ns, name, local, &|ty| simple(ty, value));
                }
            }
            for item in node.children() {
                if let Some(ns) = item.scope.el_ns(item.xml) {
                    remember(ns, &item.xml.name, item.xml.local(), &|ty| matches_value(ty, &item, 0));
                }
            }
        }
        let rdf = node.syntax("RDF");
        let start = queue.len();
        queue.extend(node.children().map(|next| (next, rdf)));
        queue[start..].reverse();
    }
    errors
}

fn name_for(ty: Ty) -> String {
    let name = match ty {
        Ty::Text => "Text",
        Ty::Guid => "GUID",
        Ty::Integer => "Integer",
        Ty::Real => "Real",
        Ty::Boolean => "Boolean",
        Ty::Date => "Date",
        Ty::Rational => "Rational",
        Ty::GpsCoordinate => "GPSCoordinate",
        Ty::LangAlt => "Lang Alt",
        Ty::Struct(name, _) => name,
        Ty::AnyStruct => "struct",
        Ty::Seq(inner) => return format!("seq {}", name_for(*inner)),
        Ty::Bag(inner) => return format!("bag {}", name_for(*inner)),
        Ty::Alt(inner) => return format!("alt {}", name_for(*inner)),
        Ty::OneOf(types) => return types.iter().copied().map(name_for).collect::<Vec<_>>().join(" or "),
    };
    name.into()
}

fn property(uri: &str, key: &str) -> Option<(&'static Schema, Ty)> {
    let schema = SCHEMAS.iter().find(|schema| schema.uri == uri)?;
    schema.properties.iter().find_map(|&(name, ty)| (name == key).then_some((schema, ty)))
}

fn predefined(uri: &str, key: &str) -> Option<Ty> {
    property(uri, key).map(|(_, ty)| ty)
}

fn check_members(node: &Node<'_>, depth: usize, lookup: impl Fn(&str, &str) -> Option<Ty>) -> bool {
    node.attributes().all(|(name, raw)| {
        let local = name.split_once(':').map_or(name, |(_, local)| local);
        node.scope.attr_ns(name).and_then(|uri| lookup(uri, local)).is_none_or(|ty| simple(ty, raw))
    }) && node
        .children()
        .all(|child| child.scope.el_ns(child.xml).and_then(|uri| lookup(uri, child.xml.local())).is_none_or(|ty| matches_value(ty, &child, depth)))
}

fn matches_value(ty: Ty, node: &Node<'_>, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    let deeper = depth + 1;
    let child = {
        let mut children = node.children();
        children.next().filter(|_| children.next().is_none())
    };
    let has_children = node.xml.elements().next().is_some();
    let description = child.as_ref().filter(|n| n.syntax("Description"));
    let parse_type = node.rdf("parseType");
    let resource = node.rdf("resource").is_some();
    let fields_resource = parse_type == Some("Resource");
    if parse_type.is_some() && !fields_resource || resource && has_children {
        return false;
    }
    let parts = if fields_resource { Some(node) } else { description };
    if let Some(parts) = parts {
        let mut values = parts.children().filter(|n| n.syntax("value"));
        if let Some(value) = values.next() {
            return values.next().is_none()
                && parts.rdf("value").is_none()
                && node.blank()
                && parts.blank()
                && matches_value(ty, &value, deeper)
                && check_members(parts, deeper, predefined);
        }
    }
    let attribute_holder = description.or((!has_children && !fields_resource).then_some(node));
    if let Some(holder) = attribute_holder
        && let Some(raw) = holder.rdf("value")
    {
        return node.blank() && holder.blank() && simple(ty, raw) && check_members(holder, deeper, predefined);
    }

    let array = |kind, member, require_language: bool| {
        !resource
            && !fields_resource
            && node.blank()
            && node.attributes().next().is_none()
            && child.as_ref().is_some_and(|array| {
                array.syntax(kind)
                    && array.blank()
                    && array.children().all(|item| {
                        item.syntax("li")
                            && (!require_language || item.scope.attr(item.xml, XML, "lang").is_some())
                            && matches_value(member, &item, deeper)
                    })
            })
    };
    let structure = || {
        node.blank().then_some(())?;
        if fields_resource {
            Some(node)
        } else if let Some(description) = description {
            description.blank().then_some(description)
        } else {
            (!has_children && !resource && node.attributes().next().is_some()).then_some(node)
        }
    };
    match ty {
        Ty::LangAlt => array("Alt", Ty::Text, true),
        Ty::Seq(member) => array("Seq", *member, false),
        Ty::Bag(member) => array("Bag", *member, false),
        Ty::Alt(member) => array("Alt", *member, false),
        Ty::Struct(_, schema) => structure().is_some_and(|holder| {
            check_members(holder, deeper, |uri, key| schema.iter().find_map(|&(ns, name, ty)| (ns == uri && name == key).then_some(ty)))
        }),
        Ty::AnyStruct => structure().is_some_and(|holder| check_members(holder, deeper, predefined)),
        Ty::OneOf(types) => types.iter().copied().any(|ty| matches_value(ty, node, depth)),
        _ if resource => matches!(ty, Ty::Text) && node.blank(),
        _ => !has_children && !fields_resource && node.attributes().next().is_none() && simple(ty, &node.xml.text()),
    }
}

fn decimal(bytes: &str) -> bool {
    !bytes.is_empty() && bytes.as_bytes().iter().all(u8::is_ascii_digit)
}

fn unsigned(value: &str) -> &str {
    value.strip_prefix(['+', '-']).unwrap_or(value)
}

fn simple(ty: Ty, value: &str) -> bool {
    match ty {
        Ty::Text | Ty::Guid => true,
        Ty::Boolean => value == "True" || value == "False",
        Ty::Integer => decimal(unsigned(value)),
        Ty::Real => {
            let value = unsigned(value);
            value.split_once('.').map_or_else(|| decimal(value), |(whole, fractional)| decimal(fractional) && (whole.is_empty() || decimal(whole)))
        }
        Ty::Rational => value.split_once('/').is_some_and(|(numerator, denominator)| decimal(unsigned(numerator)) && decimal(unsigned(denominator))),
        Ty::GpsCoordinate => value.strip_suffix(['N', 'S', 'E', 'W']).and_then(|coord| coord.split_once(',')).is_some_and(|(degree, minute)| {
            decimal(degree)
                && minute.split_once(',').or_else(|| minute.split_once('.')).is_some_and(|(first, second)| decimal(first) && decimal(second))
        }),
        Ty::Date => date(value),
        Ty::OneOf(types) => types.iter().copied().any(|ty| simple(ty, value)),
        _ => false,
    }
}

fn date(value: &str) -> bool {
    let number =
        |value: &str, width: usize, min, max| value.len() == width && decimal(value) && value.parse::<u16>().is_ok_and(|n| (min..=max).contains(&n));
    let (calendar, time) = value.split_once('T').map_or((value, None), |(day, time)| (day, Some(time)));
    let mut parts = calendar.split('-');
    if !parts.next().is_some_and(|year| number(year, 4, 0, 9999)) {
        return false;
    }
    let Some(month) = parts.next() else { return time.is_none() };
    if !number(month, 2, 1, 12) {
        return false;
    }
    let Some(day) = parts.next() else { return time.is_none() };
    if !number(day, 2, 1, 31) || parts.next().is_some() {
        return false;
    }
    let Some(time) = time else { return true };
    let (clock, zone) = time.find(['Z', '+', '-']).map_or((time, ""), |index| time.split_at(index));
    if !matches!(zone, "" | "Z")
        && !zone.strip_prefix(['+', '-']).and_then(|zone| zone.split_once(':')).is_some_and(|(h, m)| number(h, 2, 0, 23) && number(m, 2, 0, 59))
    {
        return false;
    }
    let mut clock = clock.split(':');
    if !clock.next().is_some_and(|hour| number(hour, 2, 0, 23)) || !clock.next().is_some_and(|minute| number(minute, 2, 0, 59)) {
        return false;
    }
    clock.next().is_none_or(|second| {
        let (second, fractional) = second.split_once('.').map_or((second, None), |(s, f)| (s, Some(f)));
        number(second, 2, 0, 59) && fractional.is_none_or(decimal)
    }) && clock.next().is_none()
}
