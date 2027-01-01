//! Takes titles from origins into the library, and out again.
//!
//! One title at a time goes the same way as a file that a scan has found. So
//! it gets the same artwork and the same place in every list, and a scan of
//! this server's own folders never waits for more than one of them.

use super::{GetError, Origins, lock};
use crate::infra::app_state::AppState;
use ferrex_core::{
    database::repositories::origins::{
        self, Kind, doubts,
        offers::{self, Which},
        rules::{self, Take, Titles},
        taken::{self, Offered},
    },
    domain::scan::{
        actors::provider::{
            TmdbMetadataActor,
            doubt::Evidence,
            evidence::{ProviderId, Said, Subject},
        },
        orchestration::dispatcher::work_after,
    },
    error::MediaError,
    types::LibraryId,
};
use ferrex_sources::{
    Provider, SourceError,
    offer::{Claims, SectionOf},
};
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

/// Titles that are looked up together before the next look at what is wanted.
const PAGE: i64 = 50;
/// Unclear titles that somebody looks at more closely in one round. Each takes
/// a request to the origin and some to TMDB.
const CLOSER: i64 = 60;

/// What came of one round.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Taken {
    /// Files that are new in the library.
    pub added: u64,
    /// Files that have left it.
    pub left: u64,
    /// Titles that somebody has to look at.
    pub doubtful: u64,
    /// Titles that did not work out and are tried again next time.
    pub failed: u64,
    /// Files that went to where this server has the title itself by now.
    pub joined: u64,
    /// Unclear titles that a closer look has settled. The next round takes
    /// them in.
    pub settled: u64,
}

/// Why a round ended early.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Get(#[from] GetError),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(transparent)]
    Store(#[from] MediaError),
    #[error(transparent)]
    Outdated(#[from] Outdated),
}

/// What a round goes by no longer counts. The next one begins at once.
#[derive(Debug, thiserror::Error)]
#[error("something has changed")]
struct Outdated;

/// Takes in what is wanted of an origin and takes out what is not. Only one
/// round for each origin goes on at a time. It ends early if something changes
/// meanwhile, and the background begins the next one at once.
pub async fn round(
    state: &AppState,
    origin: Uuid,
    stop: &CancellationToken,
) -> Result<Taken, MediaError> {
    let origins = state.origins();
    let Some(turn) = Turn::begin(origins, origin) else {
        return Ok(Taken::default());
    };
    let known = origins::find(origins.pool(), origin).await?;
    let round = Round {
        origins,
        origin,
        is_friend: known.is_some_and(|known| known.kind == Kind::Peer),
        titles: state.scan_control().orchestrator().actors().titles(),
        state,
    };
    let mut all = Taken {
        left: taken::leave(origins.pool(), origin).await?,
        ..Taken::default()
    };
    // Without a key for TMDB nobody can say who anything is.
    if state.metadata_provider().is_configured() {
        tokio::select! {
            biased;
            () = stop.cancelled() => {}
            done = round.take(&mut all) => match done {
                Ok(()) | Err(Failure::Outdated(_)) => {}
                Err(Failure::Store(error)) => return Err(error),
                Err(Failure::Source(error)) => {
                    origins.note(origin, Err(&error)).await?;
                }
                Err(Failure::Get(error)) => {
                    info!(%origin, %error, "no titles are taken in now");
                }
            },
        }
    }
    if all != Taken::default() {
        info!(%origin, ?all, "took titles from a source");
    }
    drop(turn);
    if all.settled > 0 {
        origins.0.changed.notify_one();
    }
    Ok(all)
}

/// What is known about a title that nobody can be sure about, after a closer
/// look at it. Nothing is, if that has settled it or nobody answers.
pub async fn look_at(state: &AppState, offer: &Offered) -> Option<Evidence> {
    let titles = state.scan_control().orchestrator().actors().titles();
    match closer(state.origins(), &titles, offer).await {
        Ok(Some(evidence)) => Some(evidence),
        Ok(None) => {
            state.origins().picked(offer.origin, &[offer.id]);
            None
        }
        Err(error) => {
            info!(offer = %offer.id, %error, "nobody could look closer");
            None
        }
    }
}

/// Asks an origin about one title alone, and compares it with everything that
/// it could be. Without evidence it is settled.
async fn closer(
    origins: &Origins,
    titles: &TmdbMetadataActor,
    offer: &Offered,
) -> Result<Option<Evidence>, Failure> {
    let (of, subject) = match offer.is_series {
        true => (SectionOf::Series, Subject::Series),
        false => (SectionOf::Films, Subject::Film),
    };
    let connection = origins.get(offer.origin).await?;
    let provider = connection.provider();
    let details = provider.details(of, &offer.key).await;
    let details = about_one(provider.as_ref(), details).await?;
    let details = details.unwrap_or_default();
    let said = Said::of_names(&offer.names());
    let mut claims = numbers(&offer.claims);
    for one in numbers(&details.claims) {
        if !claims.contains(&one) {
            claims.push(one);
        }
    }
    let found = titles.look_closer(subject, &said, &claims, details);
    let pool = origins.pool();
    match found.await? {
        Ok(tmdb_id) => {
            doubts::settle(pool, offer, tmdb_id).await?;
            Ok(None)
        }
        Err(evidence) => {
            doubts::keep(pool, offer, &evidence).await?;
            Ok(Some(evidence))
        }
    }
}

/// What an origin `said` about a single title, or `None` if it has nothing to
/// say about it. An origin that breaks off there may still be fine, and then
/// the other titles have nothing to do with it.
async fn about_one<T>(
    origin: &dyn Provider,
    said: Result<T, SourceError>,
) -> Result<Option<T>, SourceError> {
    match said {
        Err(SourceError::Gone) => Ok(None),
        Err(SourceError::Unreachable | SourceError::Unexpected) => {
            origin.account().await?;
            Ok(None)
        }
        said => said.map(Some),
    }
}

/// The numbers that an origin gives for a title.
pub fn numbers(claims: &Claims) -> Vec<ProviderId> {
    let tmdb = claims.tmdb.map(ProviderId::Tmdb);
    let imdb = claims.imdb.clone().map(ProviderId::Imdb);
    tmdb.into_iter().chain(imdb).collect()
}

/// As long as somebody has this, nobody else takes in titles of the origin.
struct Turn(Origins, Uuid);

impl Turn {
    fn begin(origins: &Origins, origin: Uuid) -> Option<Self> {
        let mut taking = lock(&origins.0.taking);
        if taking.contains_key(&origin) {
            return None;
        }
        taking.insert(origin, false);
        Some(Self(origins.clone(), origin))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let origins = &self.0.0;
        // Nobody has seen to what has changed meanwhile.
        if lock(&origins.taking).remove(&self.1) == Some(true) {
            origins.changed.notify_one();
        }
    }
}

struct Round<'a> {
    origins: &'a Origins,
    origin: Uuid,
    /// A friend's server names each file by its own id, whatever it says that
    /// the file is.
    is_friend: bool,
    titles: Arc<TmdbMetadataActor>,
    state: &'a AppState,
}

