//! Shared configuration and orchestration library for Ferrex tooling.
//!
//! This crate centralizes `.env` generation/rotation, config loading/validation,
//! runner selection (host vs docker), packaging metadata, and lightweight stack
//! orchestration. Both the `ferrexctl` binary and `ferrex-server` re-export these
//! utilities so there is a single source of truth for config defaults, managed
//! keys, and validation rules.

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
