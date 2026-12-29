//! File-backed PDF approval signatures. OpenSSL signs and verifies the CMS
//! value. The PDF layer only assembles and checks the associated byte ranges.
mod appearance;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lopdf::{
    Dictionary, Document, Object, ObjectId, StringFormat, decode_text_string, dictionary,
    text_string,
};
use serde::Deserialize;
use serde_json::{Value, json};

const SIGNATURE_SPACE: usize = 32768;
const RANGE_MARKERS: [i64; 4] = [912345678901, 912345678902, 912345678903, 912345678904];
const MAX_PDF: usize = 256 * 1024 * 1024;
const MAX_ID: usize = 4 * 1024 * 1024;

pub(crate) fn tools() -> Vec<Value> {
    let text = json!({"type":"string"});
    let flag = json!({"type":"boolean"});
    let positive = json!({"type":"integer","minimum":1});
    let rect = json!({"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"}});
    let appearance = json!({"type":"object","additionalProperties":false,"properties":{
        "date":flag,"distinguished_name":flag,"labels":flag,"location":flag,"name":flag,"reason":flag
    }});
    let labels = json!({"type":"object","additionalProperties":false,"properties":{
        "date":text,"distinguished_name":text,"location":text,"reason":text,"signed_by":text
    }});
    [
        ("sign_list","Inspect signature fields and verify signed bytes.",None,true,json!(["doc"]),json!({"doc":positive})),
        ("sign_keychain_ids","List available macOS Keychain signing identities.",Some("sign.digital"),true,json!([]),json!({})),
        ("sign_windows_ids","List current-user Windows signing identities.",Some("sign.digital"),true,json!([]),json!({})),
        ("sign_id_create","Generate a local PKCS#12 signing identity.",None,false,json!(["name","password","path"]),json!({
            "country":text,"email":text,"key":{"type":"string","enum":["rsa2048","rsa3072","rsa4096","p256"]},
            "name":{"type":"string","minLength":1},"organization":text,"password":{"type":"string","minLength":8},
            "path":text,"unit":text,"years":{"type":"integer","minimum":1,"maximum":50}
        })),
        ("sign_document","Write a PDF with a detached approval signature.",Some("sign.digital"),false,json!(["doc","id","out"]),json!({
            "doc":positive,"id":text,"out":text,"password":text,"field":text,"page":positive,"rect":rect,
            "location":text,"reason":text,"contact":text,"certify":{"type":"string","enum":["no_changes","form_fill","comments"]},
            "run_form_scripts":flag,"appearance":appearance,"labels":labels,
            "graphic":{"type":"object","maxProperties":1,"minProperties":1,"properties":{
                "image":text,"text":text,"strokes":{"type":"array","items":{"type":"array",
                "items":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"number"}}}}
            }}
        })),
        ("sign_trust","Manage explicit certificate trust for this CLI session.",None,false,json!([]),
            json!({"clear":flag,"password":text,"paths":{"type":"array","items":text},"eu_trusted_list":{"type":["string","boolean"]}})),
    ].into_iter().map(|(name,description,command,read_only,required,properties)|json!({
        "name":name,"description":description,"command":command,"read_only":read_only,
        "input_schema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}
    })).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    name: String,
    password: String,
    path: PathBuf,
    key: Option<String>,
    years: Option<u16>,
    country: Option<String>,
    email: Option<String>,
    organization: Option<String>,
    unit: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sign {
    #[serde(rename = "doc")]
    _doc: usize,
    id: PathBuf,
    out: PathBuf,
    password: Option<String>,
    field: Option<String>,
    page: Option<u32>,
    rect: Option<[f32; 4]>,
    location: Option<String>,
    reason: Option<String>,
    contact: Option<String>,
    certify: Option<String>,
    run_form_scripts: Option<bool>,
    appearance: Option<Value>,
    labels: Option<Value>,
    graphic: Option<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustArgs {
    clear: Option<bool>,
    password: Option<String>,
    paths: Option<Vec<PathBuf>>,
    eu_trusted_list: Option<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(rename = "doc")]
    _doc: usize,
}
#[derive(Default)]
pub(crate) struct Trust {
    certificates: Vec<(Vec<u8>, Value)>,
}
pub(crate) struct Signed {
    pub(crate) path: PathBuf,
    pub(crate) bytes: Vec<u8>,
    pub(crate) pdf: Document,
    pub(crate) result: Value,
}

struct Provider(tempfile::TempDir);
impl Provider {
    fn new() -> Result<Self, String> {
        let directory = tempfile::Builder::new()
            .prefix("skaf-local-sign-")
            .tempdir()
            .map_err(explain)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
                .map_err(explain)?;
        }
        fs::write(directory.path().join("openssl.cnf"), b"").map_err(explain)?;
        Ok(Self(directory))
    }
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(self.0.path().join(path))
            .and_then(|mut file| file.write_all(bytes))
            .map_err(explain)
    }
    fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        let path = self.0.path().join(path);
        if fs::metadata(&path).map_err(explain)?.len() > limit as u64 {
            return Err("signing provider output exceeds the expected size".into());
        }
        fs::read(path).map_err(explain)
    }
    fn execute(&self, args: &[&str], password: Option<&str>) -> Result<(bool, Vec<u8>), String> {
        let mut command = Command::new(crate::automation::provider::openssl()?);
        command
            .args(args.iter().map(OsStr::new))
            .current_dir(self.0.path())
            .env("OPENSSL_CONF", self.0.path().join("openssl.cnf"))
            .env_remove("OPENSSL_ENGINES")
            .env_remove("OPENSSL_MODULES");
        bounded_output(&mut command, password)
    }
    fn require(
        &self,
        args: &[&str],
        password: Option<&str>,
        error: &str,
    ) -> Result<Vec<u8>, String> {
        let (success, output) = self.execute(args, password)?;
        if success {
            Ok(output)
        } else {
            Err(error.into())
        }
    }
}

