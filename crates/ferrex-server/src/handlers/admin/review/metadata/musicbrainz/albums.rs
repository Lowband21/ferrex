//! MusicBrainz accepts either a verified release identifier or two literal
//! tag fields. All ranking and track comparison happens here.
use super::compare::{self, Input};
use super::transport::{self, Failure, RETRY, Reply, fetch, release_url};
use super::*;
use ferrex_core::database::repositories::catalog::music_lookup::{
    Comparison, Work,
};
use music_review::{Diagnostic, Stage, Status};
use reqwest::Url;
use serde_json::json;

mod editions;
mod pending;
use pending::Search;

const LIMIT: usize = 5;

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
        .append_pair("limit", &editions::PAGE.to_string())
        .append_pair("query", &query);
    Some(url)
}

#[async_trait::async_trait]
trait Source: Send + Sync {
    async fn get(&self, work: &Work, url: Url) -> Reply<Value>;
}

#[derive(Debug)]
pub(crate) struct MusicBrainz {
    repo: PostgresCatalogRepository,
    client: Client,
    prefer_retry: bool,
}

#[async_trait::async_trait]
impl Source for MusicBrainz {
    async fn get(&self, work: &Work, url: Url) -> Reply<Value> {
        fetch(
            &self.client,
            transport::CONTACT,
            url,
            Some((&self.repo, work)),
        )
        .await
    }
}

impl MusicBrainz {
    pub(crate) fn new(repo: PostgresCatalogRepository) -> Option<Self> {
        Some(Self {
            repo,
            client: transport::music_client().ok()?,
            prefer_retry: false,
        })
    }

