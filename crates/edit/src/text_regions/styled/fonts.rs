use super::*;
const OUTLINE_BATCHES: usize = 64;
struct Batch {
    face: &'static EmbeddedFace,
    codes: HashSet<char>,
    glyphs: Vec<Type3Glyph>,
    indices: Vec<usize>,
}
struct Fallback {
    per: usize,
    total: usize,
    batches: Vec<Batch>,
}
impl Fallback {
    fn reserve(&mut self, line: &TextLine, c: char, value: &str) -> Result<usize, EditError> {
        let (available, _) = type3_faces(value, source_family(&line.base_font), line.bold)?;
        let face =
            fallback_face(&available, &[c], |candidate, ch| japanese_glyph_from(candidate, ch).is_ok()).ok_or_else(|| no_fallback_font(value))?;
        let idx = self.batches.iter().position(|b| std::ptr::eq(b.face, face)).unwrap_or(self.batches.len());
        if idx == self.batches.len() {
            self.batches.push(Batch { face, codes: HashSet::new(), glyphs: vec![], indices: vec![] })
        }
        let batch = self.batches.get_mut(idx).ok_or_else(|| error("the fallback face is missing"))?;
        if batch.codes.insert(c) {
            let limit = self.per * OUTLINE_BATCHES;
            if self.total >= limit {
                return Err(EditError::Invalid(format!(
                    "the replacement needs more than {limit} fallback glyphs; edit a smaller paragraph or load a complete font"
                )));
            }
            let (path, width) = type3_glyph(face, c)?.ok_or_else(|| no_glyph_for(face, c))?;
            let code = u8::try_from(1 + batch.glyphs.len() % self.per).map_err(|_| error("replacement text has too many unique characters"))?;
            batch.glyphs.push(Type3Glyph { code, ch: c, path, width });
            self.total += 1;
        }
        Ok(idx)
    }
    fn complete(self, store: &mut Resolver<'_>, chars: &mut [StyledChar]) -> Result<(), EditError> {
        for batch in self.batches {
            let face = write_type3_glyphs(store.doc, store.fonts, batch.face, false, batch.glyphs, self.per);
            let names: Vec<Rc<str>> = face.names.iter().map(|name| Rc::from(name.as_str())).collect();
            for name in &face.names {
                store.load(name, "the fallback font could not be loaded")?
            }
            for at in batch.indices {
                let item = chars.get_mut(at).ok_or_else(|| error("the fallback character is missing"))?;
                let &(id, _) = face.codes.get(&item.0).ok_or_else(|| error("the fallback glyph is missing"))?;
                item.2 = names.get(id).cloned().ok_or_else(|| error("the fallback font is missing"))?;
            }
            store.substitution = Some(face.family.into())
        }
        Ok(())
    }
}
struct Resolver<'a> {
    doc: &'a mut Document,
    fonts: &'a mut Dict,
    table: &'a mut Faces,
    substitution: Option<String>,
    programs: HashMap<String, Option<Rc<Vec<u8>>>>,
    embedded: HashMap<String, Rc<str>>,
}
impl Resolver<'_> {
    fn load(&mut self, name: &str, missing: &str) -> Result<(), EditError> {
        let obj = self.fonts.get(name.as_bytes()).and_then(|v| self.doc.dict(v)).ok_or_else(|| error(missing))?;
        self.table.insert(name.into(), Metrics::from_dict(self.doc, &obj));
        Ok(())
    }
    fn embed(&mut self, id: String, data: &[u8], family: &str, missing: &str) -> Result<Rc<str>, EditError> {
        if let Some(key) = self.embedded.get(&id) {
            return Ok(key.clone());
        }
        let name = embedding::embed(self.doc, self.fonts, data, family).map_err(EditError::Invalid)?;
        self.load(&name, missing)?;
        let result: Rc<str> = Rc::from(name);
        self.embedded.insert(id, result.clone());
        Ok(result)
    }
    fn choose(&mut self, line: &TextLine, value: &str, request: Option<&str>) -> Result<Option<Rc<str>>, EditError> {
        let key = request.unwrap_or(&line.font);
        if self.table.get(key).is_some_and(|m| source_encodes(m, value)) {
            return Ok(Some(key.into()));
        }
        if request.is_some() {
            return Err(EditError::Invalid(format!(
                "the selected font resource {key} cannot show U+{:04X}",
                value.chars().next().map_or(0, u32::from)
            )));
        }
        let family = embedding::face_key(&line.base_font);
        for (name, m) in self.table.iter() {
            if embedding::face_key(&m.base_font) == family && source_encodes(m, value) {
                return Ok(Some(name.as_str().into()));
            }
        }
        for face in embedding::matching_faces(&line.base_font) {
            if embedding::covers(face.bytes, value) {
                return self.embed(face.name(), face.bytes, face.family, "the full source font could not be loaded").map(Some);
            }
        }
        let cached = self.programs.entry(key.to_owned()).or_insert_with(|| source_program(self.doc, self.fonts, key).map(Rc::new));
        if let Some(bytes) = cached.as_ref().filter(|data| embedding::covers(data, value)).cloned() {
            let family = embedding::names(&bytes).map(|pair| pair.0).unwrap_or_else(|_| line.base_font.clone());
            return self.embed(format!("source {key}"), &bytes, &family, "the source font could not be loaded").map(Some);
        }
        if needs_type3(value) {
            return Ok(None);
        }
        let base = source_family(&line.base_font).base_font(line.bold, line.italic);
        let name = base_font(self.fonts, base);
        if !self.table.contains_key(&name) {
            self.load(&name, "the substitute font could not be loaded")?
        }
        self.substitution = Some(base.into());
        Ok(Some(name.into()))
    }
}
pub(super) fn page_fonts(doc: &Document, res: &Dict, block: &TextBlock, lines: &[TextLine]) -> (Dict, Faces) {
    let mut fonts = res.get(b"Font").and_then(|o| doc.dict(o)).unwrap_or_default();
    for line in lines.iter().filter(|s| s.font.starts_with("PCRange")) {
        let record = Dict::from_iter([
            (b"Type".to_vec(), Object::name("Font")),
            (b"BaseFont".to_vec(), Object::name(&line.base_font)),
            (b"Encoding".to_vec(), Object::name("WinAnsiEncoding")),
            (b"Subtype".to_vec(), Object::name("Type1")),
        ]);
        fonts.set(line.font.as_bytes().to_vec(), Object::Dict(record))
    }
    let mut table = Faces::new();
    let mut measure = |name: &[u8], value: &Object| {
        let key = String::from_utf8_lossy(name);
        if !table.contains_key(key.as_ref())
            && let Some(d) = doc.resolve(value).as_dict()
        {
            table.insert(key.into_owned(), Metrics::from_dict(doc, d));
        }
    };
    for (key, val) in fonts.iter().take(256) {
        measure(key, val)
    }
    for line in block.lines.iter().filter_map(|&idx| lines.get(idx)) {
        for key in std::iter::once(&line.font).chain(line.runs.iter().map(|run| &run.3)) {
            if let Some(item) = fonts.get(key.as_bytes()) {
                measure(key.as_bytes(), item)
            }
        }
    }
    (fonts, table)
}
pub(super) struct Prepared {
    pub items: Vec<StyledChar>,
    pub thai: Thai,
    pub substitution: Option<String>,
}
pub(super) fn prepare(
    doc: &mut Document,
    fonts: &mut Dict,
    table: &mut Faces,
    styles: &Styles<'_>,
    draft: &str,
    cap: usize,
) -> Result<Prepared, EditError> {
    let bundled = builtin_thai_choice(fonts);
    let mut store = Resolver { doc, fonts, table, programs: Default::default(), embedded: Default::default(), substitution: None };
    let mut thai = Thai::default();
    let mut budget = DecodeBudget::new(64 << 20, 0);
    let mut fallback = Fallback { per: cap.clamp(1, MAX_TYPE3_GLYPHS), total: 0, batches: vec![] };
    let mut items = Vec::with_capacity(draft.len().min(65536));
    let mut cached: HashMap<(usize, char), Result<Rc<str>, usize>> = HashMap::new();
    let absent: Rc<str> = Rc::from("");
    for (range, id) in &styles.sources {
        let line = styles.get(*id);
        let requested = styles.overrides.get(id).and_then(|r| r.resource.as_deref()).or(styles.style.resource.as_deref());
        let span = draft.get(range.clone()).ok_or_else(|| error("invalid text style boundary"))?;
        let source: Rc<str> = Rc::from(line.font.as_str());
        let special: Option<Rc<str>> = if requested == Some(&bundled) || span.chars().any(is_thai) {
            let selected = thai.select(store.doc, store.fonts, line, (requested, &bundled), span, &mut budget)?;
            match selected {
                Some(ThaiFace::Existing(name)) => Some(Rc::from(name)),
                Some(choice) => {
                    let prefix = match choice {
                        ThaiFace::Outline => "PCOutlineThai",
                        _ => "PCProgramThai",
                    };
                    let mut key = format!("{prefix}{id}");
                    while store.table.contains_key(&key) {
                        key.push('_')
                    }
                    if let Some(metrics) =
                        store.table.get(&line.font).or_else(|| line.origin.state.font.as_ref().and_then(|s| store.table.get(&s.0))).cloned()
                    {
                        store.table.insert(key.clone(), metrics);
                    }
                    if matches!(choice, ThaiFace::Outline) {
                        store.substitution = baya_pdf_fonts::document_thai_font().map(|face| face.family.to_owned())
                    }
                    thai.special.insert(key.clone(), choice);
                    Some(Rc::from(key))
                }
                None => None,
            }
        } else {
            None
        };
        for (offset, c) in span.char_indices() {
            if row_break(c) {
                let crlf = c == '\r' && draft.get(range.start + offset + 1..).is_some_and(|rest| rest.starts_with('\n'));
                items.push((if crlf { '\r' } else { '\n' }, *id, source.clone()));
                continue;
            }
            let resource = if let Some(name) = &special {
                name.clone()
            } else {
                let resolved = match cached.entry((*id, c)) {
                    std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        let mut buf = [0; 4];
                        let glyph = c.encode_utf8(&mut buf);
                        let result = match store.choose(line, glyph, requested)? {
                            Some(key) => Ok(key),
                            None => Err(fallback.reserve(line, c, glyph)?),
                        };
                        slot.insert(result)
                    }
                };
                match resolved {
                    Ok(name) => name.clone(),
                    Err(group) => {
                        fallback.batches.get_mut(*group).ok_or_else(|| error("the fallback face is missing"))?.indices.push(items.len());
                        absent.clone()
                    }
                }
            };
            items.push((c, *id, resource))
        }
    }
    fallback.complete(&mut store, &mut items)?;
    Ok(Prepared { items, thai, substitution: store.substitution })
}