fn bounded_output(
    command: &mut Command,
    password: Option<&str>,
) -> Result<(bool, Vec<u8>), String> {
    let mut output = tempfile::tempfile().map_err(explain)?;
    let mut process = command
        .stdin(if password.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::from(output.try_clone().map_err(explain)?))
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "the local signing provider is unavailable")?;
    let outcome = (|| {
        if let Some(password) = password {
            let mut pipe = process
                .stdin
                .take()
                .ok_or("unable to open the provider credential stream")?;
            pipe.write_all(password.as_bytes())
                .and_then(|()| pipe.write_all(b"\n"))
                .map_err(|_| "could not supply credentials to the signing provider")?;
        }
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            if output.metadata().map_err(explain)?.len() > MAX_ID as u64 {
                return Err("signing provider output exceeds the size limit".into());
            }
            if let Some(status) = process.try_wait().map_err(explain)? {
                output.seek(SeekFrom::Start(0)).map_err(explain)?;
                let mut bytes = Vec::new();
                output
                    .take((MAX_ID + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(explain)?;
                if bytes.len() > MAX_ID {
                    return Err("signing provider output exceeds the size limit".into());
                }
                return Ok((status.success(), bytes));
            }
            if Instant::now() >= deadline {
                return Err("the signing provider did not finish within 45 seconds".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if outcome.is_err() {
        let _ = process.kill();
        let _ = process.wait();
    }
    outcome
}

pub(crate) fn create(
    args: Value,
    write: impl FnOnce(&Path, &[u8]) -> Result<PathBuf, String>,
) -> Result<Value, String> {
    let args: Identity = decode(args)?;
    check_password(&args.password, 8)?;
    if !matches!(extension(&args.path).as_str(), "p12" | "pfx") || args.name.trim().is_empty() {
        return Err("a name and a .p12 or .pfx output are required".into());
    }
    let years = args.years.unwrap_or(3);
    if !(1..=50).contains(&years) {
        return Err("identity validity must be between 1 and 50 years".into());
    }
    if args
        .country
        .as_ref()
        .is_some_and(|c| c.len() != 2 || !c.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Err("identity country must be a two-letter code".into());
    }
    let (key, option) = match args.key.as_deref().unwrap_or("rsa2048") {
        "p256" => ("EC", "ec_paramgen_curve:P-256"),
        "rsa2048" => ("RSA", "rsa_keygen_bits:2048"),
        "rsa3072" => ("RSA", "rsa_keygen_bits:3072"),
        "rsa4096" => ("RSA", "rsa_keygen_bits:4096"),
        _ => return Err("unsupported identity key algorithm".into()),
    };
    let mut name = String::new();
    for (tag, value) in [
        ("CN", Some(args.name.as_str())),
        ("O", args.organization.as_deref()),
        ("OU", args.unit.as_deref()),
        ("C", args.country.as_deref()),
        ("emailAddress", args.email.as_deref()),
    ] {
        if let Some(value) = value {
            if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Err("invalid certificate subject value".into());
            }
            name.push('/');
            name.push_str(tag);
            name.push('=');
            for ch in value.chars() {
                if matches!(ch, '/' | '\\' | '+') {
                    name.push('\\');
                }
                name.push(ch);
            }
        }
    }
    let provider = Provider::new()?;
    provider.require(
        &[
            "genpkey",
            "-aes-256-cbc",
            "-pass",
            "stdin",
            "-algorithm",
            key,
            "-pkeyopt",
            option,
            "-out",
            "identity.key",
        ],
        Some(&args.password),
        "could not generate a signing key",
    )?;
    let days = (u32::from(years) * 365).to_string();
    provider.require(
        &[
            "req",
            "-new",
            "-x509",
            "-key",
            "identity.key",
            "-passin",
            "stdin",
            "-utf8",
            "-sha256",
            "-days",
            &days,
            "-subj",
            &name,
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "keyUsage=critical,digitalSignature",
            "-out",
            "identity.pem",
        ],
        Some(&args.password),
        "could not create the signing certificate",
    )?;
    provider.require(
        &[
            "pkcs12",
            "-export",
            "-inkey",
            "identity.key",
            "-in",
            "identity.pem",
            "-out",
            "identity.p12",
            "-passin",
            "stdin",
            "-passout",
            "stdin",
        ],
        Some(&format!("{}\n{}", args.password, args.password)),
        "could not encode the PKCS#12 identity",
    )?;
    let certificate = certificate(&provider, "identity.pem")?;
    let bytes = provider.read("identity.p12", MAX_ID)?;
    let path = write(&args.path, &bytes)?;
    Ok(json!({"path":path,"certificate":certificate}))
}

pub(crate) fn trust(
    state: &mut Trust,
    args: Value,
    mut read: impl FnMut(&Path) -> Result<Vec<u8>, String>,
) -> Result<Value, String> {
    let args: TrustArgs = decode(args)?;
    if args.eu_trusted_list.is_some_and(|v| v != false) {
        return Err("remote or external trust lists are unsupported".into());
    }
    let paths = args.paths.unwrap_or_default();
    if paths.len() > 100 {
        return Err("too many certificates in one trust update".into());
    }
    let mut entries = if args.clear.unwrap_or(false) {
        Vec::new()
    } else {
        state.certificates.clone()
    };
    for path in paths {
        let bytes = read(&path)?;
        if bytes.len() > MAX_ID {
            return Err("certificate file exceeds the input size limit".into());
        }
        let provider = Provider::new()?;
        provider.write("input.cert", &bytes)?;
        if matches!(extension(&path).as_str(), "pfx" | "p12") {
            let password = args.password.as_deref().unwrap_or_default();
            check_password(password, 0)?;
            provider.require(
                &[
                    "pkcs12",
                    "-in",
                    "input.cert",
                    "-clcerts",
                    "-nokeys",
                    "-passin",
                    "stdin",
                    "-out",
                    "cert.pem",
                ],
                Some(password),
                "could not read the supplied PKCS#12 certificate",
            )?;
        } else {
            let form = if bytes.starts_with(b"-----BEGIN") {
                "PEM"
            } else {
                "DER"
            };
            provider.require(
                &[
                    "x509",
                    "-inform",
                    form,
                    "-in",
                    "input.cert",
                    "-out",
                    "cert.pem",
                ],
                None,
                "could not read the supplied certificate",
            )?;
        }
        let description = certificate(&provider, "cert.pem")?;
        let pem = provider.read("cert.pem", MAX_ID)?;
        if pem
            .windows(b"-----BEGIN CERTIFICATE-----".len())
            .filter(|w| *w == b"-----BEGIN CERTIFICATE-----")
            .count()
            != 1
        {
            return Err("supply one public certificate per trust file".into());
        }
        if !entries
            .iter()
            .any(|(_, value)| value["sha256"] == description["sha256"])
        {
            entries.push((pem, description));
        }
        if entries.len() > 100 {
            return Err("too many certificates in session trust".into());
        }
    }
    let trusted = entries
        .iter()
        .map(|(_, description)| description.clone())
        .collect::<Vec<_>>();
    state.certificates = entries;
    Ok(json!({"trusted":trusted,"trust_lists":[]}))
}

fn certificate(provider: &Provider, file: &str) -> Result<Value, String> {
    let mut args = inspection_args().to_vec();
    args.extend(["-in", file]);
    let description = provider.require(&args, None, "could not inspect the signing certificate")?;
    describe_certificate(description, || {
        Ok(provider
            .execute(
                &[
                    "verify",
                    "-check_ss_sig",
                    "-no-CAfile",
                    "-no-CApath",
                    "-no-CAstore",
                    "-trusted",
                    file,
                    file,
                ],
                None,
            )?
            .0)
    })
}

fn inspection_args() -> &'static [&'static str] {
    &[
        "x509",
        "-noout",
        "-subject",
        "-issuer",
        "-nameopt",
        "RFC2253,-esc_msb",
        "-startdate",
        "-enddate",
        "-dateopt",
        "iso_8601",
        "-serial",
        "-sha256",
        "-fingerprint",
        "-email",
        "-text",
    ]
}

// OpenSSL emits the leaf RDN first. Display the original order, with the
// short labels used by the public API. An escaped comma is part of a value.
fn distinguished_name(input: &str) -> (String, Option<String>) {
    let mut unescaped = String::new();
    let mut parts = Vec::new();
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            unescaped.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == ',' {
            parts.push(std::mem::take(&mut unescaped));
        } else {
            unescaped.push(ch);
        }
    }
    parts.push(unescaped);
    let mut name = None;
    let mut fields = Vec::new();
    for component in parts.into_iter().rev() {
        let Some((label, value)) = component.split_once('=') else {
            continue;
        };
        let key = match label {
            "UID" => "0.9.2342.19200300.100.1.1",
            "emailAddress" => "E",
            "CN" => {
                name.get_or_insert_with(|| value.to_owned());
                label
            }
            _ => label,
        };
        fields.push(format!("{key}={value}"));
    }
    (fields.join(", "), name)
}

fn certificate_serial(text: &str) -> String {
    // Preserve DER's leading sign octet for positive integers.
    if matches!(
        text.as_bytes().first(),
        Some(b'8'..=b'9' | b'A'..=b'F' | b'a'..=b'f')
    ) {
        format!("00{text}")
    } else {
        text.to_owned()
    }
}

fn describe_certificate(
    description: Vec<u8>,
    verify: impl FnOnce() -> Result<bool, String>,
) -> Result<Value, String> {
    let contents = String::from_utf8(description).map_err(explain)?;
    let field = |prefix: &str| {
        contents
            .lines()
            .find_map(|line| line.trim().strip_prefix(prefix))
            .map(str::trim)
    };
    let subject = field("subject=").unwrap_or_default();
    let issuer = field("issuer=").unwrap_or_default();
    let public_key = match field("Public Key Algorithm:") {
        Some("rsaEncryption") => field("Public-Key:").map(|bits| {
            format!(
                "RSA {}-bit",
                bits.trim_matches(|ch| ch == '(' || ch == ')')
                    .trim_end_matches(" bit")
            )
        }),
        Some("id-ecPublicKey") if field("ASN1 OID:") == Some("prime256v1") => {
            Some("ECDSA P-256".into())
        }
        Some("id-ecPublicKey") => Some("ECDSA".into()),
        _ => None,
    };
    let hash = contents
        .lines()
        .find_map(|line| line.split_once(" Fingerprint="))
        .map(|(_, value)| value.replace(':', " "))
        .filter(|hash| hash.len() == 95)
        .ok_or("missing certificate fingerprint")?;
    let self_signed = subject == issuer && !subject.is_empty() && verify()?;
    let date = |key| field(key).map(|s| s.replace('-', ".").replace('Z', " UTC"));
    let (subject, name) = distinguished_name(subject);
    let (issuer, _) = distinguished_name(issuer);
    Ok(
        json!({"email":contents.lines().find(|line|line.contains('@') && !line.contains(' ') && !line.starts_with("subject=") && !line.starts_with("issuer=")),
        "issuer":issuer,"key":public_key,"name":name,"self_signed":self_signed,"serial":field("serial=").map(certificate_serial),"sha256":hash,
        "subject":subject,"valid_from":date("notBefore="),"valid_to":date("notAfter=")}),
    )
}

fn check_password(password: &str, min: usize) -> Result<(), String> {
    if password.len() < min || password.len() > 1024 || password.chars().any(char::is_control) {
        return Err("invalid signing password length or characters".into());
    }
    Ok(())
}
fn extension(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
}
fn decode<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|_| "invalid signature arguments".into())
}
fn explain(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(crate) fn has_signature(pdf: &Document) -> bool {
    fn contains(object: &Object, depth: usize) -> bool {
        if depth > 128 {
            return true;
        }
        match object {
            Object::Dictionary(dictionary) => {
                dictionary.has(b"ByteRange")
                    || dictionary
                        .iter()
                        .any(|(_, value)| contains(value, depth + 1))
            }
            Object::Array(values) => values.iter().any(|value| contains(value, depth + 1)),
            _ => false,
        }
    }
    pdf.objects.values().any(|value| contains(value, 0))
}

pub(crate) fn sign(
    pdf: &Document,
    trust: &Trust,
    args: Value,
    read: impl Fn(&Path) -> Result<Vec<u8>, String>,
    write: impl FnOnce(&Path, &[u8]) -> Result<PathBuf, String>,
) -> Result<Signed, String> {
    let args: Sign = decode(args)?;
    if has_signature(pdf) || pdf.is_encrypted() || pdf.was_encrypted() {
        return Err(
            "a signed or password-protected input cannot be rewritten for this signature".into(),
        );
    }
    if args.run_form_scripts == Some(true) {
        return Err("dynamic XFA signing scripts are unsupported".into());
    }
    let certification = match args.certify.as_deref() {
        None => None,
        Some("no_changes") => Some(1),
        Some("form_fill") => Some(2),
        Some("comments") => Some(3),
        _ => return Err("invalid certification level".into()),
    };
    if !matches!(extension(&args.id).as_str(), "p12" | "pfx") || extension(&args.out) != "pdf" {
        return Err("use a local .p12 or .pfx identity and a .pdf output".into());
    }
    let password = args.password.as_deref().unwrap_or_default();
    check_password(password, 0)?;
    let key = read(&args.id)?;
    if key.len() > MAX_ID {
        return Err("signing identity exceeds the input size limit".into());
    }
    let provider = Provider::new()?;
    provider.write("identity.p12", &key)?;
    provider.require(
        &[
            "pkcs12",
            "-in",
            "identity.p12",
            "-clcerts",
            "-nokeys",
            "-passin",
            "stdin",
            "-out",
            "cert.pem",
        ],
        Some(password),
        "could not read the PKCS#12 signing identity",
    )?;
    let cert = certificate(&provider, "cert.pem")?;
    let mut output = pdf.clone();
    let (field, widget, page, rect) = if let Some(name) = args.field.as_deref() {
        let fields = fields(pdf)?;
        let mut matches = fields.into_iter().filter(|f| f.name == name);
        let field = matches.next().ok_or("signature field was not found")?;
        if matches.next().is_some()
            || field.read_only
            || args.rect.is_some()
            || field.value.is_some()
            || args.page.is_some_and(|page| page != field.page)
        {
            return Err(
                "select a unique empty writable signature field without a replacement rectangle"
                    .into(),
            );
        }
        (field.id, field.widget, field.page, field.rect)
    } else {
        let page = args.page.unwrap_or(1);
        let id = add_signature_field(&mut output, page)?;
        (id, id, page, args.rect)
    };
    if let Some(rect) = rect {
        appearance::attach(&mut output, widget, page, rect, &args, &cert, read)?;
    } else if args.graphic.is_some() {
        return Err("a graphic needs a visible signature".into());
    }
    let mut pattern = vec![0u8; SIGNATURE_SPACE];
    getrandom::fill(&mut pattern[..32]).map_err(|_| "system randomness unavailable")?;
    let mut signature = dictionary! {
        "Type"=>"Sig","Filter"=>"Adobe.PPKLite","SubFilter"=>"ETSI.CAdES.detached",
        "ByteRange"=>RANGE_MARKERS.into_iter().map(Object::Integer).collect::<Vec<_>>(),
        "Contents"=>Object::String(pattern.clone(),StringFormat::Hexadecimal),
        "M"=>text_string(&chrono::Utc::now().format("D:%Y%m%d%H%M%SZ").to_string()),
    };
    if let Some(name) = cert["name"].as_str() {
        signature.set("Name", text_string(name));
    }
    for (key, value) in [
        ("Location", args.location),
        ("Reason", args.reason),
        ("ContactInfo", args.contact),
    ] {
        if let Some(text) = value {
            if text.len() > 8192 {
                return Err("signature description exceeds size limit".into());
            }
            signature.set(key, text_string(&text));
        }
    }
    if let Some(level) = certification {
        let root = output
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference)
            .map_err(explain)?;
        let params = dictionary! {"Type"=>"TransformParams","P"=>level,"V"=>"1.2"};
        let reference = dictionary! {"Type"=>"SigRef","TransformMethod"=>"DocMDP","TransformParams"=>params,"Data"=>root};
        signature.set("Reference", vec![Object::Dictionary(reference)]);
    }
    let signature_id = output.add_object(signature);
    if certification.is_some() {
        let catalog = output.catalog_mut().map_err(explain)?;
        if catalog.has(b"Perms") {
            return Err("existing document permissions cannot be replaced".into());
        }
        catalog.set("Perms", dictionary! {"DocMDP"=>signature_id});
    }
    output
        .get_dictionary_mut(field)
        .map_err(explain)?
        .set("V", signature_id);
    output.prune_objects();
    let mut signed = crate::automation::document::assembly::encode(&mut output)?;
    if signed.len() > MAX_PDF {
        return Err("PDF exceeds the signing size limit".into());
    }
    let prefix = format!("<{}", hex(&pattern[..32]));
    let left = find_unique(&signed, prefix.as_bytes())?;
    let right = left + SIGNATURE_SPACE * 2 + 2;
    if signed.get(right - 1) != Some(&b'>') {
        return Err("could not locate complete signature contents placeholder".into());
    }
    for (sentinel, offset) in RANGE_MARKERS
        .into_iter()
        .zip([0, left, right, signed.len() - right])
    {
        let sentinel = sentinel.to_string();
        let position = find_unique(&signed, sentinel.as_bytes())?;
        let replacement = format!("{offset:>12}");
        if replacement.len() != sentinel.len() {
            return Err("PDF byte offset exceeds placeholder width".into());
        }
        signed[position..position + sentinel.len()].copy_from_slice(replacement.as_bytes());
    }
    let covered = [&signed[..left], &signed[right..]].concat();
    provider.write("content.bin", &covered)?;
    provider.require(
        &[
            "cms",
            "-sign",
            "-binary",
            "-md",
            "sha256",
            "-cades",
            "-signer",
            "cert.pem",
            "-inkey",
            "identity.p12",
            "-keyform",
            "P12",
            "-passin",
            "stdin",
            "-in",
            "content.bin",
            "-outform",
            "DER",
            "-out",
            "signature.der",
        ],
        Some(password),
        "could not produce detached CMS signature",
    )?;
    let cms = provider.read("signature.der", SIGNATURE_SPACE)?;
    let replacement = hex(&cms);
    signed[left + 1..left + 1 + replacement.len()].copy_from_slice(replacement.as_bytes());
    let verified_pdf = Document::load_mem_with_options(
        &signed,
        lopdf::LoadOptions::with_max_decompressed_size(64 * 1024 * 1024),
    )
    .map_err(explain)?;
    let final_report = list(&verified_pdf, &signed, trust, json!({"doc":args._doc}))?;
    let signed_report = final_report["signatures"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["signed"] == true))
        .filter(|row| row["integrity_verified"] == true && row["modification"] == "none")
        .cloned()
        .ok_or("could not verify the completed PDF signature")?;
    let path = write(&args.out, &signed)?;
    let result = json!({"path":path,"bytes":signed.len(),"signature":signed_report});
    Ok(Signed {
        path,
        bytes: signed,
        pdf: verified_pdf,
        result,
    })
}

