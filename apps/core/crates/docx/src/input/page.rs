use super::{formatting, toggle};
use document::{Document, PartKind, SectionProps, Zoom, ZoomFit, section::SectionStart};
use xml_tree::{El, Options};

fn points(s: &str) -> Option<f32> {
    let count = s.parse::<i32>().ok()?;
    (0..=31680).contains(&count).then_some(count as f32 / 20.)
}

fn note_options(el: &El) -> Option<document::section::NoteProps> {
    use document::section::{MAX_NOTE_START, NotePos, NoteProps, NoteRestart, NumFormat};
    let mut opts = NoteProps::default();
    for record in el.elements() {
        let token = record.attr("w:val").unwrap_or_default();
        match record.name.as_str() {
            "w:numFmt" => opts.num_fmt = Some(NumFormat::from_ooxml(token)),
            "w:pos" => opts.pos = NotePos::from_ooxml(token),
            "w:numStart" => opts.num_start = token.parse::<i64>().ok().map(|v| v.clamp(1, i64::from(MAX_NOTE_START)) as u32),
            "w:numRestart" => opts.num_restart = NoteRestart::from_ooxml(token),
            "w:footnote" | "w:endnote" => formatting::leaf(record, &["w:id"])?,
            _ => return None,
        }
    }
    Some(opts)
}

pub(super) fn section_with_parts(e: &El, p: &mut SectionProps, related: &mut impl FnMut(PartKind, &str) -> Option<u32>) -> Option<()> {
    section_record(e, p, related, false)
}

pub(super) fn section_revision(e: &El, p: &mut SectionProps, review: &mut super::review::Review) -> Option<()> {
    if let Some(change) = e.child("w:sectPrChange") {
        if e.children("w:sectPrChange").nth(1).is_some() {
            return None;
        }
        let old = super::review::single_snapshot(change, "w:sectPr")?;
        let revision = review.revision(change, document::RevisionKind::Format)?;
        let mut before = SectionProps::default();
        section_record(old, &mut before, &mut |_, _| None, true)?;
        p.fmt_change = document::props::PropChange::boxed(revision, before);
    }
    Some(())
}

fn page_borders(node: &El, section: &mut SectionProps) -> Option<()> {
    use document::{
        props::{BorderStyle, Borders},
        section::{PageBorderArt, PageBorderPages, PageBorderSettings},
    };
    if node.attrs.iter().any(|(name, _)| !matches!(name.as_str(), "w:display" | "w:zOrder" | "w:offsetFrom")) {
        return None;
    }
    let mut options = PageBorderSettings {
        pages: match node.attr("w:display") {
            None | Some("allPages") => PageBorderPages::All,
            Some("firstPage") => PageBorderPages::First,
            Some("notFirstPage") => PageBorderPages::AfterFirst,
            _ => return None,
        },
        behind: match node.attr("w:zOrder") {
            None | Some("front") => false,
            Some("back") => true,
            _ => return None,
        },
        from_page: match node.attr("w:offsetFrom") {
            None | Some("text") => false,
            Some("page") => true,
            _ => return None,
        },
        ..Default::default()
    };
    let mut lines = [None; 4];
    for edge in node.elements() {
        let index = match edge.name.as_str() {
            "w:top" => 0,
            "w:left" => 1,
            "w:bottom" => 2,
            "w:right" => 3,
            _ => return None,
        };
        let art = PageBorderArt::from_ooxml(edge.attr("w:val")?);
        let border = if art.is_some() {
            let width = formatting::measure(edge.attr("w:sz").unwrap_or("8"), 1.0, 1, 31)?;
            formatting::border_geometry(edge, BorderStyle::Dotted, width)?
        } else {
            formatting::border(edge)?
        };
        if lines[index].replace(border).is_some() {
            return None;
        }
        options.effects[index].art = art;
        options.effects[index].shadow = edge.attr("w:shadow").map_or(Some(false), |value| toggle(Some(value)))?;
        options.effects[index].frame = edge.attr("w:frame").map_or(Some(false), |value| toggle(Some(value)))?;
    }
    let [top, left, bottom, right] = lines;
    section.page_borders = Some(Borders { outer: [top, right, bottom, left], ..Default::default() });
    section.page_border_settings = options;
    Some(())
}

