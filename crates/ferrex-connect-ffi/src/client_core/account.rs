//! Account management. Never persist the one-shot password request.
use ferrex_client_core::{
    ResponseError,
    account::{
        AccountClient, AccountRights, DeviceAction, DeviceRecord, ProfileInfo,
        SignInRecord, SubtitlePreference,
    },
    feature::{FeatureGrant, FeatureRequest, FeatureRequestError},
};
use std::sync::Arc;
mod administration;

#[uniffi::remote(Record)]
pub struct ProfileInfo {
    pub username: String,
    pub display_name: String,
}

#[uniffi::remote(Record)]
pub struct AccountRights {
    pub roles: Vec<String>,
    pub granted: Vec<String>,
    pub administrator: bool,
}

#[uniffi::remote(Enum)]
pub enum SubtitlePreference {
    Auto,
    On,
    Off,
}

#[uniffi::remote(Record)]
pub struct DeviceRecord {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub revoked: bool,
    pub pin_configured: bool,
    pub activity_ms: i64,
    pub seen_ms: i64,
    pub remembered: bool,
    pub current: bool,
}

#[uniffi::remote(Record)]
pub struct SignInRecord {
    pub id: String,
    pub device_name: Option<String>,
    pub active_ms: i64,
    pub ip_address: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum DeviceAction {
    Rename,
    Revoke,
    ForgetTrust,
    Remove,
}

/// One login, with the server registration and verified scope.
#[derive(Debug, uniffi::Object)]
pub struct AccountClientHandle(AccountClient);

#[uniffi::export]
impl AccountClientHandle {
    #[uniffi::constructor]
    pub fn new(
        grant: FeatureGrant,
        device_session: String,
        full: bool,
    ) -> Result<Arc<Self>, FeatureRequestError> {
        Ok(Arc::new(Self(AccountClient::new(
            &grant,
            &device_session,
            full,
        )?)))
    }

    pub fn profile(&self) -> FeatureRequest {
        self.0.profile()
    }

    pub fn decode_profile(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ProfileInfo, ResponseError> {
        self.0.decode_profile(status, retry_after.as_deref(), &body)
    }

    pub fn permissions(&self) -> FeatureRequest {
        self.0.permissions()
    }

    pub fn decode_permissions(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<AccountRights, ResponseError> {
        self.0
            .decode_permissions(status, retry_after.as_deref(), &body)
    }

    pub fn preferences(&self) -> FeatureRequest {
        self.0.preferences()
    }

    pub fn set_subtitles(
        &self,
        mode: SubtitlePreference,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.set_subtitles(mode)
    }

    pub fn decode_subtitles(
        &self,
        expected: Option<SubtitlePreference>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Option<SubtitlePreference>, ResponseError> {
        self.0
            .decode_subtitles(expected, status, retry_after.as_deref(), &body)
    }

    pub fn edit_profile(
        &self,
        display_name: String,
        current: Option<String>,
        new: Option<String>,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0
            .edit_profile(&display_name, current.as_deref(), new.as_deref())
    }

    pub fn edited_profile(
        &self,
        display_name: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ProfileInfo, ResponseError> {
        self.0.edited_profile(
            &display_name,
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn devices(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.devices()
    }

    pub fn trusted(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.trusted()
    }

    pub fn decode_trusted(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<String>, ResponseError> {
        self.0.decode_trusted(status, retry_after.as_deref(), &body)
    }

    pub fn decode_devices(
        &self,
        trusted: Vec<String>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<DeviceRecord>, ResponseError> {
        self.0
            .decode_devices(&trusted, status, retry_after.as_deref(), &body)
    }

    pub fn change_device(
        &self,
        action: DeviceAction,
        target: String,
        name: Option<String>,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.change_device(action, &target, name.as_deref())
    }

    pub fn changed_device(
        &self,
        action: DeviceAction,
        target: String,
        name: Option<String>,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Option<String>, ResponseError> {
        self.0.changed_device(
            action,
            &target,
            name.as_deref(),
            status,
            retry_after.as_deref(),
            &body,
        )
    }

    pub fn sign_ins(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.sign_ins()
    }

    pub fn decode_sign_ins(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<SignInRecord>, ResponseError> {
        self.0
            .decode_sign_ins(status, retry_after.as_deref(), &body)
    }

    pub fn end_sign_in(
        &self,
        session: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.end_sign_in(&session)
    }

    pub fn ended_sign_in(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<(), ResponseError> {
        self.0.ended_sign_in(status, retry_after.as_deref(), &body)
    }
}
