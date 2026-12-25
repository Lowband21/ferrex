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

#[derive(Debug, Clone)]
pub struct Config {
    pub server: ServerConfig,
    pub direct: direct::DirectConfig,
    pub database: DatabaseConfig,
    pub media: MediaConfig,
    pub cache: CacheConfig,
    pub ffmpeg: FfmpegConfig,
    pub cors: CorsConfig,
    pub security: SecurityConfig,
    pub dev_mode: bool,
    pub auth: AuthConfig,
    pub intelligence: IntelligenceRuntimeConfig,
    pub scanner: ScannerConfig,
    pub metadata: ConfigMetadata,
    /// The settings that all of this was made from at start.
    pub settings: Arc<Settings>,
}

impl Config {
    pub fn ensure_directories(&self) -> anyhow::Result<()> {
        self.cache.ensure_directories()
    }

    pub fn normalize_paths(&mut self) -> anyhow::Result<()> {
        self.cache.normalize_paths()
    }

    pub fn cache_root(&self) -> &Path {
        &self.cache.root
    }

    pub fn transcode_cache_dir(&self) -> &Path {
        &self.cache.transcode
    }

    pub fn thumbnail_cache_dir(&self) -> &Path {
        &self.cache.thumbnails
    }

    pub fn image_cache_dir(&self) -> &Path {
        &self.cache.images
    }
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
}

#[derive(Clone)]
pub struct DatabaseConfig {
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

#[derive(Debug, Clone)]
pub struct MediaConfig {
    /// Opt in only on an isolated database with matching clients.
    pub catalog_rehearsal: bool,
    pub root: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct CacheConfig {
    pub root: PathBuf,
    pub images: PathBuf,
    pub transcode: PathBuf,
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

#[derive(Debug, Clone)]
pub struct FfmpegConfig {
    pub ffmpeg_path: String,
    pub ffprobe_path: String,
}

#[derive(Debug, Clone)]
pub struct CorsConfig {
    pub allowed_origins: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub allowed_headers: Vec<String>,
    pub allow_credentials: bool,
}

impl CorsConfig {
    pub fn is_wildcard_included(&self) -> bool {
        self.allowed_origins
            .iter()
            .any(|origin| origin.trim() == "*")
    }
}

#[derive(Debug, Clone)]
pub struct SecurityConfig {
    pub enforce_https: bool,
    pub trust_proxy_headers: bool,
    pub hsts: HstsSettings,
}

#[derive(Debug, Clone)]
pub struct HstsSettings {
    pub max_age: u64,
    pub include_subdomains: bool,
    pub preload: bool,
}

#[derive(Debug, Clone, Default)]
pub struct HstsLayerConfig {
    pub max_age: u64,
    pub include_subdomains: bool,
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
    pub password_pepper: Option<String>,
    pub token_key: Option<String>,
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

#[derive(Debug, Clone)]
pub struct IntelligenceRuntimeConfig {
    pub enabled: bool,
    pub provider: IntelligenceProviderConfig,
    pub limits: IntelligenceRuntimeLimits,
    pub retry: IntelligenceRetryConfig,
    pub discovery: IntelligenceDiscoveryConfig,
}

impl Default for IntelligenceRuntimeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: IntelligenceProviderConfig::default(),
            limits: IntelligenceRuntimeLimits::default(),
            retry: IntelligenceRetryConfig::default(),
            discovery: IntelligenceDiscoveryConfig::default(),
        }
    }
}

#[derive(Clone, Default)]
pub struct IntelligenceDiscoveryConfig {
    pub enabled: bool,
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

#[derive(Clone)]
pub struct IntelligenceProviderConfig {
    pub base_url: String,
    pub api_key: Option<String>,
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

#[derive(Debug, Clone)]
pub struct IntelligenceRuntimeLimits {
    pub model_timeout: Duration,
    pub tool_timeout: Duration,
    pub total_timeout: Duration,
    pub max_steps: u32,
    pub max_tool_calls: u32,
    pub max_output_bytes: usize,
    pub max_tool_result_bytes: usize,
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

#[derive(Debug, Clone)]
pub struct IntelligenceRetryConfig {
    pub max_retries: u32,
}

impl Default for IntelligenceRetryConfig {
    fn default() -> Self {
        Self { max_retries: 1 }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigMetadata {
    pub env_file_loaded: bool,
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
