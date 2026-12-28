//! Authenticator keys and recovery codes. The database and the account
//! mirror never need a bare seed. Like passwords these survive token-key
//! rotation and require the server's original password pepper.
use super::AuthCrypto;
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Result, anyhow, ensure};
use constant_time_eq::constant_time_eq;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, Mac};
use rand::{TryRngCore, rngs::OsRng};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

const SEED_BYTES: usize = 20;
const STEP_SECONDS: i64 = 30;
const SETUP_SECONDS: i64 = 600;

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| anyhow!("random source unavailable"))?;
    Ok(bytes)
}

/// An encrypted setup ticket is good only for the account and session
/// which requested it. It is never itself usable as a stored authenticator.
pub(crate) fn setup_context(account: Uuid, session: Uuid) -> String {
    format!("ferrex/totp/setup/v1/{account}/{session}")
}

fn context(account: Uuid) -> String {
    format!("ferrex/totp/enrolled/v1/{account}")
}

impl AuthCrypto {
    fn factor_key(&self, label: &[u8]) -> Zeroizing<[u8; 32]> {
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(&self.password_pepper)
                .expect("HMAC accepts all key lengths");
        mac.update(label);
        Zeroizing::new(mac.finalize().into_bytes().into())
    }

    fn cipher(&self) -> Aes256Gcm {
        let key = self.factor_key(b"ferrex/totp/encryption/v1");
        Aes256Gcm::new((&*key).into())
    }

    fn seal(&self, data: &[u8], binding: &str) -> Result<Vec<u8>> {
        let nonce = random::<12>()?;
        let payload = Payload {
            msg: data,
            aad: binding.as_bytes(),
        };
        let encrypted = self
            .cipher()
            .encrypt(Nonce::from_slice(&nonce), payload)
            .map_err(|_| anyhow!("could not encrypt authenticator"))?;
        let mut sealed = nonce.to_vec();
        sealed.extend(encrypted);
        Ok(sealed)
    }

    fn open(&self, sealed: &[u8], binding: &str) -> Option<Zeroizing<Vec<u8>>> {
        let (nonce, msg) = sealed.split_at_checked(12)?;
        let payload = Payload {
            msg,
            aad: binding.as_bytes(),
        };
        self.cipher()
            .decrypt(Nonce::from_slice(nonce), payload)
            .ok()
            .map(Zeroizing::new)
    }

    /// The base32 key for the app and an opaque ticket for confirmation.
    pub(crate) fn start_authenticator(
        &self,
        account: Uuid,
        session: Uuid,
        now: i64,
    ) -> Result<(String, String)> {
        let seed = Zeroizing::new(random::<SEED_BYTES>()?);
        let mut ticket = Zeroizing::new(now.to_be_bytes().to_vec());
        ticket.extend_from_slice(&*seed);
        let ticket = self.seal(&ticket, &setup_context(account, session))?;
        Ok((BASE32_NOPAD.encode(&*seed), hex::encode(ticket)))
    }

    pub(crate) fn confirm_authenticator(
        &self,
        account: Uuid,
        session: Uuid,
        ticket: &str,
        code: &str,
        now: i64,
    ) -> Result<Option<(Vec<u8>, i64)>> {
        if ticket.len() != (12 + 8 + SEED_BYTES + 16) * 2 {
            return Ok(None);
        }
        let Some(bytes) = hex::decode(ticket)
            .ok()
            .and_then(|t| self.open(&t, &setup_context(account, session)))
        else {
            return Ok(None);
        };
        let (started, seed) = bytes.split_at(8);
        let started = i64::from_be_bytes(started.try_into()?);
        if !(0..SETUP_SECONDS).contains(&now.saturating_sub(started)) {
            return Ok(None);
        }
        let Some(step) = matched_step(seed, code, now, -1) else {
            return Ok(None);
        };
        Ok(Some((self.seal(seed, &context(account))?, step)))
    }

    pub(crate) fn authenticate_code(
        &self,
        account: Uuid,
        sealed: &[u8],
        code: &str,
        now: i64,
        last: i64,
    ) -> Result<Option<i64>> {
        let seed = self
            .open(sealed, &context(account))
            .ok_or_else(|| anyhow!("could not open authenticator"))?;
        ensure!(seed.len() == SEED_BYTES, "invalid authenticator key");
        Ok(matched_step(&seed, code, now, last))
    }

    fn recovery_digest(&self, account: Uuid, code: &str) -> String {
        let key = self.factor_key(b"ferrex/totp/recovery/v1");
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&*key)
            .expect("HMAC accepts all key lengths");
        mac.update(account.as_bytes());
        mac.update(code.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }

    pub(crate) fn recovery_codes(
        &self,
        account: Uuid,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let mut codes = Vec::with_capacity(10);
        let mut hashes = Vec::with_capacity(10);
        for _ in 0..10 {
            let raw = BASE32_NOPAD.encode(&random::<10>()?);
            hashes.push(self.recovery_digest(account, &raw));
            codes.push(format!(
                "{}-{}-{}-{}",
                &raw[..4],
                &raw[4..8],
                &raw[8..12],
                &raw[12..]
            ));
        }
        Ok((codes, hashes))
    }

