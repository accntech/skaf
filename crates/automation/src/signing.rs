use baya_pdf_engine::js::SignEvent;
use baya_pdf_engine::sign::{self, Certificate, DigitalId, Modification, Name, PrivateKey};
use baya_pdf_engine::{SignOptions, SignatureInfo, SignatureStatus};
use serde_json::{Value, json};

use crate::{Args, Automation, Result, failed, write_atomic};

/// The name the EU Trusted List file is loaded under (`sign_trust eu_trusted_list`).
const EU_LIST: &str = "EU Trusted List";

use super::printing::bad;
use baya_pdf_engine::{DocId, Document};
use std::collections::{BTreeMap, HashSet};
const MAX_LABEL_CHARS: usize = 200;

fn appearance_arg(v: &Value) -> Result<sign::Appearance> {
    let mut config = sign::Appearance::default();
    let fields = [
        ("name", &mut config.name),
        ("date", &mut config.date),
        ("reason", &mut config.reason),
        ("location", &mut config.location),
        ("distinguished_name", &mut config.distinguished_name),
        ("labels", &mut config.labels),
    ];
    let names = || fields.iter().map(|f| f.0).collect::<Vec<_>>().join(", ");
    let opts = v.as_object().ok_or_else(|| bad(format!("appearance must be an object of true/false items ({})", names())))?;
    if let Some(k) = opts.keys().find(|k| !fields.iter().any(|(key, _)| key == k)) {
        return Err(bad(format!("unknown appearance item {k:?} ({})", names())));
    }
    for (key, slot) in fields {
        if let Some(raw) = opts.get(key) {
            *slot = raw.as_bool().ok_or_else(|| bad(format!("appearance.{key} must be true or false")))?
        }
    }
    Ok(config)
}
fn labels_arg(v: &Value) -> Result<sign::AppearanceLabels> {
    let mut words = sign::AppearanceLabels::default();
    let fields = [
        ("signed_by", &mut words.signed_by),
        ("distinguished_name", &mut words.distinguished_name),
        ("reason", &mut words.reason),
        ("location", &mut words.location),
        ("date", &mut words.date),
    ];
    let names = || fields.iter().map(|f| f.0).collect::<Vec<_>>().join(", ");
    let opts = v.as_object().ok_or_else(|| bad(format!("labels must be an object of strings ({})", names())))?;
    if let Some(key) = opts.keys().find(|k| !fields.iter().any(|(key, _)| key == k)) {
        return Err(bad(format!("unknown label {key:?} ({})", names())));
    }
    for (key, slot) in fields {
        let Some(raw) = opts.get(key) else { continue };
        let text = raw.as_str().ok_or_else(|| bad(format!("labels.{key} must be a string")))?;
        if text.chars().nth(MAX_LABEL_CHARS).is_some() {
            return Err(bad(format!("labels.{key} is longer than {MAX_LABEL_CHARS} characters")));
        }
        text.clone_into(slot)
    }
    if let Some((key, ch)) = words.first_undrawable() {
        let why = baya_pdf_engine::undrawable_message(&format!("the {key} label of the visible signature"), ch);
        return Err(bad(format!("labels.{key}: {why}")));
    }
    Ok(words)
}
pub(crate) fn cert_json(cert: &Certificate) -> Value {
    let subject = &cert.subject;
    json!({"subject":subject.display(),"email":subject.email(),"issuer":cert.issuer.display(),"name":cert.display_name(),"key":cert.public_key.describe(),"serial":cert.serial_hex(),"sha256":cert.fingerprint(),"self_signed":cert.is_self_signed(),"valid_to":cert.not_after.to_string(),"valid_from":cert.not_before.to_string()})
}
fn signature(doc: &Document, s: &SignatureInfo) -> Value {
    let status = match (s.signed, s.status) {
        (false, _) => "unsigned",
        (_, SignatureStatus::Valid) => "valid",
        (_, SignatureStatus::Invalid) => "invalid",
        (_, SignatureStatus::Unknown) => "unknown",
    };
    let rect = s.page.zip(s.rect).filter(|_| s.visible).and_then(|(i, [x, y, r, t])| {
        let page = doc.info.pages.get(i)?;
        let a = page.user_to_view(x as f32, t as f32);
        let b = page.user_to_view(r as f32, y as f32);
        Some([a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])])
    });
    let (kind, changes): (&str, &[&str]) = match &s.modification {
        Modification::Allowed(list) => ("allowed", list),
        Modification::Disallowed(list) => ("disallowed", list),
        Modification::None => ("none", &[]),
    };
    let mut row = json!({"field":s.field,"signed":s.signed,"status":status,"read_only":s.read_only,"signer":s.signer,"summary":s.summary(),"date":s.date,"contact":s.contact,"reason":s.reason,"location":s.location,"certify":s.certify,"visible":s.visible,"rect":rect,"page":s.page.map(|n|n.saturating_add(1)),"revision":s.revision,"verdict_shown":s.verdict_shown,"algorithm":s.algorithm,"sub_filter":s.sub_filter,"timestamp":s.timestamp,"timestamp_time":s.timestamp_time.map(|t|t.to_string()),"changes":changes,"modification":kind});
    row["certificate"] = s.certificate.as_ref().map_or(Value::Null, cert_json);
    row["chain"] = Value::Array(s.chain.iter().skip(1).map(cert_json).collect());
    row["details"] = Value::Array(s.details.iter().map(|d| json!(d.message)).collect());
    row
}
fn level(v: &Value) -> Result<u8> {
    if let Some(name) = v.as_str() {
        return match name {
            "no_changes" => Ok(1),
            "form_fill" => Ok(2),
            "comments" => Ok(3),
            _ => Err(bad(format!("unknown certify level {name:?} (no_changes, form_fill, comments)"))),
        };
    }
    match v.as_u64() {
        Some(n @ 1..=3) => Ok(n as u8),
        _ => Err(bad("certify must be 1, 2 or 3")),
    }
}
impl Automation {
    pub(crate) fn sign_list(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let mut count = 0;
        let mut valid = true;
        let mut rows = Vec::with_capacity(doc.signatures.len());
        for item in doc.signatures.iter() {
            if item.signed {
                count += 1;
                valid &= item.status == SignatureStatus::Valid
            }
            rows.push(signature(doc, item))
        }
        let mut out = json!({"signed":count,"all_valid":count!=0&&valid,"count":rows.len()});
        out["signatures"] = Value::Array(rows);
        Ok(out)
    }
    pub(crate) fn sign_id_create(&mut self, a: &Args) -> Result<Value> {
        let common = a.str("name")?.trim();
        if common.is_empty() {
            return Err(bad("name must not be empty"));
        }
        let password = a.str("password")?;
        let required = sign::pkcs12::MIN_PASSWORD_CHARS;
        if password.chars().take(required).count() != required {
            return Err(bad(format!("the password must have at least {required} characters")));
        }
        let target = self.resolve(a.str("path")?, true)?;
        let attr = |k| a.opt_str(k).map(Option::unwrap_or_default);
        let owner = Name::build(common, attr("unit")?, attr("organization")?, attr("email")?, attr("country")?);
        let years = a.opt_int("years")?.unwrap_or(5).clamp(1, 50) as u32;
        let key = match a.opt_str("key")? {
            Some("p256") => PrivateKey::generate_p256(),
            Some("rsa4096") => PrivateKey::generate_rsa(4096),
            Some("rsa3072") => PrivateKey::generate_rsa(3072),
            Some("rsa2048") | None => PrivateKey::generate_rsa(2048),
            Some(tag) => return Err(bad(format!("unknown key {tag:?} (rsa2048, rsa3072, rsa4096, p256)"))),
        }
        .map_err(failed)?;
        let timestamp = self.session.now_secs();
        let hash = sign::keys::DigestAlg::Sha256.digest(&[common.as_bytes(), &timestamp.to_be_bytes()]);
        let certificate = Certificate::self_signed(&owner, &key, sign::Time::from_unix(timestamp), years, &hash[..8]).map_err(failed)?;
        let identity = DigitalId { key, certificate, friendly_name: Some(common.into()), chain: vec![] };
        write_atomic(&target, &sign::pkcs12::write(&identity, password).map_err(failed)?)?;
        let mut response = json!({"path":target.to_string_lossy()});
        response["certificate"] = cert_json(&identity.certificate);
        Ok(response)
    }
    fn open_id(&self, a: &Args) -> Result<DigitalId> {
        let source = a.str("id")?;
        match source.split_once(':').map(|pair| pair.0) {
            Some("windows") => {
                #[cfg(target_os = "windows")]
                return sign::windows::find(source).map_err(failed);
                #[cfg(not(target_os = "windows"))]
                return Err(failed(format!("{source}: Windows certificate store identities are only available on Windows")));
            }
            Some("keychain") => {
                #[cfg(target_os = "macos")]
                return sign::keychain::find(source).map_err(failed);
                #[cfg(not(target_os = "macos"))]
                return Err(failed(format!("{source}: Keychain identities are only available on macOS")));
            }
            _ => {}
        }
        let password = a.opt_str("password")?.unwrap_or_default();
        let resolved = self.resolve(source, false)?;
        match sign::pkcs12::open(&crate::read_input(&resolved)?, password) {
            Err(sign::SignError::WrongPassword) => Err(bad("the digital ID password is incorrect")),
            other => other.map_err(failed),
        }
    }

