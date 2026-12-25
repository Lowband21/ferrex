//! What is read from the environment directly.
//!
//! Settings that people change come from the catalog in `ferrex-settings`.
//! What is left here is needed before any setting can be read, or must never
//! change while a server runs.

use crate::{models::AuthConfig, util::parse_bool_var};
use std::path::PathBuf;

/// Values from environment variables.
#[derive(Default, Clone)]
pub struct EnvConfig {
    pub database_host: Option<String>,
    pub database_port: Option<u16>,
    pub database_user: Option<String>,
    pub database_name: Option<String>,
    pub database_password: Option<String>,
    pub database_password_file: Option<PathBuf>,
    pub ferrex_app_password: Option<String>,
    pub ferrex_app_password_file: Option<PathBuf>,
    pub cache_thumbnails: Option<PathBuf>,
    pub dev_mode: Option<bool>,
    pub auth_password_pepper: Option<String>,
    pub auth_token_key: Option<String>,
    pub setup_token: Option<String>,
}

impl EnvConfig {
    pub fn gather() -> Self {
        let text = |name: &str| std::env::var(name).ok();
        // Container templates pass empty fields on.
        let secret = |name: &str| text(name).filter(|t| !t.trim().is_empty());
        let path = |name: &str| text(name).map(PathBuf::from);
        Self {
            database_host: text("DATABASE_HOST"),
            database_port: text("DATABASE_PORT").and_then(|s| s.parse().ok()),
            database_user: text("DATABASE_USER"),
            database_name: text("DATABASE_NAME"),
            database_password: text("DATABASE_PASSWORD"),
            database_password_file: path("DATABASE_PASSWORD_FILE"),
            ferrex_app_password: text("FERREX_APP_PASSWORD"),
            ferrex_app_password_file: path("FERREX_APP_PASSWORD_FILE"),
            cache_thumbnails: path("THUMBNAIL_CACHE_DIR"),
            dev_mode: parse_bool_var("DEV_MODE"),
            auth_password_pepper: secret("AUTH_PASSWORD_PEPPER"),
            auth_token_key: secret("AUTH_TOKEN_KEY"),
            setup_token: secret("FERREX_SETUP_TOKEN"),
        }
    }

    /// The secrets that the operator chose.
    pub fn auth(&self) -> AuthConfig {
        AuthConfig {
            password_pepper: self.auth_password_pepper.clone(),
            token_key: self.auth_token_key.clone(),
            setup_token: self.setup_token.clone(),
        }
    }
}
