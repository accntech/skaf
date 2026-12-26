//! Archive-local Content-ID and Content-Location resolution.

use std::borrow::Cow;
use std::collections::HashMap;

use super::mime::Part;
use super::transfer::hex_pair;

const MAX_REFERENCE: usize = 256 * 1024;

pub(super) struct Resources<'a> {
    ids: HashMap<&'a str, usize>,
    locations: HashMap<String, usize>,
}

impl<'a> Resources<'a> {
    pub(super) fn new(parts: &'a [Part<'_>]) -> Self {
        let mut resources = Self { ids: HashMap::new(), locations: HashMap::new() };
        for (index, part) in parts.iter().enumerate() {
            if let Some(id) = nonempty(part.headers.id.as_deref()) {
                resources.ids.entry(id).or_insert(index);
            }
            if let Some(location) = nonempty(part.headers.location.as_deref()) {
                resources.locations.entry(location_key(location).into_owned()).or_insert(index);
            }
        }
        resources
    }

    pub(super) fn find(&self, source: &str, base: &str) -> Option<usize> {
        let source = source.trim();
        if source.is_empty() || source.len() > MAX_REFERENCE {
            return None;
        }
        if source.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("cid:")) {
            let id = source[4..].trim();
            if id.is_empty() {
                return None;
            }
            let escaped = decode_id(id);
            return escaped.as_deref().and_then(|decoded| self.ids.get(decoded)).or_else(|| self.ids.get(id)).copied();
        }
        if let Some(&index) = self.locations.get(location_key(source).as_ref()) {
            return Some(index);
        }
        let resolved = resolve(base, source);
        self.locations.get(location_key(&resolved).as_ref()).copied()
    }
}

fn nonempty(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

/// A Content-ID URL uses percent escapes, never form encoding. Do one pass so
/// an escaped literal percent cannot turn into a second decoded escape.
fn decode_id(input: &str) -> Option<String> {
    if !input.as_bytes().contains(&b'%') {
        return None;
    }
    let mut output = Vec::with_capacity(input.len());
    let mut rest = input.as_bytes();
    while !rest.is_empty() {
        match rest {
            [b'%', a, b, tail @ ..] if hex_pair(*a, *b).is_some() => {
                output.push(hex_pair(*a, *b)?);
                rest = tail;
            }
            [head, tail @ ..] => {
                output.push(*head);
                rest = tail;
            }
            [] => break,
        }
    }
    String::from_utf8(output).ok()
}

fn lowercase(value: &str) -> Cow<'_, str> {
    if value.bytes().any(|b| b.is_ascii_uppercase()) { Cow::Owned(value.to_ascii_lowercase()) } else { Cow::Borrowed(value) }
}

/// Preserve HTTP path, user info, explicit ports, queries, and escape spelling.
/// File-like names use the case-insensitive convention of older MHTML writers.
fn location_key(value: &str) -> Cow<'_, str> {
    let Some((scheme, rest)) = value.split_once("://") else { return lowercase(value) };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return lowercase(value);
    }
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let (user, host) = authority.rsplit_once('@').map_or(("", authority), |(user, host)| (&authority[..user.len() + 1], host));
    let scheme = lowercase(scheme);
    let host = lowercase(host);
    if matches!(scheme, Cow::Borrowed(_)) && matches!(host, Cow::Borrowed(_)) {
        Cow::Borrowed(value)
    } else {
        Cow::Owned(format!("{scheme}://{user}{host}{tail}"))
    }
}

#[derive(Clone, Copy)]
struct Reference<'a> {
    // Borrow delimiters too, so empty hosts and empty queries round-trip.
    scheme: &'a str,
    authority: &'a str,
    path: &'a str,
    query: &'a str,
}

impl<'a> Reference<'a> {
    fn parse(source: &'a str) -> Self {
        let value = source.split('#').next().unwrap_or_default();
        let (url, query) = value.split_at(value.find('?').unwrap_or(value.len()));
        let prefix = url
            .find(':')
            .filter(|&end| {
                let volume = end == 1 && url[end + 1..].starts_with(['/', '\\']);
                !volume && valid_scheme(&url[..end])
            })
            .map_or(0, |end| end + 1);
        let (scheme, rest) = url.split_at(prefix);
        let length = rest.strip_prefix("//").map_or(0, |host| host.find(['/', '\\']).unwrap_or(host.len()) + 2);
        let (authority, path) = rest.split_at(length);
        Self { scheme, authority, path, query }
    }

