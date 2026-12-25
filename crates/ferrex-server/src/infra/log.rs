//! What the server writes to its log, and how much of it.

use ferrex_settings::{Settings, catalog::log};
use std::sync::OnceLock;
use tracing_subscriber::{
    EnvFilter, Registry, layer::SubscriberExt, reload, util::SubscriberInitExt,
};

static DETAIL: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();

/// Starts writing. Only the first call in a process counts.
pub fn start(settings: &Settings) {
    let (filter, handle) = reload::Layer::new(filter(settings));
    let started = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .try_init();
    if started.is_ok() {
        let _ = DETAIL.set(handle);
    }
}

/// Changes the detail while the server runs.
pub fn choose(settings: &Settings) {
    if let Some(detail) = DETAIL.get()
        && let Err(error) = detail.reload(filter(settings))
    {
        tracing::warn!(%error, "could not change the detail of the log");
    }
}

fn filter(settings: &Settings) -> EnvFilter {
    if let Some(chosen) = settings.get(&log::FILTER) {
        match EnvFilter::try_new(&chosen) {
            Ok(filter) => return filter,
            // Nothing can be logged yet.
            Err(error) => eprintln!("log.filter cannot be used: {error}"),
        }
    }
    // The libraries below Ferrex would drown everything else.
    EnvFilter::new(match settings.get(&log::LEVEL).as_str() {
        "error" => "error",
        "warn" => "warn",
        "debug" => "debug,hyper=info,h2=info,rustls=info,sqlx=info",
        "trace" => "trace",
        _ => "info,tower_http=warn",
    })
}
