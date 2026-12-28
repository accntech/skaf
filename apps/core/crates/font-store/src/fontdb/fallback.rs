use std::hash::Hash;
use std::sync::{PoisonError, RwLock};

#[cfg(not(target_arch = "wasm32"))]
use super::Ordering;
use super::face::FontFace;
use super::fallback_data::{BALLOT_BOXES, RUN_FALLBACK_CACHE_CHARS, SearchCache, arabic_block, face_priority};
#[cfg(not(target_arch = "wasm32"))]
use super::fallback_data::{CoverageIndex, IndexedFile, SYS_MISSES_MAX, file_stamp, ranges_hold, read_fallback_file};
use super::{Arc, FontDb};

fn character_set(chars: &[char]) -> Option<Vec<char>> {
    if chars.is_empty() {
        return None;
    }
    // Limit temporary memory for repeated or artificially long input. A
    // Unicode scalar always fits within the 17 planes represented here.
    if chars.len() >= 32768 {
        let mut seen = vec![0u64; 0x110000 / 64];
        for &ch in chars {
            let raw = ch as usize;
            seen[raw / 64] |= 1u64 << (raw % 64);
        }
        let mut distinct = Vec::with_capacity(seen.iter().map(|bits| bits.count_ones() as usize).sum());
        for (page, mut bits) in seen.into_iter().enumerate() {
            while bits != 0 {
                let raw = page as u32 * 64 + bits.trailing_zeros();
                if let Some(c) = char::from_u32(raw) {
                    distinct.push(c);
                }
                bits &= bits - 1;
            }
        }
        return Some(distinct);
    }
    let mut unique = chars.to_vec();
    unique.sort_unstable();
    unique.dedup();
    unique.shrink_to_fit();
    Some(unique)
}

fn is_rtl_set(chars: &[char]) -> bool {
    chars.iter().any(|&c| crate::is_rtl(c) || arabic_block(c))
}

fn complex_script(chars: &[char]) -> Option<char> {
    chars.iter().copied().find(|&c| crate::needs_layout_tables(c))
}

fn covers(face: &FontFace, chars: &[char]) -> bool {
    chars.iter().all(|&c| face.covers(c))
}

#[cfg(not(target_arch = "wasm32"))]
fn accepts_face(face: &FontFace, preference: Option<(u32, bool)>) -> bool {
    preference.is_none_or(|(exclude, serif)| face.id != exclude && face.is_serif() == serif)
}

fn ballot(chars: &[char]) -> bool {
    // Unicode Miscellaneous Symbols places the empty, checked and crossed
    // ballot boxes in a single range. An empty run has no special font need.
    match chars {
        [] => false,
        run => run.iter().all(|&symbol| ('☐'..='☒').contains(&symbol)),
    }
}

type Selection = (Option<Arc<FontFace>>, usize);

impl FontFace {
    /// Styled alternates must cover the entire text, including all box
    /// states when a checkbox may be toggled by the editor.
    pub fn can_style_fallback(&self, regular: &Self, text: &[char]) -> bool {
        if !regular.family.eq_ignore_ascii_case(&self.family) {
            return false;
        }
        let required = if ballot(text) && covers(regular, &BALLOT_BOXES) { &BALLOT_BOXES[..] } else { text };
        covers(self, required)
    }
}

impl FontDb {
    fn search_cached<K: Hash + Eq>(
        &self,
        cache: &RwLock<SearchCache<K>>,
        key: K,
        chars: usize,
        search: impl FnOnce(&K) -> (Option<Arc<FontFace>>, usize),
        before_publish: impl FnOnce(&Self),
    ) -> Option<Arc<FontFace>> {
        if chars > RUN_FALLBACK_CACHE_CHARS {
            return search(&key).0;
        }
        let stamp = self.face_snapshot();
        if let Some(answer) = cache.read().unwrap_or_else(PoisonError::into_inner).get(&key, stamp) {
            return answer;
        }

        let (answer, checked) = search(&key);
        let checked_stamp = (checked, stamp.1);
        let still_current = || self.face_snapshot() == checked_stamp;
        if still_current() {
            before_publish(self);
            let mut store = cache.write().unwrap_or_else(PoisonError::into_inner);
            // Another search or a font update can intervene while this writer is waiting.
            if still_current() {
                store.remember(key, &answer, checked_stamp, chars);
            }
        }
        answer
    }

    pub fn fallback_for(&self, ch: char, exclude: u32) -> Option<Arc<FontFace>> {
        self.search_cached(&self.fallbacks, (ch, exclude), 0, |(letter, id)| self.single(*letter, *id), |_| {})
    }

    pub fn fallback_styled(&self, ch: char, exclude: u32, bold: bool, italic: bool) -> Option<Arc<FontFace>> {
        let selected = self.fallback_for(ch, exclude)?;
        Some(self.style_choice(selected, &[ch], exclude, bold, italic, false))
    }

