//! Optional mixed-library scan adapter. A scan has no viewer permission
//! and cannot approve a release on a human's behalf. It can provide one
//! verified, independent catalog description or leave a proposal in Review.
use super::*;
use ferrex_core::{
    domain::scan::{
        actors::provider::{
            choice::Catalog,
            evidence::{About, Subject},
        },
        catalog::{AnimeDirectory, AnimePass, AnimeQuery},
    },
    infra::media::providers::{
        TmdbApiProvider, tmdb_api_provider::CatalogEpisode,
    },
};
use std::{collections::HashSet, sync::Arc};
use tokio::{sync::Mutex, time::Instant};

pub(crate) fn anime_directory(
    provider: Arc<TmdbApiProvider>,
    repo: &PostgresCatalogRepository,
) -> Arc<dyn AnimeDirectory> {
    Arc::new(Directory {
        provider,
        repo: Some(repo.clone()),
        images: images::Pictures::new(repo),
        pace: Arc::default(),
    })
}

struct Directory {
    // Only the isolated protocol tests omit the backing inventory.
    repo: Option<PostgresCatalogRepository>,
    images: Option<images::Pictures>,
    provider: Arc<TmdbApiProvider>,
    pace: Arc<Mutex<Pace>>,
}
impl std::fmt::Debug for Directory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimeDirectory").finish_non_exhaustive()
    }
}
impl AnimeDirectory for Directory {
    fn begin(
        &self,
        library: LibraryId,
        policy: AnimeLookup,
        revision: i64,
    ) -> Option<Box<dyn AnimePass>> {
        if !policy.automatic() || library.0.is_nil() {
            return None;
        }
        Some(Box::new(Pass {
            provider: self.provider.clone(),
            generation: self.provider.catalog_generation(),
            inventory: self.repo.clone().map(|repo| (repo, revision)),
            library,
            images: self
                .images
                .clone()
                .filter(|_| policy.artwork())
                .map(|p| p.scanning(revision)),
            pictures: HashMap::new(),
            pace: self.pace.clone(),
            titles: HashMap::new(),
            seasons: HashMap::new(),
        }))
    }
}

#[derive(Default)]
struct Pace {
    generation: Option<Uuid>,
    next: Option<Instant>,
    unavailable: Option<(Instant, TmdbIssue)>,
}

type QueryKey = (Subject, String, Option<u16>, Option<u64>);
type Details = (About, Option<String>, VideoDescription);
type Season = HashMap<u16, CatalogEpisode>;
type Lookup<T> = std::result::Result<T, TmdbIssue>;

struct Pass {
    inventory: Option<(PostgresCatalogRepository, i64)>,
    images: Option<images::Pictures>,
    library: LibraryId,
    pictures: HashMap<(Subject, u64), images::Pair>,
    provider: Arc<TmdbApiProvider>,
    generation: Uuid,
    pace: Arc<Mutex<Pace>>,
    titles: HashMap<QueryKey, Option<Arc<Details>>>,
    seasons: HashMap<(u64, u16), Option<Arc<Season>>>,
}

impl Pass {
    /// All simultaneous library walks share one polite lane. A rejected key,
    /// throttle or outage defers other proposals without a retry per episode.
    async fn permit(&self) -> Lookup<()> {
        let mut pace = self.pace.lock().await;
        if self.provider.catalog_generation() != self.generation
            || !self.provider.is_configured()
        {
            return Err(TmdbIssue::Credentials);
        }
        if pace.generation != Some(self.generation) {
            *pace = Pace {
                generation: Some(self.generation),
                ..Default::default()
            };
        }
        if let Some((until, reason)) = pace.unavailable
            && Instant::now() < until
        {
            return Err(reason);
        }
        if let Some(at) = pace.next {
            tokio::time::sleep_until(at).await;
        }
        if self.provider.catalog_generation() != self.generation {
            return Err(TmdbIssue::Credentials);
        }
        if let Some((repo, inventory)) = &self.inventory
            && !repo
                .provider_request_allowed(self.library, Some(*inventory), false)
                .await
                .unwrap_or(false)
        {
            return Err(TmdbIssue::Selection);
        }
        pace.next = Some(Instant::now() + Duration::from_millis(200));
        Ok(())
    }

    async fn title(
        &mut self,
        subject: Subject,
        query: &AnimeQuery,
    ) -> Lookup<Arc<Details>> {
        let name = tmdb::normalized(&query.name);
        let key = (subject, name, query.year, query.tmdb);
        if let Some(hit) = self.titles.get(&key) {
            return hit.clone().ok_or(TmdbIssue::Title);
        }
        if self.titles.len() >= 256 {
            self.titles.clear();
        }
        let id = if let Some(id) = query.tmdb {
            id
        } else {
            self.permit().await?;
            let found = self
                .provider
                .search(subject, &query.name, query.year, None)
                .await
                .map_err(tmdb::failure)?;
            let Some(id) = tmdb::exact(found, &query.name, query.year) else {
                self.titles.insert(key, None);
                return Err(TmdbIssue::Title);
            };
            id
        };
        self.permit().await?;
        let details = self
            .provider
            .review_video(subject, id)
            .await
            .map_err(tmdb::failure)?;
        if !details.0.confirms(id, &query.name, query.year) {
            self.titles.insert(key, None);
            return Err(TmdbIssue::Identity);
        }
        let details = Arc::new(details);
        self.titles.insert(key, Some(details.clone()));
        Ok(details)
    }

