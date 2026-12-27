//! Puts changed settings to work while the server runs.

mod described;
/// Settings from the database of an earlier version.
pub mod moved;
/// The rules for signing in, as older apps know them.
pub mod sign_in;

use crate::infra::{
    app_state::AppState,
    author,
    config::store::{Author, ChangeError, Entry, Store},
    errors::{AppError, AppResult},
    log,
};
use described::describe;
use ferrex_core::{
    api::types::discovery_settings::DiscoveryModelOverride,
    application::{
        intelligence_runtime::IntelligenceRunManager,
        unit_of_work::AppUnitOfWork,
    },
    domain::{server_changes, users::user::User},
    infra::{
        intelligence::QwenDiscovery,
        media::providers::tmdb_api_provider::MetadataChoice,
    },
};
use ferrex_model::playback::{conversion::ConversionLimits, plan::Quality};
use ferrex_settings::{
    AUTOMATIC, Setting, Settings, Value,
    catalog::{
        self, backup, conversion, discovery, folders, history, metadata,
    },
    change::{Change, Checked, check},
};
use std::{collections::BTreeSet, io, path::Path, sync::Arc, time::Duration};
use tokio::{sync::Mutex, task::spawn_blocking};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

/// How often the server looks whether someone edited the files.
const LOOK: Duration = Duration::from_secs(2);
/// So often a change begins again because someone edited the files meanwhile.
const AGAIN: u32 = 3;

/// Settings change one after the other, so that the record of changes says
/// what really was there before.
static ALONE: Mutex<()> = Mutex::const_new(());

/// What to ask the metadata provider with.
pub fn metadata_choice(settings: &Settings) -> MetadataChoice {
    MetadataChoice {
        api_key: settings.get(&metadata::TMDB_KEY),
        language: settings.get(&metadata::LANGUAGE),
        region: settings.get(&metadata::REGION),
        tvdb_token: settings.get(&metadata::TVDB_TOKEN),
    }
}

const PICTURES: [(&str, Quality); 4] = [
    ("2160p", Quality::P2160),
    ("1080p", Quality::P1080),
    ("720p", Quality::P720),
    ("480p", Quality::P480),
];

/// What the server may convert.
fn conversion_limits(settings: &Settings) -> ConversionLimits {
    let largest = settings.get(&conversion::LARGEST);
    let picture = PICTURES.into_iter().find(|(name, _)| *name == largest);
    ConversionLimits {
        convert: settings.get(&conversion::CONVERT),
        at_once: settings.get(&conversion::AT_ONCE),
        largest: picture.map_or(Quality::P2160, |(_, picture)| picture),
    }
}

/// The settings that say the same as these limits.
pub fn conversion_changes(limits: &ConversionLimits) -> Vec<Change> {
    let picture = PICTURES.into_iter().find(|(_, p)| *p == limits.largest);
    let at_once = match limits.at_once {
        Some(films) => Value::Number(films.into()),
        None => Value::Text(AUTOMATIC.into()),
    };
    [
        (
            conversion::CONVERT.name(),
            Some(Value::Switch(limits.convert)),
        ),
        (conversion::AT_ONCE.name(), Some(at_once)),
        (
            conversion::LARGEST.name(),
            picture.map(|(name, _)| Value::Text(name.into())),
        ),
    ]
    .into_iter()
    .map(|(key, value)| Change {
        key: key.into(),
        value,
    })
    .collect()
}

/// The model that was chosen for searches by description.
pub fn discovery_model(settings: &Settings) -> Option<DiscoveryModelOverride> {
    Some(DiscoveryModelOverride {
        model: settings.get(&discovery::MODEL)?,
        provider: settings.get(&discovery::PROVIDER)?,
    })
}