fn find_unique(data: &[u8], pattern: &[u8]) -> Result<usize, String> {
    let mut matches = data
        .windows(pattern.len())
        .enumerate()
        .filter(|(_, chunk)| *chunk == pattern);
    let (index, _) = matches
        .next()
        .ok_or("signature placeholder missing from encoded PDF")?;
    if matches.next().is_some() {
        return Err("signature placeholder is ambiguous".into());
    }
    Ok(index)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &value in bytes {
        output.push(DIGITS[(value >> 4) as usize] as char);
        output.push(DIGITS[(value & 15) as usize] as char);
    }
    output
}

fn add_signature_field(pdf: &mut Document, page: u32) -> Result<ObjectId, String> {
    let page = *pdf
        .get_pages()
        .get(&page)
        .ok_or("signature page does not exist")?;
    let existing = crate::automation::forms::list(pdf)?;
    let basename = (1..=10001)
        .map(|i| format!("Signature{i}"))
        .find(|name| !existing.iter().any(|field| field["name"] == *name))
        .ok_or("could not allocate a signature field name")?;
    let (form_id, mut form) =
        acroform(pdf)?.map_or((None, Dictionary::new()), |(id, data)| (id, data.clone()));
    let id=pdf.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Widget","FT"=>"Sig","P"=>page,"T"=>text_string(&basename),
        "Rect"=>vec![0.into(),0.into(),0.into(),0.into()],"F"=>4});
    let mut roots = array(pdf, &form, b"Fields")?;
    roots.push(Object::Reference(id));
    form.set("Fields", roots);
    let flags = form
        .get(b"SigFlags")
        .and_then(Object::as_i64)
        .unwrap_or_default();
    form.set("SigFlags", flags | 3);
    if let Some(form_id) = form_id {
        pdf.objects.insert(form_id, Object::Dictionary(form));
    } else {
        let form_id = pdf.add_object(form);
        pdf.catalog_mut().map_err(explain)?.set("AcroForm", form_id);
    }
    let mut annots = array(pdf, pdf.get_dictionary(page).map_err(explain)?, b"Annots")?;
    annots.push(Object::Reference(id));
    pdf.get_dictionary_mut(page)
        .map_err(explain)?
        .set("Annots", annots);
    Ok(id)
}

