use super::*;
use quick_xml::{
    NsReader, XmlVersion,
    events::{BytesStart, Event},
    name::ResolveResult,
};
use std::{borrow::Cow, collections::BTreeMap};

struct Attrs<'a>(BTreeMap<String, Cow<'a, str>>);

impl<'a> Attrs<'a> {
    fn from_tag(tag: &'a BytesStart<'_>) -> Result<Self, Error> {
        let mut values = BTreeMap::new();
        for (i, pair) in tag.attributes().enumerate() {
            if i >= 64 {
                return Err(damaged("attribute count"));
            }
            let pair = pair.map_err(|_| damaged("XML attribute"))?;
            let key = pair.key.as_ref();
            let value = pair.normalized_value(XmlVersion::Implicit1_0).map_err(|_| damaged(key))?;
            values.insert(key.to_owned(), value);
        }
        Ok(Self(values))
    }
    fn get(&self, k: &str) -> Result<&str, Error> {
        self.0.get(k).map(AsRef::as_ref).ok_or_else(|| damaged(k))
    }
    fn number(&self, k: &str) -> Result<u32, Error> {
        self.get(k)?.parse().map_err(|_| damaged(k))
    }
    fn binary(&self, k: &str) -> Result<Vec<u8>, Error> {
        let s = self.get(k)?;
        let compact = if s.bytes().any(|b| b.is_ascii_whitespace()) {
            Cow::Owned(s.bytes().filter(|b| !b.is_ascii_whitespace()).collect())
        } else {
            Cow::Borrowed(s.as_bytes())
        };
        if compact.len() > SALT_LIMIT.div_ceil(3) * 4 {
            return Err(damaged(k));
        }
        STANDARD.decode(compact.as_ref()).map_err(|_| damaged(k))
    }
    fn params(&self) -> Result<Params, Error> {
        let cipher = self.get("cipherAlgorithm")?;
        if !cipher.eq_ignore_ascii_case("AES") {
            return Err(Error::Unsupported(cipher.into()));
        }
        let mode = self.get("cipherChaining")?;
        if mode != "ChainingModeCBC" {
            return Err(Error::Unsupported(format!("{mode} chaining")));
        }
        let name = self.get("hashAlgorithm")?;
        let hash = match name.to_ascii_uppercase().as_str() {
            "SHA1" | "SHA-1" => Hash::Sha1,
            "SHA256" | "SHA-256" => Hash::Sha256,
            "SHA384" | "SHA-384" => Hash::Sha384,
            "SHA512" | "SHA-512" => Hash::Sha512,
            _ => return Err(Error::Unsupported(format!("{name} hash"))),
        };
        if self.number("blockSize")? != 16 {
            return Err(damaged("blockSize"));
        }
        if self.number("hashSize")? as usize != hash.size() {
            return Err(damaged("hashSize"));
        }
        let bits = self.number("keyBits")?;
        if !matches!(bits, 128 | 192 | 256) {
            return Err(damaged("keyBits"));
        }
        let salt = self.binary("saltValue")?;
        if salt.len() != self.number("saltSize")? as usize {
            return Err(damaged("saltSize"));
        }
        let p = Params { hash, key_bytes: (bits / 8) as usize, salt };
        p.validate()?;
        Ok(p)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Node {
    Root,
    Keys,
    Password,
    Skip,
}
#[derive(Default)]
struct Fields {
    data: Option<Params>,
    integrity: Option<(Vec<u8>, Vec<u8>)>,
    password: Option<PasswordKey>,
    other: Option<String>,
    seen_keys: bool,
}
impl Fields {
    fn element(&mut self, parent: Option<Node>, ns: &str, name: &str, attrs: &Attrs<'_>) -> Result<Node, Error> {
        let enc = ns == ENCRYPTION;
        match (parent, name) {
            (None, "encryption") if enc => Ok(Node::Root),
            (None, _) => Err(damaged("root element")),
            (Some(Node::Root), "keyData") if enc => {
                if self.data.is_some() {
                    return Err(damaged("duplicate keyData"));
                }
                self.data = Some(attrs.params()?);
                Ok(Node::Skip)
            }
            (Some(Node::Root), "dataIntegrity") if enc => {
                if self.integrity.is_some() {
                    return Err(damaged("duplicate dataIntegrity"));
                }
                self.integrity = Some((attrs.binary("encryptedHmacKey")?, attrs.binary("encryptedHmacValue")?));
                Ok(Node::Skip)
            }
            (Some(Node::Root), "keyEncryptors") if enc => {
                if self.seen_keys {
                    return Err(damaged("duplicate keyEncryptors"));
                }
                self.seen_keys = true;
                Ok(Node::Keys)
            }
            (Some(Node::Keys), "keyEncryptor") if enc => match attrs.get("uri")? {
                PASSWORD => Ok(Node::Password),
                uri => {
                    self.other = Some(if uri == CERTIFICATE { "certificate".into() } else { uri.to_owned() });
                    Ok(Node::Skip)
                }
            },
            (Some(Node::Password), "encryptedKey") if ns == PASSWORD => {
                if self.password.is_none() {
                    self.password = Some(PasswordKey {
                        params: attrs.params()?,
                        spin_count: attrs.number("spinCount")?,
                        verifier_input: attrs.binary("encryptedVerifierHashInput")?,
                        verifier_hash: attrs.binary("encryptedVerifierHashValue")?,
                        key_value: attrs.binary("encryptedKeyValue")?,
                    });
                }
                Ok(Node::Skip)
            }
            _ => Ok(Node::Skip),
        }
    }
}

pub(crate) fn parse(input: &[u8]) -> Result<Descriptor, Error> {
    if input.len() > 1 << 20 {
        return Err(Error::TooLarge("EncryptionInfo".into()));
    }
    if !input.starts_with(&HEADER) {
        return Err(damaged("EncryptionInfo header"));
    }
    let mut xml = NsReader::from_reader(&input[HEADER.len()..]);
    let mut stack = Vec::new();
    let mut finished = false;
    let mut fields = Fields::default();
    loop {
        let (resolved, event) = xml.read_resolved_event().map_err(|_| damaged("XML"))?;
        let ns = match resolved {
            ResolveResult::Bound(s) => s.into_inner(),
            ResolveResult::Unbound => "",
            ResolveResult::Unknown(_) => return Err(damaged("namespace")),
        };
        match event {
            Event::Start(ref tag) | Event::Empty(ref tag) => {
                if finished || stack.len() >= 64 {
                    return Err(damaged("XML nesting"));
                }
                let attrs = Attrs::from_tag(tag)?;
                let node = fields.element(stack.last().copied(), ns, tag.local_name().as_ref(), &attrs)?;
                if matches!(event, Event::Start(_)) {
                    stack.push(node);
                } else if stack.is_empty() {
                    finished = true;
                }
            }
            Event::End(_) => {
                stack.pop().ok_or_else(|| damaged("unexpected closing element"))?;
                finished = stack.is_empty();
            }
            Event::Eof => break,
            Event::DocType(_) | Event::GeneralRef(_) => return Err(damaged("XML declaration or entity")),
            Event::Text(text) if !text.as_ref().bytes().all(|b| b.is_ascii_whitespace()) => return Err(damaged("unexpected text")),
            Event::CData(_) => return Err(damaged("CDATA")),
            _ => {}
        }
    }
    if !finished || !stack.is_empty() {
        return Err(damaged("incomplete XML"));
    }
    let password = fields.password.ok_or_else(|| fields.other.map_or_else(|| damaged("password key encryptor"), Error::Unsupported))?;
    let (hmac_key, hmac_value) = fields.integrity.ok_or_else(|| damaged("dataIntegrity"))?;
    let info = Descriptor { data: fields.data.ok_or_else(|| damaged("keyData"))?, password, hmac_key, hmac_value };
    info.validate()?;
    Ok(info)
}
