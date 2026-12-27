//! Settings the editor cannot edit travel alongside its generated settings.
//! Only package-local XML is read here. External references remain opaque strings.
use document::{Document, interop::SETTINGS_ORIG};
use opc::{Rels, RelsOut};
use xml_tree::{Doctype, El, Node, Options};
pub(crate) const SOURCE: &str = "skaf:settings.mail-source";

// Preserve Word's existing verifier fields as a single record. The
// codec never interprets passwords or substitutes its own verifier.
pub(crate) fn verifier_field(key: &str, value: &str) -> bool {
    value.len() <= 2048
        && !value.chars().any(char::is_control)
        && matches!(
            key,
            "w:algorithmName"
                | "w:hashValue"
                | "w:saltValue"
                | "w:spinCount"
                | "w:cryptProviderType"
                | "w:cryptAlgorithmClass"
                | "w:cryptAlgorithmType"
                | "w:cryptAlgorithmSid"
                | "w:cryptSpinCount"
                | "w:cryptProvider"
                | "w:algIdExt"
                | "w:algIdExtSource"
                | "w:cryptProviderTypeExt"
                | "w:cryptProviderTypeExtSource"
                | "w:hash"
                | "w:salt"
        )
}

pub(crate) fn parse(data: &[u8]) -> Option<El> {
    if data.len() > 256 << 10 {
        return None;
    }
    let root = Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(data).ok()?;
    (root.name == "w:settings"
        && matches!(
            root.attr("xmlns:w"),
            Some("http://schemas.openxmlformats.org/wordprocessingml/2006/main" | "http://purl.oclc.org/ooxml/wordprocessingml/main")
        ))
    .then_some(root)
}
pub(crate) fn valid_target(url: &str) -> bool {
    !url.trim().is_empty() && url.len() <= 8192 && !url.contains(char::is_control)
}
pub(crate) fn target<'a>(links: &'a Rels, node: &El, kind: &str) -> Option<&'a str> {
    let link = links.by_id(node.attr("r:id")?)?;
    (link.external && link.kind() == kind && valid_target(&link.target_raw)).then_some(link.target_raw.as_str())
}

// CT_Settings sequence for the supported records. Stable ordering also keeps
// extension records from displacing standard properties when an option is added.
fn settings_rank(name: &str) -> u8 {
    // Leave gaps for supported properties added between schema groups.
    if name == "m:mathPr" {
        return 90;
    }
    match name.strip_prefix("w:") {
        Some("writeProtection") => 0,
        Some("view") => 1,
        Some("zoom") => 2,
        Some("displayBackgroundShape") => 3,
        Some("printFractionalCharacterWidth") => 5,
        Some("embedTrueTypeFonts") => 6,
        Some("embedSystemFonts") => 7,
        Some("removePersonalInformation") => 10,
        Some("removeDateAndTime") => 11,
        Some("doNotDisplayPageBoundaries") => 12,
        Some("mirrorMargins") => 13,
        Some("gutterAtTop") => 14,
        Some("bordersDoNotSurroundHeader") => 15,
        Some("bordersDoNotSurroundFooter") => 16,

        Some("hideSpellingErrors") => 20,
        Some("hideGrammaticalErrors") => 21,
        Some("activeWritingStyle") => 22,
        Some("proofState") => 23,
        Some("stylePaneFormatFilter") => 24,
        Some("formsDesign") => 25,
        Some("attachedTemplate") => 26,
        Some("linkStyles") => 27,
        Some("mailMerge") => 28,
        Some("trackRevisions") => 30,
        Some("doNotTrackMoves") => 31,
        Some("documentProtection") => 32,

        Some("defaultTabStop") => 40,
        Some("autoHyphenation") => 41,
        Some("consecutiveHyphenLimit") => 42,
        Some("hyphenationZone") => 43,
        Some("doNotHyphenateCaps") => 44,
        Some("evenAndOddHeaders") => 45,
        Some("drawingGridHorizontalSpacing") => 50,
        Some("drawingGridVerticalSpacing") => 51,
        Some("displayHorizontalDrawingGridEvery") => 52,
        Some("displayVerticalDrawingGridEvery") => 53,
        Some("doNotUseMarginsForDrawingGridOrigin") => 54,
        Some("doNotShadeFormData") => 55,
        Some("characterSpacingControl") => 56,
        Some("noPunctuationKerning") => 57,

        Some("savePreviewPicture") => 60,
        Some("doNotValidateAgainstSchema") => 61,
        Some("doNotDemarcateInvalidXml") => 62,
        Some("hdrShapeDefaults") => 70,
        Some("footnotePr") => 71,
        Some("endnotePr") => 72,
        Some("compat") => 80,
        Some("docVars") => 81,
        Some("rsids") => 82,
        Some("themeFontLang") => 91,
        Some("clrSchemeMapping") => 92,
        Some("uiCompat97To2003") => 93,
        Some("doNotIncludeSubdocsInStats") => 94,
        Some("doNotAutoCompressPictures") => 95,
        Some("doNotEmbedSmartTags") => 96,
        Some("smartTagType") => 97,
        Some("shapeDefaults") => 98,
        Some("decimalSymbol") => 100,
        Some("listSeparator") => 101,
        _ => u8::MAX - 1,
    }
}