struct Field {
    id: ObjectId,
    widget: ObjectId,
    name: String,
    page: u32,
    rect: Option<[f32; 4]>,
    value: Option<Dictionary>,
    read_only: bool,
}

fn acroform(pdf: &Document) -> Result<Option<(Option<ObjectId>, &Dictionary)>, String> {
    let catalog = pdf.catalog().map_err(explain)?;
    let Ok(reference) = catalog.get(b"AcroForm") else {
        return Ok(None);
    };
    let (id, object) = pdf.dereference(reference).map_err(explain)?;
    if matches!(object, Object::Null) {
        return Ok(None);
    }
    let dictionary = object.as_dict().map_err(explain)?;
    Ok(Some((id, dictionary)))
}

fn array(pdf: &Document, dictionary: &Dictionary, key: &[u8]) -> Result<Vec<Object>, String> {
    let Some(object) = member(pdf, dictionary, key) else {
        return Ok(Vec::new());
    };
    if matches!(object, Object::Null) {
        return Ok(Vec::new());
    }
    object.as_array().cloned().map_err(explain)
}

fn fields(pdf: &Document) -> Result<Vec<Field>, String> {
    let Some((_, root)) = acroform(pdf)? else {
        return Ok(Vec::new());
    };
    let mut tasks = array(pdf, root, b"Fields")?
        .into_iter()
        .rev()
        .map(|object| (object, String::new(), None, 0, 0))
        .collect::<Vec<_>>();
    let mut found = Vec::new();
    let mut visited = BTreeSet::new();
    let pages = pdf.get_pages();
    let mut widget_pages = std::collections::BTreeMap::new();
    for (&page, &id) in &pages {
        for annotation in array(pdf, pdf.get_dictionary(id).map_err(explain)?, b"Annots")? {
            if let Ok(annotation) = annotation.as_reference() {
                widget_pages.insert(annotation, (page, id));
            }
        }
    }
    while let Some((reference, prefix, inherited_kind, inherited_flags, depth)) = tasks.pop() {
        let id = reference.as_reference().map_err(explain)?;
        if depth > 48 || !visited.insert(id) || visited.len() > 10000 {
            return Err("invalid or oversized form tree".into());
        }
        let node = pdf.get_dictionary(id).map_err(explain)?;
        let kind = node
            .get(b"FT")
            .and_then(Object::as_name)
            .ok()
            .or(inherited_kind);
        let flags = node
            .get(b"Ff")
            .and_then(Object::as_i64)
            .unwrap_or(inherited_flags);
        let label = pdf_text(node, b"T").unwrap_or_default();
        let name = if prefix.is_empty() {
            label
        } else if label.is_empty() {
            prefix
        } else {
            format!("{prefix}.{label}")
        };
        let mut the_widget =
            if node.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget") {
                Some(id)
            } else {
                None
            };
        for child in array(pdf, node, b"Kids")?.into_iter().rev() {
            let child_id = child.as_reference().map_err(explain)?;
            let child_dict = pdf.get_dictionary(child_id).map_err(explain)?;
            if child_dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget")
                && !child_dict.has(b"T")
            {
                the_widget = Some(child_id);
            } else {
                tasks.push((child, name.clone(), kind, flags, depth + 1));
            }
        }
        if kind != Some(b"Sig") || the_widget.is_none() {
            continue;
        }
        let widget = the_widget.unwrap_or(id);
        let data = pdf.get_dictionary(widget).map_err(explain)?;
        let &(page, page_id) = widget_pages
            .get(&widget)
            .ok_or("signature widget not found on a page")?;
        let rect = member(pdf, data, b"Rect")
            .and_then(|value| value.as_array().ok())
            .and_then(|items| {
                let coords = items
                    .iter()
                    .map(|v| v.as_float().ok())
                    .collect::<Option<Vec<_>>>()?;
                let [left, bottom, right, top]: [f32; 4] = coords.try_into().ok()?;
                if left == right || top == bottom {
                    return None;
                }
                let [_, height] = (crate::pdf::Summary { document: pdf }).dimensions(page_id)?;
                Some([left, height - top, right, height - bottom])
            });
        let value = member(pdf, node, b"V")
            .and_then(|object| object.as_dict().ok())
            .cloned();
        found.push(Field {
            id,
            widget,
            name,
            page,
            rect,
            value,
            read_only: flags & 1 != 0,
        });
    }
    Ok(found)
}