    pub fn fallback_for_run(&self, chars: &[char], exclude: u32, bold: bool, italic: bool) -> Option<Arc<FontFace>> {
        let set = character_set(chars)?;
        let cost = set.len();
        self.search_cached(
            &self.run_fallbacks,
            (set, exclude, bold, italic),
            cost,
            |(text, skip, b, i)| {
                let (selected, count) = self.whole_run(text, *skip, None);
                (selected.map(|base| self.style_choice(base, text, *skip, *b, *i, true)), count)
            },
            |_| {},
        )
    }

    pub fn fallback_for_diagram(&self, chars: &[char], exclude: u32, prefer_serif: bool) -> Option<Arc<FontFace>> {
        let set = character_set(chars)?;
        let cost = set.len();
        self.search_cached(
            &self.diagram_fallbacks,
            (set, exclude, prefer_serif),
            cost,
            |(text, skip, serif)| {
                #[cfg(test)]
                self.diagram_searches.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let answer = self.whole_run(text, *skip, Some(*serif));
                #[cfg(test)]
                self.run_hook(&self.diagram_search_hook);
                answer
            },
            |_fonts| {
                #[cfg(test)]
                _fonts.run_hook(&_fonts.diagram_publish_hook);
            },
        )
    }

    #[cfg(test)]
    fn run_hook(&self, slot: &super::Hook) {
        let callback = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(run) = callback {
            run(self);
        }
    }

    fn style_choice(&self, base: Arc<FontFace>, text: &[char], skip: u32, bold: bool, italic: bool, _run: bool) -> Arc<FontFace> {
        let name = match (italic, bold) {
            (false, false) => return base,
            (true, false) => "Italic",
            (false, true) => "Bold",
            (true, true) => "Bold Italic",
        };
        let alternate = self.face(&base.family, name);
        #[cfg(test)]
        if _run {
            self.run_hook(&self.run_style_hook);
        }
        if alternate.id() == skip || !alternate.can_style_fallback(&base, text) { base } else { alternate }
    }