fn section_record(e: &El, p: &mut SectionProps, related: &mut impl FnMut(PartKind, &str) -> Option<u32>, snapshot: bool) -> Option<()> {
    // Editing-session identifiers have no effect on the section layout.
    if e.name != "w:sectPr"
        || e.attrs.iter().any(|(name, id)| {
            !matches!(name.as_str(), "w:rsidR" | "w:rsidRPr" | "w:rsidDel" | "w:rsidSect")
                || id.len() != 8
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
        })
    {
        return None;
    }
    for child in e.elements() {
        if child.name == "w:sectPrChange" {
            if snapshot {
                return None;
            }
            continue;
        }
        if matches!(child.name.as_str(), "w:footnotePr" | "w:endnotePr") {
            let opts = note_options(child)?;
            if child.name == "w:footnotePr" {
                p.footnote_pr = opts
            } else {
                p.endnote_pr = opts
            };
            continue;
        }
        use document::section::{ChapterSep, DocGrid, DocGridType, LineNumberRestart, LineNumbering, NumFormat, PageVAlign};
        let num = |key| child.attr(key).and_then(|s| s.trim().parse::<u32>().ok());
        match child.name.as_str() {
            "w:pgBorders" => {
                if p.page_borders.is_some() {
                    return None;
                }
                page_borders(child, p)?;
                continue;
            }
            "w:cols" if child.elements().next().is_some() => {
                let columns = &mut p.columns;
                columns.space = child.attr("w:space").and_then(points).unwrap_or(columns.space);
                columns.separator = child.attr("w:sep").is_some() && toggle(child.attr("w:sep"))?;
                for column in child.elements() {
                    if column.name != "w:col" || columns.widths.len() >= 12 {
                        return None;
                    }
                    formatting::leaf(column, &["w:w", "w:space"])?;
                    columns.widths.push((points(column.attr("w:w")?)?, column.attr("w:space").and_then(points).unwrap_or(0.)));
                }
                columns.count = columns.widths.len() as u32;
                continue;
            }
            _ => (),
        }
        if child.elements().next().is_some() {
            return None;
        }
        let (kind, refs) = match child.name.as_str() {
            "w:headerReference" => (PartKind::Header, Some(&mut p.headers)),
            "w:footerReference" => (PartKind::Footer, Some(&mut p.footers)),
            _ => (PartKind::Header, None),
        };
        if let Some(refs) = refs {
            if child.attrs.len() != 2 {
                return None;
            }
            let dest = match child.attr("w:type")? {
                "default" | "odd" => &mut refs.default,
                "first" => &mut refs.first,
                "even" => &mut refs.even,
                _ => return None,
            };
            if dest.is_some() {
                return None;
            }
            *dest = Some(related(kind, child.attr("r:id")?)?);
            continue;
        }
        match child.name.as_str() {
            "w:textDirection" => {
                let token = formatting::value(child)?;
                p.text_direction = document::props::TextDirection::from_ooxml(token);
                // Only an explicit horizontal value cancels inherited flow.
                p.text_direction_set = token == "lrTb";
                continue;
            }
            "w:pgNumType" => {
                formatting::leaf(child, &["w:fmt", "w:start", "w:chapStyle", "w:chapSep"])?;
                p.page_num_start = num("w:start");
                p.page_num_format = NumFormat::from_ooxml(child.attr("w:fmt").unwrap_or("decimal"));
                p.page_num_set = child.attr("w:fmt") == Some("decimal") && p.page_num_start.is_none();
                p.chapter_sep = child.attr("w:chapSep").and_then(ChapterSep::from_ooxml);
                p.chapter_style = num("w:chapStyle").and_then(|n| u8::try_from(n).ok());
                continue;
            }
            "w:docGrid" => {
                formatting::leaf(child, &["w:type", "w:linePitch", "w:charSpace"])?;
                p.doc_grid = Some(DocGrid {
                    kind: child.attr("w:type").and_then(DocGridType::from_ooxml).unwrap_or_default(),
                    line_pitch: child.attr("w:linePitch").and_then(points).unwrap_or(DocGrid::default().line_pitch),
                    char_space: child.attr("w:charSpace").and_then(|s| s.parse().ok()).unwrap_or_default(),
                });
                continue;
            }
            "w:lnNumType" => {
                formatting::leaf(child, &["w:countBy", "w:start", "w:distance", "w:restart"])?;
                p.line_numbers = num("w:countBy").filter(|&n| n != 0).map(|count_by| LineNumbering {
                    count_by,
                    start: num("w:start").unwrap_or(0).saturating_add(1),
                    distance: child.attr("w:distance").and_then(points).unwrap_or_default(),
                    restart: match child.attr("w:restart") {
                        Some("continuous") => LineNumberRestart::Continuous,
                        Some("newSection") => LineNumberRestart::Section,
                        _ => LineNumberRestart::Page,
                    },
                });
                continue;
            }
            "w:paperSrc" => {
                formatting::leaf(child, &["w:first", "w:other"])?;
                p.paper_src_first = num("w:first").and_then(|n| u16::try_from(n).ok());
                p.paper_src_other = num("w:other").and_then(|n| u16::try_from(n).ok());
                continue;
            }
            "w:formProt" => {
                p.form_prot = Some(formatting::flag(child)?);
                continue;
            }
            "w:noEndnote" => {
                p.no_endnote = Some(formatting::flag(child)?);
                continue;
            }
            "w15:footnoteColumns" => {
                p.footnote_columns = num("w:val").filter(|n| (1..=12).contains(n));
                continue;
            }
            "w:vAlign" => {
                p.valign = PageVAlign::parse(formatting::value(child)?);
                continue;
            }
            "w:titlePg" => {
                p.title_page = formatting::flag(child)?;
                continue;
            }
            "w:bidi" => {
                p.rtl = formatting::flag(child)?;
                continue;
            }
            _ => (),
        }
        for (name, value) in &child.attrs {
            let v = value.as_str();
            match (child.name.as_str(), name.as_str()) {
                ("w:type", "w:val") => {
                    p.start = match v {
                        "continuous" => SectionStart::Continuous,
                        "evenPage" => SectionStart::EvenPage,
                        "oddPage" => SectionStart::OddPage,
                        "nextColumn" => SectionStart::NextColumn,
                        "nextPage" => SectionStart::NextPage,
                        _ => return None,
                    }
                }
                ("w:pgSz", "w:w") => p.page_w = points(v).filter(|v| *v > 0.).unwrap_or(p.page_w),
                ("w:pgSz", "w:h") => p.page_h = points(v).filter(|v| *v > 0.).unwrap_or(p.page_h),
                ("w:pgSz", "w:code") => p.paper_code = Some(v.parse().ok()?),
                ("w:pgSz", "w:orient") => {
                    p.landscape = match v {
                        "landscape" => true,
                        "portrait" => false,
                        _ => return None,
                    }
                }
                ("w:pgMar", "w:top") => p.margin_top = points(v)?,
                ("w:pgMar", "w:bottom") => p.margin_bottom = points(v)?,
                ("w:pgMar", "w:left") => p.margin_left = points(v)?,
                ("w:pgMar", "w:right") => p.margin_right = points(v)?,
                ("w:pgMar", "w:header") => p.header = points(v)?,
                ("w:pgMar", "w:footer") => p.footer = points(v)?,
                ("w:pgMar", "w:gutter") => p.gutter = points(v)?,
                ("w:cols", "w:num") => p.columns.count = v.parse().ok().filter(|n| (1..=12).contains(n)).unwrap_or(p.columns.count),
                ("w:cols", "w:space") => p.columns.space = points(v)?,
                ("w:cols", "w:sep") => p.columns.separator = toggle(Some(v))?,
                ("w:cols", "w:equalWidth") if toggle(Some(v))? => {}
                _ => return None,
            }
        }
        if child.attrs.is_empty() {
            return None;
        }
    }
    (p.page_w >= 36. && p.page_h >= 36.).then_some(())
}