    fn write(&self, path: &str) -> String {
        [self.scheme, self.authority, path, self.query].concat()
    }
}

fn valid_scheme(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

pub(super) fn resolve(base: &str, source: &str) -> String {
    let base = Reference::parse(base.trim());
    let mut target = Reference::parse(source.trim());
    if !target.scheme.is_empty() {
        return target.write(target.path);
    }
    target.scheme = base.scheme;
    if !target.authority.is_empty() {
        return target.write(&remove_dots(target.path));
    }
    target.authority = base.authority;
    if target.path.is_empty() {
        if target.query.is_empty() {
            target.query = base.query;
        }
        return target.write(base.path);
    }
    if target.path.starts_with('/') {
        return target.write(&remove_dots(target.path));
    }

    let folder = if base.path.is_empty() && !base.authority.is_empty() {
        "/"
    } else {
        let separators = if base.scheme.is_empty() && base.authority.is_empty() { &['/', '\\'][..] } else { &['/'][..] };
        base.path.rfind(separators).map_or("", |last| &base.path[..=last])
    };
    let mut merged = String::with_capacity(folder.len() + target.path.len());
    merged.push_str(folder);
    merged.push_str(target.path);
    target.write(&remove_dots(&merged))
}

fn remove_dots(path: &str) -> Cow<'_, str> {
    if !path.split('/').any(|segment| matches!(segment, "." | "..")) {
        return Cow::Borrowed(path);
    }
    let rooted = path.starts_with('/');
    let parts = path.strip_prefix('/').unwrap_or(path);
    let mut segments = Vec::new();
    let mut input = parts.split('/').peekable();
    while let Some(part) = input.next() {
        match part {
            "." => {}
            ".." if segments.last().is_some_and(|&parent| parent != "..") => {
                segments.pop();
            }
            ".." if rooted => {}
            _ => segments.push(part),
        }
        if matches!(part, "." | "..") && input.peek().is_none() && !segments.is_empty() {
            segments.push("");
        }
    }
    let mut result = String::with_capacity(path.len());
    if rooted {
        result.push('/');
    }
    for (i, segment) in segments.iter().enumerate() {
        if i != 0 {
            result.push('/');
        }
        result.push_str(segment);
    }
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mht::mime::Archive;

    #[test]
    fn resource_lookups_preserve_http_path_spelling_and_first_entry_precedence() {
        let archive = Archive::parse(b"Content-Type: multipart/related; boundary=b\n\n--b\nContent-ID: <cid+logo@here>\nContent-Location: HTTPS://Example.test:80/assets/Logo.PNG?x=Y\n\nfirst\n--b\nContent-Location: https://example.test:80/assets/logo.png?x=Y\n\nsecond\n--b\nContent-Location: Relative.PNG\n\nthird\n--b--\n");
        let index = Resources::new(&archive.leaves);
        let base = "https://EXAMPLE.TEST:80/report/toc.html?target=/x/y/z";
        for (source, expected) in [
            ("../assets/Logo.PNG?x=Y#render", Some(0)),
            ("//example.test:80/assets/logo.png?x=Y", Some(1)),
            ("https://example.test/assets/Logo.PNG?x=Y", None),
            ("CID:cid%2Blogo%40here", Some(0)),
            ("cid:cid%252Blogo%40here", None),
            ("relative.png", Some(2)),
            ("https://unavailable.test/remote.png", None),
        ] {
            assert_eq!(index.find(source, base), expected, "{source}");
        }
    }

    #[test]
    fn file_and_query_resolution_never_rewrites_the_archive_names() {
        assert_eq!(resolve("file:///C:/a/report.htm", "../picture.PNG"), "file:///C:/picture.PNG");
        assert_eq!(resolve("https://test/a/report.htm?q", "?replace"), "https://test/a/report.htm?replace");
        assert_eq!(resolve("https://test/a/report.htm", "../../../image.jpg"), "https://test/image.jpg");
        assert_eq!(resolve("https://test/a/report.htm", "a%2Fb.png"), "https://test/a/a%2Fb.png");
    }
}
