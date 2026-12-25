use async_trait::async_trait;

use crate::domain::users::auth::policy::AuthSecuritySettings;
use crate::error::Result;

/// The rules for signing in. They are changed as settings of the server.
#[async_trait]
pub trait SecuritySettingsRepository: Send + Sync {
    async fn get_settings(&self) -> Result<AuthSecuritySettings>;
}
