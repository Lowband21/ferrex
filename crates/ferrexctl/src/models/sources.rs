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
    /// PostgreSQL host from `DATABASE_HOST`.
    pub database_host: Option<String>,
    /// Numeric PostgreSQL port from `DATABASE_PORT`.
    pub database_port: Option<u16>,
    /// Connection role from `DATABASE_USER`.
    pub database_user: Option<String>,
    /// PostgreSQL database from `DATABASE_NAME`.
    pub database_name: Option<String>,
    /// Connection password supplied in `DATABASE_PASSWORD`.
    pub database_password: Option<String>,
    /// Path to the secret named by `DATABASE_PASSWORD_FILE`.
    pub database_password_file: Option<PathBuf>,
    /// Application role password from `FERREX_APP_PASSWORD`.
    pub ferrex_app_password: Option<String>,
    /// Path to the secret named by `FERREX_APP_PASSWORD_FILE`.
    pub ferrex_app_password_file: Option<PathBuf>,
    /// Thumbnail directory from `THUMBNAIL_CACHE_DIR`.
    pub cache_thumbnails: Option<PathBuf>,
    /// Development mode flag from `DEV_MODE`.
    pub dev_mode: Option<bool>,
    /// External password pepper from `AUTH_PASSWORD_PEPPER`.
    pub auth_password_pepper: Option<String>,
    /// External token key from `AUTH_TOKEN_KEY`.
    pub auth_token_key: Option<String>,
    /// First-account setup code from `FERREX_SETUP_TOKEN`.
    pub setup_token: Option<String>,
}

// Environment values can contain credentials, even in a field meant for a path.
impl std::fmt::Debug for EnvConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvConfig")
            .field("dev_mode", &self.dev_mode)
            .field("database_password_set", &self.database_password.is_some())
            .field("app_password_set", &self.ferrex_app_password.is_some())
            .finish_non_exhaustive()
    }
}

impl EnvConfig {
    /// Read startup variables without opening files or generating secrets.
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

#[cfg(test)]
mod tests {
    use super::EnvConfig;

    #[test]
    fn debug_keeps_credentials_and_paths_private() {
        let env = EnvConfig {
            database_password: Some("private password".into()),
            ferrex_app_password_file: Some("private path".into()),
            auth_token_key: Some("private key".into()),
            setup_token: Some("private code".into()),
            ..EnvConfig::default()
        };
        let report = format!("{env:?}");
        assert!(report.contains("database_password_set: true"));
        assert!(!report.contains("private"));
    }
}
