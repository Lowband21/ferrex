//! Configuration loading from environment, `.env`, and generated defaults.
//!
//! The loader tracks which source provided each value so warnings can explain
//! whether settings came from managed defaults, user overrides, or process env.

/// Database URL parsing and normalization helpers.
pub mod db_url;

use super::{
    models::{
        AuthConfig, CacheConfig, Config, ConfigMetadata, CorsConfig,
        DatabaseConfig, FfmpegConfig, HstsSettings, IntelligenceProviderConfig,
        IntelligenceRetryConfig, IntelligenceRuntimeConfig,
        IntelligenceRuntimeLimits, MediaConfig, RateLimiterSettings,
        RedisConfig, SecurityConfig, ServerConfig,
        scanner::ScannerConfig,
        sources::{
            EnvConfig, FileConfig, FileDatabaseConfig, FileIntelligenceConfig,
        },
    },
    validation::{self, ConfigWarnings},
};
use crate::{
    constants::{DEFAULT_PASSWORD_PEPPER, DEFAULT_TOKEN_KEY},
    loader::db_url::resolve_database_url,
};

use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tracing::error;

/// Options that control where configuration is loaded from.
#[derive(Debug, Default, Clone)]
pub struct ConfigLoaderOptions {
    pub config_path: Option<PathBuf>,
    pub env_file: Option<PathBuf>,
}

/// Loader that composes environment, `.env`, defaults, and warnings into a config snapshot.
#[derive(Debug, Default)]
pub struct ConfigLoader {
    options: ConfigLoaderOptions,
}