/// What counts while a setting is empty, for those of which only the running
/// server knows it.
pub fn unfilled(state: &AppState) -> Vec<(&'static str, String)> {
    let config = state.config();
    let path = |path: &Path| path.display().to_string();
    let backups = state.settings_store().home().join("backups");
    let mut all = vec![
        (folders::CACHE.name(), path(config.cache_root())),
        (folders::IMAGES.name(), path(config.image_cache_dir())),
        (
            folders::CONVERTED.name(),
            path(config.transcode_cache_dir()),
        ),
        (backup::FOLDER.name(), path(&backups)),
    ];
    if let Ok(models) = IntelligenceRunManager::discovery_environment_models() {
        let models = [models.planning, models.selection, models.research];
        let named = |name: fn(&DiscoveryModelOverride) -> &str| {
            let mut names: Vec<_> = models.iter().map(name).collect();
            names.dedup();
            names.join(", ")
        };
        all.push((discovery::MODEL.name(), named(|one| &one.model)));
        all.push((discovery::PROVIDER.name(), named(|one| &one.provider)));
    }
    // What was chosen at the last start is in use until the next one.
    let empty = |settings: &Settings, key: &str| {
        let setting = catalog::find(key);
        setting.is_some_and(|one| settings.value(one) == Value::from(""))
    };
    let now = state.settings();
    all.retain(|(key, _)| empty(&now, key) && empty(&config.settings, key));
    all
}

/// The folder that is in use until the next start in the place of a chosen one
/// that did not work.
pub fn instead(state: &AppState, key: &str) -> Option<Value> {
    let config = state.config();
    let all = [&folders::CACHE, &folders::IMAGES, &folders::CONVERTED];
    let folder = all.into_iter().find(|one| one.name() == key)?;
    let chosen = config.settings.get(folder)?;
    let used = config.cache.instead_of(&chosen)?;
    Some(Value::Text(used.display().to_string()))
}

/// The settings that choose this model, or none.
pub fn discovery_changes(
    wanted: Option<&DiscoveryModelOverride>,
) -> Vec<Change> {
    let text = |text: Option<&String>| text.cloned().map(Value::Text);
    [
        (&discovery::MODEL, text(wanted.map(|one| &one.model))),
        (&discovery::PROVIDER, text(wanted.map(|one| &one.provider))),
    ]
    .into_iter()
    .map(|(key, value)| Change {
        key: key.name().into(),
        value,
    })
    .collect()
}

/// The same repositories, with the rules for signing in from the settings.
pub fn with_sign_in_rules(
    repositories: &AppUnitOfWork,
    store: &Arc<Store>,
) -> Arc<AppUnitOfWork> {
    let mut repositories = repositories.clone();
    repositories.security_settings =
        Arc::new(sign_in::SignInRules(Arc::clone(store)));
    Arc::new(repositories)
}

/// Makes changes for someone and puts them to work.
pub async fn change(
    state: &AppState,
    seen: Option<u64>,
    changes: &[Change],
    by: &User,
    author: &server_changes::Author,
) -> AppResult<Result<Checked, ChangeError>> {
    let by = Author {
        id: Some(by.id),
        name: by.display_name.clone(),
    };
    let wanted = changes.to_vec();
    let make = move |store: &Store| store.change(seen, &wanted, &by);
    let said = ("settings.update", "Changed settings");
    recorded(state, author, said, changes, make).await
}

/// Takes back changes for someone and puts the earlier values to work.
pub async fn undo(
    state: &AppState,
    id: u64,
    by: &User,
    author: &server_changes::Author,
) -> AppResult<Result<Checked, ChangeError>> {
    let by = Author {
        id: Some(by.id),
        name: by.display_name.clone(),
    };
    let make = move |store: &Store| store.undo(id, &by);
    let steps = past(state, None)
        .await
        .into_iter()
        .filter(|entry| entry.id == id)
        .flat_map(|one| one.steps);
    let back = steps.map(|step| Change {
        key: step.key,
        value: step.from,
    });
    let back = back.collect::<Vec<_>>();
    let said = ("settings.undo", "Took back settings");
    recorded(state, author, said, &back, make).await
}

/// What was changed, the latest first, for one setting or for all.
pub async fn past(state: &AppState, key: Option<String>) -> Vec<Entry> {
    let store = Arc::clone(state.settings_store());
    let entries = spawn_blocking(move || store.history(key.as_deref()));
    entries.await.unwrap_or_default()
}