    fn signature_graphic(&self, value: &Value) -> Result<sign::Graphic> {
        const MESSAGE: &str = "graphic must be an object with exactly one of image (a PNG or JPEG path), text, or strokes";
        let (mode, raw) = value.as_object().filter(|v| v.len() == 1).and_then(|v| v.iter().next()).ok_or_else(|| bad(MESSAGE))?;
        match mode.as_str() {
            "image" => {
                let resolved = self.resolve(raw.as_str().ok_or_else(|| bad("graphic.image must be a path"))?, false)?;
                let handle = std::fs::File::open(&resolved).map_err(|e| bad(format!("graphic.image {}: {e}", resolved.display())))?;
                baya_pdf_engine::SignatureImage::read(handle).map(|image| image.graphic()).map_err(|e| bad(e.to_string()))
            }
            "text" => {
                let name = raw.as_str().ok_or_else(|| bad("graphic.text must be a string"))?;
                if let Some(ch) = baya_pdf_engine::script_missing(name) {
                    return Err(bad(format!(
                        "the signature script font can't draw \"{}\" (U+{:04X}) in graphic.text; type it in Latin, Cyrillic or Greek letters, or pass graphic.image instead",
                        ch.escape_debug(),
                        u32::from(ch)
                    )));
                }
                baya_pdf_engine::typed_signature_graphic(name).ok_or_else(|| {
                    bad(format!(
                        "graphic.text {name:?} has nothing the script font can draw (at most {} characters)",
                        baya_pdf_engine::MAX_SIGNATURE_CHARS
                    ))
                })
            }
            "strokes" => {
                let invalid = || bad("graphic.strokes must be strokes of [x, y] points");
                let mut strokes = vec![];
                for stroke in raw.as_array().ok_or_else(invalid)? {
                    let points = stroke.as_array().ok_or_else(invalid)?;
                    let mut path = Vec::with_capacity(points.len());
                    for point in points {
                        let [x, y] = point.as_array().map(Vec::as_slice).unwrap_or_default() else { return Err(invalid()) };
                        path.push([x.as_f64().ok_or_else(invalid)?, y.as_f64().ok_or_else(invalid)?])
                    }
                    strokes.push(path)
                }
                Ok(sign::Graphic::Strokes(strokes))
            }
            _ => Err(bad(MESSAGE)),
        }
    }
    fn sign_options(&self, a: &Args) -> Result<SignOptions> {
        let pages = &self.doc(a)?.info.pages;
        let page = match a.opt_int("page")? {
            None => 0,
            Some(n) => usize::try_from(n)
                .ok()
                .and_then(|i| i.checked_sub(1))
                .filter(|&i| i < pages.len())
                .ok_or_else(|| bad(format!("page {n} does not exist")))?,
        };
        let rect = if let Some(bounds) = a.nums("rect")? {
            let sheet = pages.get(page).ok_or_else(|| bad("the document has no page to put the signature on"))?;
            let area = crate::comments::rect_to_user(sheet, bounds);
            if !area.iter().all(|n| n.is_finite()) || area[2] - area[0] < 4. || area[3] - area[1] < 4. {
                return Err(bad("the signature rectangle is too small"));
            }
            Some(area)
        } else {
            None
        };
        let opt = |key| a.opt_str(key).map(|v| v.map(str::to_owned));
        let field = opt("field")?;
        if field.is_none() && rect.is_none() {
            if let Some(g) = a.get("graphic") {
                return Err(bad(format!("graphic {g} needs a visible signature: pass rect or field")));
            }
            for k in ["appearance", "labels"] {
                if a.get(k).is_some() {
                    return Err(bad(format!("{k} needs a visible signature: pass rect or field")));
                }
            }
        }
        Ok(SignOptions {
            page,
            rect,
            field,
            graphic: a.get("graphic").map(|v| self.signature_graphic(v)).transpose()?,
            appearance: a.get("appearance").map(appearance_arg).transpose()?.unwrap_or_default(),
            appearance_labels: a.get("labels").map(labels_arg).transpose()?.unwrap_or_default(),
            certify: a.get("certify").map(level).transpose()?,
            contact: opt("contact")?,
            reason: opt("reason")?,
            location: opt("location")?,
            ..Default::default()
        })
    }
    fn before_sign(&mut self, id: DocId, field: &str) -> Result<(bool, Vec<Value>)> {
        let snapshot = |doc: &Document| doc.form.iter().map(|f| (f.name.clone(), (f.value.clone(), f.read_only()))).collect::<BTreeMap<_, _>>();
        let prior = self.session.get(id).map(snapshot).unwrap_or_default();
        if !self.session.run_sign_event(id, field, SignEvent::Before).map_err(failed)? {
            return Ok((false, vec![]));
        }
        let mut changed = vec![];
        for (k, current) in self.session.get(id).map(snapshot).unwrap_or_default() {
            if prior.get(&k) == Some(&current) {
                continue;
            }
            let (prev, locked) = prior.get(&k).map_or((&[][..], false), |(v, b)| (v.as_slice(), *b));
            changed.push(json!({"field":k,"before":prev,"after":current.0,"read_only":current.1,"read_only_before":locked}))
        }
        Ok((true, changed))
    }
    pub(crate) fn sign_document(&mut self, a: &Args) -> Result<Value> {
        let opts = self.sign_options(a)?;
        let destination = self.resolve(a.str("out")?, true)?;
        let id = self.doc(a)?.id;
        let field = a.opt_str("field")?;
        let run = a.opt_bool("run_form_scripts")? == Some(true);
        let identity = self.open_id(a)?;
        let event = |f: &str, e| self.session.sign_event_scripted(id, f, e);
        let (pre, post) = field.map(|f| (event(f, SignEvent::Before), event(f, SignEvent::After))).unwrap_or_default();
        let (before, changed) = if let Some(f) = field.filter(|_| run && pre) { self.before_sign(id, f)? } else { (false, vec![]) };
        let result = self
            .session
            .sign(id, &identity, opts)
            .map_err(|err| match err {
                baya_pdf_engine::EditError::Sign(why) if why.starts_with("the signature graphic") => bad(why),
                reason => failed(reason),
            })
            .and_then(|pdf| {
                write_atomic(&destination, &pdf)?;
                Ok(pdf)
            });
        drop(identity);
        let bytes = result.inspect_err(|_| {
            if before {
                let _ = self.session.undo(id);
                let _ = self.session.take_js_output(id);
            }
        })?;
        let size = bytes.len();
        self.session.mark_signed(id, bytes, Some(destination.to_string_lossy().into_owned())).map_err(failed)?;
        let ran = field.filter(|_| run).map(|name| self.session.run_sign_event(id, name, SignEvent::After)).transpose();
        let mut output = self.session.take_js_output(id);
        let after = match ran {
            Ok(done) => done.unwrap_or(false),
            Err(e) => {
                output.errors.push(format!("the postSign step couldn't finish: {e}"));
                true
            }
        };
        let doc = self.doc(a)?;
        let mut out = json!({"bytes":size,"path":destination.to_string_lossy()});
        out["signature"] = doc.signatures.iter().filter(|s| s.signed).max_by_key(|s| s.revision).map_or(Value::Null, |s| signature(doc, s));
        if before || after {
            let alerts: Vec<_> = output.alerts.iter().map(crate::a11y::form_tools::alert_json).collect();
            out["form_scripts"] = json!({"changed":changed,"alerts":alerts,"errors":output.errors,"after_signing":after,"before_signing":before,"unsaved_changes":doc.dirty})
        } else if pre || post {
            out["form_scripts"] = json!({"skipped":true,"why":"the field has signing scripts; pass run_form_scripts: true to run them"})
        }
        Ok(out)
    }

