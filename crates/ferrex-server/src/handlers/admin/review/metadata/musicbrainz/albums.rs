//! MusicBrainz accepts either a verified release identifier or two literal
//! tag fields. All ranking and track comparison happens here.
use super::compare::{self, Input};
use super::*;
use ferrex_core::database::repositories::catalog::music_lookup::{
    Comparison, Work,
};
use reqwest::{StatusCode, Url};
use serde_json::json;
use std::time::SystemTime;
use tokio::time::{Instant, sleep_until};

const CONTACT: &str = "https://github.com/Lowband21/ferrex";
const LIMIT: usize = 5;
const BYTES: usize = 2 * 1024 * 1024;
const RETRY: i32 = 60;

#[derive(Debug, PartialEq)]
pub(super) enum Failure {
    Cancelled,
    Retry(i32),
    Incomplete,
}

type Reply<T> = std::result::Result<T, Failure>;

pub(super) fn release_url(id: Uuid) -> Url {
    Url::parse(&format!("https://musicbrainz.org/ws/2/release/{id}?inc=artist-credits+labels+recordings+release-groups&fmt=json"))
        .expect("fixed MusicBrainz endpoint and canonical UUID")
}

fn literal(value: &str) -> Option<String> {
    let text = value.trim();
    if text.is_empty()
        || text.len() > 256
        || text.chars().any(char::is_control)
        || text.contains(['/', '\\', '@'])
        || text.starts_with('~')
    {
        return None;
    }
    Some(text.replace('"', "\\\""))
}

fn search_url(artist: &str, title: &str) -> Option<Url> {
    let query = format!(
        "artist:\"{}\" AND release:\"{}\"",
        literal(artist)?,
        literal(title)?
    );
    let mut url = Url::parse("https://musicbrainz.org/ws/2/release/").ok()?;
    url.query_pairs_mut()
        .append_pair("fmt", "json")
        .append_pair("limit", &LIMIT.to_string())
        .append_pair("query", &query);
    Some(url)
}

fn retry_after(value: Option<&str>) -> i32 {
    value
        .and_then(|v| {
            v.parse::<u64>().ok().or_else(|| {
                let when = httpdate::parse_http_date(v).ok()?;
                Some(when.duration_since(SystemTime::now()).ok()?.as_secs() + 1)
            })
        })
        .unwrap_or(RETRY as u64)
        .clamp(RETRY as u64, 86400) as i32
}

async fn receive(request: RequestBuilder) -> Reply<Value> {
    let mut response = request
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|_| Failure::Retry(RETRY))?;
    let status = response.status();
    if status.is_server_error()
        || matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT
        )
    {
        return Err(Failure::Retry(retry_after(
            response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()),
        )));
    }
    if status != StatusCode::OK
        || response.content_length().is_some_and(|n| n > BYTES as u64)
    {
        return Err(Failure::Incomplete);
    }
    let mut body = Vec::new();
    while let Some(chunk) =
        response.chunk().await.map_err(|_| Failure::Retry(RETRY))?
    {
        if body.len().saturating_add(chunk.len()) > BYTES {
            return Err(Failure::Incomplete);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Failure::Incomplete)
}

async fn permit(
    guard: Option<(&PostgresCatalogRepository, &Work)>,
) -> Reply<tokio::sync::MutexGuard<'static, Instant>> {
    let mut next = NEXT.lock().await;
    // A long cooldown never blocks the manual Review endpoint. The
    // scheduled reader leaves the job in place until the permit is due.
    if *next > Instant::now() + Duration::from_secs(2) {
        return Err(Failure::Cancelled);
    }
    sleep_until(*next).await;
    if let Some((repo, work)) = guard
        && !repo.music_lookup_allowed(work).await.unwrap_or(false)
    {
        return Err(Failure::Cancelled);
    }
    *next = Instant::now() + Duration::from_millis(1100);
    Ok(next)
}

pub(super) async fn fetch(
    client: &Client,
    contact: &str,
    url: Url,
    guard: Option<(&PostgresCatalogRepository, &Work)>,
) -> Reply<Value> {
    let mut next = permit(guard).await?;
    let agent = format!("Ferrex/{} ({contact})", env!("CARGO_PKG_VERSION"));
    let answer = receive(client.get(url).header("User-Agent", agent)).await;
    if let Err(Failure::Retry(seconds)) = &answer {
        *next = Instant::now() + Duration::from_secs(*seconds as u64);
    }
    answer
}