async fn recorded(
    state: &AppState,
    author: &server_changes::Author,
    (action, words): (&'static str, &str),
    wanted: &[Change],
    make: impl Fn(&Store) -> Result<Checked, ChangeError> + Send + Sync + 'static,
) -> AppResult<Result<Checked, ChangeError>> {
    // Whoever has no account is a program with a key. An easier password would
    // still let somebody in after the key was revoked.
    let about_people = |one: &Change| {
        one.key.split('.').next() == Some(catalog::sign_in::SECTION.id)
    };
    if author.account.is_none() && wanted.iter().any(about_people) {
        return Err(AppError::forbidden(
            "No key may change how people sign in. Sign in with an account",
        ));
    }
    let _alone = ALONE.lock().await;
    let (store, make) = (state.settings_store(), Arc::new(make));
    let mut again = 0..AGAIN;
    loop {
        take_edits(state).await;
        let before = store.settings();
        // Where this fails, `make` fails as well and says why.
        let after = check(&before, wanted).map(|checked| checked.settings);
        let changes =
            after.map(|after| describe(action, words, &before, &after));
        let changes = changes.into_iter().flatten();
        let made = author::recorded(state, author, changes, async {
            let (store, make) = (Arc::clone(store), Arc::clone(&make));
            let home = store.home().to_owned();
            let made = spawn_blocking(move || make(&store)).await;
            let made = made.unwrap_or_else(|error| {
                let source = io::Error::other(error);
                Err(ChangeError::Files { path: home, source })
            });
            made.inspect(|checked| apply(state, &checked.changed))
        });
        let made = made.await?;
        let is_edited = matches!(made, Err(ChangeError::Edited));
        if !is_edited || again.next().is_none() {
            return Ok(made);
        }
    }
}

/// Puts every setting to work that is not read anywhere else at start.
pub fn start(state: &AppState) {
    apply(state, &catalog::settings().collect::<Vec<_>>());
}

/// Makes the parts of the server that can do so use the new values. The
/// others read them at the next start.
pub fn apply(state: &AppState, changed: &[&'static Setting]) {
    let section = |setting: &&Setting| setting.key.split('.').next();
    let sections: BTreeSet<_> = changed.iter().filter_map(section).collect();
    let settings = state.settings();
    // New keys must not get into the log, whatever else happens with them.
    log::learn(&settings);
    if sections.contains(metadata::SECTION.id) {
        state.metadata_provider().choose(metadata_choice(&settings));
    }
    if sections.contains(catalog::log::SECTION.id) {
        log::choose(&settings);
    }
    if sections.contains(discovery::SECTION.id)
        && !QwenDiscovery::configured()
        && let Some(runtime) = state.discovery_runtime()
    {
        let chosen = discovery_model(&settings);
        match runtime.prepare_discovery_model_settings(chosen.as_ref()) {
            Ok(prepared) => runtime.apply_discovery_model_settings(prepared),
            Err(error) => warn!(%error, "the chosen model cannot be used"),
        }
    }
    if sections.contains(catalog::experimental::SECTION.id)
        && !settings.get(&catalog::experimental::STORY)
    {
        // Cancel preparation and expire temporary links, leaving saved edits
        // and each viewer's choice intact.
        state.playbacks().stories.clear();
    }
    if sections.contains(history::SECTION.id) {
        state.playbacks().record(settings.get(&history::RECORD));
    }
    if sections.contains(conversion::SECTION.id) {
        state.playbacks().limit(conversion_limits(&settings));
    }
    // What was missing may be there now.
    state.needs().soon();
}

/// Puts to work what someone wrote into the files by hand.
async fn take_edits(state: &AppState) {
    let store = state.settings_store();
    let before = store.settings();
    let files = Arc::clone(store);
    // A disk that does not answer must not hold up anything else.
    let changed = spawn_blocking(move || files.refresh()).await;
    let changed = changed.unwrap_or_default();
    if changed.is_empty() {
        return;
    }
    let keys: Vec<_> = changed.iter().map(|one| one.key).collect();
    info!(settings = keys.join(", "), "the settings file was edited");
    apply(state, &changed);
    // Nobody knows who it was, and nobody waits for an answer. The log has it
    // when this fails.
    let author = server_changes::Author::default();
    let (action, words) = ("settings.update", "Edited settings by hand");
    let postgres = state.postgres();
    for change in describe(action, words, &before, &store.settings()) {
        let _ = author.record(postgres.pool(), change).await;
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
        let alone = ALONE.lock().await;
        take_edits(&state).await;
        drop(alone);
        let problems = state.settings_store().problems();
        if problems != known {
            for problem in problems.iter().filter(|one| !known.contains(one)) {
                warn!("{}: {}", problem.place, problem.message);
            }
            known = problems;
        }
    }
}
