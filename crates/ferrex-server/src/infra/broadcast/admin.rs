//! Administrator-only changes are staged in the operator's file. Never
//! return source or guide addresses. Keep the permission to introduce local
//! input files with the owner of the server's filesystem.
use super::{
    CaptureMode, Definition, Endpoint, File, Kind as Input, Settings,
    StoragePolicy,
};
use crate::infra::{
    app_state::AppState,
    demo_mode,
    errors::{AppError, AppResult},
};
use axum::{Extension, Json, extract::State};
use ferrex_console::broadcast::{
    Access, Change, Choice, Field, Form, Kind, Lookup, Person, Setup, Source,
};
use ferrex_core::{
    api::types::ApiResponse, domain::content_access::AuthorizedCorpus,
};
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io::Write,
    path::Path,
    sync::{LazyLock, Mutex},
};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};
use uuid::Uuid;

const MAX_BYTES: usize = 4 << 20;
static WRITER: Mutex<()> = Mutex::new(());
static GENERATION: LazyLock<RandomState> = LazyLock::new(RandomState::new);

pub(super) fn revision(text: &str) -> String {
    format!("{:016x}", GENERATION.hash_one(text))
}
fn problem() -> AppError {
    AppError::bad_request(
        "Check live-tv.toml, the recording folder and the source settings",
    )
}
fn conflict() -> AppError {
    AppError::conflict("The configuration changed. Refresh before saving.")
}
fn io(_: std::io::Error) -> AppError {
    AppError::internal("Could not read or save live-tv.toml")
}

fn load(path: &Path) -> AppResult<String> {
    match path.metadata() {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_BYTES as u64 => {
            fs::read_to_string(path).map_err(io)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        _ => Err(problem()),
    }
}

fn kind(input: &Definition) -> Kind {
    match input.kind {
        Input::M3u => Kind::Playlist,
        Input::Hdhomerun => Kind::Tuner,
        Input::Xtream => Kind::Xtream,
    }
}

fn present(input: Definition) -> Source {
    use Field::*;
    let mut form = Form::new(kind(&input), Some(input.id.clone()));
    form.values.insert(Name, input.name);
    if form.kind != Kind::Xtream {
        form.values.insert(Origins, input.origins.join(", "));
    }
    if let Some(n) = input.streams {
        form.values.insert(Streams, n.to_string());
    }
    form.values
        .insert(Share, input.share.unwrap_or(true).to_string());
    form.values
        .insert(RecordingsOnly, input.recordings_only.to_string());
    form.values
        .insert(Refresh, input.refresh_minutes.unwrap_or(360).to_string());
    form.values
        .insert(Convert, (input.mode == CaptureMode::Compatible).to_string());
    form.access = Some(Access {
        everyone: input.all_users,
        viewers: input.users.into_iter().collect(),
        recorders: input.recorders.map(|ids| ids.into_iter().collect()),
        file_into: input.file_into.into_iter().collect(),
    });
    let mut corrections = vec![];
    for (key, c) in input.channels {
        let mut item = Form::new(Kind::Correction, Some(input.id.clone()));
        item.values.insert(Channel, key);
        item.values.insert(Name, c.name.unwrap_or_default());
        item.values.insert(Number, c.number.unwrap_or_default());
        item.values.insert(GuideId, c.guide_id.unwrap_or_default());
        item.values.insert(Hide, c.hidden.to_string());
        if let Some(n) = c.order {
            item.values.insert(Order, n.to_string());
        }
        corrections.push(item);
    }
    corrections.sort_by(|a, b| a.get(Channel).cmp(b.get(Channel)));
    Source {
        form,
        guide_saved: input.guide.is_some(),
        corrections,
        stations: Default::default(),
        status: "Not active".into(),
    }
}

fn describe(text: &str) -> AppResult<Setup> {
    use Field::*;
    let (sources, policy) = if text.is_empty() {
        (
            vec![],
            StoragePolicy {
                directory: "/recordings".into(),
                ..Default::default()
            },
        )
    } else {
        // Even a file edited outside the console must pass source validation
        // before returning the allowlist. Reject a credential-bearing origin.
        Settings::parse(text).map_err(|_| problem())?;
        let f: File = toml::from_str(text).map_err(|_| problem())?;
        (f.sources.into_iter().map(present).collect(), f.storage)
    };
    let mut storage = Form::new(Kind::Storage, None);
    storage.values.extend([
        (Directory, policy.directory.to_string_lossy().into_owned()),
        (Quota, policy.quota_gib.to_string()),
        (Reserve, policy.reserve_mib.to_string()),
        (Minutes, policy.buffer_minutes.to_string()),
        (Buffer, policy.buffer_mib.to_string()),
        (Trash, policy.trash_hours.to_string()),
    ]);
    if let Some(n) = policy.keep_days {
        storage.values.insert(Age, n.to_string());
    }
    if let Some(n) = policy.keep_latest {
        storage.values.insert(Count, n.to_string());
    }
    Ok(Setup {
        revision: revision(text),
        configured: !text.is_empty(),
        restart: !text.is_empty(),
        storage,
        report: if text.is_empty(){
            "Mount a writable recording folder before adding a source."
        }else{
            "Recorder offline. Check the mount point, write permission, hard links and server log."
        }.into(),
        sources,
        people: vec![],
        accounts: vec![],
        libraries: vec![],
    })
}

fn numbers(
    table: &mut Table,
    form: &Form,
    fields: &[(Field, &str)],
) -> AppResult<()> {
    for &(field, key) in fields {
        let raw = form.get(field).trim();
        if raw.is_empty() {
            table.remove(key);
        } else {
            table[key] = value(raw.parse::<i64>().map_err(|_| problem())?);
        }
    }
    Ok(())
}

fn strings<'a>(ids: impl Iterator<Item = &'a Uuid>) -> Item {
    value(ids.map(Uuid::to_string).collect::<Array>())
}

