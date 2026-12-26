//! Agile password key envelopes and package segments (MS-OFFCRYPTO 2.3.4.10–15).
use crate::{
    Error,
    agile::{Descriptor, Params, PasswordKey},
    crypto::{Hash, Mode, Secret, random, transform},
    invalid,
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

// Domain identifiers from sections 2.3.4.13 and 2.3.4.14, in file byte order.
const CHALLENGE: [u8; 8] = 0xfea7_d276_3b4b_9e79u64.to_be_bytes();
const RESPONSE: [u8; 8] = 0xd7aa_0f6d_3061_344eu64.to_be_bytes();
const WRAPPED: [u8; 8] = 0x146e_0be7_abac_d0d6u64.to_be_bytes();
const MAC_SECRET: [u8; 8] = 0x5fb2_ad01_0cb9_e1f6u64.to_be_bytes();
const MAC_TAG: [u8; 8] = 0xa067_7f02_b22c_8433u64.to_be_bytes();

fn prefix(bytes: &[u8]) -> [u8; 16] {
    let mut iv = [0x36; 16];
    let n = bytes.len().min(iv.len());
    iv[..n].copy_from_slice(&bytes[..n]);
    iv
}

impl Params {
    fn fresh() -> Result<Self, Error> {
        Ok(Self { hash: Hash::Sha512, key_bytes: 32, salt: random(16)?.to_vec() })
    }

    fn vector(&self, label: &[u8]) -> [u8; 16] {
        self.hash.vector(&self.salt, label)
    }

    fn wrap(&self, seed: &[u8], label: &[u8], value: &[u8], mode: Mode) -> Result<Secret, Error> {
        let mut derived = self.hash.bytes(seed, label);
        derived.resize(self.key_bytes, 0x36);
        field(&derived, &prefix(&self.salt), value, mode)
    }
}

fn field(key: &[u8], iv: &[u8; 16], value: &[u8], mode: Mode) -> Result<Secret, Error> {
    let mut out = Zeroizing::new(vec![0; value.len().next_multiple_of(16)]);
    out[..value.len()].copy_from_slice(value);
    transform(key, Some(iv), &mut out, mode)?;
    Ok(out)
}

pub fn unlock(desc: &Descriptor, password: &str) -> Result<Secret, Error> {
    let record = &desc.password;
    let p = &record.params;
    let seed = p.hash.password(&p.salt, password, record.spin_count);
    let open = |label: &[u8], value: &[u8]| p.wrap(&seed, label, value, Mode::Read);
    let challenge = open(&CHALLENGE, &record.verifier_input)?;
    let response = open(&RESPONSE, &record.verifier_hash)?;
    let digest = p.hash.bytes(&challenge[..p.salt.len()], &[]);
    if !bool::from(digest.ct_eq(&response[..digest.len()])) {
        return Err(Error::WrongPassword);
    }
    let mut secret = open(&WRAPPED, &record.key_value)?;
    secret.truncate(desc.data.key_bytes);
    Ok(secret)
}

pub fn authenticate(desc: &Descriptor, key: &[u8], package: &[u8]) -> Result<(), Error> {
    let spec = &desc.data;
    let mut secret = field(key, &spec.vector(&MAC_SECRET), &desc.hmac_key, Mode::Read)?;
    let expected = field(key, &spec.vector(&MAC_TAG), &desc.hmac_value, Mode::Read)?;
    // Producers use either the salt length or the hash length. Discard
    // padding beyond the digest size on non-block-aligned hash schemes.
    secret.truncate(spec.hash.size());
    let computed = spec.hash.mac(&secret, package)?;
    if !bool::from(computed.ct_eq(&expected[..computed.len()])) {
        return Err(invalid("package integrity check failed"));
    }
    Ok(())
}

pub fn segments(spec: &Params, secret: &[u8], body: &mut [u8], mode: Mode) -> Result<(), Error> {
    for (index, segment) in body.chunks_mut(4096).enumerate() {
        let counter = u32::try_from(index).map_err(|_| Error::TooLarge("segment index".into()))?;
        transform(secret, Some(&spec.vector(&counter.to_le_bytes())), segment, mode)?;
    }
    Ok(())
}

pub fn seal(stream: &mut [u8], password: &str, spin_count: u32) -> Result<Descriptor, Error> {
    let data = Params::fresh()?;
    let params = Params::fresh()?;
    let secret = random(data.key_bytes)?;
    let challenge = random(params.salt.len())?;
    let seed = params.hash.password(&params.salt, password, spin_count);
    let encrypt = |label: &[u8], value: &[u8]| params.wrap(&seed, label, value, Mode::Write).map(|r| r.to_vec());
    let password = PasswordKey {
        spin_count,
        verifier_input: encrypt(&CHALLENGE, &challenge)?,
        verifier_hash: encrypt(&RESPONSE, &params.hash.bytes(&challenge, &[]))?,
        key_value: encrypt(&WRAPPED, &secret)?,
        params,
    };
    segments(&data, &secret, &mut stream[8..], Mode::Write)?;
    let mac_key = random(data.hash.size())?;
    let mac = data.hash.mac(&mac_key, stream)?;
    let hmac_key = field(&secret, &data.vector(&MAC_SECRET), &mac_key, Mode::Write)?.to_vec();
    let hmac_value = field(&secret, &data.vector(&MAC_TAG), &mac, Mode::Write)?.to_vec();
    Ok(Descriptor { data, password, hmac_key, hmac_value })
}
