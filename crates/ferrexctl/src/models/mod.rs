//! Runtime configuration model types shared by `ferrexctl` and `ferrex-server`.

/// Opt-in direct remote listener configuration.
pub mod direct;
/// Scanner config models.
pub mod scanner;
/// Value-source metadata for configuration diagnostics.
pub mod sources;

use crate::{loader::db_url::redact_database_url, util::in_a_container};

use scanner::{ScannerConfig, ScannerConfigSource};

use anyhow::Context;
use ferrex_settings::{Setting, Settings};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// Server configuration resolved for one startup.
#[derive(Debug, Clone)]
pub struct Config {
    /// HTTP listener address and port.
    pub server: ServerConfig,
    /// Direct connections from native clients.
    pub direct: direct::DirectConfig,
    /// PostgreSQL connection details.
    pub database: DatabaseConfig,
    /// Media paths and catalog options.
    pub media: MediaConfig,
    /// Effective storage locations for generated and reusable data.
    pub cache: CacheConfig,
    /// Programs for inspecting and converting media.
    pub ffmpeg: FfmpegConfig,
    /// Browser access policy for other origins.
    pub cors: CorsConfig,
    /// Transport security and forwarded header policy.
    pub security: SecurityConfig,
    /// Whether the server runs in development mode.
    pub dev_mode: bool,
    /// Authentication values supplied by the operator.
    pub auth: AuthConfig,
    /// Model provider, request limits and discovery settings.
    pub intelligence: IntelligenceRuntimeConfig,
    /// Library scanning and file watch options.
    pub scanner: ScannerConfig,
    /// Sources used to build this configuration.
    pub metadata: ConfigMetadata,
    /// The settings that all of this was made from at start.
    pub settings: Arc<Settings>,
}

impl Config {
    /// Create missing cache directories, including the review artwork folder.
    pub fn ensure_directories(&self) -> anyhow::Result<()> {
        self.cache.ensure_directories()
    }

    /// Canonicalize the cache paths. Their directories must already exist.
    pub fn normalize_paths(&mut self) -> anyhow::Result<()> {
        self.cache.normalize_paths()
    }

    /// Base directory for reusable server data.
    pub fn cache_root(&self) -> &Path {
        &self.cache.root
    }

    /// Temporary storage for converted playback output.
    pub fn transcode_cache_dir(&self) -> &Path {
        &self.cache.transcode
    }

    /// Directory for generated thumbnail images.
    pub fn thumbnail_cache_dir(&self) -> &Path {
        &self.cache.thumbnails
    }

    /// Location of cached artwork.
    pub fn image_cache_dir(&self) -> &Path {
        &self.cache.images
    }
}

/// Address of the server's HTTP listener.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Host or interface to bind.
    pub host: String,
    /// TCP port to listen on.
    pub port: u16,
}

/// Connection configuration for the primary PostgreSQL database.
#[derive(Clone)]
pub struct DatabaseConfig {
    /// Explicit database URL, if supplied. It may include credentials.
    pub primary_url: Option<String>,
}

impl fmt::Debug for DatabaseConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let address = self.primary_url.as_deref().map(redact_database_url);
        f.debug_struct("DatabaseConfig")
            .field("primary_url", &address)
            .finish()
    }
}

/// Media library defaults and optional catalog behavior.
#[derive(Debug, Clone)]
pub struct MediaConfig {
    /// Opt in only on an isolated database with matching clients.
    pub catalog_rehearsal: bool,
    /// Configured media root, when supplied.
    pub root: Option<PathBuf>,
}

/// Cache directories in use for this run, including any replacements.
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// Base path for cache data and review artwork.
    pub root: PathBuf,
    /// Cached images for library titles.
    pub images: PathBuf,
    /// Files generated while converting media for playback.
    pub transcode: PathBuf,
    /// Thumbnails generated from media.
    pub thumbnails: PathBuf,
    /// The folders that somebody chose for these and that do not work.
    pub replaced: Vec<Replaced>,
}

impl CacheConfig {
    /// Pictures of titles that somebody may choose.
    pub fn review(&self) -> PathBuf {
        self.root.join("review")
    }

    fn ensure_directories(&self) -> anyhow::Result<()> {
        for folder in [
            &self.root,
            &self.images,
            &self.transcode,
            &self.thumbnails,
            &self.review(),
        ] {
            std::fs::create_dir_all(folder)
                .with_context(|| format!("cannot make {}", folder.display()))?;
        }
        Ok(())
    }