    fn certificate_file(&self, path: &str, a: &Args) -> Result<Vec<Certificate>> {
        let resolved = self.resolve(path, false)?;
        let data = crate::read_input(&resolved)?;
        if resolved.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pfx") || ext.eq_ignore_ascii_case("p12")) {
            let identity = sign::pkcs12::open(&data, a.opt_str("password")?.unwrap_or_default()).map_err(failed)?;
            let mut out = Vec::with_capacity(1 + identity.chain.len());
            out.push(identity.certificate);
            out.extend(identity.chain);
            Ok(out)
        } else {
            sign::x509::load_certificates(&data).map_err(failed)
        }
    }
    pub(crate) fn sign_trust(&mut self, a: &Args) -> Result<Value> {
        let clear = a.opt_bool("clear")? == Some(true);
        let files = if let Some(v) = a.get("paths") { v.as_array().ok_or_else(|| bad("paths must be an array"))?.as_slice() } else { &[] };
        let replacement = if clear || !files.is_empty() {
            let mut next = if clear { vec![] } else { self.session.trusted_certificates().to_vec() };
            let mut seen: HashSet<_> = next.iter().map(Certificate::fingerprint).collect();
            for raw in files {
                let requested = raw.as_str().ok_or_else(|| bad("paths must be strings"))?;
                next.extend(self.certificate_file(requested, a)?.into_iter().filter(|cert| seen.insert(cert.fingerprint())));
            }
            Some(next)
        } else {
            None
        };
        let list = match a.get("eu_trusted_list") {
            None => None,
            Some(Value::Bool(false)) => Some(None),
            Some(Value::String(path)) => {
                let resolved = self.resolve(path, false)?;
                let bytes = baya_pdf_engine::input::read_limited(&resolved, sign::trust::MAX_LIST_BYTES as u64)
                    .map_err(|e| failed(format!("{}: {e}", resolved.display())))?;
                let parsed = sign::trust::TrustList::from_bytes(EU_LIST, &bytes).map_err(failed)?;
                Some(Some(parsed))
            }
            _ => return Err(bad("eu_trusted_list must be the path of a trust list file, or false")),
        };
        if replacement.is_some() || list.is_some() {
            self.session.update_trust(|store| {
                if let Some(next) = replacement {
                    store.certs = next
                }
                if let Some(change) = list {
                    if let Some(add) = change { store.add_list(add) } else { store.remove_list(EU_LIST) }
                }
            })
        }
        let mut out = json!({});
        out["trusted"] = Value::Array(self.session.trusted_certificates().iter().map(cert_json).collect());
        out["trust_lists"] =
            Value::Array(self.session.trust_lists().iter().map(|group| json!({"certificates":group.certs.len(),"name":group.name})).collect());
        Ok(out)
    }
}