impl ConfigLoader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_options(options: ConfigLoaderOptions) -> Self {
        Self { options }
    }

    pub fn with_path<P: Into<PathBuf>>(mut self, path: P) -> Self {
        self.options.env_file = Some(path.into());
        self
    }

    pub fn load(&self) -> Result<ConfigLoad, error::ConfigLoadError> {
        // Load .env with the following precedence:
        // 1) Explicit file path provided via options.env_file
        // 2) Path from $FERREX_ENV_FILE
        // 3) Default dotenv discovery from the current working directory
        let env_file_loaded = if let Some(path) = &self.options.env_file {
            // When an env file path is explicitly provided, treat it as the
            // authoritative source for configuration and override any inherited
            // shell variables (e.g. when a parent process started with stale
            // `.env` values already loaded).
            dotenvy::from_path_override(path)
                .map(|_| true)
                .or_else(|err| match err {
                    dotenvy::Error::Io(_) => Ok(false),
                    _ => Err(err),
                })?
        } else if let Ok(path) = std::env::var("FERREX_ENV_FILE") {
            // Same rationale as above: if a specific env file is provided via
            // FERREX_ENV_FILE, it should win over any already-set environment.
            dotenvy::from_path_override(Path::new(&path))
                .map(|_| true)
                .or_else(|err| match err {
                    dotenvy::Error::Io(e) => {
                        error!("{}", e);
                        Ok(false)
                    }
                    _ => Err(err),
                })?
        } else {
            dotenvy::dotenv().map(|_| true).or_else(|err| match err {
                dotenvy::Error::Io(_) => Ok(false),
                _ => Err(err),
            })?
        };

        let env_config = EnvConfig::gather();

        let (file_config, config_path, config_present) = (None, None, false);

        let (config, warnings) = self.compose_config(
            file_config,
            env_config,
            config_path.clone(),
            env_file_loaded,
            config_present,
        )?;

        Ok(ConfigLoad { config, warnings })
    }

    #[allow(dead_code)]
    fn load_file_config(
        &self,
        _env_config: &EnvConfig,
    ) -> Result<
        (Option<FileConfig>, Option<PathBuf>, bool),
        error::ConfigLoadError,
    > {
        Ok((None, None, false))
    }

    #[allow(clippy::too_many_arguments)]
    fn compose_config(
        &self,
        file_config: Option<FileConfig>,
        env: EnvConfig,
        _config_path: Option<PathBuf>,
        env_file_loaded: bool,
        _config_present: bool,
    ) -> Result<(Config, ConfigWarnings), error::ConfigLoadError> {
        let mut warnings = ConfigWarnings::default();

        // No file-based config; environment-only configuration.

        let file = file_config.unwrap_or_default();
        let FileConfig {
            server: file_server,
            database: file_database,
            redis: file_redis,
            media: file_media,
            cache: file_cache,
            ffmpeg: file_ffmpeg,
            cors: file_cors,
            security: file_security,
            auth: file_auth,
            intelligence: file_intelligence,
            rate_limiter: _file_rate_limiter,
            scanner: _file_scanner,
            dev_mode: file_dev_mode,
        } = file;
        let file_media_root = file_media.root;

        let env = env.clone();
        let direct = crate::models::direct::DirectConfig::from_source(&env)
            .map_err(error::ConfigLoadError::Direct)?;

        let server = ServerConfig {
            host: env
                .server_host
                .clone()
                .or(file_server.host.clone())
                .unwrap_or_else(|| "0.0.0.0".to_string()),
            port: env.server_port.or(file_server.port).unwrap_or(3000),
        };

        let database = DatabaseConfig {
            primary_url: self.database_url(&env, &file_database)?,
        };

        let redis = env
            .redis_url
            .clone()
            .map(|url| RedisConfig { url })
            .or_else(|| file_redis.map(|r| RedisConfig { url: r.url }));

        let media_root = match (file_media_root, env.media_root.clone()) {
            (Some(file_root), _) => Some(file_root),
            (None, env_root) => env_root,
        };
        let media = MediaConfig {
            root: media_root,
            catalog_rehearsal: file_media.catalog_rehearsal.unwrap_or(false),
        };

        let cache_root = env
            .cache_root
            .clone()
            .or(file_cache.root.clone())
            .unwrap_or_else(|| PathBuf::from("./cache"));
        let images = env
            .cache_images
            .clone()
            .or(file_cache.images.clone())
            .unwrap_or_else(|| cache_root.join("images"));
        let transcode = env
            .cache_transcode
            .clone()
            .or(file_cache.transcode.clone())
            .unwrap_or_else(|| cache_root.join("transcode"));
        let thumbnails = env
            .cache_thumbnails
            .clone()
            .or(file_cache.thumbnails.clone())
            .unwrap_or_else(|| cache_root.join("thumbnails"));
        let cache = CacheConfig {
            root: cache_root,
            images,
            transcode,
            thumbnails,
        };

        let ffmpeg = FfmpegConfig {
            ffmpeg_path: env
                .ffmpeg_path
                .clone()
                .or(file_ffmpeg.ffmpeg_path.clone())
                .unwrap_or_else(|| "ffmpeg".into()),
            ffprobe_path: env
                .ffprobe_path
                .clone()
                .or(file_ffmpeg.ffprobe_path.clone())
                .unwrap_or_else(|| "ffprobe".into()),
        };

        let cors = CorsConfig {
            allowed_origins: env
                .cors_allowed_origins
                .clone()
                .or(file_cors.allowed_origins.clone())
                .unwrap_or_else(default_cors_origins),
            allowed_methods: env
                .cors_allowed_methods
                .clone()
                .or(file_cors.allowed_methods.clone())
                .unwrap_or_else(default_cors_methods),
            allowed_headers: env
                .cors_allowed_headers
                .clone()
                .or(file_cors.allowed_headers.clone())
                .unwrap_or_else(default_cors_headers),
            allow_credentials: env
                .cors_allow_credentials
                .or(file_cors.allow_credentials)
                .unwrap_or(false),
        };

        let dev_mode = env.dev_mode.or(file_dev_mode).unwrap_or(false);

        let security = SecurityConfig {
            // Secure by default outside dev: if unset, default to true when not in dev_mode
            enforce_https: env
                .enforce_https
                .or(file_security.enforce_https)
                .unwrap_or(!dev_mode),
            trust_proxy_headers: env
                .trust_proxy_headers
                .or(file_security.trust_proxy_headers)
                .unwrap_or(false),
            hsts: HstsSettings {
                max_age: env
                    .hsts_max_age
                    .or(file_security.hsts.max_age)
                    .unwrap_or(31_536_000),
                include_subdomains: env
                    .hsts_include_subdomains
                    .or(file_security.hsts.include_subdomains)
                    .unwrap_or(false),
                preload: env
                    .hsts_preload
                    .or(file_security.hsts.preload)
                    .unwrap_or(false),
            },
        };

        let auth = AuthConfig {
            password_pepper: env
                .auth_password_pepper
                .clone()
                .or(file_auth.password_pepper.clone())
                .unwrap_or_else(|| DEFAULT_PASSWORD_PEPPER.to_string()),
            token_key: env
                .auth_token_key
                .clone()
                .or(file_auth.token_key.clone())
                .unwrap_or_else(|| DEFAULT_TOKEN_KEY.to_string()),
            setup_token: env.setup_token.clone().or(file_auth.setup_token),
        };

        let intelligence =
            compose_intelligence_config(&env, file_intelligence)?;

        let (scanner, scanner_source) = ScannerConfig::load_from_env()
            .map_err(error::ConfigLoadError::Scanner)?;

        let (rate_limiter, rate_limit_source) =
            if let Some(env_spec) = env.rate_limits {
                let (config, source) = env_spec
                    .load_from_env()
                    .map_err(error::ConfigLoadError::RateLimiter)?;
                let settings = RateLimiterSettings {
                    config,
                    source: source.clone(),
                };
                (Some(settings), Some(source))
            } else {
                (None, None)
            };

        let metadata = ConfigMetadata {
            config_path: None,
            env_file_loaded,
            scanner_source,
            rate_limit_source,
        };

        let mut config = Config {
            server,
            direct,
            database,
            redis,
            media,
            cache,
            ffmpeg,
            cors,
            security,
            dev_mode,
            auth,
            intelligence,
            scanner,
            rate_limiter,
            metadata,
        };

        config.ensure_directories().map_err(|err| {
            error::ConfigLoadError::Filesystem { source: err }
        })?;
        config.normalize_paths().map_err(|err| {
            error::ConfigLoadError::Filesystem { source: err }
        })?;

        let guard_warnings = validation::apply_guard_rails(&config)?;
        warnings.extend(guard_warnings);

        Ok((config, warnings))
    }

    fn database_url(
        &self,
        env: &EnvConfig,
        file_database: &FileDatabaseConfig,
    ) -> Result<Option<String>, error::ConfigLoadError> {
        resolve_database_url(env, file_database)
    }
}

