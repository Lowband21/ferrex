//! Authentication DTOs shared at the player API boundary.

use ferrex_core::{
    domain::users::auth::device::DeviceInfo,
    player_prelude::{User, UserPermissions},
};
use serde::Serialize;
use uuid::Uuid;

pub use ferrex_core::api::types::device_enrollment::EnrollmentPurpose;
pub use ferrex_player_foundation::auth::{
    DeviceAuthStatus, DeviceTrustPolicyResponse, PasswordPolicyResponse,
    PinPolicyResponse, SetupStatus,
};

/// Authenticated player identity and permission state returned by login flows.
#[derive(Debug, Clone)]
pub struct PlayerAuthResult {
    pub user: User,
    pub permissions: UserPermissions,
    pub device_has_pin: bool,
    pub pin_enrollment: Option<EnrollmentPurpose>,
}

/// Scope for updating remember-device/auto-login preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoLoginScope {
    /// Only update device-local state (trust record, cache).
    DeviceOnly,
    /// Update both device-local state and the user-wide server preference.
    UserDefault,
}

/// A browser handoff and local credentials are mutually exclusive.
/// Never derive Debug here. Even a one-time recovery code is a secret.
#[derive(Serialize)]
#[serde(untagged)]
pub enum DeviceSignIn {
    Password {
        username: String,
        password: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        two_factor_code: Option<String>,
    },
    Provider {
        oidc_code: String,
    },
}

/// Device login request accepted by the server auth API.
#[derive(Serialize)]
pub struct DeviceLoginRequest {
    #[serde(flatten)]
    pub sign_in: DeviceSignIn,
    pub device_info: Option<DeviceInfo>,
    pub remember_device: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_key_alg: Option<String>,
}

impl std::fmt::Debug for DeviceSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceSignIn(..)")
    }
}

impl std::fmt::Debug for DeviceLoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceLoginRequest")
            .field("remember_device", &self.remember_device)
            .finish_non_exhaustive()
    }
}

/// PIN login request accepted by the server auth API.
#[derive(Debug, Serialize)]
pub struct PinLoginRequest {
    /// Server-side device session id returned by `/auth/device/login`.
    pub device_id: Uuid,
    /// Client-derived PIN proof (PHC string).
    pub client_proof: String,
    pub challenge_id: Uuid,
    pub device_signature: String,
}

/// Device PIN setup/change request accepted by the server auth API.
#[derive(Debug, Serialize)]
pub struct SetPinRequest {
    /// Server-side device session id returned by `/auth/device/login`.
    pub device_id: Uuid,
    /// Client-derived PIN proof (PHC string).
    pub client_proof: String,
    pub challenge_id: Uuid,
    pub device_signature: String,
}

#[cfg(test)]
mod sign_in_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn local_and_federated_proofs_are_separate_and_redacted() {
        let request = |sign_in| DeviceLoginRequest {
            sign_in,
            device_info: None,
            remember_device: false,
            device_public_key: None,
            device_key_alg: None,
        };
        let password = |code| {
            request(DeviceSignIn::Password {
                username: "viewer".into(),
                password: "secret".into(),
                two_factor_code: code,
            })
        };
        let plain = password(None);
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            json!({"username":"viewer", "password":"secret","remember_device":false,"device_info":null})
        );
        let local = password(Some("012345".into()));
        let json = serde_json::to_value(&local).unwrap();
        assert_eq!(json["two_factor_code"], "012345");
        assert!(json.get("oidc_code").is_none());
        let provider = request(DeviceSignIn::Provider {
            oidc_code: "player-code".into(),
        });
        assert_eq!(
            serde_json::to_value(&provider).unwrap(),
            json!({"oidc_code":"player-code","remember_device":false,"device_info":null})
        );
        for req in [plain, local, provider] {
            let debug = format!("{req:?} {:?}", req.sign_in);
            for secret in ["secret", "012345", "player-code"] {
                assert!(!debug.contains(secret));
            }
        }
    }
}