fn member<'a>(pdf: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    pdf.dereference(dictionary.get(key).ok()?)
        .ok()
        .map(|(_, value)| value)
}
fn pdf_text(dictionary: &Dictionary, key: &[u8]) -> Option<String> {
    decode_text_string(dictionary.get(key).ok()?).ok()
}

struct Verification {
    certificate: Value,
    algorithm: Option<String>,
    cryptographic_ok: bool,
    complete: bool,
    trusted: bool,
    detail: &'static str,
}

pub(crate) fn list(
    pdf: &Document,
    source: &[u8],
    trust: &Trust,
    args: Value,
) -> Result<Value, String> {
    let _: List = decode(args)?;
    let mut signatures = Vec::new();
    for field in fields(pdf)? {
        let visibility = field.rect.is_some();
        let mut row = json!({"algorithm":null,"certificate":null,"certify":null,"chain":[],"changes":[],
            "contact":null,"date":null,"details":[],"field":field.name,"location":null,"modification":"none","page":field.page,
            "read_only":field.read_only,"reason":null,"rect":field.rect,"revision":0,"signed":false,"signer":null,
            "status":"unsigned","sub_filter":null,"summary":"Unsigned signature field","timestamp":false,"timestamp_time":null,
            "verdict_shown":false,"visible":visibility});
        if let Some(dictionary) = field.value {
            let method = dictionary
                .get(b"SubFilter")
                .and_then(Object::as_name)
                .ok()
                .map(String::from_utf8_lossy);
            if let Some(level) = member(pdf, &dictionary, b"Reference")
                .and_then(|a| a.as_array().ok())
                .and_then(|items| {
                    items.iter().find_map(|item| {
                        let reference = pdf.dereference(item).ok()?.1.as_dict().ok()?;
                        if reference
                            .get(b"TransformMethod")
                            .and_then(Object::as_name)
                            .ok()
                            != Some(b"DocMDP")
                        {
                            return None;
                        }
                        member(pdf, reference, b"TransformParams")?
                            .as_dict()
                            .ok()?
                            .get(b"P")
                            .ok()?
                            .as_i64()
                            .ok()
                            .filter(|p| (1..=3).contains(p))
                    })
                })
            {
                row["certify"] = json!(level);
            }
            let verification = verify(source, &dictionary, trust)?;
            row["signed"] = json!(true);
            row["revision"] = json!(if verification.complete { 1 } else { 0 });
            row["sub_filter"] = json!(method);
            row["reason"] = json!(pdf_text(&dictionary, b"Reason"));
            row["date"] = json!(pdf_text(&dictionary, b"M"));
            row["location"] = json!(pdf_text(&dictionary, b"Location"));
            row["contact"] = json!(pdf_text(&dictionary, b"ContactInfo"));
            row["certificate"] = verification.certificate;
            row["algorithm"] = json!(verification.algorithm);
            row["signer"] = row["certificate"]
                .get("name")
                .cloned()
                .unwrap_or_else(|| json!(pdf_text(&dictionary, b"Name")));
            row["details"] = json!([verification.detail]);
            row["modification"] = json!(if verification.complete {
                "none"
            } else {
                "unknown"
            });
            row["status"] = json!(if verification.cryptographic_ok
                && verification.complete
                && verification.trusted
            {
                "valid"
            } else if !verification.cryptographic_ok && verification.complete {
                "invalid"
            } else {
                "unknown"
            });
            row["summary"] = json!(match row["status"].as_str() {
                Some("valid") => "Signature is valid",
                Some("invalid") => "Signature did not verify",
                _ => "Signature validity is unknown",
            });
            row["integrity_verified"] = json!(verification.cryptographic_ok);
        }
        signatures.push(row);
    }
    let signed = signatures
        .iter()
        .filter(|row| row["signed"] == true)
        .count();
    let all_valid = !signatures.is_empty() && signatures.iter().all(|row| row["status"] == "valid");
    Ok(
        json!({"all_valid":all_valid,"count":signatures.len(),"signed":signed,"signatures":signatures}),
    )
}

