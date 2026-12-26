//! Errors returned while composing Ferrex runtime configuration.

use super::super::validation::ConfigGuardRailError;

use thiserror::Error;

/// A failure while loading the server's startup configuration.
#[derive(Debug, Error)]
pub enum ConfigLoadError {
    /// An invalid direct access option.
    #[error("invalid direct connection configuration: {0}")]
    Direct(#[source] anyhow::Error),
    /// The configured database URL could not be parsed.
    #[error("invalid database URL")]
    InvalidDatabaseUrl {
        /// URL parsing error with the credentials omitted.
        #[source]
        source: url::ParseError,
    },
    /// The database username cannot be used in a connection URL.
    #[error("invalid database username '{username}'")]
    InvalidDatabaseUsername {
        /// Username that was rejected.
        username: String,
    },
    /// The database password could not be encoded for a URL.
    #[error("failed to encode database password into URL")]
    InvalidDatabasePassword,
    /// Without the path, because people also put the password itself there.
    #[error("{variable} names a file that cannot be read")]
    SecretFileIo {
        /// Name of the variable pointing to the secret file.
        variable: &'static str,
        /// Underlying file read error.
        #[source]
        source: std::io::Error,
    },
    /// The scanner options could not be loaded.
    #[error("failed to load scanner configuration: {0}")]
    Scanner(#[source] anyhow::Error),
    /// A required local directory could not be prepared.
    #[error("filesystem initialization failed")]
    Filesystem {
        /// Underlying filesystem failure.
        source: anyhow::Error,
    },
    /// A startup configuration check rejected the combined values.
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
