//! Puts the server's configuration together at start.
//!
//! The values come from the catalog in `ferrex-settings`, through the
//! [`Store`]. Only what is needed before that, or what no one may change
//! while the server runs, is read from the environment here.

/// The database address and what it may be made of.
pub mod db_url;
/// Why a configuration could not be used.
pub mod error;

use crate::{
    loader::db_url::database_url_from_parts,
    models::{
        CacheConfig, Config, ConfigMetadata, CorsConfig, DatabaseConfig,
        FfmpegConfig, HstsSettings, IntelligenceDiscoveryConfig,
        IntelligenceProviderConfig, IntelligenceRetryConfig,
        IntelligenceRuntimeConfig, IntelligenceRuntimeLimits, MediaConfig,
        SecurityConfig, ServerConfig, direct::DirectConfig,
        scanner::ScannerConfig, sources::EnvConfig,
    },
    older,
    store::{self, Store},
    validation::{self, ConfigWarnings},
};
use error::ConfigLoadError;
use ferrex_settings::{
    Settings,
    catalog::{conversion, database, discovery, folders, network},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tracing::error;

/// Where to look for the environment and the settings.
#[derive(Debug, Default, Clone)]
pub struct ConfigLoaderOptions {
    /// The folder with the settings, if it is not the usual one.
    pub home: Option<PathBuf>,
    /// A file with environment variables, which go before inherited ones.
    pub env_file: Option<PathBuf>,
}

/// Reads the environment and the settings.
#[derive(Debug, Default)]
pub struct ConfigLoader {
    options: ConfigLoaderOptions,
}

/// The configuration, what is odd about it, and the settings behind it.
#[derive(Debug)]
pub struct ConfigLoad {
    pub config: Config,
    pub warnings: ConfigWarnings,
    pub store: Arc<Store>,
}

impl ConfigLoader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_options(options: ConfigLoaderOptions) -> Self {
        Self { options }
    }

    /// Uses this file with environment variables.
    pub fn with_path<P: Into<PathBuf>>(mut self, path: P) -> Self {
        self.options.env_file = Some(path.into());
        self
    }

    /// Uses this folder for the settings.
    pub fn with_home<P: Into<PathBuf>>(mut self, home: P) -> Self {
        self.options.home = Some(home.into());
        self
    }

    pub fn load(&self) -> Result<ConfigLoad, ConfigLoadError> {
        let env_file_loaded = self.load_env_file()?;
        let home = self.options.home.clone().unwrap_or_else(store::home);
        let store = Arc::new(Store::open(home));
        let env = EnvConfig::gather();
        let (config, mut warnings) =
            compose(&env, store.settings(), store.home(), env_file_loaded)?;
        for problem in store.problems() {
            warnings.push(format!("{}: {}", problem.place, problem.message));
        }
        Ok(ConfigLoad {
            config,
            warnings,
            store,
        })
    }

    /// Adds the variables from a file to the environment, if there is one.
    ///
    /// A file that was named goes before the inherited environment, because
    /// a parent process may still hold older values.
    pub fn load_env_file(&self) -> Result<bool, ConfigLoadError> {
        let named = |path: &Path| match dotenvy::from_path_override(path) {
            Ok(()) => Ok(true),
            Err(dotenvy::Error::Io(e)) => {
                error!("{}: {e}", path.display());
                Ok(false)
            }
            Err(e) => Err(e),
        };
        if let Some(path) = &self.options.env_file {
            return Ok(named(path)?);
        }
        if let Ok(path) = std::env::var("FERREX_ENV_FILE") {
            return Ok(named(Path::new(&path))?);
        }
        match dotenvy::dotenv() {
            Ok(_) => Ok(true),
            Err(dotenvy::Error::Io(_)) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}

fn compose(
    env: &EnvConfig,
    settings: Arc<Settings>,
    home: &Path,
    env_file_loaded: bool,
) -> Result<(Config, ConfigWarnings), ConfigLoadError> {
    let dev_mode = env.dev_mode.unwrap_or(false);
    let primary_url = match settings.get(&database::ADDRESS) {
        Some(address) => Some(address),
        None => database_url_from_parts(env)?,
    };
    let (base, scanner_source) =
        ScannerConfig::load_from_env().map_err(ConfigLoadError::Scanner)?;
    let metadata = ConfigMetadata {
        env_file_loaded,
        scanner_source,
    };

    let mut config = Config {
        server: ServerConfig {
            host: settings.get(&network::LISTEN),
            port: settings.get(&network::PORT),
        },
        direct: DirectConfig::from_settings(&settings, home)
            .map_err(ConfigLoadError::Direct)?,
        database: DatabaseConfig { primary_url },
        media: MediaConfig {
            root: settings.get(&folders::MEDIA),
            catalog_rehearsal: false,
        },
        cache: cache(env, &settings, home),
        ffmpeg: FfmpegConfig {
            ffmpeg_path: settings.get(&conversion::FFMPEG),
            ffprobe_path: settings.get(&conversion::FFPROBE),
        },
        cors: CorsConfig {
            allowed_origins: settings.get(&network::ORIGINS),
            allowed_methods: settings.get(&network::ORIGIN_METHODS),
            allowed_headers: settings.get(&network::ORIGIN_HEADERS),
            allow_credentials: settings.get(&network::ORIGIN_CREDENTIALS),
        },
        security: security(&settings, dev_mode),
        dev_mode,
        auth: env.auth(),
        intelligence: intelligence(&settings),
        scanner: older::scanner_config(&settings, base),
        metadata,
        settings,
    };
    let files = |source| ConfigLoadError::Filesystem { source };
    config.ensure_directories().map_err(files)?;
    config.normalize_paths().map_err(files)?;
    let warnings = validation::apply_guard_rails(&config)?;
    Ok((config, warnings))
}

/// The folders for everything that Ferrex can make again.
pub(crate) fn cache(
    env: &EnvConfig,
    settings: &Settings,
    home: &Path,
) -> CacheConfig {
    let root = settings
        .get(&folders::CACHE)
        .unwrap_or_else(|| home.join("cache"));
    let below = |chosen: Option<PathBuf>, name| {
        chosen.unwrap_or_else(|| root.join(name))
    };
    CacheConfig {
        images: below(settings.get(&folders::IMAGES), "images"),
        transcode: below(settings.get(&folders::CONVERTED), "transcode"),
        thumbnails: below(env.cache_thumbnails.clone(), "thumbnails"),
        root,
    }
}

fn security(settings: &Settings, dev_mode: bool) -> SecurityConfig {
    let enforce_https = match settings.get(&network::REQUIRE_HTTPS).as_str() {
        "always" => true,
        "never" => false,
        _ => !dev_mode && network::has_https(settings),
    };
    SecurityConfig {
        enforce_https,
        trust_proxy_headers: settings.get(&network::BEHIND_PROXY),
        hsts: HstsSettings {
            max_age: settings.get(&network::HSTS_SECONDS),
            include_subdomains: settings.get(&network::HSTS_SUBDOMAINS),
            preload: settings.get(&network::HSTS_PRELOAD),
        },
    }
}

fn intelligence(settings: &Settings) -> IntelligenceRuntimeConfig {
    IntelligenceRuntimeConfig {
        discovery: IntelligenceDiscoveryConfig {
            enabled: settings.get(&discovery::ENABLED),
            api_key: settings.get(&discovery::API_KEY),
        },
        enabled: settings.get(&discovery::LOCAL),
        provider: IntelligenceProviderConfig {
            base_url: settings.get(&discovery::LOCAL_ADDRESS).unwrap_or_else(
                || IntelligenceProviderConfig::default().base_url,
            ),
            api_key: settings.get(&discovery::LOCAL_KEY),
            model: settings.get(&discovery::LOCAL_MODEL),
        },
        limits: IntelligenceRuntimeLimits {
            model_timeout: settings.get(&discovery::ANSWER_TIME),
            tool_timeout: settings.get(&discovery::LOOKUP_TIME),
            total_timeout: settings.get(&discovery::TOTAL_TIME),
            max_steps: settings.get(&discovery::STEPS),
            max_tool_calls: settings.get(&discovery::LOOKUPS),
            max_output_bytes: settings.get(&discovery::ANSWER_BYTES),
            max_tool_result_bytes: settings.get(&discovery::LOOKUP_BYTES),
            per_user_concurrency: settings
                .get(&discovery::QUESTIONS_PER_PERSON),
        },
        retry: IntelligenceRetryConfig {
            max_retries: settings.get(&discovery::RETRIES),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_settings::{Declared, Layer, Value};

    fn composed(set: &[(&str, Value)]) -> Config {
        let home = tempfile::tempdir().unwrap();
        let mut layer = Layer::default();
        for (key, value) in set {
            let setting = ferrex_settings::catalog::find(key).unwrap();
            let value = setting.kind.check(value).unwrap();
            layer.set(setting, Some(value));
        }
        let env = EnvConfig {
            dev_mode: Some(true),
            ..EnvConfig::default()
        };
        let settings = Settings::new(Declared::default(), layer);
        compose(&env, Arc::new(settings), home.path(), false)
            .unwrap()
            .0
    }

    #[test]
    fn a_broken_line_with_a_password_is_not_repeated() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(".env");
        std::fs::write(&file, "DATABASE_PASSWORD=my s3cret\n").unwrap();
        let loaded = ConfigLoader::new().with_path(file).load_env_file();
        let said = format!("{:#}", anyhow::Error::from(loaded.unwrap_err()));
        assert!(said.contains("has a line that cannot be read"), "{said}");
        assert!(!said.contains("s3cret"), "{said}");
    }

    #[test]
    fn nothing_set_gives_the_older_defaults() {
        let config = composed(&[]);
        assert_eq!(
            (config.server.host.as_str(), config.server.port),
            ("0.0.0.0", 3000)
        );
        assert_eq!(config.security.hsts.max_age, 31_536_000);
        assert!(!config.direct.enabled && !config.direct.publish);
        assert_eq!(config.direct.bind.port(), 33_111);
        let (ours, theirs) =
            (&config.intelligence, IntelligenceRuntimeConfig::default());
        assert_eq!(ours.provider.base_url, theirs.provider.base_url);
        assert_eq!(ours.provider.model, theirs.provider.model);
        assert_eq!(ours.limits.total_timeout, theirs.limits.total_timeout);
        assert_eq!(ours.limits.max_steps, theirs.limits.max_steps);
        assert_eq!(
            ours.limits.max_output_bytes,
            theirs.limits.max_output_bytes
        );
        assert_eq!(ours.retry.max_retries, theirs.retry.max_retries);
    }

    #[test]
    fn remote_access_needs_nothing_but_its_switch() {
        let config = composed(&[("remote.enabled", Value::Switch(true))]);
        assert!(config.direct.enabled);
        assert!(config.direct.key_file.ends_with("remote.json"));
    }

    #[test]
    fn https_is_required_once_it_can_be_used() {
        let require = |set: &[(&str, Value)]| {
            let config = composed(set);
            security(&config.settings, false).enforce_https
        };
        let trusted = ("network.proxy.trusted", Value::Switch(true));
        let never = ("network.https.require", Value::Text("never".into()));
        assert!(!require(&[]), "a new server at home has no certificate");
        assert!(require(std::slice::from_ref(&trusted)));
        assert!(!require(&[trusted, never]));
    }

    #[test]
    fn printing_the_configuration_hides_its_secrets() {
        let secret = Value::Text("0123456789-a-secret".into());
        let config = composed(&[
            ("metadata.tmdb_key", secret.clone()),
            ("discovery.key", secret.clone()),
            ("discovery.local.key", secret),
        ]);
        let printed = format!("{config:?}");
        assert!(!printed.contains("0123456789-a-secret"), "{printed}");
    }
}