fn source(table: &mut Table, form: &Form) -> AppResult<()> {
    use Field::*;
    let access = form.access.as_ref().ok_or_else(problem)?;
    table["name"] = value(form.get(Name).trim());
    table["all_users"] = value(access.everyone);
    table["users"] = if access.everyone {
        value(Array::new())
    } else {
        strings(access.viewers.iter())
    };
    if let Some(recorders) = &access.recorders {
        table["recorders"] = strings(recorders.iter());
    } else {
        table.remove("recorders");
    }
    if access.file_into.is_empty() {
        table.remove("file_into");
    } else {
        table["file_into"] = strings(access.file_into.iter());
    }
    table["mode"] = value(if form.on(Convert) {
        "compatible"
    } else {
        "copy"
    });
    table["share"] = value(form.on(Share));
    if form.on(RecordingsOnly) {
        table["recordings_only"] = value(true);
    } else {
        table.remove("recordings_only");
    }
    numbers(
        table,
        form,
        &[(Refresh, "refresh_minutes"), (Streams, "streams")],
    )?;
    if form.kind != Kind::Xtream {
        let origins = form
            .get(Origins)
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty());
        table["origins"] = value(origins.collect::<Array>());
    }
    for (field, name) in [(Location, "location"), (Guide, "guide")] {
        let address = form.get(field).trim();
        if !address.is_empty() {
            if address.len() > 8192 || Endpoint::parse(address).is_none() {
                return Err(problem());
            }
            table[name] = value(address);
        }
    }
    Ok(())
}

fn correction(source: &mut Table, form: &Form, remove: bool) -> AppResult<()> {
    use Field::*;
    let key = form.get(Channel).trim();
    if key.is_empty() || key.len() > 256 {
        return Err(problem());
    }
    if !source.contains_key("channels") {
        source["channels"] = Item::Table(Table::new());
    }
    let channels =
        source["channels"].as_table_like_mut().ok_or_else(problem)?;
    if remove {
        channels.remove(key).ok_or_else(conflict)?;
        return Ok(());
    }
    let mut entry = Table::new();
    for (field, name) in
        [(Name, "name"), (Number, "number"), (GuideId, "guide_id")]
    {
        let text = form.get(field).trim();
        if !text.is_empty() {
            entry[name] = value(text);
        }
    }
    entry["hidden"] = value(form.on(Hide));
    numbers(&mut entry, form, &[(Order, "order")])?;
    channels.insert(key, Item::Table(entry));
    Ok(())
}

