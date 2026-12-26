//! AutoCorrect preferences and per-session feedback on automatic edits.
use super::typing::NOT_SENTENCE_END;
use crate::{CmdError, CmdResult, Selection, Session, p};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skaf_docs_model::{Path, Pos, StoryRef, para::OBJ};
use std::collections::{BTreeSet, HashSet};

const MAX_RULES: usize = 10_000;
const KEY_LIMIT: usize = 255;
const OUTPUT_LIMIT: usize = 2000;

// Keep command spellings and output characters stable. Sorted by key, so
// checking the built-ins never requires scanning a user's exception list
// once for each unrelated rule.
pub const AUTOCORRECT: &[(&str, &str)] = &[
    ("(c)", "©"),
    ("(r)", "®"),
    ("(tm)", "™"),
    ("-->", "→"),
    ("->", "→"),
    ("...", "…"),
    ("1/2", "½"),
    ("1/4", "¼"),
    ("3/4", "¾"),
    (":(", "☹"),
    (":)", "☺"),
    (":-(", "☹"),
    (":-)", "☺"),
    (":|", "😐"),
    ("<-", "←"),
    ("=>", "⇒"),
    ("accomodate", "accommodate"),
    ("acheive", "achieve"),
    ("adn", "and"),
    ("alot", "a lot"),
    ("becuase", "because"),
    ("beleive", "believe"),
    ("calender", "calendar"),
    ("cant", "can't"),
    ("definately", "definitely"),
    ("didnt", "didn't"),
    ("doesnt", "doesn't"),
    ("dont", "don't"),
    ("goverment", "government"),
    ("i", "I"),
    ("isnt", "isn't"),
    ("occured", "occurred"),
    ("recieve", "receive"),
    ("recieved", "received"),
    ("seperate", "separate"),
    ("teh", "the"),
    ("thier", "their"),
    ("tommorow", "tomorrow"),
    ("untill", "until"),
    ("wich", "which"),
    ("wierd", "weird"),
    ("wont", "won't"),
];

pub(super) fn lookup(key: &str) -> Option<&'static str> {
    let i = AUTOCORRECT.binary_search_by(|pair| pair.0.cmp(key)).ok()?;
    Some(AUTOCORRECT[i].1)
}

