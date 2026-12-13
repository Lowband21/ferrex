//! Phone PIN enrolment and login share the desktop and Android PHC format.
//! The host owns the ephemeral challenge, Keychain signature and transport.

use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{PasswordHasher, SaltString},
};
use zeroize::Zeroizing;

/// Derive one proof off the UI thread. Inputs are UTF-8 and the decoded salt.
/// The result is a credential. Send it only with the signed challenge, then
/// discard it. Refuse invalid inputs without including them in an error.
#[uniffi::export]
pub fn derive_device_pin_proof(pin: Vec<u8>, salt: Vec<u8>) -> Option<String> {
    let pin = Zeroizing::new(pin);
    let salt = Zeroizing::new(salt);
    if pin.is_empty() || pin.len() > 512 || !(8..=48).contains(&salt.len()) {
        return None;
    }
    let text = std::str::from_utf8(&pin).ok()?;
    if text.trim().is_empty()
        || text.encode_utf16().count() > 128
        || text.chars().any(char::is_control)
    {
        return None;
    }

    // The salt is both the suffix of the material and the PHC salt.
    let mut material =
        Zeroizing::new(Vec::with_capacity(pin.len() + salt.len()));
    material.extend_from_slice(&pin);
    material.extend_from_slice(&salt);
    let phc_salt = SaltString::encode_b64(&salt).ok()?;
    let params = Params::new(65_536, 3, 1, Some(32)).ok()?;
    let hash = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(&material, &phc_salt)
        .ok()?;
    Some(hash.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_android_enrollment_and_desktop_phc_vector() {
        let phc = derive_device_pin_proof(b"2580".to_vec(), (0..16).collect());
        assert_eq!(
            phc.as_deref(),
            Some(concat!(
                "$argon2id$v=19$m=65536,t=3,p=1$AAECAwQFBgcICQoLDA0ODw$",
                "8YYMWPSVmHpyJ5RaMSrYPXIgwcO4NdiXmZYwkNdjjys"
            ))
        );
    }

    #[test]
    fn refuses_invalid_material_before_derivation() {
        for pin in [
            vec![],
            vec![0xff],
            vec![b'1'; 129],
            b"1\n2".to_vec(),
            "\u{a0} ".as_bytes().to_vec(),
        ] {
            assert!(derive_device_pin_proof(pin, vec![1; 16]).is_none());
        }
        for size in [0, 7, 49] {
            assert!(
                derive_device_pin_proof(b"2580".to_vec(), vec![0; size])
                    .is_none()
            );
        }
    }
}
