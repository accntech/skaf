//! Address policy and target extraction for Word hyperlinks.

use std::borrow::Cow;

fn external_scheme(candidate: &[u8]) -> bool {
    [b"http".as_slice(), b"https", b"mailto"].into_iter().any(|scheme| candidate.eq_ignore_ascii_case(scheme))
}

pub fn is_web_or_mail_link(address: &str) -> bool {
    let Some((protocol, destination)) = address.split_once(':') else { return false };
    external_scheme(protocol.as_bytes()) && destination.chars().all(|ch| !ch.is_control())
}

pub fn is_safe_href(address: &str) -> bool {
    // Match the exporter when it removes ASCII controls. Non-ASCII controls
    // and invalid XML scalar values are refused anywhere in the reference.
    if !address.is_ascii() && address.chars().any(|ch| matches!(ch, '\u{80}'..='\u{9f}' | '\u{fffe}' | '\u{ffff}')) {
        return false;
    }
    let mut significant = address.bytes().filter(|&byte| byte > 32 && byte != 127);
    let Some(initial) = significant.next() else { return false };
    if is_separator(initial) {
        return significant.next().is_none_or(|byte| !is_separator(byte));
    }
    if !initial.is_ascii_alphabetic() {
        return true;
    }
    let mut prefix = [0u8; 6];
    prefix[0] = initial;
    for (suffix, byte) in significant.enumerate() {
        let length = suffix + 1;
        if byte == b':' {
            return prefix.get(..length).is_some_and(external_scheme);
        }
        if !byte.is_ascii_alphanumeric() && !matches!(byte, b'.' | b'+' | b'-') {
            break;
        }
        if let Some(slot) = prefix.get_mut(length) {
            *slot = byte;
        }
    }
    true
}

fn is_separator(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}

struct Argument<'a> {
    source: &'a str,
    quoted: bool,
}

impl<'a> Argument<'a> {
    fn text(self) -> Cow<'a, str> {
        if !self.quoted || !self.source.contains('\\') {
            return Cow::Borrowed(self.source);
        }
        let mut output = String::with_capacity(self.source.len());
        let mut chars = self.source.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => output.extend(chars.next()),
                ch => output.push(ch),
            }
        }
        Cow::Owned(output)
    }
}

struct Arguments<'a>(&'a str);

