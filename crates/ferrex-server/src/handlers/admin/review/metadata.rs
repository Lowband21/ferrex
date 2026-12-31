//! Explicit, operator-configured lookups. A proposal is revalidated as
//! ordinary local edits, without making a second request during Apply.
use crate::infra::app_state::AppState;
use ferrex_core::{
    api::types::catalog::*,
    database::repositories::catalog::{PostgresCatalogRepository, ReviewInput},
    domain::content_access::AuthorizedCorpus,
    error::{MediaError, Result},
};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, time::Duration};
use uuid::Uuid;

mod automatic;
pub(super) mod comparison;
mod images;
mod musicbrainz;
#[cfg(target_os = "linux")]
mod sequences;
mod shoko;
mod tmdb;
pub(crate) use automatic::anime_directory;
pub(crate) use musicbrainz::{MusicBrainz, reference};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    #[serde(default)]
    shoko: Option<shoko::Profile>,
    #[serde(default)]
    tmdb: Option<tmdb::Profile>,
    #[serde(default)]
    musicbrainz: Option<musicbrainz::Profile>,
}

enum Service {
    Shoko(shoko::Profile),
    MusicBrainz(musicbrainz::Profile),
}

fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(4))
        .build()
}

impl Service {
    fn configured(state: &AppState, library: Uuid) -> (Option<Self>, bool) {
        Self::profiles(state, library).unwrap_or_default()
    }

    fn profiles(
        state: &AppState,
        library: Uuid,
    ) -> Option<(Option<Self>, bool)> {
        let raw = state
            .config()
            .settings
            .get(&ferrex_settings::catalog::experimental::REVIEW_SOURCES)?;
        if raw.len() > 64 * 1024 {
            return None;
        }
        let config: Profiles = serde_json::from_str(&raw).ok()?;
        let features = crate::infra::config::catalog_features(state.config());
        let shoko = config
            .shoko
            .filter(|p| features.anime && p.enabled(library));
        let music = config
            .musicbrainz
            .filter(|p| features.music && p.enabled(library));
        let tmdb = features.anime
            && config.tmdb.is_some_and(|p| p.enabled(library))
            && state.discovery_tmdb().is_some();
        match (shoko, music) {
            (Some(provider), None) => Some((Some(Self::Shoko(provider)), tmdb)),
            (None, Some(provider)) if !tmdb => {
                Some((Some(Self::MusicBrainz(provider)), false))
            }
            (None, None) => Some((None, tmdb)),
            _ => None,
        }
    }

    fn source(&self) -> LookupSource {
        match self {
            Self::Shoko(_) => LookupSource::Shoko,
            Self::MusicBrainz(_) => LookupSource::MusicBrainz,
        }
    }

    async fn lookup(
        &self,
        library: Uuid,
        inputs: &[ReviewInput],
    ) -> Vec<SuggestedCorrection> {
        let build = match self {
            Self::MusicBrainz(_) => musicbrainz::music_client,
            Self::Shoko(_) => client,
        };
        let Ok(client) = build() else {
            return vec![];
        };
        let mut results = vec![];
        let mut cache = HashMap::new();
        // The admin UI shows incomplete matches as unchanged. A failure
        // never turns all unmatched files into a deletion or a background job.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        for item in inputs {
            let fetch = async {
                match self {
                    Self::Shoko(p)
                        if item.family == LibraryFamily::MixedVideo
                            && item.release.is_some() =>
                    {
                        p.lookup(&client, library, item, &mut cache).await
                    }
                    Self::MusicBrainz(p)
                        if item.family == LibraryFamily::Music =>
                    {
                        p.lookup(&client, item, &mut cache).await
                    }
                    _ => None,
                }
            };
            let Ok(answer) = tokio::time::timeout_at(deadline, fetch).await
            else {
                break;
            };
            if let Some(mut fields) = answer {
                if item.pinned {
                    fields.title = None;
                }
                if fields.valid(item.family)
                    && fields != LocalCorrection::default()
                {
                    results.push(SuggestedCorrection {
                        id: item.target.id,
                        fields,
                    });
                }
            }
        }
        results
    }
}