    fn symbol(&self, family: &str, text: &[char], skip: u32) -> Option<Arc<FontFace>> {
        let available = || self.find(family, "Regular").filter(|candidate| candidate.id() != skip && covers(candidate, text));
        if let Some(face) = available() {
            return Some(face);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.system_enabled() && !self.is_loaded(family) && self.family_maps_all(family, text) {
            self.load_cataloged(family);
            return available();
        }
        None
    }

    fn boxes(&self, text: &[char], skip: u32) -> Option<Arc<FontFace>> {
        if !ballot(text) {
            return None;
        }
        crate::word::symbol_defaults().iter().find_map(|name| self.symbol(name, &BALLOT_BOXES, skip))
    }

    fn single(&self, ch: char, skip: u32) -> Selection {
        let content = &[ch];
        // Loading a lower-ranked face can race with registration of a higher
        // ranked one. Only publish against the set at the start of selection.
        let snapshot = self.read_faces().len();
        let special = if ch == '●' { self.symbol("Times New Roman", content, skip) } else { self.boxes(content, skip) };
        if special.is_some() {
            return (special, snapshot);
        }
        let select = || {
            let loaded = self.read_faces();
            let rtl = is_rtl_set(content);
            let icon = crate::is_emoji(ch).then_some(ch);
            let complex = complex_script(content);
            let mut best = None;
            let mut rank = None;
            // Most candidates are lower priority than a face already found.
            // Avoid initializing their character maps or allocating a sorted list.
            for face in loaded.iter().filter(|f| f.id() != skip) {
                let priority = face_priority(face, rtl, icon, complex, None);
                if rank.is_none_or(|prior| priority < prior) && face.covers(ch) {
                    best = Some(face);
                    rank = Some(priority);
                }
            }
            (best.cloned(), loaded.len())
        };
        let first = select();
        #[cfg(not(target_arch = "wasm32"))]
        if first.0.is_none() && self.system_enabled() {
            let _serial = self.searching.lock().unwrap_or_else(PoisonError::into_inner);
            let current = select();
            if current.0.is_some() || !self.discover(ch, None) {
                return current;
            }
            return select();
        }
        first
    }

    fn choose_run(&self, text: &[char], skip: u32, serif: Option<bool>) -> Selection {
        let loaded = self.read_faces();
        let rtl = is_rtl_set(text);
        let complex = complex_script(text);
        let selected = if serif.is_some() {
            loaded
                .iter()
                .filter(|candidate| candidate.id() != skip && covers(candidate, text))
                .min_by_key(|candidate| face_priority(candidate, rtl, None, complex, serif))
        } else {
            super::fallback_data::fallback_order(&loaded, skip, rtl, complex).into_iter().find(|candidate| covers(candidate, text))
        };
        (selected.cloned(), loaded.len())
    }

    fn whole_run(&self, text: &[char], skip: u32, serif: Option<bool>) -> Selection {
        let snapshot = self.read_faces().len();
        if let Some(choice) = self.boxes(text, skip) {
            return (Some(choice), snapshot);
        }
        let initial = self.choose_run(text, skip, serif);
        #[cfg(target_arch = "wasm32")]
        {
            initial
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let acceptable = |s: &Selection| s.0.as_ref().is_some_and(|f| serif.is_none_or(|kind| kind == f.is_serif()));
            if acceptable(&initial) || !self.system_enabled() {
                return initial;
            }
            let preference = serif.map(|kind| (skip, kind));
            let mut choice = initial;
            for &ch in text {
                let present = self.read_faces().iter().any(|f| f.id() != skip && f.covers(ch) && accepts_face(f, preference));
                if !present && self.discover(ch, preference) {
                    let next = self.choose_run(text, skip, serif);
                    if acceptable(&next) {
                        return next;
                    }
                    if next.0.is_some() || choice.0.is_none() {
                        choice = next;
                    }
                }
            }
            if !text.iter().any(|c| c.is_control()) && self.system_enabled() {
                self.load_indexed_matching(text, true, preference);
            }
            let updated = self.choose_run(text, skip, serif);
            if updated.0.is_none() && choice.0.is_some() { choice } else { updated }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl FontDb {
    fn system_enabled(&self) -> bool {
        self.sys.lock().unwrap_or_else(PoisonError::into_inner).enabled
    }

    fn discover(&self, letter: char, style: Option<(u32, bool)>) -> bool {
        if letter.is_whitespace() || letter.is_control() {
            return false;
        }
        {
            let state = self.sys.lock().unwrap_or_else(PoisonError::into_inner);
            if !state.enabled || state.misses.contains(&letter) {
                return false;
            }
        }
        // Build the shortlist against the same generation as our miss cache.
        // A catalog refresh publishes both while holding the system lock.
        self.initialize_catalog();
        let (candidates, version) = {
            let state = self.sys.lock().unwrap_or_else(PoisonError::into_inner);
            if !state.enabled || state.misses.contains(&letter) {
                return false;
            }
            let rtl = is_rtl_set(&[letter]);
            let choices = crate::script_fallbacks(letter).iter().copied().chain(super::fallback_data::rtl_families().filter(|_| rtl));
            let mut folded = String::new();
            let selected = choices
                .filter(|candidate| {
                    if state.tried.contains(candidate) {
                        return false;
                    }
                    folded.clear();
                    folded.extend(candidate.chars().map(|c| c.to_ascii_lowercase()));
                    state.families.contains(&folded)
                })
                .collect::<Vec<_>>();
            (selected, self.catalog_gen.load(Ordering::Acquire))
        };
        for family in candidates {
            if self.is_loaded(family) || !self.family_maps(family, letter) {
                continue;
            }
            let fresh = self.system_state_for_scan(version).is_some_and(|mut state| state.enabled && state.tried.insert(family));
            if !fresh {
                continue;
            }
            self.load_cataloged(family);
            if self.read_faces().iter().any(|f| f.covers(letter) && accepts_face(f, style)) {
                return true;
            }
        }
        if self.load_indexed_matching(&[letter], false, style) {
            return true;
        }
        #[cfg(test)]
        self.run_hook(&self.system_miss_hook);
        if style.is_some() && self.read_faces().iter().any(|f| f.covers(letter)) {
            return false;
        }
        if let Some(mut state) = self.system_state_for_scan(version) {
            if state.misses.len() >= SYS_MISSES_MAX {
                state.misses.clear();
            }
            state.misses.insert(letter);
        }
        false
    }

    fn system_state_for_scan(&self, expected: u32) -> Option<std::sync::MutexGuard<'_, super::SysFallback>> {
        let guard = self.sys.lock().unwrap_or_else(PoisonError::into_inner);
        if self.catalog_gen.load(Ordering::Acquire) != expected {
            return None;
        }
        Some(guard)
    }

    pub(super) fn family_maps(&self, name: &str, ch: char) -> bool {
        self.family_maps_all(name, &[ch])
    }

    // A collection may provide different codepoints from different files.
    // Resolve its paths once per run without nesting catalog and coverage locks.
    fn family_maps_all(&self, name: &str, run: &[char]) -> bool {
        if run.is_empty() {
            return true;
        }
        let paths = self.family_paths(name);
        let mut index = self.coverage_index();
        run.iter().all(|&c| paths.iter().any(|path| index.file_holds(path, u32::from(c))))
    }

    fn coverage_index(&self) -> std::sync::MutexGuard<'_, CoverageIndex> {
        let mut index = self.coverage.lock().unwrap_or_else(PoisonError::into_inner);
        let scan = self.catalog_gen.load(Ordering::Acquire);
        if index.generation == Some(scan) {
            return index;
        }

        let paths = self.catalog.read().unwrap_or_else(PoisonError::into_inner).source_paths();
        let mut previous = std::mem::take(&mut index.files).into_iter().peekable();
        let mut refreshed = Vec::with_capacity(paths.len());
        for path in paths {
            while previous.peek().is_some_and(|file| file.path < path) {
                previous.next();
            }
            if let Some(mut retained) = previous.next_if(|file| file.path == path) {
                if retained.ranges.is_some() && retained.stamp != file_stamp(&path) {
                    retained.ranges = None;
                }
                refreshed.push(retained);
            } else {
                refreshed.push(IndexedFile { used: index.loaded.contains(&path), path, ranges: None, stamp: None });
            }
        }
        index.files = refreshed;
        index.generation = Some(scan);
        index
    }

    /// Scan unused paths lazily for a file covering every requested character. Load its family or
    /// the closest regular sibling. Confirm that a loaded face satisfies both coverage and style
    /// before reporting success.
    fn load_indexed_matching(&self, chars: &[char], whole_family: bool, style: Option<(u32, bool)>) -> bool {
        let maps = |ranges: &[(u32, u32)]| chars.iter().all(|&c| ranges_hold(ranges, u32::from(c)));
        let mut index = self.coverage_index();
        let CoverageIndex { files, reads, .. } = &mut *index;
        let mut cursor = 0;
        while let Some(offset) = files[cursor..].iter_mut().position(|file| !file.used && maps(file.ranges(reads))) {
            let candidate = cursor + offset;
            cursor = candidate + 1;
            let chosen = if whole_family { candidate } else { self.most_regular_sibling(files, reads, candidate, &maps) };
            let path = files[chosen].path.clone();
            files[chosen].used = true;
            let added = if whole_family {
                self.load_indexed_family(files, &path)
            } else {
                super::catalog::read_installed(&path).map_or(0, |data| self.add_font(data))
            };
            if added != 0 && self.read_faces().iter().any(|face| accepts_face(face, style) && covers(face, chars)) {
                return true;
            }
        }
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_indexed_family(&self, files: &mut [IndexedFile], selected: &std::path::Path) -> usize {
        let family_name = self.read_catalog().first_at(selected).map(|entry| entry.family.clone());
        let Some(name) = family_name else {
            return read_fallback_file(selected).map_or(0, |data| self.add_font(data));
        };
        let siblings = self.family_paths(&name);
        let mut sources = Vec::new();
        for file in files {
            if file.path == selected || (!file.used && siblings.binary_search(&file.path).is_ok()) {
                file.used = true;
                if let Some(data) = read_fallback_file(&file.path) {
                    sources.push((data, None));
                }
            }
        }
        self.add_fonts(sources)
    }

    /// Keep the initial candidate on ties. Inspect the coverage of an unused sibling only when its
    /// style is closer to regular weight, upright posture and normal width.
    #[cfg(not(target_arch = "wasm32"))]
    fn most_regular_sibling(&self, files: &mut [IndexedFile], reads: &mut usize, first: usize, complete: &dyn Fn(&[(u32, u32)]) -> bool) -> usize {
        let catalog = self.read_catalog();
        let Some(entry) = catalog.first_at(&files[first].path) else {
            return first;
        };
        let mut best = (first, distance_from_regular(&entry.style));
        if best.1 == 0. {
            return first;
        }
        for related in catalog.iter().filter(|f| f.family.eq_ignore_ascii_case(&entry.family)) {
            let score = distance_from_regular(&related.style);
            if score >= best.1 {
                continue;
            }
            let Ok(index) = files.binary_search_by(|item| item.path.cmp(&related.path)) else { continue };
            let item = &mut files[index];
            if !item.used && complete(item.ranges(reads)) {
                best = (index, score);
                if score == 0. {
                    break;
                }
            }
        }
        best.0
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn distance_from_regular(style: &str) -> f32 {
    let key = super::names::norm(style);
    let mut penalty = (super::names::style_weight(style) - 400.).abs();
    if super::names::style_italic(style) {
        penalty += 2000.;
    }
    for marker in ["narrow", "condensed", "compressed", "wide", "extended", "expanded"] {
        if key.contains(marker) {
            return penalty + 1000.;
        }
    }
    penalty
}

#[cfg(test)]
mod set_tests {
    use super::*;
    #[test]
    fn repeated_text_does_not_retain_an_input_sized_key() {
        for times in [4000, 20000] {
            let run = ['🌀', 'א', 'a', char::MAX, 'a'].repeat(times);
            let key = character_set(&run).unwrap();
            assert_eq!(key, ['a', 'א', '🌀', char::MAX]);
            assert!(key.capacity() <= 8);
        }
    }
}
