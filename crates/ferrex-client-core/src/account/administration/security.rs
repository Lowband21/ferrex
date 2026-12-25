//! The security handlers replace whole groups and have no revision token.
//! Preserve every field, require a fresh comparison and refuse an unknown
//! field rather than overwriting a future policy with our defaults.
use super::*;

const SECURITY: &str = "/api/v1/admin/security/password-policy";

/// Rules for either a user or an administrator password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordRules {
    /// Whether enforcement is active.
    pub enforce: bool,
    /// Minimum character count.
    pub min_length: u16,
    /// Uppercase letter required.
    pub require_uppercase: bool,
    /// Lowercase letter required.
    pub require_lowercase: bool,
    /// Numeric character required.
    pub require_number: bool,
    /// Special character required.
    pub require_special: bool,
}

/// The server's PIN acceptance rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinRules {
    /// Minimum length.
    pub min_length: u16,
    /// Maximum length.
    pub max_length: u16,
    /// Official clients require numeric PINs.
    pub require_numeric: bool,
    /// Applies the maximum run length below.
    pub reject_repeated_digits: bool,
    /// Largest allowed run of a repeated digit.
    pub max_consecutive_identical: u16,
    /// Reject a sequence of consecutive digits.
    pub reject_sequential_digits: bool,
}

/// Server device registration and PIN lockout policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustRules {
    /// Initial remember-device selection.
    pub remember_device_default: bool,
    /// Server trust window.
    pub trust_duration_days: u16,
    /// Attempts before lockout.
    pub pin_max_attempts: u8,
    /// Lockout duration.
    pub pin_lockout_minutes: u16,
    /// The server requires this field to remain false.
    pub admin_pin_unlock_enabled: bool,
}

/// Complete policy returned by GET and acknowledged by PUT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityRules {
    /// Administrator passwords.
    pub admin_password_policy: PasswordRules,
    /// General passwords.
    pub user_password_policy: PasswordRules,
    /// Device PINs.
    pub pin_policy: PinRules,
    /// Device trust.
    pub device_trust_policy: TrustRules,
}

impl SecurityRules {
    fn valid(&self) -> bool {
        let p = &self.pin_policy;
        let t = &self.device_trust_policy;
        [&self.admin_password_policy, &self.user_password_policy]
            .iter()
            .all(|r| !r.enforce || r.min_length >= 4)
            && p.require_numeric
            && p.min_length >= 4
            && p.min_length <= p.max_length
            && p.max_length <= 16
            && (!p.reject_repeated_digits
                || (1..p.min_length).contains(&p.max_consecutive_identical))
            && !t.admin_pin_unlock_enabled
            && (1..=365).contains(&t.trust_duration_days)
            && (1..=10).contains(&t.pin_max_attempts)
            && (1..=1440).contains(&t.pin_lockout_minutes)
    }
}

impl Administration {
    /// Read the current settings.
    pub fn security(&self) -> Result<FeatureRequest, Error> {
        self.require("server:read_settings")?;
        Ok(request(FeatureMethod::Get, SECURITY))
    }

    /// Supply the submitted policy when checking the write response and
    /// the subsequent GET. Neither endpoint accepts partial success.
    pub fn decode_security(
        &self,
        expected: Option<&SecurityRules>,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<SecurityRules, Refusal> {
        self.security().map_err(|_| Refusal::Forbidden)?;
        let settings: SecurityRules =
            response::decode(status, retry_after, body, MAX_BYTES)?;
        if !settings.valid() || expected.is_some_and(|e| e != &settings) {
            return Err(Refusal::Malformed);
        }
        Ok(settings)
    }

    /// Refuse to submit a stale edit. The server is still authoritative
    /// if there is a concurrent change after this check.
    pub fn set_security(
        &self,
        original: &SecurityRules,
        current: &SecurityRules,
        desired: &SecurityRules,
    ) -> Result<FeatureRequest, Error> {
        self.require("server:update_settings")?;
        if original != current {
            return Err(Error::Stale);
        }
        if !desired.valid() {
            return Err(Error::Invalid);
        }
        request(FeatureMethod::Put, SECURITY).with_body(desired)
    }
}
