//! Standard PDF password handling through lopdf. The session keeps credentials
//! out of history and applies pending protection only while saving a PDF.
use lopdf::{
    Document, EncryptionState, EncryptionVersion, Object, Permissions,
    encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) fn tools() -> Vec<Value> {
    let doc = json!({"type":"integer","minimum":1});
    let password = json!({"type":"string","minLength":1});
    let flag = json!({"type":"boolean"});
    [
        ("doc_protect","Configure password protection for the next complete save.","protect.password",json!({
            "doc":doc,"open_password":password,"permissions_password":password,
            "printing":{"type":"string","enum":["none","low","high"]},
            "changes":{"type":"string","enum":["none","pages","fill-sign","comment-fill-sign","any-except-extract"]},
            "copy":flag,"accessibility":flag,"encrypt_metadata":flag,
            "compatibility":{"type":"string","enum":["aes-256","aes-128","rc4-128","rc4-40"]}
        })),
        ("doc_unprotect","Prepare an owner-authorized unencrypted save.","protect.remove",json!({"doc":doc})),
    ].into_iter().map(|(name,description,command,properties)|json!({
        "name":name,"description":description,"command":command,"read_only":false,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":["doc"]}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Protect {
    #[serde(rename = "doc")]
    _doc: usize,
    open_password: Option<String>,
    permissions_password: Option<String>,
    printing: Option<String>,
    changes: Option<String>,
    copy: Option<bool>,
    accessibility: Option<bool>,
    compatibility: Option<String>,
    encrypt_metadata: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unprotect {
    #[serde(rename = "doc")]
    _doc: usize,
}

#[derive(Clone)]
pub(crate) struct Opened {
    pub(crate) state: EncryptionState,
    pub(crate) owner: bool,
    file_id: Option<Object>,
}

pub(crate) enum ReaderOperation {
    Owner,
    Copy,
    Assemble,
    ExtractPages,
    Fill,
    Annotate,
}

impl Opened {
    pub(crate) fn print_limits(&self) -> Result<(bool, Option<f64>), String> {
        if self.owner {
            return Ok((false, None));
        }
        let permissions = self.state.permissions();
        if !permissions.contains(Permissions::PRINTABLE) {
            return Err("the document's security settings don't allow printing; open it with the owner password to perform this operation".into());
        }
        if !permissions.contains(Permissions::PRINTABLE_IN_HIGH_QUALITY) {
            return Ok((true, Some(150.0)));
        }
        // Vector exports preserve recoverable source text and resources.
        Ok((!permissions.contains(Permissions::COPYABLE), None))
    }

    pub(crate) fn require(&self, operation: ReaderOperation) -> Result<(), String> {
        if self.owner {
            return Ok(());
        }
        let (required, activity) = match operation {
            ReaderOperation::Owner => {
                return Err(
                    "this operation requires the authenticated permissions password".into(),
                );
            }
            ReaderOperation::Copy => (Permissions::COPYABLE, "copying text and images"),
            ReaderOperation::Assemble => (Permissions::ASSEMBLABLE, "page changes"),
            ReaderOperation::ExtractPages => (
                Permissions::ASSEMBLABLE | Permissions::COPYABLE,
                "extracting pages",
            ),
            ReaderOperation::Fill => (Permissions::FILLABLE, "filling forms"),
            ReaderOperation::Annotate => (Permissions::ANNOTABLE, "editing comments"),
        };
        if self.state.permissions().contains(required) {
            Ok(())
        } else {
            Err(format!(
                "the document's security settings don't allow {activity}; open it with the owner password to perform this operation"
            ))
        }
    }
}

pub(crate) fn opened(pdf: &Document, password: Option<&str>) -> Result<Option<Opened>, String> {
    let Some(state) = pdf.encryption_state.as_ref() else {
        return Ok(None);
    };
    let owner = if let Some(password) = password.filter(|password| !password.is_empty()) {
        // The reader retains the library's security parameters, while the
        // decrypted document deliberately omits the encryption dictionary.
        // Install those parameters into a metadata-only verification document.
        let mut verifier = Document::with_version(pdf.version.as_str());
        if let Ok(value) = pdf.trailer.get(b"ID") {
            verifier.trailer.set("ID", value.clone());
        }
        let dictionary = state
            .encode()
            .map_err(|_| "could not read password ownership details")?;
        let id = verifier.add_object(dictionary);
        verifier.trailer.set("Encrypt", id);
        verifier.authenticate_owner_password(password).is_ok()
    } else {
        false
    };
    Ok(Some(Opened {
        state: state.clone(),
        owner,
        file_id: pdf.trailer.get(b"ID").ok().cloned(),
    }))
}

pub(crate) fn protect(pdf: &Document, args: Value) -> Result<(Opened, Value), String> {
    let args: Protect = decode(args)?;
    ensure_editable(pdf)?;
    if args.open_password.is_none() && args.permissions_password.is_none() {
        return Err("provide an opening or permissions password".into());
    }
    if args.permissions_password.is_none()
        && (args.printing.is_some()
            || args.changes.is_some()
            || args.copy.is_some()
            || args.accessibility.is_some())
    {
        return Err("setting restrictions requires a permissions password".into());
    }
    let compatibility = args.compatibility.as_deref().unwrap_or("aes-256");
    if !matches!(compatibility, "aes-256" | "aes-128") {
        return Err("password protection supports AES-256 and AES-128".into());
    }
    for password in [
        args.open_password.as_deref(),
        args.permissions_password.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let limit = if compatibility == "aes-128" { 32 } else { 127 };
        if password.is_empty()
            || password.len() > limit
            || password.chars().any(char::is_control)
            || compatibility == "aes-128" && !password.is_ascii()
        {
            return Err(
                "password contains characters or length unsupported by the selected compatibility"
                    .into(),
            );
        }
    }
    let user = args.open_password.as_deref().unwrap_or_default();
    let owner = args.permissions_password.as_deref().unwrap_or(user);
    if !user.is_empty() && args.permissions_password.is_some() && owner == user {
        return Err("use different opening and permissions passwords".into());
    }
    let permissions = permissions(&args)?;
    let encrypt_metadata = args.encrypt_metadata.unwrap_or(true);
    let filter = b"StdCF".to_vec();
    let cipher: Arc<dyn CryptFilter> = if compatibility == "aes-128" {
        Arc::new(Aes128CryptFilter)
    } else {
        Arc::new(Aes256CryptFilter)
    };
    let crypt_filters = BTreeMap::from([(filter.clone(), cipher)]);
    let file_id = if compatibility == "aes-128" {
        Some(document_id(pdf)?)
    } else {
        pdf.trailer.get(b"ID").ok().cloned()
    };
    let state = if let ("aes-128", Some(id)) = (compatibility, file_id.as_ref()) {
        let mut parameters = Document::with_version(pdf.version.as_str());
        parameters.trailer.set("ID", id.clone());
        EncryptionState::try_from(EncryptionVersion::V4 {
            document: &parameters,
            encrypt_metadata,
            crypt_filters,
            stream_filter: filter.clone(),
            string_filter: filter,
            owner_password: owner,
            user_password: user,
            permissions,
        })
        .map_err(|_| "could not initialize AES-128 password protection")?
    } else {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|_| "the system random generator is unavailable")?;
        let result = EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata,
            crypt_filters,
            file_encryption_key: &key,
            stream_filter: filter.clone(),
            string_filter: filter,
            owner_password: owner,
            user_password: user,
            permissions,
        });
        key.fill(0);
        result.map_err(|_| "could not initialize AES-256 password protection")?
    };
    let mut report = security(&state, false, true);
    if let Some(object) = report.as_object_mut() {
        object.remove("opened_as_owner");
    }
    Ok((
        Opened {
            state,
            owner: true,
            file_id,
        },
        report,
    ))
}

fn permissions(args: &Protect) -> Result<Permissions, String> {
    if args.permissions_password.is_none() {
        return Ok(Permissions::all());
    }
    let mut flags = match args.printing.as_deref().unwrap_or("high") {
        "none" => Permissions::empty(),
        "low" => Permissions::PRINTABLE,
        "high" => Permissions::PRINTABLE | Permissions::PRINTABLE_IN_HIGH_QUALITY,
        _ => return Err("invalid printing permission".into()),
    };
    flags |= match args.changes.as_deref().unwrap_or("none") {
        "none" => Permissions::empty(),
        "pages" => Permissions::ASSEMBLABLE,
        "fill-sign" => Permissions::FILLABLE,
        "comment-fill-sign" => Permissions::FILLABLE | Permissions::ANNOTABLE,
        "any-except-extract" => {
            Permissions::MODIFIABLE | Permissions::ANNOTABLE | Permissions::FILLABLE
        }
        _ => return Err("invalid change permission".into()),
    };
    flags.set(Permissions::COPYABLE, args.copy.unwrap_or(false));
    flags.set(
        Permissions::COPYABLE_FOR_ACCESSIBILITY,
        args.accessibility.unwrap_or(true),
    );
    Ok(flags)
}

pub(crate) fn unprotect(pdf: &Document, authorized: bool, args: Value) -> Result<Value, String> {
    let _: Unprotect = decode(args)?;
    ensure_editable(pdf)?;
    if !authorized {
        return Err(
            "removing password protection requires the authenticated permissions password".into(),
        );
    }
    Ok(json!({"protected":false}))
}

fn ensure_editable(pdf: &Document) -> Result<(), String> {
    if pdf.is_encrypted()
        || pdf
            .objects
            .values()
            .any(|value| value.as_dict().is_ok_and(|d| d.has(b"ByteRange")))
    {
        return Err("signed or inaccessible documents cannot be rewritten by this tool".into());
    }
    Ok(())
}

fn document_id(pdf: &Document) -> Result<Object, String> {
    if let Ok(id) = pdf.trailer.get(b"ID") {
        return Ok(id.clone());
    }
    // The PDF library needs a stable PDF file identifier both
    // when initializing the protection and when writing the encrypted trailer.
    let mut identifier = [0u8; 16];
    getrandom::fill(&mut identifier).map_err(|_| "the system random generator is unavailable")?;
    let id = Object::String(identifier.to_vec(), lopdf::StringFormat::Hexadecimal);
    Ok(Object::Array(vec![id.clone(), id]))
}

pub(crate) fn encode(pdf: &Document, protection: &Opened) -> Result<Vec<u8>, String> {
    ensure_editable(pdf)?;
    let mut output = pdf.clone();
    if let Some(id) = &protection.file_id {
        output.trailer.set("ID", id.clone());
    }
    output.prune_objects();
    if output.version.as_str() < "1.7" {
        output.version = "1.7".into();
    }
    let mut bytes = Vec::new();
    output
        .encrypt(&protection.state)
        .map_err(|_| "could not apply PDF encryption")?;
    output
        .save_to(&mut bytes)
        .map_err(|_| "could not write the protected PDF")?;
    Ok(bytes)
}

pub(crate) fn security(state: &EncryptionState, owner: bool, pending: bool) -> Value {
    let permissions = state.permissions();
    let permitted = |flag| permissions.contains(flag);
    let printing = if permitted(Permissions::PRINTABLE_IN_HIGH_QUALITY | Permissions::PRINTABLE) {
        "high"
    } else if permitted(Permissions::PRINTABLE) {
        "low"
    } else {
        "none"
    };
    let mode = state
        .crypt_filters()
        .get(state.default_stream_filter())
        .map(|cipher| cipher.method());
    let method = match (state.version(), mode) {
        (1, _) => "RC4, 40-bit",
        (2, _) if state.key_length() == Some(128) => "RC4, 128-bit",
        (2, _) | (_, Some(b"V2")) => "RC4",
        (_, Some(b"AESV2")) => "AES, 128-bit",
        (_, Some(b"AESV3")) => "AES, 256-bit",
        _ => "Standard PDF password security",
    };
    json!({"accessibility":permitted(Permissions::COPYABLE_FOR_ACCESSIBILITY),
        "annotate":permitted(Permissions::ANNOTABLE),"assemble":permitted(Permissions::ASSEMBLABLE),
        "copy":permitted(Permissions::COPYABLE),"extract_pages":permitted(Permissions::ASSEMBLABLE|Permissions::COPYABLE),
        "fill_forms":permitted(Permissions::FILLABLE),"modify":permitted(Permissions::MODIFIABLE),
        "printing":printing,"protected":true,"opened_as_owner":owner,"pending":pending,"method":method})
}

fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|_| "invalid protection arguments".into())
}
