//! Exact published ferrex-tv-proof-v1 transcript. No JSON bytes are signed.
use crate::api::types::tv_authorization::{TvAction, TvCreate, TvDevice};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use uuid::Uuid;
type Result<T> = std::result::Result<T, &'static str>;
fn field(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_be_bytes());
    out.extend_from_slice(b);
}
pub fn tv_decimal(s: &str) -> Result<u64> {
    if s.is_empty()
        || (s.len() > 1 && s.starts_with('0'))
        || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("invalid_decimal");
    }
    let n = s.parse::<u64>().map_err(|_| "invalid_decimal")?;
    if n > i64::MAX as u64 {
        return Err("invalid_decimal");
    }
    Ok(n)
}
pub fn tv_decode<const N: usize>(s: &str) -> Result<[u8; N]> {
    let b = STANDARD.decode(s).map_err(|_| "invalid_encoding")?;
    if STANDARD.encode(&b) != s {
        return Err("invalid_encoding");
    }
    b.try_into().map_err(|_| "invalid_length")
}
pub fn tv_digest(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}
fn text(s: &str, max: usize) -> Result<()> {
    if s.len() > max || s.chars().any(char::is_control) {
        Err("invalid_device_text")
    } else {
        Ok(())
    }
}
pub fn tv_device_bytes(d: &TvDevice) -> Result<Vec<u8>> {
    if d.key_algorithm != "ed25519" {
        return Err("unsupported_key");
    }
    let key = tv_decode::<32>(&d.public_key)?;
    VerifyingKey::from_bytes(&key).map_err(|_| "invalid_key")?;
    text(&d.app_version, 64)?;
    text(&d.user_agent, 256)?;
    text(&d.device_name, 512)?;
    if d.device_name.chars().count() > 128 {
        return Err("invalid_device_text");
    }
    let mut hw = Vec::new();
    if let Some(s) = &d.hardware_id {
        if s.is_empty() {
            return Err("invalid_hardware_id");
        }
        text(s, 256)?;
        hw.push(1);
        hw.extend_from_slice(s.as_bytes());
    }
    let mut b = Vec::new();
    for x in [
        b"Ferrex-TV-device-v1".as_slice(),
        d.device_id.as_bytes(),
        b"ed25519",
        &key,
        d.platform.as_ref().as_bytes(),
        d.app_version.as_bytes(),
        d.device_name.as_bytes(),
        &hw,
        d.user_agent.as_bytes(),
        &[u8::from(d.remember_device)],
    ] {
        field(&mut b, x);
    }
    Ok(b)
}
fn common(domain: &str, server: Uuid) -> Vec<u8> {
    let mut b = Vec::new();
    field(&mut b, domain.as_bytes());
    b.extend_from_slice(&1u16.to_be_bytes());
    field(&mut b, server.as_bytes());
    b
}
pub fn tv_create_proof(r: &TvCreate) -> Result<Vec<u8>> {
    let mut b = common("Ferrex-TV-create-v1", r.server_id);
    field(&mut b, r.create_id.as_bytes());
    field(&mut b, &tv_decimal(&r.issued_at_ms)?.to_be_bytes());
    field(&mut b, &tv_device_bytes(&r.device)?);
    field(&mut b, &tv_digest(&tv_decode::<32>(&r.poll_secret)?));
    Ok(b)
}
pub fn tv_action_proof(
    action: &str,
    id: Uuid,
    r: &TvAction,
) -> Result<Vec<u8>> {
    let domain = match action {
        "redeem" => "Ferrex-TV-redeem-v1",
        "cancel" => "Ferrex-TV-cancel-v1",
        "abandon" => "Ferrex-TV-abandon-v1",
        _ => return Err("unsupported_action"),
    };
    if (action == "abandon") != r.original_redeem_id.is_some() {
        return Err("invalid_redemption_binding");
    }
    let digest =
        hex::decode(&r.request_digest).map_err(|_| "invalid_digest")?;
    if digest.len() != 32 || hex::encode(&digest) != r.request_digest {
        return Err("invalid_digest");
    }
    let mut b = common(domain, r.server_id);
    for x in [
        id.as_bytes().as_slice(),
        r.create_id.as_bytes(),
        r.action_id.as_bytes(),
        &tv_decimal(&r.expected_revision)?.to_be_bytes(),
        &digest,
        &tv_digest(&tv_decode::<32>(&r.poll_secret)?),
    ] {
        field(&mut b, x);
    }
    if let Some(id) = r.original_redeem_id {
        field(&mut b, id.as_bytes());
    }
    Ok(b)
}
pub fn tv_verify(
    public_key: &str,
    signature: &str,
    message: &[u8],
) -> Result<()> {
    let key = VerifyingKey::from_bytes(&tv_decode::<32>(public_key)?)
        .map_err(|_| "invalid_key")?;
    let sig = Signature::from_bytes(&tv_decode::<64>(signature)?);
    key.verify_strict(message, &sig)
        .map_err(|_| "invalid_proof")
}