    pub(crate) fn use_recovery_code(
        &self,
        account: Uuid,
        code: &str,
        hashes: &mut Vec<String>,
    ) -> bool {
        if code.len() > 32 {
            return false;
        }
        let code = code.replace(['-', ' '], "").to_ascii_uppercase();
        if code.len() != 16 {
            return false;
        }
        let wanted = self.recovery_digest(account, &code);
        let count = hashes.len();
        hashes
            .retain(|one| !constant_time_eq(one.as_bytes(), wanted.as_bytes()));
        hashes.len() < count
    }
}

/// Accept a clock error of one period either way. Saving the highest step
/// under the account lock prevents reuse even across the clock boundary.
fn matched_step(seed: &[u8], code: &str, now: i64, last: i64) -> Option<i64> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let current = now.div_euclid(STEP_SECONDS);
    let mut found = None;
    for step in (current - 1)..=(current + 1) {
        if step < 0 {
            continue;
        }
        let expected = generate(seed, step as u64);
        if constant_time_eq(code.as_bytes(), expected.as_bytes()) && step > last
        {
            found = Some(step);
        }
    }
    found
}

fn generate(seed: &[u8], step: u64) -> String {
    use totp_rs::{Algorithm, TOTP};
    TOTP::new_unchecked(
        Algorithm::SHA1,
        6,
        1,
        STEP_SECONDS as u64,
        seed.to_vec(),
    )
    .generate(step * STEP_SECONDS as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_6238_sha1_six_digits_and_replay_window() {
        let seed = b"12345678901234567890";
        for (time, code) in [
            (59, "287082"),
            (1111111109, "081804"),
            (1111111111, "050471"),
            (1234567890, "005924"),
            (2000000000, "279037"),
            (20000000000, "353130"),
        ] {
            let step = time / STEP_SECONDS;
            for now in [time - 30, time, time + 30] {
                assert_eq!(matched_step(seed, code, now, step - 1), Some(step));
                assert_eq!(matched_step(seed, code, now, step), None);
            }
            assert_eq!(matched_step(seed, code, time + 60, -1), None);
        }
        assert_eq!(matched_step(seed, " 287082", 59, -1), None);
    }

    #[test]
    fn tickets_expire_and_cannot_be_moved_or_used_as_keys() {
        let crypto = AuthCrypto::new("pepper", "key").unwrap();
        let (user, actor) = (Uuid::now_v7(), Uuid::now_v7());
        let (key, ticket) =
            crypto.start_authenticator(user, actor, 60).unwrap();
        let bytes = BASE32_NOPAD.decode(key.as_bytes()).unwrap();
        let code = generate(&bytes, 2);
        let confirm = |u, a, t: &str, code: &str, now| {
            crypto.confirm_authenticator(u, a, t, code, now).unwrap()
        };
        assert!(confirm(actor, user, &ticket, &code, 60).is_none());
        assert!(confirm(user, user, &ticket, &code, 60).is_none());
        assert!(
            confirm(user, actor, &ticket, &generate(&bytes, 22), 660).is_none()
        );
        assert!(confirm(user, actor, "invalid", &code, 60).is_none());
        let (sealed, step) = confirm(user, actor, &ticket, &code, 60).unwrap();
        assert_eq!(step, 2);
        assert!(
            crypto
                .authenticate_code(user, &sealed, &code, 60, step)
                .unwrap()
                .is_none()
        );
        assert!(
            crypto
                .authenticate_code(actor, &sealed, &code, 60, -1)
                .is_err()
        );
        assert!(
            crypto
                .authenticate_code(
                    user,
                    &hex::decode(ticket).unwrap(),
                    &code,
                    60,
                    -1
                )
                .is_err()
        );
        let next = generate(&bytes, 3);
        let rotated = AuthCrypto::new("pepper", "different").unwrap();
        assert_eq!(
            rotated
                .authenticate_code(user, &sealed, &next, 90, step)
                .unwrap(),
            Some(3)
        );
    }

    #[test]
    fn recovery_codes_are_independent_and_consumable_once() {
        let crypto = AuthCrypto::new("pepper", "key").unwrap();
        let user = Uuid::now_v7();
        let (codes, mut hashes) = crypto.recovery_codes(user).unwrap();
        assert_eq!(codes.len(), 10);
        assert!(!crypto.use_recovery_code(
            Uuid::now_v7(),
            &codes[0],
            &mut hashes
        ));
        for code in codes {
            assert!(!hashes.contains(&code));
            assert!(crypto.use_recovery_code(
                user,
                &code.to_lowercase(),
                &mut hashes
            ));
            assert!(!crypto.use_recovery_code(user, &code, &mut hashes));
        }
        assert!(hashes.is_empty());
    }
}
