//! Configuration and orchestration for Ferrex.
//!
//! The server uses [`ConfigLoader`] to read startup options and
//! [`store::Store`] for settings that can change while it runs. The
//! `ferrexctl` command also manages development environments, local
//! services and release packages.

/// CLI-facing init/check helpers and option structs.
pub mod cli;
/// The names of managed keys.
pub mod constants;
#[cfg(target_os = "linux")]
pub mod container;
/// `.env` merge/write utilities that preserve unmanaged user values.
pub mod env_writer;
/// Whether the server can work in the folders that people choose.
pub mod folders;
/// Configuration loading, source tracking, and validation entry points.
pub mod loader;
/// Runtime configuration model types.
pub mod models;
mod older;
/// Packaging/release metadata loaded from `packaging.toml`.
pub mod packaging_config;
/// Host/Docker runner selection and command execution helpers.
pub mod runner;
/// The server's settings on disk.
pub mod store;
/// Miscellaneous utility helpers used by config loading.
pub mod util;
/// Configuration guard rails and warning generation.
pub mod validation;

/// Config loader entry points and load errors.
pub use loader::{ConfigLoad, ConfigLoader, error::ConfigLoadError};
/// Scanner configuration model re-exports.
pub use models::scanner::{ScannerConfig, ScannerConfigSource};
/// Top-level server configuration model re-exports.
pub use models::{
    AuthConfig, CacheConfig, Config, ConfigMetadata, CorsConfig,
    DatabaseConfig, FfmpegConfig, HstsLayerConfig, HstsSettings,
    IntelligenceProviderConfig, IntelligenceRetryConfig,
    IntelligenceRuntimeConfig, IntelligenceRuntimeLimits, MediaConfig,
    SecurityConfig, ServerConfig,
};
/// Packaging configuration model re-exports.
pub use packaging_config::{
    FlatpakConfig, PackagingConfig, PackagingConfigError, PreflightConfig,
    ReleaseConfig, VersionConfig, VersionSource,
};
/// Config validation errors and warnings.
pub use validation::{ConfigGuardRailError, ConfigWarning, ConfigWarnings};
