//! Errors returned while composing Ferrex runtime configuration.

use super::super::validation::ConfigGuardRailError;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigLoadError {
    #[error("invalid direct connection configuration: {0}")]
    Direct(#[source] anyhow::Error),
    #[error("invalid database URL")]
    InvalidDatabaseUrl {
        #[source]
        source: url::ParseError,
    },
    #[error("invalid database username '{username}'")]
    InvalidDatabaseUsername { username: String },
    #[error("failed to encode database password into URL")]
    InvalidDatabasePassword,
    /// Without the path, because people also put the password itself there.
    #[error("{variable} names a file that cannot be read")]
    SecretFileIo {
        variable: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to load scanner configuration: {0}")]
    Scanner(#[source] anyhow::Error),
    #[error("filesystem initialization failed")]
    Filesystem { source: anyhow::Error },
    #[error(transparent)]
    GuardRail(#[from] ConfigGuardRailError),
    /// Without the line, because it can hold a password.
    #[error(
        "the file with environment variables has a line that cannot be read. \
         Write NAME='value', with the quotes around every value that has \
         spaces or special characters in it"
    )]
    EnvFile,
}

impl From<dotenvy::Error> for ConfigLoadError {
    fn from(_: dotenvy::Error) -> Self {
        Self::EnvFile
    }
}
