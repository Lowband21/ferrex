pub use ferrexctl::{
    AuthConfig, CacheConfig, Config, ConfigLoad, ConfigLoadError, ConfigLoader,
    ConfigMetadata, ConfigWarnings, CorsConfig, DatabaseConfig, FfmpegConfig,
    HstsLayerConfig, HstsSettings, IntelligenceProviderConfig,
    IntelligenceRetryConfig, IntelligenceRuntimeConfig,
    IntelligenceRuntimeLimits, MediaConfig, ScannerConfig, SecurityConfig,
    ServerConfig, cli, loader, models,
    models::{scanner, sources},
    store, validation,
};

/// Startup snapshot used by routes, the library console and watch recovery.
pub fn catalog_features(
    config: &Config,
) -> ferrex_core::database::repositories::catalog::CatalogFeatures {
    use ferrex_settings::catalog::experimental;
    ferrex_core::database::repositories::catalog::CatalogFeatures {
        rehearsal: config.media.catalog_rehearsal,
        music: config.settings.get(&experimental::MUSIC),
        anime: config.settings.get(&experimental::ANIME),
    }
}

/// Separate consent for release ID lookups. Enabling Music alone is local.
pub fn music_cover_archive(config: &Config) -> bool {
    use ferrex_settings::catalog::experimental;
    config.settings.get(&experimental::MUSIC)
        && config.settings.get(&experimental::MUSIC_COVER_ART_ARCHIVE)
}