    pub(crate) async fn step(&mut self) -> Result<bool> {
        if transport::cooling_down().await {
            return Ok(false);
        }
        let Some(work) = self.repo.music_job(self.prefer_retry).await? else {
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
        self.prefer_retry = !self.prefer_retry;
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
    let url = search_url(&artist, &title).ok_or(Failure::Failed(
        Status::LocalEvidence,
        None,
        None,
    ))?;
    let result = source.get(work, url).await?;
    editions::choose(&result, &title, work.members.len())
}

async fn lookup(source: &dyn Source, work: &Work) -> Reply<Comparison> {
    if work.members.is_empty() {
        return Err(Failure::Cancelled);
    }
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
    let mut stage = match input {
        Input::Release(_) => Stage::Release,
        Input::Search(..) => Stage::Search,
    };
    let searched = matches!(input, Input::Search(..));
    let mut search = if searched {
        Search::resume(work, &mut result)
    } else {
        None
    };
    let completed = result.album.candidates.len();
    let replies = async {
        let current = match &search {
            Some(checkpoint) => checkpoint,
            None => {
                let (ids, complete) = releases(source, work, input).await?;
                search.insert(Search::new(ids, complete))
            }
        };
        stage = Stage::Release;
        let mut incomplete = None;
        for &id in &current.ids {
            if result.album.candidates.iter().any(|entry| entry.id == id) {
                continue;
            }
            let answer = source.get(work, release_url(id)).await;
            let (candidate, patches) = match answer {
                Ok(value) => match compare::candidate(work, id, &value) {
                    Some(candidate) => candidate,
                    None => {
                        incomplete = Some(Failure::Failed(
                            Status::Parse,
                            Some(200),
                            None,
                        ));
                        continue;
                    }
                },
                // The endpoint may redirect an obsolete ID. Never follow a
                // supplied URL, guess a replacement or silently drop an
                // edition from the evidence. Finish the bounded set of
                // original IDs for Review. A service outage, throttle or
                // lost grant still stops the walk immediately.
                Err(
                    error @ Failure::Failed(
                        Status::Http,
                        Some(301 | 302 | 303 | 307 | 308 | 404 | 410),
                        None,
                    ),
                )
                | Err(
                    error @ Failure::Failed(
                        Status::Parse | Status::TooLarge,
                        Some(200),
                        None,
                    ),
                ) => {
                    incomplete = Some(error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            if candidate.selectable {
                result.choices[id.to_string()] = patches;
            }
            result.album.candidates.push(candidate);
        }
        incomplete.map_or(Ok(current.complete), Err)
    }
    .await;
    let mut backoff = (RETRY << work.failures.clamp(0, 11)).min(86400);
    if let Some(search) = search.filter(|_| searched) {
        result.album.candidates.sort_by_key(|candidate| {
            search.ids.iter().position(|id| *id == candidate.id)
        });
        if matches!(
            replies,
            Err(Failure::Paused(..) | Failure::Failed(_, _, Some(_)))
        ) {
            backoff = search.save(
                &mut result,
                completed,
                matches!(replies, Err(Failure::Failed(..))),
            );
        }
    }
    let album = &mut result.album;
    let complete = match replies {
        Ok(all) => all,
        Err(Failure::Cancelled) => return Err(Failure::Cancelled),
        Err(error @ Failure::Paused(_, _, seconds)) => {
            album.diagnostic = error.diagnostic(stage);
            result.retry_seconds = Some(seconds);
            album.reason =
                "MusicBrainz requests are paused. Ferrex will retry.".into();
            return Ok(result);
        }
        Err(error @ Failure::Failed(status, code, delay)) => {
            if status == Status::LocalEvidence {
                stage = Stage::Tags;
            }
            album.diagnostic = error.diagnostic(stage);
            if let Some(diagnostic) = &mut album.diagnostic {
                // Review reads the actual committed deadline from the DB.
                diagnostic.retry_at = None;
            }
            // The provider-wide pause already backs off across requests.
            // A long run of intermittent overloads must not consign this
            // album to one attempt per day or outlive its search.
            if transport::busy(status, code) {
                backoff = backoff.min(3600);
            }
            result.retry_seconds = delay.map(|after| after.max(backoff));
            if let Some(problem) = album
                .diagnostic
                .as_ref()
                .and_then(ferrex_console::review::albums::release_problem)
            {
                album.reason = problem.into();
                return Ok(result);
            }
            album.reason = match status {
                Status::LocalEvidence => "The embedded names cannot be safely searched. Check the album and artist tags.",
                Status::Dns => "The server could not resolve musicbrainz.org. Check server DNS.",
                Status::Tls => "The server could not verify MusicBrainz over TLS. Check the server clock and certificate chain.",
                Status::Connect => "The server could not connect to MusicBrainz. Check outbound HTTPS access.",
                Status::Timeout => "MusicBrainz took too long to respond. Check the server connection.",
                Status::RateLimited => "MusicBrainz asked Ferrex to slow down.",
                Status::IpLimited => "Check for other MusicBrainz clients sharing the server’s public IP address.",
                Status::AgentLimited => "MusicBrainz is limiting Ferrex requests. Check the application's provider access.",
                Status::ProviderBusy => "MusicBrainz reports that its web service is busy. Local tags are unchanged.",
                Status::SearchBusy => "MusicBrainz reports that its search service is busy. Local tags are unchanged.",
                Status::Http if code == Some(404) => "MusicBrainz did not find the requested endpoint.",
                Status::Http if delay.is_none() => "MusicBrainz rejected the request. Check provider access before retrying.",
                Status::Http => "MusicBrainz is busy or unavailable. Ferrex will retry.",
                Status::TooLarge => "The release is too large to verify safely.",
                Status::Parse => "MusicBrainz returned incomplete or unsupported data. Check the edition before choosing.",
                _ => "The MusicBrainz response was interrupted. Ferrex will retry.",
            }.into();
            return Ok(result);
        }
    };
    let mut status = Status::Uncertain;
    album.reason = if !complete {
        "Only some editions were compared. Check the available releases."
    } else if album.candidates.is_empty() {
        status = Status::NoResults;
        "No release found for the tagged album and artist."
    } else if album.candidates.len() > 1 {
        "Several editions found. Compare the discs, credits and release details."
    } else if let [only] = album.candidates.as_slice() && only.selectable && only.differences.is_empty() {
        album.chosen = Some(only.id);
        status = Status::Verified;
        "Matched every track, credit and available edition detail."
    } else {
        "The release differs from the local album. Check the track list and edition."
    }.into();
    let stage = if status == Status::NoResults {
        Stage::Search
    } else {
        Stage::Edition
    };
    album.diagnostic = Some(Diagnostic::new(stage, status));
    Ok(result)
}

#[cfg(test)]
mod tests;
