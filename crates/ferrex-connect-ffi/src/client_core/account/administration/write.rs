//! Exact per-operation validation with no password-bearing projections.
use super::AdministrationHandle;
use ferrex_client_core::{
    ResponseError,
    account::administration::{LibraryAccess, OperatorAction, UserFields},
    feature::{FeatureRequest, FeatureRequestError},
};
use std::sync::Arc;
#[uniffi::remote(Record)]
pub struct UserFields {
    pub display_name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub active: bool,
}

/// One send and its expected acknowledgement.
#[derive(Debug, uniffi::Object)]
pub struct OperatorActionHandle(OperatorAction);

#[uniffi::export]
impl AdministrationHandle {
    pub fn create_user(
        &self,
        username: String,
        fields: UserFields,
        roles: Vec<String>,
        password: String,
    ) -> Result<Arc<OperatorActionHandle>, FeatureRequestError> {
        Ok(Arc::new(OperatorActionHandle(
            self.0.create_user(&username, fields, &roles, &password)?,
        )))
    }

    pub fn edit_user(
        &self,
        user: String,
        fields: UserFields,
        new_password: Option<String>,
    ) -> Result<Arc<OperatorActionHandle>, FeatureRequestError> {
        Ok(Arc::new(OperatorActionHandle(self.0.edit_user(
            &user,
            fields,
            new_password.as_deref(),
        )?)))
    }

    pub fn delete_user(
        &self,
        user: String,
    ) -> Result<Arc<OperatorActionHandle>, FeatureRequestError> {
        Ok(Arc::new(OperatorActionHandle(self.0.delete_user(&user)?)))
    }

    pub fn assign(
        &self,
        user: String,
        roles: Vec<String>,
    ) -> Result<Arc<OperatorActionHandle>, FeatureRequestError> {
        Ok(Arc::new(OperatorActionHandle(
            self.0.assign(&user, &roles)?,
        )))
    }

    pub fn set_permission(
        &self,
        user: String,
        permission: String,
        granted: bool,
        reason: Option<String>,
    ) -> Result<Arc<OperatorActionHandle>, FeatureRequestError> {
        Ok(Arc::new(OperatorActionHandle(self.0.set_permission(
            &user,
            &permission,
            granted,
            reason.as_deref(),
        )?)))
    }

    pub fn set_policy(
        &self,
        access: LibraryAccess,
    ) -> Result<Arc<OperatorActionHandle>, FeatureRequestError> {
        Ok(Arc::new(OperatorActionHandle(self.0.set_policy(access)?)))
    }

    pub fn end_sign_in(
        &self,
        user: String,
        session: String,
    ) -> Result<Arc<OperatorActionHandle>, FeatureRequestError> {
        Ok(Arc::new(OperatorActionHandle(
            self.0.end_sign_in(&user, &session)?,
        )))
    }
}

#[uniffi::export]
impl OperatorActionHandle {
    pub fn request(&self) -> FeatureRequest {
        self.0.request()
    }
    pub fn acknowledge(
        &self,
        status: u16,
        retry_after: Option<String>,
        body: Vec<u8>,
    ) -> Result<String, ResponseError> {
        self.0.acknowledge(status, retry_after.as_deref(), &body)
    }
}
