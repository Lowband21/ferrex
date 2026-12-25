//! Puts changed settings to work while the server runs.

use crate::infra::{app_state::AppState, log};
use ferrex_core::infra::media::providers::tmdb_api_provider::MetadataChoice;
use ferrex_settings::{Setting, Settings, catalog::metadata};
use std::{collections::BTreeSet, time::Duration};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// How often the server looks whether someone edited the files.
const LOOK: Duration = Duration::from_secs(2);

/// What to ask the metadata provider with.
pub fn metadata_choice(settings: &Settings) -> MetadataChoice {
    MetadataChoice {
        api_key: settings.get(&metadata::TMDB_KEY),
        language: settings.get(&metadata::LANGUAGE),
        region: settings.get(&metadata::REGION),
        tvdb_token: settings.get(&metadata::TVDB_TOKEN),
    }
}

/// Makes the parts of the server that can do so use the new values. The
/// others read them at the next start.
pub fn apply(state: &AppState, changed: &[&'static Setting]) {
    let section = |setting: &&Setting| setting.key.split('.').next();
    let sections: BTreeSet<_> = changed.iter().filter_map(section).collect();
    let settings = state.settings();
    if sections.contains(metadata::SECTION.id) {
        state.metadata_provider().choose(metadata_choice(&settings));
    }
    if sections.contains(ferrex_settings::catalog::log::SECTION.id) {
        log::choose(&settings);
    }
}

/// Notices edits of the settings files.
pub async fn watch(state: AppState, stop: CancellationToken) {
    let mut known = state.settings_store().problems();
    let mut looks = tokio::time::interval(LOOK);
    looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            _ = looks.tick() => {}
        }
        let store = state.settings_store();
        let changed = store.refresh();
        if !changed.is_empty() {
            let keys: Vec<_> = changed.iter().map(|one| one.key).collect();
            info!(settings = keys.join(", "), "the settings file was edited");
            apply(&state, &changed);
        }
        let problems = store.problems();
        if problems != known {
            for problem in problems.iter().filter(|one| !known.contains(one)) {
                warn!("{}: {}", problem.place, problem.message);
            }
            known = problems;
        }
    }
}