fn compose_intelligence_config(
    env: &EnvConfig,
    file: FileIntelligenceConfig,
) -> Result<IntelligenceRuntimeConfig, error::ConfigLoadError> {
    let default = IntelligenceRuntimeConfig::default();
    let provider_default = IntelligenceProviderConfig::default();
    let limit_default = IntelligenceRuntimeLimits::default();
    let retry_default = IntelligenceRetryConfig::default();

    let discovery_api_key = if let Some(path) = &env.discovery_api_key_file {
        Some(
            std::fs::read_to_string(path)
                .map_err(|source| error::ConfigLoadError::SecretFileIo {
                    path: path.clone(),
                    source,
                })?
                .trim()
                .to_owned(),
        )
    } else {
        env.discovery_api_key.clone()
    };
    Ok(IntelligenceRuntimeConfig {
        discovery: crate::models::IntelligenceDiscoveryConfig {
            enabled: env.discovery_enabled.unwrap_or(false),
            api_key: discovery_api_key.filter(|key| !key.is_empty()),
        },
        enabled: env
            .intelligence_enabled
            .or(file.enabled)
            .unwrap_or(default.enabled),
        provider: IntelligenceProviderConfig {
            base_url: env
                .intelligence_base_url
                .clone()
                .or(file.base_url)
                .unwrap_or(provider_default.base_url),
            api_key: env.intelligence_api_key.clone().or(file.api_key),
            model: env
                .intelligence_model
                .clone()
                .or(file.model)
                .or(provider_default.model),
        },
        limits: IntelligenceRuntimeLimits {
            model_timeout: duration_from_ms(
                env.intelligence_model_timeout_ms.or(file.model_timeout_ms),
                limit_default.model_timeout,
            ),
            tool_timeout: duration_from_ms(
                env.intelligence_tool_timeout_ms.or(file.tool_timeout_ms),
                limit_default.tool_timeout,
            ),
            total_timeout: duration_from_ms(
                env.intelligence_total_timeout_ms.or(file.total_timeout_ms),
                limit_default.total_timeout,
            ),
            max_steps: env
                .intelligence_max_steps
                .or(file.max_steps)
                .filter(|value| *value > 0)
                .unwrap_or(limit_default.max_steps),
            max_tool_calls: env
                .intelligence_max_tool_calls
                .or(file.max_tool_calls)
                .filter(|value| *value > 0)
                .unwrap_or(limit_default.max_tool_calls),
            max_output_bytes: env
                .intelligence_max_output_bytes
                .or(file.max_output_bytes)
                .filter(|value| *value > 0)
                .unwrap_or(limit_default.max_output_bytes),
            max_tool_result_bytes: env
                .intelligence_max_tool_result_bytes
                .or(file.max_tool_result_bytes)
                .filter(|value| *value > 0)
                .unwrap_or(limit_default.max_tool_result_bytes),
            per_user_concurrency: env
                .intelligence_per_user_concurrency
                .or(file.per_user_concurrency)
                .filter(|value| *value > 0)
                .unwrap_or(limit_default.per_user_concurrency),
        },
        retry: IntelligenceRetryConfig {
            max_retries: env
                .intelligence_max_retries
                .or(file.max_retries)
                .unwrap_or(retry_default.max_retries),
        },
    })
}

