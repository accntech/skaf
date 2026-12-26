use std::borrow::Cow;

pub(crate) fn spelling(value: &str) -> String {
    value.trim_start_matches(['/', '\\']).replace('\\', "/")
}
pub(crate) fn lookup_key(name: &str) -> Cow<'_, str> {
    let relative = name.trim_start_matches(['/', '\\']);
    if !relative.bytes().any(|b| b == b'\\' || b.is_ascii_uppercase()) {
        return Cow::Borrowed(relative);
    }
    let mut key = spelling(relative);
    key.make_ascii_lowercase();
    Cow::Owned(key)
}

pub fn normalize(name: &str) -> String {
    lookup_key(name).into_owned()
}
pub fn split_dir(part: &str) -> (&str, &str) {
    let name = part.trim_start_matches('/');
    name.rsplit_once('/').unwrap_or(("", name))
}
pub fn dir_of(part: &str) -> &str {
    split_dir(part).0
}
pub fn file_of(part: &str) -> &str {
    split_dir(part).1
}
pub fn rels_path(part: &str) -> String {
    let (parent, file) = split_dir(part);
    if parent.is_empty() { format!("_rels/{file}.rels") } else { format!("{parent}/_rels/{file}.rels") }
}
pub fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] == b'%'
            && let Some(pair) = bytes[cursor + 1..].first_chunk::<2>()
            && let (Some(a), Some(b)) = ((pair[0] as char).to_digit(16), (pair[1] as char).to_digit(16))
        {
            decoded.push((16 * a + b) as u8);
            cursor += 3;
        } else {
            decoded.push(bytes[cursor]);
            cursor += 1;
        }
    }
    match String::from_utf8(decoded) {
        Ok(text) => text,
        Err(bad) => String::from_utf8_lossy(bad.as_bytes()).into_owned(),
    }
}
pub fn resolve(dir: &str, target: &str) -> String {
    let path = target.split('#').next().unwrap_or_default();
    let mut segments = Vec::new();
    let base = if path.starts_with(['/', '\\']) { "" } else { dir };
    for part in base.split(['/', '\\']).chain(path.split(['/', '\\'])) {
        match part {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            _ => segments.push(part),
        }
    }
    segments.join("/")
}
pub fn relative(from: &str, to: &str) -> String {
    let mut origin = dir_of(from).split('/').filter(|s| !s.is_empty()).peekable();
    let mut target = to.split('/').filter(|s| !s.is_empty());
    let leaf = target.next_back();
    let mut dest = target.peekable();
    while origin.peek().is_some() && origin.peek() == dest.peek() {
        origin.next();
        dest.next();
    }
    origin.map(|_| "..").chain(dest).chain(leaf).collect::<Vec<_>>().join("/")
}
