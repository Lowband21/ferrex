//! Build the server configuration at startup.
//!
//! [`Store`](crate::store::Store) resolves settings from the `ferrex-settings`
//! catalog. The loader reads the environment directly for early startup
//! values and options that stay fixed while the server is running.

/// The database address and what it may be made of.
pub mod db_url;
/// Why a configuration could not be used.
pub mod error;

use crate::{
    folders::{trouble, trouble_with},
    loader::db_url::database_url_from_parts,
    models::{
        CacheConfig, Config, ConfigMetadata, CorsConfig, DatabaseConfig,
        FfmpegConfig, HstsSettings, IntelligenceDiscoveryConfig,
        IntelligenceProviderConfig, IntelligenceRetryConfig,
        IntelligenceRuntimeConfig, IntelligenceRuntimeLimits, MediaConfig,
        Replaced, SecurityConfig, ServerConfig, direct::DirectConfig,
        scanner::ScannerConfig, sources::EnvConfig,
    },
    older,
    store::{self, Store},
    util::{is_mapped_itself, mounts},
    validation::{self, ConfigWarnings},
};
use error::ConfigLoadError;
use ferrex_settings::{
    Settings,
    catalog::{conversion, database, discovery, folders, network},
};
use std::{
    mem,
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
    /// Resolved configuration at startup.
    pub config: Config,
    /// Nonfatal problems found while loading the configuration.
    pub warnings: ConfigWarnings,
    /// Settings store used to resolve values and observe subsequent changes.
    pub store: Arc<Store>,
}

impl ConfigLoader {
    /// Use the default environment and settings locations.
    pub fn new() -> Self {
        Self::default()
    }

    /// Specify where to load the environment and settings.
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

    /// Read configuration sources, initialize paths and validate the result.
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

    let mut cache = cache(env, &settings, home, mounts().as_deref());
    replace_broken(&mut cache, home);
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
        cache,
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
    let mut warnings = validation::apply_guard_rails(&config)?;
    for one in &config.cache.replaced {
        warnings.push_with_hint(one.told(), one.advice());
    }
    Ok((config, warnings))
}

/// The folder for the cache that a container gets from an older Compose file or
/// template. Many people update without ever changing theirs.
pub(crate) fn older_cache(mounts: &str) -> Option<PathBuf> {
    let folder = PathBuf::from("/app/cache");
    is_mapped_itself(mounts, &folder).then_some(folder)
}

/// The folders for everything that Ferrex can make again, as people want them.
pub(crate) fn cache(
    env: &EnvConfig,
    settings: &Settings,
    home: &Path,
    mounts: Option<&str>,
) -> CacheConfig {
    let root = settings
        .get(&folders::CACHE)
        .or_else(|| older_cache(mounts?))
        .unwrap_or_else(|| home.join("cache"));
    let below = |chosen: Option<PathBuf>, name| {
        chosen.unwrap_or_else(|| root.join(name))
    };
    CacheConfig {
        images: below(settings.get(&folders::IMAGES), "images"),
        transcode: below(settings.get(&folders::CONVERTED), "transcode"),
        thumbnails: below(env.cache_thumbnails.clone(), "thumbnails"),
        root,
        replaced: Vec::new(),
    }
}