fn duration_from_ms(value: Option<u64>, default: Duration) -> Duration {
    value
        .filter(|millis| *millis > 0)
        .map(Duration::from_millis)
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn discovery_requires_explicit_opt_in_and_redacts_file_secret() {
        let default = compose_intelligence_config(
            &EnvConfig::default(),
            FileIntelligenceConfig::default(),
        )
        .unwrap();
        assert!(!default.discovery.enabled);
        assert!(default.discovery.api_key.is_none());
        let dir = tempdir().unwrap();
        let key_path = dir.path().join("discovery-key");
        std::fs::write(&key_path, "  file-only-secret\n").unwrap();
        let env = EnvConfig {
            discovery_enabled: Some(true),
            discovery_api_key: Some("ignored-inline-secret".into()),
            discovery_api_key_file: Some(key_path),
            ..Default::default()
        };
        let loaded = compose_intelligence_config(
            &env,
            FileIntelligenceConfig::default(),
        )
        .unwrap();
        assert!(loaded.discovery.enabled);
        assert_eq!(
            loaded.discovery.api_key.as_deref(),
            Some("file-only-secret")
        );
        let debug = format!("{loaded:?}");
        assert!(!debug.contains("file-only-secret"));
        assert!(!debug.contains("ignored-inline-secret"));
        assert_eq!(
            loaded.provider.base_url, default.provider.base_url,
            "Discovery opt-in must preserve the local runtime provider"
        );
        assert_eq!(loaded.provider.model, default.provider.model);
        std::fs::remove_file(env.discovery_api_key_file.as_ref().unwrap())
            .unwrap();
        assert!(matches!(
            compose_intelligence_config(
                &env,
                FileIntelligenceConfig::default()
            ),
            Err(error::ConfigLoadError::SecretFileIo { .. })
        ));
    }

    struct EnvGuard {
        key: &'static str,
        prev: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let prev = std::env::var(key).ok();
            // NOTE: `std::env::set_var` is `unsafe` on newer Rust toolchains
            // because mutating the process environment is not thread-safe.
            // Tests here run in-process and must restore state.
            unsafe {
                std::env::set_var(key, value);
            }
            Self { key, prev }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.prev {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    #[test]
    fn explicit_env_file_overrides_inherited_env() {
        let _db_guard = EnvGuard::set("DATABASE_URL", "postgresql://old");

        let dir = tempdir().expect("tempdir");
        let env_file = dir.path().join(".env");
        std::fs::write(
            &env_file,
            "DEV_MODE=true\nDATABASE_URL=postgresql://new\n",
        )
        .expect("write .env");

        let loader = ConfigLoader::new().with_path(&env_file);
        let loaded = loader.load().expect("config load");

        assert_eq!(
            loaded.config.database.primary_url.as_deref().map(str::trim),
            Some("postgresql://new")
        );
    }

    #[test]
    fn intelligence_env_config_redacts_api_key_debug() {
        let dir = tempdir().expect("tempdir");
        let env_file = dir.path().join(".env");
        std::fs::write(
            &env_file,
            "DEV_MODE=true\n\
             FERREX_INTELLIGENCE_ENABLED=true\n\
             FERREX_INTELLIGENCE_BASE_URL=http://localhost:8081/v1\n\
             FERREX_INTELLIGENCE_API_KEY=test-secret\n\
             FERREX_INTELLIGENCE_MODEL=gemma-4-12b\n\
             FERREX_INTELLIGENCE_MODEL_TIMEOUT_MS=70000\n\
             FERREX_INTELLIGENCE_TOOL_TIMEOUT_MS=15000\n\
             FERREX_INTELLIGENCE_TOTAL_TIMEOUT_MS=240000\n\
             FERREX_INTELLIGENCE_MAX_STEPS=9\n\
             FERREX_INTELLIGENCE_MAX_TOOL_CALLS=11\n\
             FERREX_INTELLIGENCE_MAX_OUTPUT_BYTES=12345\n\
             FERREX_INTELLIGENCE_MAX_TOOL_RESULT_BYTES=54321\n\
             FERREX_INTELLIGENCE_MAX_RETRIES=2\n\
             FERREX_INTELLIGENCE_PER_USER_CONCURRENCY=3\n",
        )
        .expect("write .env");

        let loaded = ConfigLoader::new()
            .with_path(&env_file)
            .load()
            .expect("config load");
        let cfg = loaded.config.intelligence;

        assert!(cfg.enabled);
        assert_eq!(cfg.provider.base_url, "http://localhost:8081/v1");
        assert_eq!(cfg.provider.api_key.as_deref(), Some("test-secret"));
        assert_eq!(cfg.provider.model.as_deref(), Some("gemma-4-12b"));
        assert_eq!(cfg.limits.model_timeout, Duration::from_millis(70_000));
        assert_eq!(cfg.limits.tool_timeout, Duration::from_millis(15_000));
        assert_eq!(cfg.limits.total_timeout, Duration::from_millis(240_000));
        assert_eq!(cfg.limits.max_steps, 9);
        assert_eq!(cfg.limits.max_tool_calls, 11);
        assert_eq!(cfg.limits.max_output_bytes, 12_345);
        assert_eq!(cfg.limits.max_tool_result_bytes, 54_321);
        assert_eq!(cfg.retry.max_retries, 2);
        assert_eq!(cfg.limits.per_user_concurrency, 3);
        assert!(!format!("{:?}", cfg.provider).contains("test-secret"));
    }
}

/// Error types returned by configuration loading.
pub mod error;

fn default_cors_origins() -> Vec<String> {
    vec![
        "http://localhost:3000".to_string(),
        "http://localhost:5173".to_string(),
    ]
}

fn default_cors_methods() -> Vec<String> {
    vec![
        "GET".to_string(),
        "POST".to_string(),
        "PUT".to_string(),
        "PATCH".to_string(),
        "DELETE".to_string(),
        "OPTIONS".to_string(),
    ]
}

fn default_cors_headers() -> Vec<String> {
    vec![
        "Authorization".to_string(),
        "Content-Type".to_string(),
        "X-CSRF-Token".to_string(),
    ]
}

/// Result of loading configuration and non-fatal warnings.
#[derive(Debug)]
pub struct ConfigLoad {
    pub config: Config,
    pub warnings: ConfigWarnings,
}