/// Edit only the selected table. Never rebuild the file from a redacted
/// read, and never silently convert a different kind of source.
fn apply(old: &str, change: &Change) -> AppResult<String> {
    use Field::*;
    let form = &change.form;
    if revision(old) != change.revision {
        return Err(conflict());
    }
    if (!change.remove && form.problem().is_some())
        || form.values.iter().any(|(key, text)| {
            !form.kind.controls().contains(key)
                || text.len() > 8192
                || text.chars().any(char::is_control)
        })
    {
        return Err(problem());
    }
    let mut doc = old.parse::<DocumentMut>().map_err(|_| problem())?;
    if form.kind == Kind::Storage {
        if change.remove || form.source.is_some() {
            return Err(problem());
        }
        let path = Path::new(form.get(Directory));
        if !path.is_absolute() || !path.is_dir() {
            return Err(problem());
        }
        if let Some(dir) = doc
            .get("storage")
            .and_then(|t| t.get("directory"))
            .and_then(Item::as_str)
            && Path::new(dir) != path
            && Path::new(dir).join(super::FOLDER).exists()
        {
            return Err(AppError::conflict(
                "Keep the mount point for existing recordings. Replace the disk at that path on the server.",
            ));
        }
        if !doc.contains_key("storage") {
            doc["storage"] = Item::Table(Table::new());
        }
        let storage = doc["storage"].as_table_mut().ok_or_else(problem)?;
        storage["directory"] = value(form.get(Directory));
        numbers(
            storage,
            form,
            &[
                (Quota, "quota_gib"),
                (Reserve, "reserve_mib"),
                (Minutes, "buffer_minutes"),
                (Buffer, "buffer_mib"),
                (Trash, "trash_hours"),
                (Age, "keep_days"),
                (Count, "keep_latest"),
            ],
        )?;
    } else {
        if old.is_empty() {
            return Err(problem());
        }
        if doc
            .get("sources")
            .is_none_or(|i| i.as_array().is_some_and(Array::is_empty))
        {
            doc["sources"] = Item::ArrayOfTables(ArrayOfTables::new());
        }
        let sources = doc["sources"]
            .as_array_of_tables_mut()
            .ok_or_else(problem)?;
        if let Some(key) = &form.source {
            let at = sources
                .iter()
                .position(|item| {
                    item.get("id").and_then(Item::as_str) == Some(key.as_str())
                })
                .ok_or_else(conflict)?;
            let table = sources.get_mut(at).ok_or_else(conflict)?;
            if form.kind == Kind::Correction {
                correction(table, form, change.remove)?;
            } else {
                let previous: File =
                    toml::from_str(old).map_err(|_| problem())?;
                if previous.sources.get(at).map(kind) != Some(form.kind) {
                    return Err(problem());
                }
                if change.remove {
                    sources.remove(at);
                } else {
                    source(table, form)?;
                }
            }
        } else {
            if change.remove {
                return Err(problem());
            }
            let mut table = Table::new();
            let (kind, key) = match form.kind {
                Kind::Playlist => ("m3u", Uuid::new_v4().to_string()),
                Kind::Tuner => ("hdhomerun", Uuid::new_v4().to_string()),
                Kind::Xtream => (
                    "xtream",
                    Uuid::parse_str(form.get(Account))
                        .map_err(|_| problem())?
                        .to_string(),
                ),
                _ => return Err(problem()),
            };
            table["id"] = value(key);
            table["kind"] = value(kind);
            source(&mut table, form)?;
            sources.push(table);
        }
    }
    let new = doc.to_string();
    if new.len() > MAX_BYTES || Settings::parse(&new).is_err() {
        return Err(problem());
    }
    Ok(new)
}

fn edit(home: &Path, change: Option<Change>) -> AppResult<Setup> {
    let _guard = WRITER.lock().map_err(|_| problem())?;
    let path = home.join("live-tv.toml");
    let before = load(&path)?;
    let Some(change) = change else {
        return describe(&before);
    };
    if path.is_symlink() {
        return Err(AppError::conflict("This file is managed on the server"));
    }
    let text = apply(&before, &change)?;
    let setup = describe(&text)?;
    let mut temp = tempfile::NamedTempFile::new_in(home).map_err(io)?;
    temp.write_all(text.as_bytes()).map_err(io)?;
    temp.as_file().sync_all().map_err(io)?;
    if load(&path)? != before {
        return Err(conflict());
    }
    temp.persist(path).map_err(|e| io(e.error))?;
    #[cfg(unix)]
    fs::File::open(home)
        .and_then(|f| f.sync_all())
        .map_err(io)?;
    Ok(setup)
}