/// Puts the usual folders in the place of those that do not work.
///
/// People choose folders on other disks. If one is missing, a server that does
/// not start helps nobody, and everything in here can be made again.
fn replace_broken(cache: &mut CacheConfig, home: &Path) {
    let usual = home.join("cache");
    let settings = [&folders::IMAGES, &folders::CONVERTED];
    let [images, converted] = settings.map(|one| Some(one.setting()));
    let review = cache.review();
    let root = &mut cache.root;
    let mut parts = [
        (images, &mut cache.images, "images"),
        (converted, &mut cache.transcode, "transcode"),
        (None, &mut cache.thumbnails, "thumbnails"),
    ];
    if *root != usual {
        // Ferrex only writes into its own folders in there. This one may well
        // belong to somebody else.
        let inside = parts.iter().map(|(_, part, _)| part.to_path_buf());
        let inside = inside.filter(|part| part.starts_with(&*root));
        let inside = inside.chain([review]).collect();
        if let Some(why) = trouble_with(root, inside) {
            let chosen = mem::replace(root, usual.clone());
            for (_, part, _) in &mut parts {
                if let Ok(name) = part.strip_prefix(&chosen) {
                    **part = usual.join(name);
                }
            }
            cache.replaced.push(Replaced {
                setting: Some(folders::CACHE.setting()),
                chosen,
                used: usual.clone(),
                why,
            });
        }
    }
    for (setting, part, name) in parts {
        if part.starts_with(&*root) {
            continue;
        }
        let Some(why) = trouble(part) else {
            continue;
        };
        let mut used = root.join(name);
        if trouble(&used).is_some() {
            used = usual.join(name);
        }
        let chosen = mem::replace(part, used.clone());
        cache.replaced.push(Replaced {
            setting,
            chosen,
            used,
            why,
        });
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
        composed_in(tempfile::tempdir().unwrap().path(), set).0
    }

    fn composed_in(
        home: &Path,
        set: &[(&str, Value)],
    ) -> (Config, ConfigWarnings) {
        let env = EnvConfig {
            dev_mode: Some(true),
            ..EnvConfig::default()
        };
        compose(&env, Arc::new(settings(set)), home, false).unwrap()
    }

    fn settings(set: &[(&str, Value)]) -> Settings {
        let mut layer = Layer::default();
        for (key, value) in set {
            let setting = ferrex_settings::catalog::find(key).unwrap();
            let value = setting.kind.check(value).unwrap();
            layer.set(setting, Some(value));
        }
        Settings::new(Declared::default(), layer)
    }

    #[test]
    fn an_older_container_goes_on_with_its_cache_folder() {
        let root = |set: &[(&str, Value)], mounts| {
            let (env, home) = (EnvConfig::default(), Path::new("/config"));
            cache(&env, &settings(set), home, mounts).root
        };
        let older = "9 8 8:1 /ferrex/cache /app/cache rw - ext4 /dev/sda1 rw";
        assert_eq!(root(&[], Some(older)), Path::new("/app/cache"));
        assert_eq!(root(&[], Some("")), Path::new("/config/cache"));
        assert_eq!(root(&[], None), Path::new("/config/cache"));
        let chosen = [("folders.cache", Value::Text("/ssd".into()))];
        assert_eq!(root(&chosen, Some(older)), Path::new("/ssd"));
    }

    #[cfg(unix)]
    #[test]
    fn a_server_starts_without_the_disk_that_somebody_chose() {
        use crate::folders::tests::{close, open};
        let all = tempfile::tempdir().unwrap();
        let all = all.path().canonicalize().unwrap();
        let (disk, usual) = (all.join("disk"), all.join("home/cache"));
        std::fs::create_dir(&disk).unwrap();
        let (chosen, art) = (disk.join("ferrex/cache"), disk.join("art"));
        let load = || {
            let text = |path: &Path| Value::Text(path.display().to_string());
            let set = [
                ("folders.cache", text(&chosen)),
                ("folders.images", text(&art)),
            ];
            let (config, warnings) = composed_in(&all.join("home"), &set);
            let told = warnings.items.into_iter().map(|one| one.message);
            let told = told.filter(|one| one.contains("Ferrex uses"));
            (config.cache, told.collect::<Vec<_>>())
        };
        let said = |broken: &Path, used: &Path| {
            format!(
                "{} cannot be written to: Permission denied (os error 13). \
                 Ferrex uses {} until the next start",
                broken.display(),
                used.display()
            )
        };

        if !close(&disk) {
            return open(&disk);
        }
        let (cache, told) = load();
        let images = usual.join("images");
        assert_eq!((&cache.root, &cache.images), (&usual, &images));
        assert_eq!(told, [said(&chosen, &usual), said(&art, &images)]);
        let instead = cache.instead_of(&chosen.join("transcode"));
        assert_eq!(instead, Some(usual.join("transcode")));

        open(&disk);
        let (cache, told) = load();
        assert_eq!((&cache.root, &cache.images), (&chosen, &art), "it is back");
        assert!(told.is_empty(), "{told:?}");

        close(&art);
        let (cache, told) = load();
        let images = chosen.join("images");
        assert_eq!((&cache.root, &cache.images), (&chosen, &images));
        assert_eq!(told, [said(&art, &images)]);

        open(&art);
        let review = cache.review();
        close(&review);
        let (cache, told) = load();
        assert_eq!((&cache.root, &cache.images), (&usual, &art));
        assert_eq!(told, [said(&review, &usual)]);
        open(&review);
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