impl Round<'_> {
    async fn take(&self, all: &mut Taken) -> Result<(), Failure> {
        self.take_picked(all).await?;
        self.reunite(all).await?;
        let (pool, origin) = (self.origins.pool(), self.origin);
        for which in [Which::Films, Which::Series] {
            let mut after = None;
            loop {
                let open = Titles::Open;
                let page = rules::taken(pool, origin, which, open, after, PAGE);
                let page = page.await?;
                let Some(last) = page.last() else { break };
                after = Some(last.offer);
                let ids: Vec<Uuid> = page.iter().map(|one| one.offer).collect();
                let offered = taken::offered(pool, &ids).await?;
                for take in &page {
                    self.goes_on()?;
                    let offer = offered.iter().find(|one| one.id == take.offer);
                    let Some(offer) = offer else { continue };
                    self.take_one(offer, take, all).await?;
                }
            }
        }
        self.look_closer(all).await
    }

    /// Sees to what somebody has decided about one by one. There can be
    /// thousands of other titles, and somebody waits for these. Each has its
    /// turn once, and is like all others after that.
    async fn take_picked(&self, all: &mut Taken) -> Result<(), Failure> {
        let (pool, origin) = (self.origins.pool(), self.origin);
        loop {
            self.goes_on()?;
            let picked = {
                let mut picked = lock(&self.origins.0.picked);
                picked.get_mut(&origin).and_then(VecDeque::pop_front)
            };
            let Some(picked) = picked else { return Ok(()) };
            let Some(offer) = taken::offered(pool, &[picked]).await?.pop()
            else {
                continue;
            };
            let which = match offer.is_series {
                true => Which::Series,
                false => Which::Films,
            };
            let only = Titles::Only(picked);
            let take = rules::taken(pool, origin, which, only, None, 1);
            if let Some(take) = take.await?.pop() {
                self.take_one(&offer, &take, all).await?;
            }
        }
    }

    /// Ends this round if something has changed since it began.
    fn goes_on(&self) -> Result<(), Outdated> {
        match lock(&self.origins.0.taking).get(&self.origin) {
            Some(true) => Err(Outdated),
            _ => Ok(()),
        }
    }

    /// Finds out more about titles that nobody can be sure about, so that
    /// people need less time to decide. For some of them that is enough.
    async fn look_closer(&self, all: &mut Taken) -> Result<(), Failure> {
        let pool = self.origins.pool();
        let rules = rules::all(pool, self.origin).await?;
        let open = doubts::open(pool, self.origin, &rules, CLOSER).await?;
        for offer in taken::offered(pool, &open).await? {
            self.goes_on()?;
            match closer(self.origins, &self.titles, &offer).await {
                Ok(Some(_)) => {}
                Ok(None) => all.settled += 1,
                Err(Failure::Store(error)) => {
                    all.failed += 1;
                    warn!(offer = %offer.id, %error, "it stays unclear");
                }
                // The origin is the matter, and not this title.
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Brings titles together that this server has in another library by now.
    /// What people watched goes along.
    async fn reunite(&self, all: &mut Taken) -> Result<(), Failure> {
        let pool = self.origins.pool();
        let astray = taken::astray(pool, self.origin).await?;
        let ids = astray.iter().flat_map(|one| [Some(one.offer), one.series]);
        let ids: Vec<Uuid> = ids.flatten().collect();
        let offered = taken::offered(pool, &ids).await?;
        let known = |id: Uuid| offered.iter().find(|one| one.id == id);
        for one in &astray {
            self.goes_on()?;
            let Some(offer) = known(one.offer) else {
                continue;
            };
            let title = one.series.map_or(Some(offer), known);
            let Some((title, tmdb_id)) =
                title.and_then(|title| Some((title, title.tmdb_id?)))
            else {
                continue;
            };
            let stored = match one.series {
                Some(_) => {
                    let library = one.library;
                    self.store_episode(title, offer, tmdb_id, library).await
                }
                None => self.store_film(offer, tmdb_id, one.library).await,
            };
            match stored {
                Ok(()) => all.joined += 1,
                Err(error) => {
                    all.failed += 1;
                    warn!(offer = %offer.id, %error, "a title stays apart");
                }
            }
        }
        Ok(())
    }

    async fn store_film(
        &self,
        offer: &Offered,
        tmdb_id: u64,
        library: LibraryId,
    ) -> Result<(), MediaError> {
        let path = self.path_for(offer, offer, tmdb_id).await?.1;
        let ready = self.titles.store_remote_film(
            library,
            &path,
            tmdb_id,
            Some(offer.metadata()),
        );
        self.announce(&ready.await?).await;
        Ok(())
    }

    async fn store_episode(
        &self,
        series: &Offered,
        episode: &Offered,
        tmdb_id: u64,
        library: LibraryId,
    ) -> Result<(), MediaError> {
        let Some(place) = episode.place else {
            return Ok(());
        };
        let (root, path) = self.path_for(series, episode, tmdb_id).await?;
        let ready = self.titles.store_remote_episode(
            library,
            &root,
            &path,
            tmdb_id,
            place,
            Some(episode.title.clone()),
            Some(episode.metadata()),
        );
        self.announce(&ready.await?).await;
        Ok(())
    }

    /// Where an offer is, and the folder of its title. A file that was there
    /// before keeps its path, and with it everything that is known about it,
    /// also if somebody was wrong about what it is. But a provider can use a
    /// key again for something else. Then nobody has watched this one yet.
    async fn path_for(
        &self,
        title: &Offered,
        offer: &Offered,
        tmdb_id: u64,
    ) -> Result<(String, String), MediaError> {
        let pool = self.origins.pool();
        let (root, new) =
            taken::path_of(self.origin, &title.title, title.year, offer);
        let Some(before) = taken::before(pool, offer.id).await? else {
            return Ok((root, new));
        };
        let is_same = before.tmdb_id == Some(tmdb_id);
        if is_same || self.is_friend || before.path == new {
            return Ok((root, before.path));
        }
        taken::release(pool, self.origin, offer.id, &new).await?;
        Ok((root, new))
    }

    /// Takes a film or a series in. An error says that the origin is the
    /// matter, and not this title.
    async fn take_one(
        &self,
        offer: &Offered,
        take: &Take,
        all: &mut Taken,
    ) -> Result<(), Failure> {
        let done = match offer.is_series {
            true => self.series(offer, take, all).await,
            false => self.film(offer, take, all).await,
        };
        if let Err(Failure::Store(error)) = done {
            all.failed += 1;
            warn!(offer = %offer.id, %error, "a title was not taken in");
            return Ok(());
        }
        done
    }

    /// Who an offer is. Nobody is asked about it twice.
    async fn who(
        &self,
        offer: &Offered,
        subject: Subject,
        all: &mut Taken,
    ) -> Result<Option<u64>, Failure> {
        if offer.tmdb_id.is_some() {
            return Ok(offer.tmdb_id);
        }
        let claims = numbers(&offer.claims);
        let said = Said::of_names(&offer.names());
        let found = self.titles.identify(subject, &said, &claims).await?;
        // What somebody has said meanwhile counts from the next round on.
        if !taken::settle(self.origins.pool(), offer, found).await? {
            return Ok(None);
        }
        all.doubtful += u64::from(found.is_none());
        Ok(found)
    }

    async fn film(
        &self,
        offer: &Offered,
        take: &Take,
        all: &mut Taken,
    ) -> Result<(), Failure> {
        let Some(tmdb_id) = self.who(offer, Subject::Film, all).await? else {
            return Ok(());
        };
        let pool = self.origins.pool();
        // Two origins with the same new film must not store it twice.
        let _turn = self.origins.0.storing.lock().await;
        let library = taken::library_of(pool, false, tmdb_id).await?;
        let library = library.unwrap_or(take.library);
        self.store_film(offer, tmdb_id, library).await?;
        all.added += 1;
        Ok(())
    }

    async fn series(
        &self,
        offer: &Offered,
        take: &Take,
        all: &mut Taken,
    ) -> Result<(), Failure> {
        let Some(tmdb_id) = self.who(offer, Subject::Series, all).await? else {
            return Ok(());
        };
        let pool = self.origins.pool();
        let connection = self.origins.get(self.origin).await?;
        let provider = connection.provider();
        let said = provider.episodes(&offer.key).await;
        let mut episodes = about_one(provider.as_ref(), said).await?;
        if episodes.as_ref().is_some_and(Vec::is_empty)
            && taken::has_episodes(pool, offer.id).await?
        {
            // That is more often a fault than a decision, and what a login
            // hears that has ended.
            provider.account().await?;
            episodes = None;
        }
        let Some(episodes) = episodes else {
            // What is known stays until the next look.
            taken::read_episodes(pool, offer.id, tmdb_id).await?;
            all.failed += 1;
            warn!(offer = %offer.id, "nobody says what episodes there are");
            return Ok(());
        };
        let which = Which::EpisodesOf(offer.id);
        offers::keep(pool, self.origin, which, &episodes).await?;
        let present: HashSet<String> =
            episodes.into_iter().map(|one| one.key).collect();
        offers::withdraw(pool, self.origin, which, &present, false).await?;
        taken::renumber(pool, offer.id).await?;
        let mut turn = Some(self.origins.0.storing.lock().await);
        let library = taken::library_of(pool, true, tmdb_id).await?;
        let library = library.unwrap_or(take.library);
        let mut failed = false;
        for episode in taken::missing_episodes(pool, offer.id, tmdb_id).await? {
            let stored = self.store_episode(offer, &episode, tmdb_id, library);
            match stored.await {
                Ok(()) => {
                    all.added += 1;
                    // Others find the series where it is now.
                    turn.take();
                }
                // TMDB does not know every special. That is for good, and the
                // other episodes play without it.
                Err(MediaError::InvalidMedia(why)) => {
                    info!(offer = %episode.id, why, "an episode is left out");
                }
                Err(error) => {
                    failed = true;
                    all.failed += 1;
                    warn!(offer = %episode.id, %error,
                        "an episode was not taken in");
                }
            }
        }
        if !failed {
            taken::part(pool, offer.id, tmdb_id).await?;
            taken::read_episodes(pool, offer.id, tmdb_id).await?;
        }
        Ok(())
    }

    /// Has the rest of the server hear of a title, as after a scan.
    async fn announce(
        &self,
        ready: &ferrex_core::domain::scan::actors::metadata::MediaReadyForIndex,
    ) {
        let scans = self.state.scan_control().orchestrator();
        for work in work_after(ready) {
            if let Err(error) = scans.enqueue(work).await {
                warn!(%error, "work that follows a new title is missing");
            }
        }
    }
}