/// Resolve only against a configured, already loaded lineup. A search
/// cannot cause a new upstream request or return a provider credential.
pub(crate) async fn lookup(
    State(state): State<AppState>,
    Json(find): Json<Lookup>,
) -> AppResult<Json<ApiResponse<Vec<Choice>>>> {
    if demo_mode::is_demo_mode(&state) {
        return Err(AppError::forbidden(
            "Live TV is unavailable on a demo server",
        ));
    }
    if find.query.len() > 256 || find.source.len() > 80 {
        return Err(problem());
    }
    let service = state.broadcast.get().await.ok_or_else(conflict)?;
    let id = if find.account {
        Uuid::parse_str(&find.source).map_err(|_| problem())?
    } else {
        super::source_id(&find.source)
    };
    let list = service
        .lineups
        .read()
        .get(&id)
        .cloned()
        .ok_or_else(conflict)?;
    let query = find.query.trim().to_lowercase();
    let station = query
        .strip_prefix('@')
        .and_then(|s| Uuid::parse_str(s).ok());
    let now = chrono::Utc::now().timestamp();
    let choices = list
        .channels
        .iter()
        .map(|ch| &ch.station)
        .filter(|ch| {
            query.is_empty()
                || ch.number.to_lowercase().contains(&query)
                || ch.name.to_lowercase().contains(&query)
                || station == Some(ch.id)
        })
        .take(12)
        .map(|ch| Choice {
            id: ch.id,
            label: format!("{}  {}", ch.number, ch.name).trim().to_owned(),
            listed: ch.programmes.iter().any(|p| p.end > now),
        })
        .collect();
    Ok(Json(ApiResponse::success(choices)))
}

type Reply = AppResult<Json<ApiResponse<Setup>>>;
pub(crate) async fn activate(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<ferrex_console::broadcast::Activate>,
) -> Reply {
    if demo_mode::is_demo_mode(&state) {
        return Err(AppError::forbidden(
            "Live TV is unavailable on a demo server",
        ));
    }
    state.broadcast.activate(request.revision).await?;
    setup(state, corpus, None).await
}

pub(crate) async fn read(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
) -> Reply {
    setup(state, corpus, None).await
}
pub(crate) async fn save(
    State(state): State<AppState>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(change): Json<Change>,
) -> Reply {
    setup(state, corpus, Some(change)).await
}

