use crate::cli::{
    RotateTarget,
    stack::{ServerMode, StackMode},
};

use std::path::PathBuf;

#[derive(Debug, Clone)]
/// User-facing options for stack up/down orchestration.
pub struct StackOptions {
    /// Environment file used for setup and Compose.
    pub env_file: PathBuf,
    /// Network configuration for the stack.
    pub mode: StackMode,
    /// Build profile passed to the server.
    pub profile: String,
    /// Optional `RUST_LOG` filter for child processes.
    pub rust_log: Option<String>,
    /// Override `FERREX_ENABLE_WILD` for the stack build.
    pub wild: Option<bool>,
    /// Where to run the server process.
    pub server_mode: ServerMode,
    /// When running with `server_mode=Host`, keep the server process in the foreground
    /// and stream compile/runtime output immediately (like `docker compose up`).
    ///
    /// When `false` (default), the host server is spawned in the background and a PID
    /// file is written so it can be stopped on `stack down`.
    pub host_attach: bool,
    /// Remove the project's database volume before startup. This erases data.
    pub reset_db: bool,
    /// Take down existing containers and request a rebuild on startup.
    pub clean: bool,
    /// Use existing values and defaults without prompting.
    pub init_non_interactive: bool,
    /// Include advanced settings in the setup menu.
    pub init_advanced: bool,
    /// Use the full-screen setup menu when prompting.
    pub init_tui: bool,
    /// Rerun initialization even when the environment file exists.
    pub force_init: bool,
    /// Explicit Compose project name for this stack.
    pub project_name_override: Option<String>,
    /// Request Tailscale Serve configuration for the server.
    pub tailscale_serve: bool,
    /// Skip confirmation prompts for destructive operations (--yes flag).
    pub skip_confirmation: bool,
    /// Postgres performance preset (small, medium, large, custom).
    pub postgres_preset: Option<String>,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            env_file: Default::default(),
            mode: StackMode::Local,
            profile: "release".to_string(),
            rust_log: None,
            wild: Some(true),
            server_mode: ServerMode::Docker,
            host_attach: false,
            reset_db: false,
            clean: false,
            init_non_interactive: false,
            init_advanced: false,
            init_tui: true,
            force_init: false,
            project_name_override: None,
            tailscale_serve: false,
            skip_confirmation: false,
            postgres_preset: None,
        }
    }
}

#[derive(Debug, Clone)]
/// Options controlling config initialization.
pub struct InitOptions {
    /// File to read for existing values.
    pub env_path: PathBuf,
    /// Skip prompts and use defaults for missing values.
    pub non_interactive: bool,
    /// Offer additional configuration choices.
    pub advanced: bool,
    /// Prepare the environment for the Tailscale overlay.
    pub tailscale: bool,
    /// Groups of existing secrets to replace.
    pub rotate: RotateTarget,
    /// Force regeneration of authentication secrets.
    pub force: bool,
    /// Use a full-screen menu instead of line prompts.
    pub tui: bool,
    /// PostgreSQL tuning preset, if requested.
    pub postgres_preset: Option<String>,
}

impl Default for InitOptions {
    fn default() -> Self {
        Self {
            env_path: PathBuf::from(".env"),
            non_interactive: false,
            advanced: false,
            tailscale: false,
            rotate: RotateTarget::None,
            force: false,
            tui: true,
            postgres_preset: None,
        }
    }
}

impl InitOptions {
    /// Configure an interactive setup with the full-screen menu.
    pub fn new(env_path: PathBuf, advanced: bool) -> Self {
        Self {
            env_path,
            advanced,
            tailscale: false,
            rotate: RotateTarget::None,
            force: false,
            tui: true,
            non_interactive: false,
            postgres_preset: None,
        }
    }

    /// Configure setup to run from saved values and defaults without prompts.
    pub fn new_non_interactive(env_path: PathBuf, advanced: bool) -> Self {
        Self {
            env_path,
            advanced,
            tailscale: false,
            rotate: RotateTarget::None,
            force: false,
            tui: true,
            non_interactive: true,
            postgres_preset: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
/// Options for configuration validation (`ferrexctl check`).
pub struct CheckOptions {
    /// Reserved configuration path. Checks read the local settings store.
    pub config_path: Option<PathBuf>,
    /// Environment file to load before validating the server configuration.
    pub env_file: Option<PathBuf>,
    /// Certificate chain to check when validating HTTPS.
    pub tls_cert_path: Option<PathBuf>,
    /// Private key to check with the certificate chain.
    pub tls_key_path: Option<PathBuf>,
}