/// Only keep the inert shape counter and ID mapping. A VML shape, an
/// external reference or an unfamiliar child needs full compatibility handling.
pub(crate) fn shape_counters(node: &El) -> bool {
    fn properties(e: &El, numeric: &str) -> bool {
        e.attrs.iter().all(|(key, v)| match key.as_str() {
            "v:ext" => v == "edit",
            _ => key == numeric && !numeric.is_empty() && v.len() <= 64 && !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit() || c == b','),
        })
    }
    node.attrs.is_empty()
        && node.elements().all(|e| match e.name.as_str() {
            "o:shapedefaults" => {
                properties(e, "spidmax")
                    && e.elements().all(|item| {
                        if item.name == "o:colormenu" && item.elements().next().is_none() {
                            return item.attrs.iter().all(|(k, v)| match k.as_str() {
                                "v:ext" => v == "edit",
                                "strokecolor" | "shadowcolor" | "fillcolor" => v == "none",
                                _ => false,
                            });
                        }
                        if item.name != "v:textbox" || item.attrs.len() != 1 || item.elements().next().is_some() {
                            return false;
                        }
                        let Some(inset) = item.attr("inset").filter(|s| s.len() <= 128) else { return false };
                        let mut values = inset.split(',');
                        (0..4).all(|_| {
                            values
                                .next()
                                .and_then(|unit| unit.trim().strip_suffix("pt"))
                                .and_then(|num| num.parse::<f32>().ok())
                                .is_some_and(|v| v.abs() <= 31680.)
                        }) && values.next().is_none()
                    })
            }
            "o:shapelayout" => {
                properties(e, "") && e.elements().all(|id| id.name == "o:idmap" && properties(id, "data") && id.elements().next().is_none())
            }
            _ => false,
        })
}
pub(crate) fn view(el: &El) -> bool {
    el.attrs.len() == 1
        && el.elements().next().is_none()
        && matches!(el.attr("w:val"), Some("none" | "print" | "outline" | "masterPages" | "normal" | "web"))
}
pub(crate) fn pane_filter(el: &El) -> bool {
    el.elements().next().is_none()
        && el.attrs.iter().all(|(name, value)| match name.as_str() {
            "w:val" => value.len() == 4 && value.bytes().all(|b| b.is_ascii_hexdigit()),
            "w:allStyles"
            | "w:customStyles"
            | "w:latentStyles"
            | "w:stylesInUse"
            | "w:headingStyles"
            | "w:numberingStyles"
            | "w:tableStyles"
            | "w:directFormattingOnRuns"
            | "w:directFormattingOnParagraphs"
            | "w:directFormattingOnNumbering"
            | "w:directFormattingOnTables"
            | "w:clearFormatting"
            | "w:top3HeadingStyles"
            | "w:visibleStyles"
            | "w:alternateStyleNames" => matches!(value.as_str(), "0" | "1" | "true" | "false" | "on" | "off"),
            _ => false,
        })
}

