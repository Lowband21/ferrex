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

mod musicbrainz;
#[cfg(target_os = "linux")]
mod sequences;
mod shoko;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profiles {
    #[serde(default)]
    shoko: Option<shoko::Profile>,
    #[serde(default)]
    musicbrainz: Option<musicbrainz::Profile>,
}

enum Service {
    Shoko(shoko::Profile),
    MusicBrainz(musicbrainz::Profile),
}

impl Service {
    fn configured(state: &AppState, library: Uuid) -> Option<Self> {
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
        match (shoko, music) {
            (Some(provider), None) => Some(Self::Shoko(provider)),
            (None, Some(provider)) => Some(Self::MusicBrainz(provider)),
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
        let Ok(client) = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(4))
            .build()
        else {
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
                        if item.family == LibraryFamily::MixedVideo =>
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
    let provider = Service::configured(state, request.library);
    let mut matches = vec![];
    let mut source = provider.as_ref().map(Service::source);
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
    Ok(page)
}