    async fn season(&mut self, id: u64, season: u16) -> Lookup<Arc<Season>> {
        let key = (id, season);
        if let Some(entries) = self.seasons.get(&key) {
            return entries.clone().ok_or(TmdbIssue::Order);
        }
        if self.seasons.len() >= 32 {
            self.seasons.clear();
        }
        self.permit().await?;
        let entries = self
            .provider
            .review_season(id, season)
            .await
            .map_err(tmdb::failure)?;
        let mut indexed = HashMap::new();
        let mut ids = HashSet::new();
        for episode in entries {
            if episode.id == 0
                || episode.episode_number == 0
                || episode.season_number != season
                || !ids.insert(episode.id)
                || indexed.insert(episode.episode_number, episode).is_some()
            {
                self.seasons.insert(key, None);
                return Err(TmdbIssue::Order);
            }
        }
        let indexed = Arc::new(indexed);
        self.seasons.insert(key, Some(indexed.clone()));
        Ok(indexed)
    }

    async fn resolve(&mut self, query: &AnimeQuery) -> Lookup<LocalCorrection> {
        if self.provider.catalog_generation() != self.generation
            || !self.provider.is_configured()
        {
            return Err(TmdbIssue::Credentials);
        }
        let subject = if query.episode.is_some() {
            Subject::Series
        } else {
            Subject::Film
        };
        if subject == Subject::Film
            && query.year.is_none()
            && query.tmdb.is_none()
        {
            return Err(TmdbIssue::Title);
        }
        let details = self.title(subject, query).await?;
        let title = &details.0.title;
        if query
            .other_names
            .iter()
            .any(|name| !details.0.confirms(title.tmdb_id, name, query.year))
        {
            return Err(TmdbIssue::Identity);
        }
        let season;
        let episode = if let Some(address) = query.episode {
            if address.season == 0 || address.number == 0 {
                return Err(TmdbIssue::Order);
            }
            season = self.season(title.tmdb_id, address.season).await?;
            let entry = season.get(&address.number).ok_or(TmdbIssue::Order)?;
            if address.tmdb.is_some_and(|id| id != entry.id)
                || query.episode_name.as_ref().is_some_and(|name| {
                    tmdb::normalized(&entry.name) != tmdb::normalized(name)
                })
            {
                return Err(TmdbIssue::Identity);
            }
            Some(entry)
        } else {
            None
        };
        let evidence = AnimeTags {
            episode: query.episode.map(|a| a.number.to_string()),
            ..Default::default()
        };
        let mut patch = tmdb::correction(&evidence, title, episode)
            .ok_or(TmdbIssue::Identity)?;
        let overview = if let Some(entry) = episode {
            entry.overview.as_deref()
        } else {
            details.1.as_deref()
        };
        patch.synopsis = overview.and_then(AnimeTags::synopsis_text);
        let mut description = details.2.clone();
        if let Some(images) = &self.images {
            let key = (subject, title.tmdb_id);
            if let Some(pair) = self.pictures.get(&key) {
                pair.apply(&mut description);
            } else {
                let pair = images
                    .lookup(self.library, subject == Subject::Film, title)
                    .await;
                pair.apply(&mut description);
                if self.pictures.len() >= 256 {
                    self.pictures.clear();
                }
                self.pictures.insert(key, pair);
            }
        }
        patch.catalog_details = Some(description);
        Ok(patch)
    }
}

#[async_trait::async_trait]
impl AnimePass for Pass {
    async fn identify(
        &mut self,
        query: &AnimeQuery,
    ) -> Lookup<LocalCorrection> {
        let answer =
            tokio::time::timeout(Duration::from_secs(15), self.resolve(query))
                .await
                .unwrap_or(Err(TmdbIssue::Timeout));
        if self.provider.catalog_generation() != self.generation {
            return Err(TmdbIssue::Credentials);
        }
        match answer {
            Ok(patch) => Ok(patch),
            Err(reason) => {
                let seconds = match reason {
                    TmdbIssue::Throttled | TmdbIssue::Credentials => 60,
                    TmdbIssue::Timeout | TmdbIssue::Unavailable => 30,
                    _ => return Err(reason),
                };
                let mut pace = self.pace.lock().await;
                if pace.generation == Some(self.generation)
                    && pace
                        .unavailable
                        .is_none_or(|(until, _)| until <= Instant::now())
                {
                    pace.unavailable = Some((
                        Instant::now() + Duration::from_secs(seconds),
                        reason,
                    ));
                }
                Err(reason)
            }
        }
    }
}

#[cfg(test)]
mod tests;