pub(crate) fn document_id(el: &El) -> bool {
    let Some(id) = el.attr("w15:val").and_then(|v| v.strip_prefix('{')).and_then(|v| v.strip_suffix('}')) else { return false };
    el.attrs.len() == 1
        && el.elements().next().is_none()
        && id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() })
}
pub(crate) fn compat_flag(key: &str) -> bool {
    matches!(
        key,
        "w:doNotAutofitConstrainedTables"
            | "w:doNotVertAlignCellWithSp"
            | "w:doNotBreakConstrainedForcedTable"
            | "w:useAnsiKerningPairs"
            | "w:cachedColBalance"
            | "w:splitPgBreakAndParaMark"
            | "w:spaceForUL"
            | "w:balanceSingleByteDoubleByteWidth"
            | "w:doNotLeaveBackslashAlone"
            | "w:ulTrailSpace"
            | "w:adjustLineHeightInTable"
            | "w:growAutofit"
            | "w:footnoteLayoutLikeWW8"
            | "w:shapeLayoutLikeWW8"
            | "w:alignTablesRowByRow"
            | "w:forgetLastTabAlignment"
            | "w:layoutRawTableWidth"
            | "w:layoutTableRowsApart"
            | "w:useWord97LineBreakRules"
            | "w:doNotBreakWrappedTables"
            | "w:doNotSnapToGridInCell"
            | "w:selectFldWithFirstOrLastChar"
            | "w:doNotWrapTextWithPunct"
            | "w:doNotUseEastAsianBreakRules"
            | "w:useWord2002TableStyleRules"
            | "w:useFELayout"
            | "w:useNormalStyleForList"
            | "w:doNotUseIndentAsNumberingTabStop"
            | "w:useAltKinsokuLineBreakRules"
            | "w:allowSpaceOfSameStyleInTable"
            | "w:doNotSuppressIndentation"
            | "w:autofitToFirstFixedWidthCell"
            | "w:underlineTabInNumList"
            | "w:displayHangulFixedWidth"
            | "w:doNotVertAlignInTxbx"
    )
}

pub(crate) fn writing_style(el: &El) -> bool {
    el.elements().next().is_none()
        && el.attrs.iter().all(|(key, value)| {
            value.len() <= 256
                && match key.as_str() {
                    "w:appName" | "w:lang" => !value.chars().any(char::is_control),
                    "w:vendorID" | "w:dllVersion" => value.parse::<u32>().is_ok(),
                    "w:nlCheck" | "w:checkStyle" => matches!(value.as_str(), "true" | "false" | "on" | "off" | "0" | "1"),
                    _ => false,
                }
        })
}
fn retained(group: &str, item: &El) -> bool {
    match group {
        "w:compat" if compat_flag(&item.name) => item.elements().next().is_none() && item.attrs.iter().all(|(k, _)| k == "w:val"),
        "w:compat" => {
            item.name == "w:compatSetting"
                && !(item.attr("w:name") == Some("compatibilityMode") && item.attr("w:uri") == Some("http://schemas.microsoft.com/office/word"))
        }
        "m:mathPr" => !matches!(item.name.as_str(), "m:brkBin" | "m:brkBinSub" | "m:wrapIndent" | "m:wrapRight"),
        _ => false,
    }
}

// OMML interleaves retained settings with Skaf's editable equation options.
fn math_rank(node: &Node) -> u8 {
    let Node::El(element) = node else { return u8::MAX };
    match element.name.as_str() {
        "m:mathFont" => 0,
        "m:brkBin" => 1,
        "m:brkBinSub" => 2,
        "m:smallFrac" => 3,
        "m:dispDef" => 4,
        "m:lMargin" => 5,
        "m:rMargin" => 6,
        "m:defJc" => 7,
        "m:preSp" => 8,
        "m:postSp" => 9,
        "m:interSp" => 10,
        "m:intraSp" => 11,
        "m:wrapIndent" | "m:wrapRight" => 12,
        "m:intLim" => 13,
        "m:naryLim" => 14,
        _ => u8::MAX,
    }
}

