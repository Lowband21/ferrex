//! Reading and changing the server's settings.

use crate::infra::{
    app_state::AppState,
    config::store::{ChangeError, Entry},
    errors::{AppError, AppResult},
    folders::SILENT,
    settings,
};
use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::SecondsFormat;
use ferrex_core::{
    api::types::{ApiResponse, discovery_settings::DiscoveryModelOverride},
    domain::{
        intelligence::IntelligenceProviderError, server_changes::Author,
        users::user::User,
    },
    infra::{
        intelligence::QwenDiscovery,
        media::providers::tmdb_api_provider::ProviderError,
    },
};
use ferrex_settings::{
    Applies, Settings, catalog,
    catalog::{
        backup,
        discovery::{MODEL, PROVIDER},
        folders,
        metadata::TMDB_KEY,
    },
    change::{Change, Checked, Refusal},
    wire::{
        ChangeRequest, CheckAnswer, HistoryEntry, HistoryStep, SettingsView,
    },
};
use serde::Deserialize;
use tokio::task::spawn_blocking;

/// Every setting with its value and where that comes from.
pub async fn read(
    State(state): State<AppState>,
) -> Json<ApiResponse<SettingsView>> {
    Json(ApiResponse::success(view(&state)))
}

fn view(state: &AppState) -> SettingsView {
    let store = state.settings_store();
    let mut view = SettingsView::new(
        &store.settings(),
        &state.config().settings,
        store.revision(),
        store.problems(),
        store.home().display().to_string(),
    );
    let unfilled = settings::unfilled(state);
    for one in view.sections.iter_mut().flat_map(|one| &mut one.settings) {
        let says = unfilled.iter().find(|(key, _)| *key == one.key);
        if let Some((_, says)) = says {
            one.default_says = Some(says.clone());
        }
        one.instead = settings::instead(state, &one.key);
    }
    view
}

/// What the changes would do, without making them.
pub async fn check(
    State(state): State<AppState>,
    Json(request): Json<ChangeRequest>,
) -> Json<ApiResponse<CheckAnswer>> {
    let answer = match state.settings_store().check(&request.changes) {
        Ok(checked) => match objection(&state, &request.changes).await {
            Some(refused) => refusal(vec![refused]),
            None => effects(&checked),
        },
        Err(refused) => refusal(refused),
    };
    Json(ApiResponse::success(answer))
}

/// Makes the changes, all of them or none.
pub async fn change(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Json(request): Json<ChangeRequest>,
) -> AppResult<Response> {
    if let Some(refused) = objection(&state, &request.changes).await {
        return Ok(unchanged(vec![refused]));
    }
    let ChangeRequest { revision, changes } = &request;
    let made = settings::change(&state, *revision, changes, &user, &author);
    answer(&state, made.await?)
}

/// Which setting's history is wanted.
#[derive(Debug, Deserialize)]
pub struct About {
    key: Option<String>,
}

/// What was changed, the latest first.
pub async fn history(
    State(state): State<AppState>,
    Query(about): Query<About>,
) -> Json<ApiResponse<Vec<HistoryEntry>>> {
    let entries = settings::past(&state, about.key).await;
    let entries = entries.into_iter().map(entry).collect();
    Json(ApiResponse::success(entries))
}

/// Takes back changes that were made together.
pub async fn undo(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(author): Extension<Author>,
    Path(id): Path<u64>,
) -> AppResult<Response> {
    let undone = settings::undo(&state, id, &user, &author);
    answer(&state, undone.await?)
}

fn answer(
    state: &AppState,
    result: Result<Checked, ChangeError>,
) -> AppResult<Response> {
    match result {
        Ok(_) => Ok(Json(ApiResponse::success(view(state))).into_response()),
        Err(ChangeError::Refused(refused)) => Ok(unchanged(refused)),
        Err(error) => Err(error.into()),
    }
}

impl From<ChangeError> for AppError {
    fn from(error: ChangeError) -> Self {
        let status = match &error {
            ChangeError::Outdated
            | ChangeError::Edited
            | ChangeError::NotUndone(_)
            | ChangeError::Broken(_) => StatusCode::CONFLICT,
            ChangeError::Refused(_) => StatusCode::UNPROCESSABLE_ENTITY,
            ChangeError::Files { .. } => StatusCode::INSUFFICIENT_STORAGE,
        };
        let message = match &error {
            ChangeError::Outdated => {
                "Someone else changed the settings in the meantime. Look at \
                 them again before you save."
                    .into()
            }
            ChangeError::Edited => {
                "Someone is editing the settings files right now. Try again \
                 in a moment."
                    .into()
            }
            ChangeError::Refused(refused) => {
                let said = refused.iter().map(|one| {
                    let setting = catalog::find(&one.key);
                    let title = setting.map_or(&*one.key, |one| one.title);
                    format!("{title} {}", one.message)
                });
                said.collect::<Vec<_>>().join(". ")
            }
            ChangeError::Broken(problem) => format!(
                "Correct the settings file first: {} {}",
                problem.place, problem.message
            ),
            ChangeError::Files { path, source } => format!(
                "The settings cannot be saved, because {} cannot be \
                 written: {source}",
                path.display()
            ),
            ChangeError::NotUndone(why) => {
                format!("This change cannot be undone: {why}.")
            }
        };
        Self::new(status, message)
    }
}

