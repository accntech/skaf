use std::fmt;

const COMMAND: u8 = 1;
const CONTROL: u8 = 2;
const ALT: u8 = 4;
const SHIFT: u8 = 8;
const MAX_CHORD: usize = 72;
pub(super) const MAX_BINDING: usize = 128;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Key {
    Symbol(char),
    Function(u8),
    Named(&'static str),
}

impl Key {
    fn read(text: &str) -> Option<Self> {
        let mut chars = text.chars();
        let first = chars.next()?;
        if chars.next().is_none() && (first.is_ascii_alphanumeric() || "-=+[]\\;'`,./:|?!{}".contains(first)) {
            return Some(Self::Symbol(first.to_ascii_uppercase()));
        }
        let lower = text.to_ascii_lowercase();
        if let Some(index) = lower.strip_prefix('f').and_then(|tail| tail.parse::<u8>().ok())
            && (1..=35).contains(&index)
            && lower.len() == if index < 10 { 2 } else { 3 }
        {
            return Some(Self::Function(index));
        }
        if let Some(digit) = lower.strip_prefix("num").filter(|x| x.len() == 1).and_then(|x| x.chars().next())
            && digit.is_ascii_digit()
        {
            return Some(Self::Symbol(digit));
        }
        let key = match lower.as_str() {
            "arrowdown" | "down" | "↓" => "Down",
            "arrowleft" | "left" | "←" => "Left",
            "arrowright" | "right" | "→" => "Right",
            "arrowup" | "up" | "↑" => "Up",
            "backspace" | "⌫" => "Backspace",
            "del" | "delete" | "⌦" => "Delete",
            "end" => "End",
            "enter" | "return" | "⏎" | "↩" => "Enter",
            "esc" | "escape" | "⎋" => "Escape",
            "home" => "Home",
            "insert" | "ins" => "Insert",
            "intlbackslash" => "IntlBackslash",
            "menu" => "Menu",
            "pagedown" | "page down" | "pgdn" => "PageDown",
            "pageup" | "page up" | "pgup" => "PageUp",
            "space" | "spacebar" => "Space",
            "tab" | "⇥" => "Tab",
            "apostrophe" | "quote" => "'",
            "backslash" => "\\",
            "backquote" | "backtick" | "grave" => "`",
            "closebracket" => "]",
            "closecurlybracket" => "}",
            "colon" => ":",
            "comma" => ",",
            "equal" | "equals" => "=",
            "exclamationmark" => "!",
            "minus" | "−" => "-",
            "openbracket" => "[",
            "opencurlybracket" => "{",
            "period" => ".",
            "pipe" => "|",
            "plus" => "+",
            "questionmark" => "?",
            "semicolon" => ";",
            "slash" => "/",
            _ => return None,
        };
        Some(if key.len() == 1 { Self::Symbol(key.as_bytes()[0] as char) } else { Self::Named(key) })
    }
}

fn modifier(word: &str) -> Option<u8> {
    let names: &[(u8, &[&str])] = &[
        (COMMAND, &["cmd", "command", "meta", "super", "mod"]),
        (CONTROL, &["ctrl", "control", "ctl"]),
        (ALT, &["alt", "opt", "option"]),
        (SHIFT, &["shift"]),
    ];
    names.iter().find_map(|(bit, aliases)| aliases.iter().any(|alias| word.eq_ignore_ascii_case(alias)).then_some(*bit))
}

fn glyph(text: &str) -> Option<(u8, usize)> {
    let symbol = text.chars().next()?;
    let bit = match symbol {
        '⌘' => COMMAND,
        '⌃' => CONTROL,
        '⌥' => ALT,
        '⇧' => SHIFT,
        _ => return None,
    };
    Some((bit, symbol.len_utf8()))
}

fn following_key(raw: &str) -> Result<&str, InvalidShortcut> {
    let key = raw.trim_start();
    if key != raw {
        // A glyph starts a new modifier word across whitespace only with its own delimiter.
        if key == "+" || glyph(key).is_some_and(|(_, n)| !key[n..].starts_with('+') || key.len() == n + 1) {
            return Err(InvalidShortcut);
        }
    }
    Ok(key)
}

/// A single key and the modifiers held with it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct Chord {
    modifiers: u8,
    key: Key,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct InvalidShortcut;

impl Chord {
    pub(crate) fn parse(text: &str) -> Result<Self, InvalidShortcut> {
        if text.len() > MAX_CHORD {
            return Err(InvalidShortcut);
        }
        let mut rest = text.trim();
        let mut modifiers = 0;
        loop {
            if let Some((bit, len)) = glyph(rest) {
                if modifiers & bit != 0 {
                    return Err(InvalidShortcut);
                }
                modifiers |= bit;
                let tail = &rest[len..];
                if tail == "+" {
                    rest = tail;
                    break;
                }
                if tail.trim_start().starts_with('+') && !tail.starts_with('+') {
                    return Err(InvalidShortcut);
                }
                rest = following_key(tail.strip_prefix('+').unwrap_or(tail))?;
                continue;
            }
            if let Some((word, tail)) = rest.split_once('+')
                && let Some(bit) = modifier(word.trim())
            {
                if modifiers & bit != 0 {
                    return Err(InvalidShortcut);
                }
                modifiers |= bit;
                rest = following_key(tail)?;
                continue;
            }
            break;
        }
        let key = Key::read(rest).ok_or(InvalidShortcut)?;
        Ok(Self { modifiers, key })
    }

    pub(crate) fn portable(self) -> String {
        self.to_string()
    }

    pub(super) fn effective(self, mac: bool) -> Self {
        if mac || self.modifiers & CONTROL == 0 { self } else { Self { modifiers: self.modifiers & !CONTROL | COMMAND, ..self } }
    }

    pub(super) fn holdable(self) -> bool {
        self.modifiers & !SHIFT == 0 && (matches!(self.key, Key::Symbol(ch) if ch != '`') || self.key == Key::Named("IntlBackslash"))
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (bit, label) in [(COMMAND, "Cmd+"), (CONTROL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+")] {
            if self.modifiers & bit != 0 {
                f.write_str(label)?;
            }
        }
        match self.key {
            Key::Symbol(ch) => write!(f, "{ch}"),
            Key::Function(index) => write!(f, "F{index}"),
            Key::Named(name) => f.write_str(name),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Press {
    Once,
    Twice,
    Hold,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Binding {
    pub(crate) chord: Chord,
    pub(super) press: Press,
    pub(super) scope: Option<String>,
}

impl Binding {
    pub(crate) fn parse(text: &str) -> Result<Self, InvalidShortcut> {
        if text.len() > MAX_BINDING {
            return Err(InvalidShortcut);
        }
        if let Ok(binding) = Self::trigger(text) {
            return Ok(binding);
        }
        let (scope, shortcut) = text.split_once(": ").ok_or(InvalidShortcut)?;
        let scope = scope.trim();
        if scope.is_empty() || scope.len() > 64 || scope.contains(':') {
            return Err(InvalidShortcut);
        }
        let mut binding = Self::trigger(shortcut)?;
        if scope != "Application" {
            binding.scope = Some(scope.to_owned());
        }
        Ok(binding)
    }

    fn trigger(text: &str) -> Result<Self, InvalidShortcut> {
        if text.len() > MAX_CHORD {
            return Err(InvalidShortcut);
        }
        let text = text.trim();
        let mut words = text.splitn(2, char::is_whitespace);
        let first = words.next().ok_or(InvalidShortcut)?;
        let rest = words.next().map(str::trim_start);
        let (chord, press) = if let Some(held) = text.strip_prefix("Hold ") {
            (Chord::parse(held)?, Press::Hold)
        } else if let Ok(chord) = Chord::parse(text) {
            (chord, Press::Once)
        } else {
            let left = Chord::parse(first)?;
            let right = Chord::parse(rest.ok_or(InvalidShortcut)?)?;
            if left != right {
                return Err(InvalidShortcut);
            }
            (left, Press::Twice)
        };
        Ok(Self { chord, press, scope: None })
    }

    pub(crate) fn text(&self) -> String {
        let mut output = self.scope.as_deref().map_or_else(String::new, |scope| format!("{scope}: "));
        let ch = self.chord.portable();
        if self.press == Press::Hold {
            output.push_str("Hold ");
        }
        output.push_str(&ch);
        if self.press == Press::Twice {
            output.push(' ');
            output.push_str(&ch);
        }
        output
    }

    pub(super) fn matches(&self, other: &Self, mac: bool) -> bool {
        self.press == other.press && self.scope == other.scope && self.chord.effective(mac) == other.chord.effective(mac)
    }
}