async fn setup(
    state: AppState,
    corpus: AuthorizedCorpus,
    change: Option<Change>,
) -> Reply {
    if demo_mode::is_demo_mode(&state) {
        return Err(AppError::forbidden(
            "Live TV is unavailable on a demo server",
        ));
    }
    let home = state.settings_store().home().to_owned();
    let people = state.unit_of_work().users.get_all_users().await?;
    let all_libraries = state.unit_of_work().libraries.list_libraries().await?;
    if let Some(edit) = change
        .as_ref()
        .filter(|edit| edit.form.kind == Kind::Storage)
    {
        let folder = tokio::fs::canonicalize(edit.form.get(Field::Directory))
            .await
            .map_err(|_| problem())?
            .join(super::FOLDER);
        for path in all_libraries.iter().flat_map(|library| &library.paths) {
            let existing = tokio::fs::canonicalize(path)
                .await
                .unwrap_or_else(|_| path.clone());
            if existing.starts_with(&folder) || folder.starts_with(&existing) {
                return Err(AppError::conflict(
                    "Choose a recording folder outside every library",
                ));
            }
        }
    }
    let mut libraries = all_libraries
        .into_iter()
        .filter(|l| corpus.permits_library(l.id) && !l.paths.is_empty())
        .map(|l| Person {
            id: l.id.to_uuid(),
            name: format!("{} · {}", l.name, l.library_type),
        })
        .collect::<Vec<_>>();
    libraries.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(grants) = change
        .as_ref()
        .filter(|edit| !edit.remove)
        .and_then(|edit| edit.form.access.as_ref())
        && grants
            .file_into
            .iter()
            .any(|id| !libraries.iter().any(|l| l.id == *id))
    {
        return Err(AppError::forbidden(
            "Choose a local library you can manage",
        ));
    }
    use ferrex_core::database::repositories::origins;
    let accounts = origins::all(state.postgres().pool())
        .await?
        .into_iter()
        .filter(|account| {
            account.kind == origins::Kind::Xtream
                && account.enabled
                && account.has_login
        })
        .map(|account| Person {
            id: account.id,
            name: account.name,
        })
        .collect::<Vec<_>>();
    // An address typed into this form cannot introduce a second provider.
    // Existing entries may still be removed or switched to recordings only
    // after their account has been retired.
    if let Some(add) = change.as_ref().filter(|edit| {
        !edit.remove
            && edit.form.kind == Kind::Xtream
            && edit.form.source.is_none()
    }) {
        let id = Uuid::parse_str(add.form.get(Field::Account))
            .map_err(|_| problem())?;
        if !accounts.iter().any(|account| account.id == id) {
            return Err(AppError::conflict(
                "Choose an enabled Xtream account with a saved login in Sources",
            ));
        }
    }
    let mut reply = tokio::task::spawn_blocking(move || edit(&home, change))
        .await
        .map_err(|_| problem())??;
    reply.accounts = accounts;
    reply.libraries = libraries;
    reply.people = people
        .into_iter()
        .map(|a| Person {
            id: a.id,
            name: format!("{} (@{})", a.display_name, a.username),
        })
        .collect();
    reply.people.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(live) = state.broadcast.get().await {
        reply.restart = reply.revision != live.config.revision;
        let used =
            super::super::service::used(&live.schedule.lock().await.ledger);
        let status = live.engine.disk.status(used);
        reply.report = status.problem.unwrap_or_else(|| {
            format!(
                "{} MiB recorded · {} MiB available",
                used >> 20,
                status.available >> 20
            )
        });
        let listings = live.lineups.read().clone();
        let health = live.status.read().clone();
        for source in &mut reply.sources {
            let Some(key) = &source.form.source else {
                continue;
            };
            let id = if source.form.kind == Kind::Xtream {
                Uuid::parse_str(key).map_err(|_| problem())?
            } else {
                super::source_id(key)
            };
            if live.source(id).is_some_and(|s| s.recordings_only) {
                source.status =
                    "Recordings only · Tuning and guide updates are off".into();
            } else if let Some(list) = listings.get(&id) {
                let now = chrono::Utc::now().timestamp();
                let mut listed = 0usize;
                let keys = source
                    .corrections
                    .iter()
                    .map(|entry| {
                        let key = entry.get(Field::Channel);
                        let station = key
                            .strip_prefix('@')
                            .and_then(|s| Uuid::parse_str(s).ok())
                            .unwrap_or_else(|| {
                                Uuid::new_v5(&id, key.as_bytes())
                            });
                        (station, key)
                    })
                    .collect::<std::collections::HashMap<_, _>>();
                for ch in list.channels.iter().map(|channel| &channel.station) {
                    let active = ch.programmes.iter().any(|p| p.end > now);
                    if active {
                        listed += 1;
                    }
                    if let Some(key) = keys.get(&ch.id) {
                        source.stations.insert(
                            (*key).to_owned(),
                            Choice {
                                id: ch.id,
                                label: format!("{}  {}", ch.number, ch.name)
                                    .trim()
                                    .to_owned(),
                                listed: active,
                            },
                        );
                    }
                }
                let (limit, in_use) = if source.form.kind == Kind::Xtream {
                    match live.engine.accounts.capacity(id).await {
                        Ok(usage) => usage,
                        Err(problem) => {
                            source.status = problem.to_string();
                            continue;
                        }
                    }
                } else {
                    (Some(list.streams), live.hub.used(id))
                };
                let usage = match limit {
                    Some(n) => format!("{in_use} of {n} streams in use"),
                    None => format!("{in_use} in use · No reported limit"),
                };
                let total = list.channels.len();
                let noun = if total == 1 { "channel" } else { "channels" };
                source.status = format!(
                    "{total} {noun} · {listed} with listings · {usage}"
                );
                if let Some((_, Some(problem))) = health.get(&id) {
                    source.status.push_str(&format!(" · {problem}"));
                } else if listed == 0 && total > 0 {
                    source
                        .status
                        .push_str(" · Check the guide or use a manual timer.");
                }
                if list.skipped > 0 {
                    source.status.push_str(&format!(
                        " · {} skipped. Check addresses and allowed origins.",
                        list.skipped
                    ));
                }
            } else if let Some((_, Some(problem))) = health.get(&id) {
                source.status = problem.to_string();
            } else if live.source(id).is_some() {
                source.status = "Loading the channel list…".into();
            } else {
                source.status =
                    "Apply saved settings to start this source".into();
            }
        }
    } else if reply.configured {
        reply.report="The recorder is offline. Check the recording folder and apply your settings.".into();
    }
    Ok(Json(ApiResponse::success(reply)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Field::*;
    #[test]
    fn admin_edits_preserve_addresses_and_reject_old_revisions_and_local_inputs()
     {
        let folder = tempfile::tempdir().unwrap();
        let invalid = "[storage]\ndirectory='/dvr'\n[[sources]]\nid='one'\nname='One'\nkind='m3u'\nlocation='/guide'\nall_users=true\norigins=['https://stream.invalid/?login=private']";
        assert!(describe(invalid).is_err());
        let start = edit(folder.path(), None).unwrap();
        let mut storage = start.storage;
        storage
            .values
            .insert(Directory, folder.path().display().to_string());
        let patch = Change {
            form: storage,
            revision: start.revision,
            remove: false,
        };
        let setup = edit(folder.path(), Some(patch.clone())).unwrap();
        assert!(edit(folder.path(), Some(patch)).is_err());
        let mut form = Form::new(Kind::Playlist, None);
        form.access.as_mut().unwrap().everyone = true;
        form.values.insert(Name, "Sports".into());
        form.values.insert(Location, "/unapproved/input".into());
        let mut patch = Change {
            form,
            revision: setup.revision,
            remove: false,
        };
        assert!(edit(folder.path(), Some(patch.clone())).is_err());
        patch.form.values.insert(
            Location,
            "https://local.invalid/channels?private=test".into(),
        );
        patch
            .form
            .values
            .insert(Guide, "https://local.invalid/guide?private=test".into());
        let setup = edit(folder.path(), Some(patch)).unwrap();
        assert!(
            !serde_json::to_string(&setup)
                .unwrap()
                .contains("private=test")
        );
        let mut form = setup.sources[0].form.clone();
        form.values.insert(Streams, "2".into());
        form.values.insert(RecordingsOnly, "true".into());
        let setup = edit(
            folder.path(),
            Some(Change {
                form,
                revision: setup.revision,
                remove: false,
            }),
        )
        .unwrap();
        assert!(setup.sources[0].form.on(RecordingsOnly));
        assert!(
            Settings::load(folder.path()).unwrap().unwrap().sources[0]
                .recordings_only
        );
        let mut correction =
            Form::new(Kind::Correction, setup.sources[0].form.source.clone());
        correction.values.insert(Channel, "sports.one".into());
        correction.values.insert(GuideId, "sports-1".into());
        let setup = edit(
            folder.path(),
            Some(Change {
                form: correction,
                revision: setup.revision,
                remove: false,
            }),
        )
        .unwrap();
        assert_eq!(setup.sources[0].corrections[0].get(GuideId), "sports-1");
        assert_eq!(setup.sources[0].form.get(Streams), "2");
        let saved =
            fs::read_to_string(folder.path().join("live-tv.toml")).unwrap();
        assert_eq!(saved.matches("private=test").count(), 2);
        let setup = edit(
            folder.path(),
            Some(Change {
                form: setup.sources[0].form.clone(),
                revision: setup.revision,
                remove: true,
            }),
        )
        .unwrap();
        assert!(setup.sources.is_empty());
        assert!(
            Settings::load(folder.path())
                .unwrap()
                .unwrap()
                .sources
                .is_empty()
        );
    }
}