fn verify(source: &[u8], dictionary: &Dictionary, trust: &Trust) -> Result<Verification, String> {
    let mut report = Verification {
        certificate: Value::Null,
        algorithm: None,
        cryptographic_ok: false,
        complete: false,
        trusted: false,
        detail: "The signature byte range could not be checked.",
    };
    let method = dictionary
        .get(b"SubFilter")
        .and_then(Object::as_name)
        .unwrap_or_default();
    if !matches!(method, b"adbe.pkcs7.detached" | b"ETSI.CAdES.detached") {
        report.detail = "This signature format is unsupported.";
        return Ok(report);
    }
    let Some((first, second, contents, complete)) = signature_ranges(source, dictionary) else {
        return Ok(report);
    };
    report.complete = complete;
    let Some(der) = der_contents(&contents) else {
        report.detail = "The CMS signature container is malformed.";
        return Ok(report);
    };
    let provider = Provider::new()?;
    provider.write("content.bin", &[first, second].concat())?;
    provider.write("signature.der", der)?;
    let (parsed, description) = provider.execute(
        &[
            "cms",
            "-cmsout",
            "-inform",
            "DER",
            "-in",
            "signature.der",
            "-print",
        ],
        None,
    )?;
    let description = String::from_utf8_lossy(&description);
    let detached = description
        .split_once("encapContentInfo:")
        .and_then(|(_, tail)| tail.split_once("certificates:"))
        .is_some_and(|(content, _)| {
            content
                .lines()
                .any(|line| line.trim() == "eContent: <ABSENT>")
        });
    if !parsed || !detached {
        report.detail = "The CMS signature does not contain detached signed data.";
        return Ok(report);
    }
    let verified = provider
        .execute(
            &[
                "cms",
                "-verify",
                "-binary",
                "-inform",
                "DER",
                "-in",
                "signature.der",
                "-content",
                "content.bin",
                "-noverify",
                "-signer",
                "signer.pem",
                "-out",
                "verified.bin",
            ],
            None,
        )?
        .0;
    if !verified {
        report.detail = "Detached CMS verification failed for the declared bytes.";
        return Ok(report);
    }
    report.cryptographic_ok = true;
    let verified_signers = provider.read("signer.pem", MAX_ID)?;
    let delimiter = b"-----BEGIN CERTIFICATE-----";
    if verified_signers
        .windows(delimiter.len())
        .filter(|line| *line == delimiter)
        .count()
        != 1
    {
        report.detail = "CMS integrity verified without a unique signer certificate.";
        return Ok(report);
    }
    let cert = certificate(&provider, "signer.pem")?;
    if let Some(key) = cert["key"].as_str() {
        let sha256 = description
            .split_once("digestAlgorithms:")
            .and_then(|(_, tail)| tail.split_once("encapContentInfo:"))
            .is_some_and(|(algorithms, _)| {
                algorithms
                    .lines()
                    .filter(|line| line.trim_start().starts_with("algorithm:"))
                    .count()
                    == 1
                    && algorithms.contains("algorithm: sha256 (")
            });
        if sha256 {
            report.algorithm = Some(format!("{key} with SHA-256"));
        }
    }
    if let Some((trusted, _)) = trust
        .certificates
        .iter()
        .find(|(_, anchor)| anchor["sha256"] == cert["sha256"])
    {
        provider.write("trust.pem", trusted)?;
        report.trusted = provider
            .execute(
                &[
                    "verify",
                    "-purpose",
                    "any",
                    "-partial_chain",
                    "-no-CAfile",
                    "-no-CApath",
                    "-no-CAstore",
                    "-trusted",
                    "trust.pem",
                    "signer.pem",
                ],
                None,
            )?
            .0;
    }
    report.certificate = cert;
    report.detail = if !complete {
        "CMS integrity verified for an earlier byte range; later bytes are outside this signature."
    } else if report.trusted {
        "The signed bytes verified and the signer matches a certificate explicitly trusted in this session."
    } else {
        "The signed bytes verified. The signing certificate is not explicitly trusted in this session."
    };
    Ok(report)
}

type SignedRanges<'a> = (&'a [u8], &'a [u8], Vec<u8>, bool);

fn signature_ranges<'a>(source: &'a [u8], dictionary: &Dictionary) -> Option<SignedRanges<'a>> {
    if source.len() > MAX_PDF {
        return None;
    }
    let array = dictionary.get(b"ByteRange").ok()?.as_array().ok()?;
    let [start, left, right, count] = array.as_slice() else {
        return None;
    };
    let integer = |object: &Object| usize::try_from(object.as_i64().ok()?).ok();
    if integer(start)? != 0 {
        return None;
    }
    let (left, right, count) = (integer(left)?, integer(right)?, integer(count)?);
    let end = right.checked_add(count)?;
    if left == 0 || right <= left || count == 0 || end > source.len() {
        return None;
    }
    let contents = dictionary.get(b"Contents").ok()?.as_str().ok()?;
    if contents.len() > SIGNATURE_SPACE || contents.is_empty() {
        return None;
    }
    let gap = source
        .get(left..right)?
        .strip_prefix(b"<")?
        .strip_suffix(b">")?;
    let expected = hex(contents);
    let actual = gap
        .iter()
        .filter(|byte| !byte.is_ascii_whitespace())
        .map(u8::to_ascii_uppercase);
    if !actual.eq(expected.bytes()) {
        return None;
    }
    Some((
        &source[..left],
        &source[right..end],
        contents.to_vec(),
        end == source.len(),
    ))
}