fn unchanged(refused: Vec<Refusal>) -> Response {
    let body = Json(ApiResponse::success(refusal(refused)));
    (StatusCode::UNPROCESSABLE_ENTITY, body).into_response()
}

fn refusal(refused: Vec<Refusal>) -> CheckAnswer {
    CheckAnswer {
        refused,
        ..CheckAnswer::default()
    }
}

fn effects(checked: &Checked) -> CheckAnswer {
    let keys = |after_restart: bool| {
        let changed = checked.changed.iter();
        let wanted = changed.filter(|setting| {
            !after_restart || setting.applies == Applies::Restart
        });
        wanted.map(|setting| setting.key.to_owned()).collect()
    };
    CheckAnswer {
        refused: Vec::new(),
        changed: keys(false),
        after_restart: keys(true),
    }
}

/// What only the outside world can object to. A TMDB key that TMDB does not
/// accept would otherwise show up as missing artwork much later, and a folder
/// that nobody can write to as missing backups. When nobody can be asked, the
/// value is believed.
async fn objection(state: &AppState, changes: &[Change]) -> Option<Refusal> {
    let refuse = |key: &str, message: &str| {
        Some(Refusal {
            key: key.into(),
            message: message.into(),
        })
    };
    let wanted = |key: &str| changes.iter().any(|one| one.key == key);
    let next = state.settings_store().check(changes).ok()?.settings;
    if let Some(refused) = unusable_folder(state, changes, &next).await {
        return Some(refused);
    }
    if wanted(TMDB_KEY.name())
        && let Some(key) = next.get(&TMDB_KEY)
        && let Err(ProviderError::InvalidApiKey) =
            state.metadata_provider().try_key(&key).await
    {
        return refuse(
            TMDB_KEY.name(),
            "is not accepted by TMDB. Copy the whole API key from your \
             account's settings there",
        );
    }
    if (wanted(MODEL.name()) || wanted(PROVIDER.name()))
        && let Some(model) = settings::discovery_model(&next)
    {
        if let Err(why) = model.validate() {
            return refuse(MODEL.name(), &format!("cannot be used. {why}"));
        }
        if !answers_searches(state, &model).await {
            return refuse(
                MODEL.name(),
                "is not offered by this company, or it lacks what a search \
                 needs: tools, structured answers and a known price",
            );
        }
    }
    None
}

/// A folder that somebody chooses for the server's own files, and in which it
/// could not keep any.
async fn unusable_folder(
    state: &AppState,
    changes: &[Change],
    next: &Settings,
) -> Option<Refusal> {
    let now = state.settings();
    let own = [
        &folders::CACHE,
        &folders::IMAGES,
        &folders::CONVERTED,
        &backup::FOLDER,
    ];
    // The way back to what counts without a choice stays open.
    for Change { key, .. } in changes.iter().filter(|one| one.value.is_some()) {
        let setting = own.into_iter().find(|one| one.name() == key);
        let values = setting.map(|one| (now.get(one), next.get(one)));
        let Some((before, Some(folder))) = values else {
            continue;
        };
        if before.as_ref() == Some(&folder) {
            continue;
        }
        let asked =
            spawn_blocking(move || ferrexctl::folders::objection(&folder));
        let Ok(Some(mut message)) = asked.await else {
            continue;
        };
        if now.declared().by == "NixOS" && message != SILENT {
            // The service may write into no other folder there.
            message += &format!(
                ". On NixOS, set services.ferrex.settings.{key} to it, so \
                 that the server may write there"
            );
        }
        return Some(Refusal {
            key: key.clone(),
            message,
        });
    }
    None
}

/// Asks the provider whether it offers the model with all that a search
/// needs. The question costs nothing.
async fn answers_searches(
    state: &AppState,
    model: &DiscoveryModelOverride,
) -> bool {
    use IntelligenceProviderError::{
        InvalidRequest, ModelUnavailable, ProviderRejectedOptions,
    };
    let Some(runtime) = state.discovery_runtime() else {
        return true;
    };
    if QwenDiscovery::configured() {
        return true;
    }
    let answer = match runtime.prepare_discovery_model_settings(Some(model)) {
        Ok(prepared) => prepared.validate().await,
        Err(error) => Err(error),
    };
    !matches!(
        answer,
        Err(InvalidRequest { .. }
            | ModelUnavailable { .. }
            | ProviderRejectedOptions { .. })
    )
}

fn entry(entry: Entry) -> HistoryEntry {
    HistoryEntry {
        id: entry.id,
        at: entry.at.to_rfc3339_opts(SecondsFormat::Secs, true),
        by: entry.by.name,
        steps: entry
            .steps
            .into_iter()
            .map(|step| HistoryStep {
                title: catalog::find(&step.key).map(|one| one.title.into()),
                key: step.key,
                from: step.from,
                to: step.to,
                secret: step.secret,
            })
            .collect(),
    }
}
