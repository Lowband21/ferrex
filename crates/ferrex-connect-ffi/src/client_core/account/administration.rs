//! Operator views derived from an authenticated permissions read.
use super::AccountClientHandle;
mod configuration;
mod scans;
mod write;
use ferrex_client_core::{
    ResponseError,
    account::{
        AccountRights, SignInRecord,
        administration::{
            Administration, LibraryAccess, ManagedRole, ManagedUser,
            ManagedUsersPage, PermissionInfo, UserAccess, UserDirectory,
        },
    },
    feature::{FeatureRequest, FeatureRequestError},
};
use std::sync::{Arc, Mutex};
#[uniffi::remote(Record)]
pub struct ManagedUser {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub active: bool,
    pub roles: Vec<String>,
    pub updated_at: i64,
    pub session_count: u32,
}

#[uniffi::remote(Record)]
pub struct ManagedUsersPage {
    pub users: Vec<ManagedUser>,
    pub complete: bool,
}

#[uniffi::remote(Record)]
pub struct ManagedRole {
    pub id: String,
    pub name: String,
    pub summary: Option<String>,
    pub permissions: Vec<String>,
}

#[uniffi::remote(Record)]
pub struct PermissionInfo {
    pub name: String,
    pub category: String,
    pub description: Option<String>,
}

#[uniffi::remote(Record)]
pub struct UserAccess {
    pub user: String,
    pub administrator: bool,
    pub roles: Vec<String>,
    pub granted: Vec<String>,
    pub denied: Vec<String>,
}

#[uniffi::remote(Record)]
pub struct LibraryAccess {
    pub user: String,
    pub revision: i64,
    pub all: bool,

    pub libraries: Vec<String>,
}

/// Fresh permissions for one administration visit or action.
#[derive(Debug, uniffi::Object)]
pub struct AdministrationHandle(Administration);

/// One directory traversal. A handle never sees response bytes from a
/// different session unless the host violates its visit check.
#[derive(Debug, uniffi::Object)]
pub struct UserDirectoryHandle(Mutex<UserDirectory>);

#[uniffi::export]
impl AccountClientHandle {
    pub fn administration(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Arc<AdministrationHandle>, ResponseError> {
        Ok(Arc::new(AdministrationHandle(self.0.administration(
            status,
            retry_after.as_deref(),
            &body,
        )?)))
    }
}

#[uniffi::export]
impl UserDirectoryHandle {
    pub fn request(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0
            .lock()
            .map_err(|_| FeatureRequestError::Stale)?
            .request()
    }
    pub fn accept(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<ManagedUsersPage, ResponseError> {
        self.0.lock().map_err(|_| ResponseError::Malformed)?.accept(
            status,
            retry_after.as_deref(),
            &body,
        )
    }
}

#[uniffi::export]
impl AdministrationHandle {
    pub fn users(
        &self,
    ) -> Result<Arc<UserDirectoryHandle>, FeatureRequestError> {
        Ok(Arc::new(UserDirectoryHandle(Mutex::new(self.0.users()?))))
    }
    pub fn rights(&self) -> AccountRights {
        self.0.rights()
    }

    pub fn may_touch(&self, target: UserAccess) -> bool {
        self.0.may_touch(&target)
    }

    pub fn may_turn(
        &self,
        role: ManagedRole,
        target: Option<UserAccess>,
    ) -> bool {
        self.0.may_turn(&role, target.as_ref())
    }

    pub fn roles(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.roles()
    }

    pub fn catalog(&self) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.catalog()
    }

    pub fn access(
        &self,
        user: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.access(&user)
    }

    pub fn policy(
        &self,
        user: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.policy(&user)
    }

    pub fn sign_ins(
        &self,
        user: String,
    ) -> Result<FeatureRequest, FeatureRequestError> {
        self.0.sign_ins(&user)
    }

    pub fn decode_roles(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<ManagedRole>, ResponseError> {
        self.0.decode_roles(status, retry_after.as_deref(), &body)
    }

    pub fn decode_catalog(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<PermissionInfo>, ResponseError> {
        self.0.decode_catalog(status, retry_after.as_deref(), &body)
    }

    pub fn decode_access(
        &self,
        user: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<UserAccess, ResponseError> {
        self.0
            .decode_access(&user, status, retry_after.as_deref(), &body)
    }

    pub fn decode_policy(
        &self,
        user: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<LibraryAccess, ResponseError> {
        self.0
            .decode_policy(&user, status, retry_after.as_deref(), &body)
    }

    pub fn decode_sign_ins(
        &self,
        user: String,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<Vec<SignInRecord>, ResponseError> {
        self.0
            .decode_sign_ins(&user, status, retry_after.as_deref(), &body)
    }
}