fn der_contents(contents: &[u8]) -> Option<&[u8]> {
    if contents.first() != Some(&0x30) {
        return None;
    }
    let length = *contents.get(1)? as usize;
    let (header, body) = if length < 128 {
        (2, length)
    } else {
        let octets = length & 127;
        if octets == 0 || octets > 4 {
            return None;
        }
        let body = contents
            .get(2..2 + octets)?
            .iter()
            .try_fold(0usize, |value, &byte| {
                value.checked_mul(256)?.checked_add(byte as usize)
            })?;
        (2 + octets, body)
    };
    let end = header.checked_add(body)?;
    if contents.get(end..)?.iter().any(|&byte| byte != 0) {
        return None;
    }
    contents.get(..end)
}

pub(crate) fn native_list(name: &str, args: Value) -> Result<Value, String> {
    if !args.as_object().is_some_and(serde_json::Map::is_empty) {
        return Err("native identity listing does not accept arguments".into());
    }
    match name {
        "sign_keychain_ids" => mac_identities(),
        "sign_windows_ids" => windows_identities(),
        _ => Err("unknown native identity provider".into()),
    }
}

#[cfg(not(target_os = "macos"))]
fn mac_identities() -> Result<Value, String> {
    Ok(json!({"ids":[],"count":0}))
}

// Keep public identity metadata in memory. The list and certificate lookup
// never request a private-key operation. Bound both output and elapsed time.
#[cfg(unix)]
#[cfg(any(target_os = "macos", test))]
fn public_output(
    command: &mut Command,
    input: &[u8],
    trust: bool,
) -> Result<(bool, Vec<u8>), String> {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let mut anchor = None;
    if trust {
        // OpenSSL reads its trust anchor independently from the certificate on stdin.
        let (sender, receiver) = UnixStream::pair().map_err(explain)?;
        command.stderr(Stdio::from(OwnedFd::from(receiver)));
        anchor = Some(sender);
    } else {
        command.stderr(Stdio::null());
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "public certificate provider unavailable")?;
    let mut stdin = child.stdin.take().ok_or("missing certificate input")?;
    let stdout = child.stdout.take().ok_or("missing certificate output")?;
    let payload = input.to_vec();
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        if let Some(mut stream) = anchor {
            stream.write_all(&payload)?;
            stream.shutdown(std::net::Shutdown::Write)?;
        }
        stdin.write_all(&payload)
    });
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take((MAX_ID + 1) as u64)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("public certificate provider did not finish".into());
            }
        }
    };
    writer
        .join()
        .map_err(|_| "certificate input failed")?
        .map_err(explain)?;
    let bytes = reader
        .join()
        .map_err(|_| "certificate output failed")?
        .map_err(explain)?;
    if bytes.len() > MAX_ID {
        return Err("public certificate output too large".into());
    }
    Ok((status.success(), bytes))
}

#[cfg(all(unix, any(target_os = "macos", test)))]
fn inspect_pem(args: &[&str], pem: &[u8], trust: bool) -> Result<(bool, Vec<u8>), String> {
    let mut command = Command::new(crate::automation::provider::openssl()?);
    command
        .args(args)
        .env("OPENSSL_CONF", "/dev/null")
        .env_remove("OPENSSL_MODULES")
        .env_remove("OPENSSL_ENGINES");
    public_output(&mut command, pem, trust)
}

#[cfg(target_os = "macos")]
fn mac_identities() -> Result<Value, String> {
    let (success, output) = public_output(
        Command::new("/usr/bin/security").args(["find-identity", "-v"]),
        &[],
        false,
    )?;
    if !success {
        return Err("Keychain identity enumeration failed".into());
    }
    let text = std::str::from_utf8(&output).map_err(explain)?;
    mac_inventory(text, |label| {
        let (success, output) = public_output(
            Command::new("/usr/bin/security").args(["find-certificate", "-a", "-p", "-c", label]),
            &[],
            false,
        )?;
        if !success {
            return Err("a listed Keychain identity has no accessible public certificate".into());
        }
        Ok(output)
    })
}

#[cfg(all(unix, any(target_os = "macos", test)))]
fn mac_inventory(
    text: &str,
    mut certificates: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Value, String> {
    let identities = parse_mac_list(text)?;
    let mut covered = BTreeSet::new();
    let mut ids = Vec::new();
    for (sha1, label) in identities {
        if !covered.insert(sha1.clone()) {
            continue;
        }
        let output = certificates(&label)?;
        let public = std::str::from_utf8(&output).map_err(explain)?;
        let mut matched = false;
        for pem in pem_certificates(public) {
            let (ok, fingerprint) = inspect_pem(
                &["x509", "-noout", "-sha1", "-fingerprint"],
                pem.as_bytes(),
                false,
            )?;
            if !ok {
                return Err("unable to identify a public certificate".into());
            }
            let fingerprint = std::str::from_utf8(&fingerprint).map_err(explain)?;
            let hash = fingerprint
                .trim()
                .split_once('=')
                .map(|(_, hash)| hash.replace(':', ""))
                .unwrap_or_default();
            if !hash.eq_ignore_ascii_case(&sha1) {
                continue;
            }
            let (ok, details) = inspect_pem(inspection_args(), pem.as_bytes(), false)?;
            if !ok {
                return Err("unable to inspect a public certificate".into());
            }
            let description = describe_certificate(details, || {
                Ok(inspect_pem(
                    &[
                        "verify",
                        "-check_ss_sig",
                        "-no-CAfile",
                        "-no-CApath",
                        "-no-CAstore",
                        "-trusted",
                        "/dev/fd/2",
                    ],
                    pem.as_bytes(),
                    true,
                )?
                .0)
            })?;
            let identifier = native_id("keychain", &description)?;
            ids.push(json!({"id":identifier,"certificate":description}));
            matched = true;
            break;
        }
        if !matched {
            return Err("a listed Keychain identity has no matching public certificate".into());
        }
    }
    Ok(json!({"count":ids.len(),"ids":ids}))
}

#[cfg(any(target_os = "macos", test))]
fn parse_mac_list(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let Some((ordinal, rest)) = line.trim().split_once(')') else {
            continue;
        };
        if ordinal.parse::<u32>().is_err() {
            continue;
        }
        let (hash, caption) = rest
            .trim_start()
            .split_once(char::is_whitespace)
            .ok_or("malformed Keychain identity entry")?;
        let caption = caption.trim_start();
        let text = caption
            .strip_prefix('"')
            .and_then(|s| s.rsplit_once('"'))
            .map(|(label, _)| label)
            .ok_or("malformed Keychain identity label")?;
        if hash.len() != 40
            || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            || text.is_empty()
            || text.chars().any(char::is_control)
        {
            return Err("invalid identity fingerprint or label from Keychain".into());
        }
        rows.push((hash.to_owned(), text.to_owned()));
        if rows.len() > 100 {
            return Err("too many Keychain identities for one response".into());
        }
    }
    Ok(rows)
}