impl<'a> Iterator for Arguments<'a> {
    type Item = Argument<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let input = self.0.trim_start();
        if input.is_empty() {
            return None;
        }
        if let Some(inside) = input.strip_prefix('"') {
            let mut previous_escape = false;
            for (index, byte) in inside.bytes().enumerate() {
                match (previous_escape, byte) {
                    (false, b'"') => {
                        self.0 = &inside[index + 1..];
                        return Some(Argument { source: &inside[..index], quoted: true });
                    }
                    (false, b'\\') => previous_escape = true,
                    _ => previous_escape = false,
                }
            }
            self.0 = "";
            Some(Argument { source: inside, quoted: true })
        } else {
            let end = input.find(|ch: char| ch == '"' || ch.is_whitespace()).unwrap_or(input.len());
            self.0 = &input[end..];
            Some(Argument { source: &input[..end], quoted: false })
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Slot {
    #[default]
    Destination,
    Bookmark,
    Ignored,
}

pub fn hyperlink_target(instruction: &str) -> Option<String> {
    let (keyword, arguments) = instruction.trim_start().split_at_checked("HYPERLINK".len())?;
    if !keyword.eq_ignore_ascii_case("HYPERLINK") || arguments.starts_with(|ch: char| ch != '"' && !ch.is_whitespace()) {
        return None;
    }
    let mut next = Slot::Destination;
    let mut destination = None;
    let mut bookmark = None;
    for argument in Arguments(arguments) {
        if !argument.quoted
            && let Some(switch) = argument.source.strip_prefix('\\')
        {
            next = match switch {
                "l" | "L" => Slot::Bookmark,
                "o" | "O" | "t" | "T" | "*" | "@" | "#" => Slot::Ignored,
                _ => Slot::Destination,
            };
            continue;
        }
        match std::mem::take(&mut next) {
            Slot::Destination if destination.is_none() => destination = Some(argument.text()),
            Slot::Bookmark => bookmark = Some(argument.text()),
            _ => (),
        }
    }

    let address = destination.as_deref().unwrap_or("").trim();
    let anchor = bookmark.as_deref().unwrap_or("").trim().trim_start_matches('#');
    if anchor.is_empty() {
        return (!address.is_empty()).then(|| address.to_owned());
    }

    let base = address.split('#').next().unwrap_or("");
    let mut target = String::with_capacity(base.len() + 1 + anchor.len());
    target.push_str(base);
    target.push('#');
    target.push_str(anchor);
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_and_web_actions_require_an_explicit_unambiguous_scheme() {
        for good in ["HtTp:example", "https://docs.example/guide?a=1#top", "MAILTO:someone@example.org"] {
            assert!(is_web_or_mail_link(good), "{good}");
        }
        for other in [
            "file:/tmp/test",
            "C:\\Report",
            "ms-msdt:/id",
            "javascript:test",
            "/local",
            "docs.example",
            "#top",
            "",
            " https://example.org",
            "htt\0ps://example.org",
            "mailto:user@example.org\r\nX-Test: no",
        ] {
            assert!(!is_web_or_mail_link(other), "{other:?}");
        }
    }

    #[test]
    fn exported_links_accept_relative_references_with_colons_after_a_separator() {
        for address in [
            "https://example.org",
            "mailto:person@example.org",
            "../index",
            "#there",
            "?query",
            "notes.html",
            "docs/foo:bar",
            "dir/file.html#top",
            "other.html",
        ] {
            assert!(is_safe_href(address), "{address}");
        }
        for address in [
            "javascript:test",
            "JaVaScRiPt:test",
            "java\nscript:test",
            "\t javascript:test",
            "java\0script:test",
            "vbscript:test",
            "file:/test",
            "data:text/plain,hello",
            "ms-msdt:/id",
            "mailtoX:user",
            "//remote/f",
            r"\\remote\f",
            r"/\remote\f",
            " //remote/f",
            "/ \t\\remote/f",
            "file\u{85}:/test",
            "java\u{9f}script:test",
            "/\u{fffe}/remote/file",
            "",
            " \t ",
        ] {
            assert!(!is_safe_href(address), "{address:?}");
        }
    }

    #[test]
    fn extraction_combines_the_first_address_and_last_bookmark() {
        for (arguments, target) in [
            (r#" "https://example.net/path" \l title"#, "https://example.net/path#title"),
            (r#" \l " _Toc1 " \l"#, "#_Toc1"),
            (r##" "" \l "#part" \m"##, "#part"),
            (r#" "https://example.net/p#old" \l "new" \o "read this""#, "https://example.net/p#new"),
            (r#" \o "Help text" \t "_blank" "https://example.net/a b""#, "https://example.net/a b"),
            (r#" "https://example.net" \l \o "tip""#, "https://example.net"),
            (r#" \n https://example.net/"#, "https://example.net/"),
            (r#" \l "part" \* MERGEFORMAT"#, "#part"),
            (r#""C:\\Docs\\My file.docx""#, r"C:\Docs\My file.docx"),
            (r#" "say \"hi\" \* \latest" extra"#, r#"say "hi" * latest"#),
            (r#" " http://example.net "#, "http://example.net"),
            ("\t\"http://example.net\"", "http://example.net"),
        ] {
            assert_eq!(hyperlink_target(&format!("  HyperLink{arguments}")).as_deref(), Some(target), "{arguments}");
        }
        for instruction in
            ["", "HYPERLINK", r#"HYPERLINK "" \o "Tip""#, "HYPERLINKS test", "HYPERLINKX a", "HYPERLINK\\l test", "PAGEREF _Toc1 \\h", "ab日本語"]
        {
            assert_eq!(hyperlink_target(instruction), None, "{instruction}");
        }
        let large_tip = format!(r#"HYPERLINK \o "{}" #result"#, "x".repeat(100_000));
        assert_eq!(hyperlink_target(&large_tip).as_deref(), Some("#result"));
    }
}