    fn normalize_paths(&mut self) -> anyhow::Result<()> {
        self.root = std::fs::canonicalize(&self.root)?;
        self.images = std::fs::canonicalize(&self.images)?;
        self.transcode = std::fs::canonicalize(&self.transcode)?;
        self.thumbnails = std::fs::canonicalize(&self.thumbnails)?;
        Ok(())
    }

    /// What is used instead of a folder that was chosen, if that one does not
    /// work.
    pub fn instead_of(&self, chosen: &Path) -> Option<PathBuf> {
        self.replaced.iter().find_map(|one| {
            let below = chosen.strip_prefix(&one.chosen).ok()?;
            // This also takes away the slash after nothing.
            Some(one.used.join(below).components().collect())
        })
    }
}

/// A folder that somebody chose and that does not work. The usual one takes
/// its place until the next start.
#[derive(Debug, Clone)]
pub struct Replaced {
    /// The setting that they chose it with, if it was one.
    pub setting: Option<&'static Setting>,
    /// What they chose.
    pub chosen: PathBuf,
    /// What is used instead.
    pub used: PathBuf,
    /// What is wrong, in a sentence without its full stop.
    pub why: String,
}

impl Replaced {
    /// What is wrong, and what happens instead.
    pub fn told(&self) -> String {
        let used = self.used.display();
        format!("{}. Ferrex uses {used} until the next start", self.why)
    }

    /// What helps.
    pub fn advice(&self) -> String {
        // A container does not see a disk that was connected after its start.
        let whole = if in_a_container() {
            "container"
        } else {
            "server"
        };
        format!(
            "Connect the disk or let Ferrex write there, and restart the \
             {whole}. Or choose another folder"
        )
    }
}

/// Tools used to convert and inspect media files.
#[derive(Debug, Clone)]
pub struct FfmpegConfig {
    /// Path or command name for the FFmpeg executable.
    pub ffmpeg_path: String,
    /// Path or command name for the ffprobe executable.
    pub ffprobe_path: String,
}

/// Cross-origin resource sharing policy for browser clients.
#[derive(Debug, Clone)]
pub struct CorsConfig {
    /// Origins allowed to make cross-origin requests.
    pub allowed_origins: Vec<String>,
    /// HTTP methods allowed by preflight responses.
    pub allowed_methods: Vec<String>,
    /// Request header names permitted across origins.
    pub allowed_headers: Vec<String>,
    /// Allow the browser to include credentials on permitted requests.
    pub allow_credentials: bool,
}

impl CorsConfig {
    /// Check whether the origin list contains a literal `*` after trimming.
    pub fn is_wildcard_included(&self) -> bool {
        self.allowed_origins
            .iter()
            .any(|origin| origin.trim() == "*")
    }
}

/// HTTPS requirements and reverse proxy handling.
#[derive(Debug, Clone)]
pub struct SecurityConfig {
    /// Require secure connections for server access.
    pub enforce_https: bool,
    /// Accept forwarding information from the configured proxy.
    pub trust_proxy_headers: bool,
    /// Strict Transport Security policy for browsers.
    pub hsts: HstsSettings,
}

/// Browser policy for remembering that a host requires HTTPS.
#[derive(Debug, Clone)]
pub struct HstsSettings {
    /// Lifetime of the policy in seconds.
    pub max_age: u64,
    /// Extend the policy to child domains.
    pub include_subdomains: bool,
    /// Request inclusion of the preload directive.
    pub preload: bool,
}

/// Values used to construct the Strict-Transport-Security response header.
#[derive(Debug, Clone, Default)]
pub struct HstsLayerConfig {
    /// Number of seconds for the `max-age` directive.
    pub max_age: u64,
    /// Whether to emit `includeSubDomains`.
    pub include_subdomains: bool,
    /// Whether to emit `preload`.
    pub preload: bool,
}

impl From<&HstsSettings> for HstsLayerConfig {
    fn from(value: &HstsSettings) -> Self {
        HstsLayerConfig {
            max_age: value.max_age,
            include_subdomains: value.include_subdomains,
            preload: value.preload,
        }
    }
}

/// What the operator chose. The server makes up the rest.
#[derive(Clone)]
pub struct AuthConfig {
    /// External secret used when hashing and checking passwords.
    pub password_pepper: Option<String>,
    /// Externally supplied authentication token key.
    pub token_key: Option<String>,
    /// Operator-provided code for creating the first administrator.
    pub setup_token: Option<String>,
}