async fn json(request: RequestBuilder, limit: usize) -> Option<Value> {
    let mut response = request
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if response.status() != reqwest::StatusCode::OK
        || response.content_length().is_some_and(|n| n > limit as u64)
    {
        return None;
    }
    let mut body = vec![];
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len().saturating_add(chunk.len()) > limit {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

fn label(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()
        && text.len() <= 256
        && !text.chars().any(char::is_control))
    .then(|| text.to_owned())
}

pub(super) async fn review(
    state: &AppState,
    repo: &PostgresCatalogRepository,
    corpus: &AuthorizedCorpus,
    mut request: ReviewLocalRequest,
) -> Result<LocalReviewPage> {
    let (provider, _) = Service::configured(state, request.library);
    let policy = lookup_choice(
        state,
        request.library,
        repo.anime_lookup(corpus, LibraryId(request.library))
            .await?,
    );
    let tmdb = policy.enabled() && state.discovery_tmdb().is_some();
    let mut matches = vec![];
    let mut choices = vec![];
    let mut issue = None;
    let mut source = match (provider.as_ref().map(Service::source), tmdb) {
        (Some(LookupSource::Shoko), true) => Some(LookupSource::ShokoAndTmdb),
        (None, true) => Some(LookupSource::Tmdb),
        (service, _) => service,
    };
    if let ReviewLocal::Revise {
        targets,
        revision,
        commit,
    } = &mut request.action
        && matches!(
            revision,
            LocalRevision::CheckTmdb { .. } | LocalRevision::BrowseTmdb { .. }
        )
    {
        let service = state
            .discovery_tmdb()
            .filter(|_| tmdb && !*commit)
            .ok_or_else(|| {
                MediaError::InvalidMedia("Metadata lookup unavailable".into())
            })?;
        let sources =
            repo.review_inputs(corpus, request.library, targets).await?;
        let limit = Duration::from_secs(15);
        match revision {
            LocalRevision::BrowseTmdb { query } => {
                match tokio::time::timeout(
                    limit,
                    tmdb::choices(&service, &sources, query),
                )
                .await
                {
                    Ok(Ok(hits)) => choices = hits,
                    Ok(Err(reason)) => issue = Some(reason),
                    Err(_) => issue = Some(TmdbIssue::Timeout),
                }
            }
            LocalRevision::CheckTmdb { query, group } => {
                let images = if policy.artwork() {
                    images::Pictures::new(repo)
                } else {
                    None
                };
                match tokio::time::timeout(
                    limit,
                    tmdb::lookup_with_art(
                        &service,
                        &sources,
                        query,
                        group.as_deref(),
                        images
                            .as_ref()
                            .map(|p| (p, LibraryId(request.library))),
                    ),
                )
                .await
                {
                    Ok(Ok(hits)) => matches = hits,
                    Ok(Err(reason)) => issue = Some(reason),
                    Err(_) => issue = Some(TmdbIssue::Timeout),
                }
            }
            _ => unreachable!(),
        }
        *revision = LocalRevision::Matched(matches.clone());
    }
    if let ReviewLocal::Revise {
        targets,
        revision,
        commit,
    } = &mut request.action
        && *revision == LocalRevision::DetectScenes
    {
        if *commit || !(3..=6).contains(&targets.len()) {
            return Err(MediaError::InvalidMedia(
                "Select three to six episodes".into(),
            ));
        }
        #[cfg(not(target_os = "linux"))]
        return Err(MediaError::InvalidMedia(
            "Local comparison unavailable".into(),
        ));
        #[cfg(target_os = "linux")]
        {
            let inputs =
                repo.review_inputs(corpus, request.library, targets).await?;
            let (status, scenes) = sequences::check(
                state,
                corpus.account_id(),
                request.library,
                inputs,
            )
            .await?;
            source = Some(status);
            matches = scenes;
            *revision = LocalRevision::Matched(matches.clone());
        }
    }
    if let ReviewLocal::Revise {
        targets,
        revision,
        commit,
    } = &mut request.action
        && *revision == LocalRevision::Lookup
    {
        let service =
            provider.as_ref().filter(|_| !*commit).ok_or_else(|| {
                MediaError::InvalidMedia("Metadata lookup unavailable".into())
            })?;
        let sources =
            repo.review_inputs(corpus, request.library, targets).await?;
        matches = service.lookup(request.library, &sources).await;
        *revision = LocalRevision::Matched(matches.clone());
    }
    let mut page = repo.review_local(corpus, &request).await?;
    page.source = source;
    page.suggestions = matches;
    page.choices = choices;
    page.tmdb_issue = issue;
    Ok(page)
}

/// Preserve the older opt-in to Review until an operator chooses a
/// library policy. No legacy setting authorizes automatic scans or images.
pub(crate) fn lookup_choice(
    state: &AppState,
    library: Uuid,
    choice: Option<AnimeLookup>,
) -> AnimeLookup {
    if !crate::infra::config::catalog_features(state.config()).anime
        || crate::infra::demo_mode::is_demo_mode(state)
    {
        return AnimeLookup::Local;
    }
    choice.unwrap_or_else(|| {
        let configured = state
            .config()
            .settings
            .get(&ferrex_settings::catalog::experimental::REVIEW_SOURCES);
        if configured
            .as_deref()
            .filter(|raw| raw.len() <= 64 * 1024)
            .and_then(|raw| serde_json::from_str::<Profiles>(raw).ok())
            .and_then(|p| p.tmdb)
            .is_some_and(|p| p.enabled(library))
        {
            AnimeLookup::Review
        } else {
            AnimeLookup::Local
        }
    })
}