#[cfg(any(target_os = "macos", test))]
fn pem_certificates(public: &str) -> Vec<String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    public
        .split(BEGIN)
        .skip(1)
        .filter_map(|text| text.split_once(END))
        .map(|(block, _)| format!("{BEGIN}{block}{END}\n"))
        .collect()
}

#[cfg(not(target_os = "windows"))]
fn windows_identities() -> Result<Value, String> {
    Ok(json!({"ids":[],"count":0,"unusable":[]}))
}

#[cfg(target_os = "windows")]
fn windows_identities() -> Result<Value, String> {
    let root = std::env::var_os("SystemRoot").ok_or("Windows system location is unavailable")?;
    let powershell = PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let script = r#"[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$ErrorActionPreference = 'Stop'
$records = @(Get-ChildItem -LiteralPath 'Cert:\CurrentUser\My' | Where-Object { $_.HasPrivateKey } | ForEach-Object {
   [PSCustomObject]@{ der = [System.BitConverter]::ToString($_.RawData).Replace('-', '') }
})
ConvertTo-Json -InputObject $records -Compress"#;
    let (success, output) = bounded_output(
        Command::new(powershell).args(["-NoProfile", "-NonInteractive", "-Command", script]),
        None,
    )?;
    if !success {
        return Err("Windows certificate enumeration failed".into());
    }
    let raws = parse_windows_list(&output)?;
    let provider = Provider::new()?;
    let mut ids = Vec::new();
    for bytes in raws {
        provider.write("native.der", &bytes)?;
        provider.require(
            &[
                "x509",
                "-inform",
                "DER",
                "-in",
                "native.der",
                "-out",
                "native.pem",
            ],
            None,
            "could not read the public Windows certificate",
        )?;
        let description = certificate(&provider, "native.pem")?;
        let identifier = native_id("windows", &description)?;
        ids.push(json!({"id":identifier,"certificate":description}));
    }
    Ok(json!({"count":ids.len(),"ids":ids,"unusable":[]}))
}

#[cfg(any(target_os = "windows", test))]
fn parse_windows_list(input: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    #[derive(Deserialize)]
    struct Record {
        der: String,
    }
    let records: Vec<Record> =
        serde_json::from_slice(input).map_err(|_| "malformed Windows certificate inventory")?;
    if records.len() > 100 {
        return Err("too many Windows certificates for one response".into());
    }
    records
        .iter()
        .map(|record| {
            let text = record.der.as_bytes();
            if text.is_empty() || !text.len().is_multiple_of(2) || text.len() > MAX_ID * 2 {
                return Err("invalid Windows public certificate size".into());
            }
            text.as_chunks::<2>()
                .0
                .iter()
                .map(|pair| {
                    let digits = std::str::from_utf8(pair)
                        .map_err(|_| "invalid Windows certificate bytes")?;
                    u8::from_str_radix(digits, 16)
                        .map_err(|_| "invalid Windows certificate bytes".into())
                })
                .collect()
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn native_id(prefix: &str, certificate: &Value) -> Result<String, String> {
    let hash = certificate["sha256"]
        .as_str()
        .ok_or("missing public certificate identifier")?
        .replace(' ', "");
    Ok(format!("{prefix}:{}", hash.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn mac_inventory_matches_public_certificates_without_a_live_identity_store() {
        let provider = Provider::new().unwrap();
        provider
            .require(
                &[
                    "req",
                    "-new",
                    "-x509",
                    "-newkey",
                    "ec",
                    "-pkeyopt",
                    "ec_paramgen_curve:prime256v1",
                    "-keyout",
                    "example.key",
                    "-passout",
                    "stdin",
                    "-days",
                    "1",
                    "-subj",
                    "/CN=Ephemeral",
                    "-out",
                    "example.pem",
                ],
                Some("disposable-fixture-only"),
                "fixture generation failed",
            )
            .unwrap();
        let pem = provider.read("example.pem", MAX_ID).unwrap();
        let output = provider
            .require(
                &[
                    "x509",
                    "-in",
                    "example.pem",
                    "-noout",
                    "-fingerprint",
                    "-sha1",
                ],
                None,
                "fixture identification failed",
            )
            .unwrap();
        let hash = std::str::from_utf8(&output)
            .unwrap()
            .trim()
            .split_once('=')
            .unwrap()
            .1
            .replace(':', "");
        let listing = format!("1) {hash} \"Ephemeral\"\n2) {hash} \"Ephemeral\"");
        let mut queries = 0;
        let result = mac_inventory(&listing, |label| {
            assert_eq!(label, "Ephemeral");
            queries += 1;
            Ok(pem.clone())
        })
        .unwrap();
        assert_eq!(queries, 1);
        assert_eq!(
            result["ids"][0]["certificate"],
            certificate(&provider, "example.pem").unwrap()
        );
        assert_eq!(result["count"], 1);
        assert_eq!(
            result["ids"][0]["id"],
            native_id("keychain", &certificate(&provider, "example.pem").unwrap()).unwrap()
        );
        let invalid = listing.replace(&hash, &"0".repeat(40));
        assert!(mac_inventory(&invalid, |_| Ok(pem.clone())).is_err());
        assert_eq!(
            mac_inventory("0 valid identities found", |_| unreachable!()).unwrap(),
            json!({"ids":[],"count":0})
        );
    }

    #[test]
    fn certificate_fields_retain_der_order_and_positive_serial_sign() {
        let (dn, name) = distinguished_name(
            r"emailAddress=test@example.invalid,O=Example\, Inc,CN=QA\, Test,UID=qa",
        );
        assert_eq!(
            dn,
            "0.9.2342.19200300.100.1.1=qa, CN=QA, Test, O=Example, Inc, E=test@example.invalid"
        );
        assert_eq!(name.as_deref(), Some("QA, Test"));
        assert_eq!(certificate_serial("80"), "0080");
        assert_eq!(certificate_serial("0437"), "0437");
    }

    #[test]
    fn parses_synthetic_mac_identity_output_and_pem_blocks() {
        let text = "  1) 0123456789ABCDEF0123456789ABCDEF01234567 \"Ephemeral Signing Name\"\n     1 valid identities found";
        let rows = parse_mac_list(text).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "Ephemeral Signing Name");
        assert_eq!(
            pem_certificates(
                "initial note\n-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----\n"
            )
            .len(),
            1
        );
        assert!(parse_mac_list("1) junk \"Label\"").is_err());
    }

    #[test]
    fn parses_synthetic_windows_inventory_records() {
        assert_eq!(
            parse_windows_list(br#"[{"der":"3001AB"}]"#).unwrap(),
            vec![vec![0x30, 1, 0xab]]
        );
        assert!(parse_windows_list(br#"[{"der":"Z1"}]"#).is_err());
    }
}