pub(super) fn section_margins_fit(doc: &Document) -> bool {
    let fits = |props: &SectionProps| {
        let page = props.binding_geometry(&doc.settings);
        let top = if page.gutter != props.gutter { page.margin_top.abs() } else { page.margin_top };
        page.margin_left + page.margin_right + page.gutter + 12. <= page.page_w && top + page.margin_bottom + 36. <= page.page_h
    };
    doc.sections().into_iter().all(|(_, section)| fits(section) && section.fmt_change.as_ref().is_none_or(|change| fits(&change.edit.previous)))
}
pub(super) fn settings(xml: &[u8], doc: &mut Document, links: &opc::Rels, copy_preview: bool) -> Option<Option<String>> {
    let e = crate::setting_parts::parse(xml)?;
    let p = &mut doc.settings;
    let mut theme_bidi = None;
    let mut retain_settings = false;
    let mut smart_types = 0;
    for c in e.elements() {
        let val = c.attr("w:val");
        match c.name.as_str() {
            "w:attachedTemplate" => {
                let target = crate::setting_parts::target(links, c, "attachedTemplate")?;
                p.attached_template = Some(target.to_owned());
            }
            "w:mailMerge" => {
                crate::mail_merge::capture(&mut doc.passthrough, c, links)?;
                retain_settings = true;
            }
            "w:footnotePr" | "w:endnotePr" => {
                let mut opts = note_options(c)?;
                let (format, props) =
                    if c.name == "w:footnotePr" { (&mut p.footnote_format, &mut p.footnote_pr) } else { (&mut p.endnote_format, &mut p.endnote_pr) };
                if let Some(v) = opts.num_fmt.take() {
                    *format = v;
                }
                *props = opts;
            }
            "w:proofState" | "w:characterSpacingControl" | "w:docVars" | "w:rsids" | "w:decimalSymbol" | "w:listSeparator" | "w14:docId" => {
                retain_settings = true
            }
            "w:compat" => {
                for flag in c.elements() {
                    match flag.name.as_str() {
                        "w:doNotExpandShiftReturn" => p.do_not_expand_shift_return = formatting::flag(flag)?,
                        "w:doNotUseHTMLParagraphAutoSpacing" => p.sum_paragraph_spacing = formatting::flag(flag)?,
                        "w:doNotSuppressIndentation" => p.do_not_suppress_indentation = formatting::flag(flag)?,
                        "w:allowSpaceOfSameStyleInTable" => p.allow_space_of_same_style_in_table = formatting::flag(flag)?,
                        "w:compatSetting"
                            if flag.attr("w:name") == Some("compatibilityMode")
                                && flag.attr("w:uri") == Some("http://schemas.microsoft.com/office/word") =>
                        {
                            p.compat_mode = flag.attr("w:val").and_then(|v| v.parse::<i64>().ok()).map(|v| v.clamp(11, 99) as u32);
                        }
                        "w:compatSetting" => retain_settings = true,
                        name if crate::setting_parts::compat_flag(name) => {
                            formatting::flag(flag)?;
                            retain_settings = true;
                        }
                        _ => return None,
                    }
                }
            }
            "w:displayHorizontalDrawingGridEvery" | "w:displayVerticalDrawingGridEvery" => {
                formatting::value(c)?.parse::<u32>().ok()?;
                retain_settings = true;
            }
            "w:drawingGridHorizontalSpacing" => p.grid_h = points(formatting::value(c)?)?,
            "w:drawingGridVerticalSpacing" => p.grid_v = points(formatting::value(c)?)?,
            "w:writeProtection"
                if c.elements().next().is_none()
                    && c.attrs.iter().all(|(k, v)| k == "w:recommended" || crate::setting_parts::verifier_field(k, v)) =>
            {
                retain_settings = true
            }
            "w:documentProtection" => {
                if p.protection.is_some() || c.elements().next().is_some() {
                    return None;
                }
                for (key, value) in &c.attrs {
                    if matches!(key.as_str(), "w:edit" | "w:enforcement" | "w:formatting") {
                        continue;
                    }
                    if !crate::setting_parts::verifier_field(key, value) {
                        return None;
                    }
                    p.protect_hash.push((key.clone(), value.clone()));
                }
                if !toggle(c.attr("w:enforcement"))? || c.attr("w:enforcement").is_none() {
                    return None;
                }
                p.protect_formatting = c.attr("w:formatting").is_some() && toggle(c.attr("w:formatting"))?;
                // WordprocessingML uses "none" when the edit attribute is omitted.
                let mode = c.attr("w:edit").or(p.protect_formatting.then_some("none"))?;
                p.protection = Some(mode.to_owned());
            }
            "m:mathPr" => {
                use document::math::{BrkBin, BrkBinSub, MathProps};
                let mut props = MathProps::default();
                for item in c.elements() {
                    let attr = item.attr("m:val");
                    match item.name.as_str() {
                        "m:brkBin" => {
                            props.operators.placement = match attr? {
                                "before" => BrkBin::Before,
                                "after" => BrkBin::After,
                                "repeat" => BrkBin::Repeat,
                                _ => return None,
                            }
                        }
                        "m:brkBinSub" => {
                            props.operators.repeated_subtraction = match attr? {
                                "--" => BrkBinSub::MinusMinus,
                                "-+" => BrkBinSub::MinusPlus,
                                "+-" => BrkBinSub::PlusMinus,
                                _ => return None,
                            }
                        }
                        "m:wrapIndent" => props.continuation.indent = points(attr?)?,
                        "m:wrapRight" => props.continuation.at_right = toggle(attr)?,
                        _ => retain_settings = true,
                    }
                }
                p.math = Some(props);
            }
            "w:displayBackgroundShape" if formatting::flag(c)? => {}
            "w:activeWritingStyle" if crate::setting_parts::writing_style(c) => retain_settings = true,
            "w:zoom" => {
                formatting::leaf(c, &["w:percent", "w:val"])?;
                let percent = c.attr("w:percent").unwrap_or("100").trim_end_matches('%').parse::<u32>().ok()?.clamp(10, 500);
                let fit = match val {
                    None | Some("none") => None,
                    Some("fullPage") => Some(ZoomFit::OnePage),
                    Some("bestFit") => Some(ZoomFit::PageWidth),
                    Some("textFit") => Some(ZoomFit::TextWidth),
                    _ => None,
                };
                p.zoom = (percent != 100 || fit.is_some()).then_some(Zoom::new(percent, fit));
            }
            "w:clrSchemeMapping" if c.elements().next().is_none() => retain_settings = true,
            "w:themeFontLang" => {
                formatting::leaf(c, &["w:val", "w:eastAsia", "w:bidi"])?;
                if c.attrs.iter().any(|(_, value)| value.len() > 128) {
                    return None;
                }
                let script = super::theme::language_script;
                theme_bidi = c.attr("w:bidi").and_then(script).map(str::to_owned);
                p.theme_ea_script = c
                    .attr("w:eastAsia")
                    .and_then(script)
                    .and_then(|value| ["Hans", "Hant", "Jpan", "Hang"].into_iter().find(|s| value.eq_ignore_ascii_case(s)))
                    .map(str::to_owned);
                retain_settings = true;
            }
            "w:defaultTabStop" => {
                p.default_tab = points(val?)?;
                if p.default_tab < 1. {
                    return None;
                }
            }
            "w:removePersonalInformation" => p.remove_personal_info = formatting::flag(c)?,
            "w:removeDateAndTime" => p.remove_date_time = formatting::flag(c)?,
            "w:linkStyles" => p.link_styles = formatting::flag(c)?,
            "w:view" if crate::setting_parts::view(c) => retain_settings = true,
            "w:autoHyphenation" => p.auto_hyphenation = formatting::flag(c)?,
            "w:doNotHyphenateCaps" => p.hyphenate_caps = !formatting::flag(c)?,
            "w:hyphenationZone" => p.hyphenation_zone = points(formatting::value(c)?)?,
            "w:consecutiveHyphenLimit" => p.consecutive_hyphen_limit = formatting::value(c)?.parse().ok()?,
            "w:mirrorMargins" => p.mirror_margins = toggle(val)?,
            "w:evenAndOddHeaders" => p.even_odd_headers = toggle(val)?,
            "w:gutterAtTop" => p.gutter_at_top = toggle(val)?,
            "w:hideSpellingErrors" => p.hide_spelling_errors = toggle(val)?,
            "w:hideGrammaticalErrors" => p.hide_grammar_errors = toggle(val)?,
            "w:stylePaneFormatFilter" if crate::setting_parts::pane_filter(c) => retain_settings = true,
            "w:smartTagType" if smart_types < crate::smart_tags::MAX_TYPES && crate::smart_tags::declaration(c) => {
                smart_types += 1;
                retain_settings = true;
            }
            "w15:chartTrackingRefBased" if e.attr("xmlns:w15") == Some("http://schemas.microsoft.com/office/word/2012/wordml") => {
                formatting::leaf(c, &["w15:val"])?;
                toggle(c.attr("w15:val"))?;
                retain_settings = true;
            }
            "w15:docId"
                if e.attr("xmlns:w15") == Some("http://schemas.microsoft.com/office/word/2012/wordml") && crate::setting_parts::document_id(c) =>
            {
                retain_settings = true
            }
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
            | "w:savePreviewPicture"
            | "w:doNotEmbedSmartTags"
            | "w:doNotAutoCompressPictures" => {
                formatting::flag(c)?;
                retain_settings = true;
            }
            "w14:defaultImageDpi" if e.attr("xmlns:w14") == Some("http://schemas.microsoft.com/office/word/2010/wordml") => {
                formatting::leaf(c, &["w14:val"])?;
                c.attr("w14:val")?.parse::<u32>().ok()?;
                retain_settings = true;
            }
            "w:shapeDefaults" | "w:hdrShapeDefaults"
                if crate::setting_parts::shape_counters(c)
                    && e.attr("xmlns:o") == Some("urn:schemas-microsoft-com:office:office")
                    && e.attr("xmlns:v") == Some("urn:schemas-microsoft-com:vml") =>
            {
                retain_settings = true
            }
            // The copy-only path preserves the original settings part verbatim.
            // Do not import application defaults into an editable document.
            "w:shapeDefaults" | "w15:docId" if copy_preview => {}
            "w:bordersDoNotSurroundHeader" | "w:bordersDoNotSurroundFooter" => {
                formatting::flag(c)?;
                retain_settings = true;
            }
            "w:trackRevisions" => p.track_changes = toggle(val)?,
            "w:doNotTrackMoves" => p.track_moves = !toggle(val)?,
            _ => return None,
        }
    }
    if retain_settings {
        doc.passthrough.insert(document::interop::SETTINGS_ORIG.to_owned(), std::sync::Arc::new(xml.to_vec()));
    }
    Some(theme_bidi)
}
pub(super) fn properties(xml: &[u8], doc: &mut Document) -> Option<()> {
    let names = xml_tree::Canonical::new(&[
        ("cp", "http://schemas.openxmlformats.org/package/2006/metadata/core-properties"),
        ("dc", "http://purl.org/dc/elements/1.1/"),
        ("dcterms", "http://purl.org/dc/terms/"),
    ]);
    let root = Options { doctype: xml_tree::Doctype::Reject, ..Options::canonical(&names).strict() }.parse(xml).ok()?;
    if root.name != "cp:coreProperties" {
        return None;
    }
    let core = &mut doc.core;
    for item in root.elements() {
        let value = item.text();
        if item.elements().next().is_some() {
            return None;
        }
        let field = match item.name.as_str() {
            "cp:lastPrinted" => &mut core.last_printed,
            "dc:language" => &mut core.language,
            "dc:title" => &mut core.title,
            "dc:creator" => &mut core.creator,
            "dc:subject" => &mut core.subject,
            "dc:description" => &mut core.description,
            "cp:contentStatus" => &mut core.content_status,
            "cp:category" => &mut core.category,
            "cp:keywords" => &mut core.keywords,
            "cp:lastModifiedBy" => &mut core.last_modified_by,
            "dcterms:created" => &mut core.created,
            "dcterms:modified" => &mut core.modified,
            "cp:revision" => {
                core.revision = value.parse().ok()?;
                continue;
            }
            _ => return None,
        };
        *field = value.into_owned();
    }
    Some(())
}

#[cfg(test)]
mod protection_settings_tests {
    use super::*;

    #[test]
    fn formatting_only_settings_can_omit_the_edit_attribute() {
        const SETTINGS: &[u8] = br#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
            <w:documentProtection w:enforcement="true" w:formatting="true"/>
        </w:settings>"#;
        let mut doc = Document::new();
        settings(SETTINGS, &mut doc, &opc::Rels::default(), false).expect("formatting-only protection");
        assert!(doc.settings.protect_formatting);
        assert_eq!(doc.settings.protection.as_deref(), Some("none"));
    }
}