#[async_trait::async_trait]
trait Source: Send + Sync {
    async fn get(&self, work: &Work, url: Url) -> Reply<Value>;
}

#[derive(Debug)]
pub(crate) struct MusicBrainz {
    repo: PostgresCatalogRepository,
    client: Client,
}

#[async_trait::async_trait]
impl Source for MusicBrainz {
    async fn get(&self, work: &Work, url: Url) -> Reply<Value> {
        fetch(&self.client, CONTACT, url, Some((&self.repo, work))).await
    }
}

impl MusicBrainz {
    pub(crate) fn new(repo: PostgresCatalogRepository) -> Option<Self> {
        Some(Self {
            repo,
            client: client().ok()?,
        })
    }

    pub(crate) async fn step(&self) -> Result<bool> {
        if *NEXT.lock().await > Instant::now() + Duration::from_secs(2) {
            return Ok(false);
        }
        let Some(work) = self.repo.next_music_lookup().await? else {
            return Ok(false);
        };
        let result = if work.cached {
            None
        } else {
            match lookup(self, &work).await {
                Ok(comparison) => Some(comparison),
                Err(_) => return Ok(false),
            }
        };
        self.repo.save_music_lookup(&work, result).await?;
        Ok(true)
    }
}

async fn releases(
    source: &dyn Source,
    work: &Work,
    input: Input,
) -> Reply<(Vec<Uuid>, bool)> {
    let (artist, title) = match input {
        Input::Release(id) => return Ok((vec![id], true)),
        Input::Search(artist, title) => (artist, title),
    };
    let url = search_url(&artist, &title).ok_or(Failure::Incomplete)?;
    let result = source.get(work, url).await?;
    let rows = result["releases"].as_array().ok_or(Failure::Incomplete)?;
    let count = result["count"].as_u64().ok_or(Failure::Incomplete)?;
    let mut ids = Vec::new();
    for row in rows.iter().take(LIMIT) {
        let id = uuid(&row["id"]).ok_or(Failure::Incomplete)?;
        if !ids.contains(&id) {
            ids.push(id)
        }
    }
    let complete = count == ids.len() as u64
        && rows.len() == ids.len()
        && result["offset"].as_u64() == Some(0);
    Ok((ids, complete))
}

async fn lookup(source: &dyn Source, work: &Work) -> Reply<Comparison> {
    let mut result = Comparison {
        album: compare::album(work),
        choices: json!({}),
        retry_seconds: None,
    };
    let input = match compare::input(work) {
        Ok(value) => value,
        Err(reason) => {
            result.album.reason = reason.into();
            return Ok(result);
        }
    };
    let mut complete = false;
    let mut failed = false;
    let replies = async {
        let (ids, all) = releases(source, work, input).await?;
        complete = all;
        for id in ids {
            match source.get(work, release_url(id)).await {
                Ok(value) => {
                    if let Some((candidate, patches)) =
                        compare::candidate(work, id, &value)
                    {
                        if candidate.selectable {
                            result.choices[id.to_string()] = patches;
                        }
                        result.album.candidates.push(candidate);
                    } else {
                        failed = true
                    }
                }
                Err(Failure::Incomplete) => failed = true,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    .await;
    match replies {
        Err(Failure::Cancelled) => return Err(Failure::Cancelled),
        Err(Failure::Retry(after)) => {
            // Persist the retry even across restarts. After repeated outages
            // leave one actionable case and resume after a longer interval.
            let backoff = (RETRY << work.failures.clamp(0, 10)).min(86400);
            result.retry_seconds = Some(after.max(backoff));
            result.album.reason =
                "MusicBrainz is unavailable. Ferrex will retry this album."
                    .into();
            return Ok(result);
        }
        Err(Failure::Incomplete) => failed = true,
        Ok(()) => {}
    }
    let album = &mut result.album;
    album.reason=if failed {
        "MusicBrainz returned an incomplete release. Check the available evidence."
    } else if !complete {
        "The search did not return every edition. Compare the available releases."
    } else if album.candidates.is_empty() {
        "No release found for the tagged album and artist."
    } else if album.candidates.len()>1 {
        "Several editions found. Compare the discs, credits and release details."
    } else if let [only]=album.candidates.as_slice() && only.selectable && only.differences.is_empty() {
        album.chosen=Some(only.id);
        "Matched every track, credit and available edition detail."
    } else {
        "The release differs from the local album. Check the track list and edition."
    }.into();
    Ok(result)
}

#[cfg(test)]
mod tests;