pub(crate) fn merge(doc: &Document, generated: Vec<u8>, links: &mut RelsOut) -> Option<Vec<u8>> {
    let Some(bytes) = doc.passthrough.get(SETTINGS_ORIG) else { return Some(generated) };
    let mut original = parse(bytes)?;
    crate::strict::declarations(&mut original);
    if let Some(script) = &doc.settings.theme_ea_script {
        let locale = original.child("w:themeFontLang")?.attr("w:eastAsia")?;
        if !crate::input::language_script(locale)?.eq_ignore_ascii_case(script) {
            return None;
        }
    }
    let mut fresh = parse(&generated)?;
    for (name, value) in &fresh.attrs {
        if !original.attrs.iter().any(|(key, _)| key == name) {
            original.set_attr(name, value);
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut smart_types = 0;
    for node in std::mem::take(&mut original.children) {
        let Node::El(mut el) = node else { continue };
        if el.name == "w:smartTagType" {
            if smart_types == crate::smart_tags::MAX_TYPES || !crate::smart_tags::declaration(&el) {
                return None;
            }
            smart_types += 1;
            fresh.children.push(Node::El(el));
            continue;
        }
        if el.name != "w:activeWritingStyle" && !seen.insert(el.name.clone()) {
            return None;
        }
        match el.name.as_str() {
            "w:writeProtection"
            | "w:proofState"
            | "w:docVars"
            | "w:rsids"
            | "w:characterSpacingControl"
            | "w:clrSchemeMapping"
            | "w:themeFontLang"
            | "w:decimalSymbol"
            | "w:listSeparator"
            | "w14:docId" => {}
            "w:displayHorizontalDrawingGridEvery"
            | "w:displayVerticalDrawingGridEvery"
            | "w:bordersDoNotSurroundHeader"
            | "w:bordersDoNotSurroundFooter"
                if el.elements().next().is_none() && el.attrs.iter().all(|(k, _)| k == "w:val") => {}
            "w:activeWritingStyle" if writing_style(&el) => {}
            "w:shapeDefaults" | "w:hdrShapeDefaults" if shape_counters(&el) => {}
            "w:view" if view(&el) => {}
            "w:stylePaneFormatFilter" if pane_filter(&el) => {}
            "w15:chartTrackingRefBased" if el.elements().next().is_none() && el.attrs.iter().all(|(k, _)| k == "w15:val") => {}
            "w15:docId" if document_id(&el) => {}
            "w:doNotUseMarginsForDrawingGridOrigin"
            | "w:doNotShadeFormData"
            | "w:doNotDisplayPageBoundaries"
            | "w:noPunctuationKerning"
            | "w:doNotIncludeSubdocsInStats"
            | "w:embedSystemFonts"
            | "w:formsDesign"
            | "w:embedTrueTypeFonts"
            | "w:printFractionalCharacterWidth"
            | "w:doNotValidateAgainstSchema"
            | "w:doNotDemarcateInvalidXml"
            | "w:uiCompat97To2003"
                if el.elements().next().is_none() && el.attrs.iter().all(|(k, _)| k == "w:val") => {}
            "w:savePreviewPicture" | "w:doNotEmbedSmartTags" | "w:doNotAutoCompressPictures" | "w14:defaultImageDpi"
                if el.elements().next().is_none() => {}
            "w:mailMerge" => {
                if let Some(source) = el.child_mut("w:dataSource") {
                    let url = std::str::from_utf8(doc.passthrough.get(SOURCE)?).ok()?;
                    if !valid_target(url) {
                        return None;
                    }
                    source.set_attr("r:id", links.add("mailMergeSource", url, true));
                }
            }
            "w:compat" | "m:mathPr" => {
                el.children.retain(|n| matches!(n,Node::El(item) if retained(&el.name,item)));
                if el.children.is_empty() {
                    continue;
                }
                if let Some(group) = fresh.child_mut(el.name.as_str()) {
                    if el.name == "m:mathPr" {
                        group.children.extend(el.children);
                        group.children.sort_by_key(math_rank);
                    } else {
                        // Legacy switches precede the list of named compatibility options.
                        let (flags, options): (Vec<_>, Vec<_>) =
                            el.children.into_iter().partition(|n| matches!(n,Node::El(e) if compat_flag(&e.name)));
                        let split =
                            group.children.iter().position(|n| matches!(n,Node::El(e) if e.name=="w:compatSetting")).unwrap_or(group.children.len());
                        group.children.splice(split..split, flags);
                        group.children.extend(options);
                    }
                    continue;
                }
            }
            _ => continue,
        }
        fresh.children.push(Node::El(el));
    }
    fresh.children.sort_by_cached_key(|node| match node {
        Node::El(e) => settings_rank(&e.name),
        _ => u8::MAX,
    });
    original.children = fresh.children;
    let mut out = String::new();
    if bytes.starts_with(b"<?xml ") {
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    }
    out.push_str(&original.to_xml());
    Some(out.into_bytes())
}