impl fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthConfig")
            .field("password_pepper_chosen", &self.password_pepper.is_some())
            .field("token_key_chosen", &self.token_key.is_some())
            .field("setup_token_chosen", &self.setup_token.is_some())
            .finish()
    }
}

/// Settings for model requests and the separate discovery service.
#[derive(Debug, Clone, Default)]
pub struct IntelligenceRuntimeConfig {
    /// Whether to enable the locally configured model endpoint.
    pub enabled: bool,
    /// Address, credentials and model for that endpoint.
    pub provider: IntelligenceProviderConfig,
    /// Time, size and concurrency limits for one run or user.
    pub limits: IntelligenceRuntimeLimits,
    /// Policy for retrying failed requests.
    pub retry: IntelligenceRetryConfig,
    /// Independent controls for discovery features.
    pub discovery: IntelligenceDiscoveryConfig,
}

/// Availability and credentials of the discovery service.
#[derive(Clone, Default)]
pub struct IntelligenceDiscoveryConfig {
    /// Whether discovery features are enabled.
    pub enabled: bool,
    /// Credential supplied for discovery requests.
    pub api_key: Option<String>,
}
impl fmt::Debug for IntelligenceDiscoveryConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntelligenceDiscoveryConfig")
            .field("enabled", &self.enabled)
            .field("api_key_configured", &self.api_key.is_some())
            .finish()
    }
}

/// Configuration of the model provider used by the runtime.
#[derive(Clone)]
pub struct IntelligenceProviderConfig {
    /// Root URL of the provider API.
    pub base_url: String,
    /// Bearer credential for providers that require authentication.
    pub api_key: Option<String>,
    /// Model identifier sent to the provider, if configured.
    pub model: Option<String>,
}

impl fmt::Debug for IntelligenceProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IntelligenceProviderConfig")
            .field("base_url", &self.base_url)
            .field("api_key_configured", &self.api_key.is_some())
            .field("model", &self.model)
            .finish()
    }
}

impl Default for IntelligenceProviderConfig {
    fn default() -> Self {
        Self {
            base_url: "http://localhost:8081/v1".to_string(),
            api_key: None,
            model: Some("gemma-4-12b".to_string()),
        }
    }
}

/// Bounds on work performed for model requests.
#[derive(Debug, Clone)]
pub struct IntelligenceRuntimeLimits {
    /// Time allowed for a single model response.
    pub model_timeout: Duration,
    /// Time allowed for a single tool lookup.
    pub tool_timeout: Duration,
    /// Maximum elapsed time across all steps of a request.
    pub total_timeout: Duration,
    /// Maximum number of steps per request.
    pub max_steps: u32,
    /// Maximum number of tool calls in one run.
    pub max_tool_calls: u32,
    /// Maximum accepted model response size in bytes.
    pub max_output_bytes: usize,
    /// Maximum size of one tool result in bytes.
    pub max_tool_result_bytes: usize,
    /// Maximum simultaneous requests from one account.
    pub per_user_concurrency: u32,
}

impl Default for IntelligenceRuntimeLimits {
    fn default() -> Self {
        Self {
            model_timeout: Duration::from_secs(60),
            tool_timeout: Duration::from_secs(20),
            total_timeout: Duration::from_secs(180),
            max_steps: 12,
            max_tool_calls: 24,
            max_output_bytes: 64 * 1024,
            max_tool_result_bytes: 256 * 1024,
            per_user_concurrency: 1,
        }
    }
}

/// Retry policy for provider failures.
#[derive(Debug, Clone)]
pub struct IntelligenceRetryConfig {
    /// Number of additional attempts allowed after the initial request.
    pub max_retries: u32,
}

impl Default for IntelligenceRetryConfig {
    fn default() -> Self {
        Self { max_retries: 1 }
    }
}

/// Where the loader obtained startup values.
#[derive(Debug, Clone)]
pub struct ConfigMetadata {
    /// Whether the loader read an environment file.
    pub env_file_loaded: bool,
    /// Source of scanner-specific overrides.
    pub scanner_source: ScannerConfigSource,
}

impl Default for ConfigMetadata {
    fn default() -> Self {
        Self {
            env_file_loaded: false,
            scanner_source: ScannerConfigSource::Default,
        }
    }
}