// Keep the command names, persisted keys and startup values in one place.
macro_rules! preferences{
    ($($field:ident => $name:literal = $initial:literal),+ $(,)?)=>{
        #[derive(Debug,Clone,Serialize,Deserialize,PartialEq)]
        #[serde(default,rename_all="camelCase")]
        pub struct AutoCorrectPrefs{
            $(#[serde(rename=$name)] pub $field:bool,)+
            pub entries:Vec<(String,String)>,
            pub removed:Vec<String>,
            pub exceptions:Vec<String>,
            pub initial_caps_exceptions:Vec<String>,
            pub exceptions_removed:Vec<String>,
        }
        impl Default for AutoCorrectPrefs{
            fn default()->Self{Self{
                $($field:$initial,)+
                entries:vec![],removed:vec![],exceptions:vec![],exceptions_removed:vec![],initial_caps_exceptions:vec![],
            }}
        }
        impl AutoCorrectPrefs{
            fn switches(&mut self,args:&Value)->Value{
                let mut result=json!({});
                $(if let Some(state)=p::bool(args,$name){self.$field=state;}
                result[$name]=Value::Bool(self.$field);)+
                result
            }
        }
    }
}
preferences! {
    enabled=>"enabled"=true, replace_text=>"replaceText"=true,
    cap_cells=>"capCells"=true, cap_days=>"capDays"=true,
    cap_sentences=>"capSentences"=true, caps_lock=>"capsLock"=true,
    two_initial_caps=>"twoInitialCaps"=true,
    auto_add_initial_caps=>"autoAddInitialCaps"=true,
    auto_add_first_letter=>"autoAddFirstLetter"=true,
    bullets=>"bullets"=true, numbering=>"numbering"=true, border_lines=>"borderLines"=true,
    smart_quotes=>"smartQuotes"=true, dashes=>"dashes"=true, links=>"links"=true,
    ordinals=>"ordinals"=true, fractions=>"fractions"=true,
    heading_styles=>"headingStyles"=false, bold_italic=>"boldItalic"=false,
    tab_indent=>"tabIndent"=false, double_space_period=>"doubleSpacePeriod"=false,
}

fn line(value: &str, limit: usize) -> bool {
    value.len() <= 4 * limit && !value.contains(['\n', '\r']) && value.chars().nth(limit).is_none()
}
fn valid_key(text: &str) -> bool {
    line(text, KEY_LIMIT) && !text.trim().is_empty()
}
fn one_word(word: &str) -> bool {
    valid_key(word) && !word.contains(char::is_whitespace) && !word.contains(OBJ)
}

impl AutoCorrectPrefs {
    pub fn cleaned(mut self) -> Self {
        let mut keys = HashSet::new();
        self.entries.retain(|(key, value)| keys.len() < MAX_RULES && valid_key(key) && line(value, OUTPUT_LIMIT) && keys.insert(key.clone()));
        for values in [&mut self.exceptions, &mut self.exceptions_removed, &mut self.removed, &mut self.initial_caps_exceptions] {
            keys.clear();
            values.retain(|entry| keys.len() < MAX_RULES && valid_key(entry) && keys.insert(entry.clone()));
        }
        self
    }

    pub fn replacement(&self, text: &str) -> Option<String> {
        self.replacement_in(text, true)
    }
    pub fn replacement_in(&self, text: &str, english: bool) -> Option<String> {
        if let Some((_, value)) = self.entries.iter().find(|(key, _)| key == text) {
            return Some(value.to_owned());
        }
        let capital = text.starts_with(char::is_uppercase);
        let normalized;
        let key = if capital {
            if !english || text.len() > 4 * KEY_LIMIT {
                return None;
            }
            normalized = text.to_lowercase();
            if !normalized.chars().all(char::is_lowercase) {
                return None;
            }
            normalized.as_str()
        } else {
            text
        };
        let value = lookup(key)?;
        if (!english && key.bytes().all(|b| b.is_ascii_alphabetic()))
            || (!self.fractions && matches!(key, "1/2" | "1/4" | "3/4"))
            || self.removed.iter().any(|removed| removed == key)
            || (capital && self.entries.iter().any(|(custom, _)| custom == key))
        {
            return None;
        }
        if capital && value.starts_with(char::is_lowercase) {
            let mut letters = value.chars();
            let first = letters.next()?;
            return Some(first.to_uppercase().chain(letters).collect());
        }
        Some(value.to_owned())
    }

    pub fn list(&self) -> Vec<(String, String, bool)> {
        let hidden: HashSet<_> = self.removed.iter().chain(self.entries.iter().map(|pair| &pair.0)).map(String::as_str).collect();
        let mut rows: Vec<_> = self.entries.iter().map(|(key, replacement)| (key.to_owned(), replacement.to_owned(), false)).collect();
        rows.extend(AUTOCORRECT.iter().filter(|pair| !hidden.contains(pair.0)).map(|&(key, value)| (key.to_owned(), value.to_owned(), true)));
        rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        rows.sort_by_cached_key(|row| row.0.to_lowercase());
        rows
    }

    pub fn exception_list(&self) -> Vec<String> {
        let blocked: HashSet<_> = self.exceptions_removed.iter().map(|s| s.to_ascii_lowercase()).collect();
        let mut all: BTreeSet<_> = self.exceptions.iter().map(|s| s.to_lowercase()).collect();
        all.extend(NOT_SENTENCE_END.iter().copied().filter(|key| !blocked.contains(*key)).map(str::to_owned));
        all.into_iter().collect()
    }

    pub(super) fn add_exception(&mut self, key: String) {
        if !one_word(&key) {
            return;
        }
        self.exceptions_removed.retain(|existing| existing != &key);
        if self.exceptions.len() < MAX_RULES && !NOT_SENTENCE_END.contains(&key.as_str()) && !self.exceptions.contains(&key) {
            self.exceptions.push(key)
        }
    }
    fn keep_initials(&mut self, word: &str) {
        if one_word(word) && self.initial_caps_exceptions.len() < MAX_RULES && !self.initial_caps_exceptions.iter().any(|e| e == word) {
            self.initial_caps_exceptions.push(word.into())
        }
    }

    fn update(&mut self, args: &Value) -> CmdResult {
        let mut out = self.switches(args);
        if let Some(rule) = args.get("add") {
            let from = p::req_str(rule, "from")?;
            let to = p::req_str(rule, "to")?;
            if !valid_key(from) || !line(to, OUTPUT_LIMIT) {
                return Err(CmdError::Params("Use a single line of 1–255 characters and a replacement of at most 2,000 characters.".into()));
            }
            self.entries.retain(|entry| entry.0 != from);
            if self.entries.len() >= MAX_RULES {
                return Err(CmdError::Params("AutoCorrect holds at most 10,000 custom entries.".into()));
            }
            self.entries.push((from.into(), to.into()));
            self.removed.retain(|item| item != from);
        }
        if let Some(key) = p::str(args, "delete") {
            let before = self.entries.len();
            self.entries.retain(|pair| pair.0 != key);
            if lookup(key).is_some() && !self.removed.iter().any(|item| item == key) {
                self.removed.push(key.to_owned())
            } else if self.entries.len() == before {
                return Err(CmdError::Params(format!("no AutoCorrect entry {key:?}")));
            }
        }
        if let Some(term) = p::str(args, "addException") {
            let normalized = term.trim().to_lowercase();
            check_exception(&normalized)?;
            self.add_exception(normalized);
        }
        if let Some(term) = p::str(args, "deleteException") {
            let normalized = term.trim().to_lowercase();
            self.exceptions.retain(|key| key != &normalized);
            if NOT_SENTENCE_END.contains(&normalized.as_str()) && !self.exceptions_removed.contains(&normalized) {
                self.exceptions_removed.push(normalized)
            }
        }
        if let Some(word) = p::str(args, "addInitialCapsException").map(str::trim) {
            check_exception(word)?;
            self.keep_initials(word);
        }
        if let Some(word) = p::str(args, "deleteInitialCapsException") {
            self.initial_caps_exceptions.retain(|entry| entry != word.trim());
        }
        out["entries"] = Value::Array(self.list().into_iter().map(|(from, to, built_in)| json!({"from":from,"to":to,"builtIn":built_in})).collect());
        out["user"] = json!(self.entries);
        out["exceptions"] = json!(self.exception_list());
        out["initialCapsExceptions"] = json!(&self.initial_caps_exceptions);
        Ok(out)
    }
}

fn check_exception(token: &str) -> Result<(), CmdError> {
    if one_word(token) { Ok(()) } else { Err(CmdError::Params("Enter one word or abbreviation of at most 255 characters.".into())) }
}

pub(super) fn autocorrect_options(s: &mut Session, args: &Value) -> CmdResult {
    s.prefs.autocorrect.update(args)
}

pub fn lenient_autocorrect<'de, D: serde::Deserializer<'de>>(de: D) -> Result<AutoCorrectPrefs, D::Error> {
    let raw = Value::deserialize(de)?;
    let options = AutoCorrectPrefs::deserialize(raw).unwrap_or_else(|_| AutoCorrectPrefs::default());
    Ok(options.cleaned())
}

const PENDING: u64 = u64::MAX;
#[derive(Debug, Clone)]
pub(super) struct PronounCap {
    location: Pos,
    caret: usize,
    depth: u64,
    backspaced: bool,
}

#[derive(Debug, Clone)]
pub struct AutoCap {
    pub(crate) depth: u64,
    pub(super) story: StoryRef,
    pub(super) path: Path,
    pub(super) start: usize,
    pub(super) prev: String,
    pub(super) two_caps: Option<String>,
    pub(super) pronoun: Option<PronounCap>,
    pub(super) backspaced: bool,
}

impl AutoCap {
    pub(crate) fn commit_depth(&mut self, depth: u64) {
        if let Some(entry) = &mut self.pronoun
            && entry.depth == PENDING
        {
            entry.depth = depth
        }
        if self.depth == PENDING {
            self.depth = depth
        }
    }
    pub(crate) fn clear_uncommitted(state: &mut Option<Self>) {
        if state.take_if(|item| item.depth == PENDING).is_none()
            && let Some(item) = state
        {
            item.pronoun.take_if(|entry| entry.depth == PENDING);
        }
    }
    pub(super) fn record_pronoun(state: &mut Option<Self>, story: StoryRef, path: Path, start: usize, caret: usize) {
        let location = Pos::new(story, path, start);
        if state.as_ref().is_none_or(|item| item.two_caps.is_none() && item.prev.is_empty()) {
            *state = Some(Self {
                story,
                path: location.path.clone(),
                start,
                depth: PENDING,
                prev: String::new(),
                pronoun: None,
                two_caps: None,
                backspaced: false,
            });
        }
        if let Some(item) = state {
            item.pronoun = Some(PronounCap { location, caret, depth: PENDING, backspaced: false })
        }
    }
    pub(super) fn take_backspaced_pronoun(state: &mut Option<Self>, english: bool, word: &str, cursor: &Pos, start: usize) -> bool {
        let Some(entry) = state.as_mut().and_then(|item| item.pronoun.take()) else { return false };
        state.take_if(|item| item.is_empty());
        let pos = entry.location;
        english && entry.backspaced && word == "i" && pos.off == start && pos.story == cursor.story && pos.path == cursor.path
    }
    pub(crate) fn pronoun_before_separator(&self, start: &Pos, end: &Pos, undo_steps: u64) -> Option<Pos> {
        let entry = self.pronoun.as_ref()?;
        let pos = &entry.location;
        if entry.backspaced
            || pos.story != end.story
            || pos.path != end.path
            || start.off.checked_sub(1) != Some(pos.off)
            || undo_steps.checked_sub(1) != Some(entry.depth)
        {
            return None;
        }
        Some(pos.clone())
    }
    pub(crate) fn drop_stale_pronoun(&mut self, selection: &Selection) {
        let at = &selection.drag.end;
        self.pronoun.take_if(|entry| {
            let same = selection.is_collapsed() && entry.caret == at.off && entry.location.story == at.story && entry.location.path == at.path;
            !entry.backspaced && !same
        });
    }
    pub(crate) fn note_backspace(&mut self, a: &Pos, b: &Pos) {
        let erased = |story, path: &Path, off| story == b.story && path == &b.path && (a.off..b.off).contains(&off);
        self.backspaced |= erased(self.story, &self.path, self.start);
        if let Some(entry) = &mut self.pronoun {
            let pos = &entry.location;
            entry.backspaced |= erased(pos.story, &pos.path, pos.off);
        }
    }
    pub(crate) fn is_empty(&self) -> bool {
        match (&self.pronoun, &self.two_caps) {
            (None, None) => self.prev.is_empty(),
            _ => false,
        }
    }
    pub(crate) fn add_exceptions(self, options: &mut AutoCorrectPrefs) {
        if options.auto_add_initial_caps
            && let Some(initials) = self.two_caps
        {
            options.keep_initials(&initials)
        }
        if options.auto_add_first_letter {
            options.add_exception(self.prev)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_builtin_key_has_one_exact_match() {
        let options = AutoCorrectPrefs::default();
        assert!(AUTOCORRECT.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for &(key, value) in AUTOCORRECT {
            assert_eq!(options.replacement(key).as_deref(), Some(value), "{key}")
        }
    }
    #[test]
    fn custom_rule_precedence_and_empty_substitution_survive_serialization() {
        let mut options = AutoCorrectPrefs::default();
        options.update(&json!({"add":{"from":"teh","to":""}})).unwrap();
        let copy: AutoCorrectPrefs = serde_json::from_value(json!(options)).unwrap();
        assert_eq!(copy.replacement("teh"), Some(String::new()));
        assert!(copy.replacement("Teh").is_none());
        assert_eq!(copy.replacement("Adn").as_deref(), Some("And"));
        assert!(copy.replacement_in("Adn", false).is_none());
    }
}
