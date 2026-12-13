//! Library configuration and administrator security policies.
use super::AdministrationHandle;
use ferrex_client_core::{
    ResponseError,
    account::administration::{
        LibraryOperation, LibrarySettings, ManagedLibrary, PasswordRules,
        PinRules, SecurityRules, TrustRules,
    },
    catalog_index::CatalogMediaKind,
    feature::{FeatureRequest, FeatureRequestError},
};

#[uniffi::remote(Record)]
pub struct LibrarySettings {
    pub name: String,
    pub kind: CatalogMediaKind,
    pub paths: Vec<String>,
    pub scan_interval_minutes: u32,
    pub enabled: bool,
    pub auto_scan: bool,
    pub watch_for_changes: bool,
    pub analyze_on_scan: bool,
    pub max_retry_attempts: u32,
    pub movie_ref_batch_size: u32,
}

#[uniffi::remote(Record)]
pub struct ManagedLibrary {
    pub id: String,
    pub settings: LibrarySettings,
    pub last_scan_ms: Option<i64>,
}

#[uniffi::remote(Enum)]
pub enum LibraryOperation {
    Create,
    Update,
    Delete,
}

#[uniffi::remote(Record)]
pub struct PasswordRules {
    pub enforce: bool,
    pub min_length: u16,
    pub require_uppercase: bool,
    pub require_lowercase: bool,
    pub require_number: bool,
    pub require_special: bool,
}

#[uniffi::remote(Record)]
pub struct PinRules {
    pub min_length: u16,
    pub max_length: u16,
    pub require_numeric: bool,
    pub reject_repeated_digits: bool,
    pub max_consecutive_identical: u16,
    pub reject_sequential_digits: bool,
}

#[uniffi::remote(Record)]
pub struct TrustRules {
    pub remember_device_default: bool,
    pub trust_duration_days: u16,
    pub pin_max_attempts: u8,
    pub pin_lockout_minutes: u16,
    pub admin_pin_unlock_enabled: bool,
}

#[uniffi::remote(Record)]
pub struct SecurityRules {
    pub admin_password_policy: PasswordRules,
    pub user_password_policy: PasswordRules,
    pub pin_policy: PinRules,
    pub device_trust_policy: TrustRules,
}

#[uniffi::export]
impl AdministrationHandle {
    pub fn libraries(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.libraries()
    }

    pub fn decode_libraries(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ManagedLibrary>, ResponseError> {
        self.0
            .decode_libraries(status, retry_after.as_deref(), &body)
    }

    pub fn create_library(
        &self,
        settings: LibrarySettings,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.create_library(settings)
    }

    pub fn edit_library(
        &self,
        original: ManagedLibrary,
        settings: LibrarySettings,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.edit_library(&original, settings)
    }

    pub fn delete_library(
        &self,
        library: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.delete_library(&library)
    }

    pub fn changed_library(
        &self,
        operation: LibraryOperation,
        library: Option<String>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<String, ResponseError> {
        self.0.changed_library(
            operation,
            library.as_deref(),
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn security(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.security()
    }

    pub fn decode_security(
        &self,
        expected: Option<SecurityRules>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<SecurityRules, ResponseError> {
        self.0.decode_security(
            expected.as_ref(),
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn set_security(
        &self,
        original: SecurityRules,
        current: SecurityRules,
        desired: SecurityRules,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.set_security(&original, &current, &desired)
    }
}
