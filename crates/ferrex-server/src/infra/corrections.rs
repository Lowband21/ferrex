//! Carries out what people decide about titles.
//!
//! A film gets its title at once, and so does a series that has another one.
//! A series that nobody knew so far comes into the library with a scan of its
//! folder. A file that turns out to be a trailer leaves its film. Everything can
//! be taken back. What cannot be carried out leaves nothing behind, and whatever
//! was decided before still counts then.

use crate::infra::{
    app_state::AppState, matches::FAILURES, orchestration::ScanOrchestrator,
};
use chrono::{DateTime, Utc};
use ferrex_core::{
    database::{
        repositories::{
            match_decisions::MatchDecisions,
            match_verdicts::{
                ChosenTitle, KeptVerdict, MatchVerdicts, Place, Verdict,
            },
            media_problems::MediaProblems,
            trailers::Trailers,
        },
        repository_ports::{
            intelligence::IntelligenceRepository, library::LibraryRepository,
        },
    },
    domain::scan::{
        actors::provider::{
            TmdbMetadataActor,
            choice::{Catalog, film_of_trailer},
            decision::Decision,
            evidence::Subject,
        },
        orchestration::{
            context::SeriesRootPath,
            dispatcher::work_after,
            job::EnqueueRequest,
            problem::{FileStamp, MediaProblemLog, ProblemCode},
            series::DefaultSeriesResolver,
            work_planning::{find_unplanned, plan_another_look},
        },
        trailers::{FoundTrailer, LONGEST, is_trailer_of},
    },
    error::MediaError,
    infra::media::providers::ProviderError,
    types::MediaID,
};
use ferrex_model::MovieID;
use std::{
    collections::HashSet,
    fmt,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::Path,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use thiserror::Error;
use tokio::{
    fs,
    sync::{Mutex, MutexGuard},
    time::sleep,
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

/// A scan can store the same title at the same time. Then it takes another
/// try.
const TRIES: u32 = 3;

/// Decisions about the same title come one after the other, or else one could
/// take back what another has just stored. Titles share these locks, and two
/// that have nothing to do with each other rarely need the same one.
static TURNS: [Mutex<()>; 64] = [const { Mutex::const_new(()) }; 64];

/// Why a decision could not be carried out, in a sentence without a full stop.
#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum Refusal {
    #[error("It is not here any more")]
    Gone,
    #[error(
        "This local proposal has changed or is unavailable. Open it again before publishing."
    )]
    LocalChanged,
    #[error(
        "This release belongs to a local watch history. Review the series title and episode details first."
    )]
    LocalIdentity,
    #[error("Nobody has decided anything about it")]
    NothingSaid,
    #[error("It has no title that could be right")]
    NoTitle,
    #[error("Only a film or the folder of a series can get a title")]
    NotATitle,
    #[error("Only a file among films can be a trailer")]
    NoTrailer,
    #[error("It is a trailer, so nobody has to ignore it")]
    IsTrailer,
    #[error("TMDB has no such title")]
    UnknownTitle,
    #[error("TMDB does not answer")]
    NoAnswer,
    #[error("The file cannot be read at the moment")]
    Unreadable,
    #[error("No title fits it well enough")]
    NoBest,
    /// No scan can look at it, as before.
    #[error("{}", .0.brief())]
    Still(ProblemCode),
    #[error("This server does not know that decision")]
    Unknown,
    #[error("The server could not do it, and its log has the details")]
    Failed,
}

impl From<MediaError> for Refusal {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::Io(_) => Self::Unreadable,
            error => {
                error!(%error, "a decision about a title was not carried out");
                Self::Failed
            }
        }
    }
}

/// The right to decide about something. Everybody else waits until it is
/// dropped.
#[derive(Debug)]
pub struct Turn {
    place: Place,
    _alone: MutexGuard<'static, ()>,
}

impl Turn {
    /// What it is about.
    pub fn place(&self) -> &Place {
        &self.place
    }
}

pub struct Corrections {
    verdicts: MatchVerdicts,
    decisions: MatchDecisions,
    trailers: Trailers,
    problems: MediaProblems,
    libraries: Arc<dyn LibraryRepository>,
    intelligence: Arc<dyn IntelligenceRepository>,
    titles: Arc<TmdbMetadataActor>,
    catalog: Arc<dyn Catalog>,
    tmdb: Arc<ferrex_core::infra::media::providers::TmdbApiProvider>,
    scans: Arc<ScanOrchestrator>,
}

impl fmt::Debug for Corrections {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Corrections").finish_non_exhaustive()
    }
}

impl Corrections {
    pub fn of(state: &AppState) -> Self {
        let unit_of_work = state.unit_of_work();
        let scans = state.scan_control().orchestrator();
        let pool = state.postgres().pool().clone();
        Self {
            verdicts: MatchVerdicts::new(pool.clone()),
            decisions: MatchDecisions::new(pool.clone()),
            trailers: Trailers::new(pool.clone()),
            problems: MediaProblems::new(pool),
            libraries: unit_of_work.libraries.clone(),
            intelligence: unit_of_work.intelligence.clone(),
            titles: scans.actors().titles(),
            catalog: Arc::clone(state.metadata_provider()) as Arc<dyn Catalog>,
            tmdb: Arc::clone(state.metadata_provider()),
            scans,
        }
    }

    /// What has this name in addresses.
    pub async fn place(&self, id: Uuid) -> Result<Place, Refusal> {
        self.verdicts.place(id).await?.ok_or(Refusal::Gone)
    }

    /// Waits until nobody else decides about this, or about anything that one
    /// decision would count for together with it.
    pub async fn turn(&self, place: Place) -> Result<Turn, MediaError> {
        let mut hasher = DefaultHasher::new();
        self.verdicts.scope(&place).await?.hash(&mut hasher);
        let turn = hasher.finish() % TURNS.len() as u64;
        let _alone = TURNS[turn as usize].lock().await;
        Ok(Turn { place, _alone })
    }

    /// Gives something the title that somebody chose, and says what that is
    /// called. The same file or folder on other disks of the library gets it
    /// as well, and so do other versions of a film.
    pub async fn choose(
        &self,
        turn: &Turn,
        tmdb_id: u64,
        by: Uuid,
    ) -> Result<ChosenTitle, Refusal> {
        let subject = turn.place.subject.ok_or(Refusal::NotATitle)?;
        if self
            .decisions
            .get(turn.place.id)
            .await?
            .is_some_and(|saved| {
                saved.decision.said.local_episode_of.is_some()
                    || (saved.decision.said.local_item.is_some()
                        && saved.decision.media_id.is_some())
            })
        {
            return Err(Refusal::LocalIdentity);
        }
        let title = self.look_up(subject, tmdb_id).await?;
        let mut gone = Vec::new();
        let place = turn.place.clone();
        let done = self.replace(place, subject, &title, by, &mut gone).await;
        if let Err(why) = done {
            for said in gone.iter().rev() {
                if let Err(error) = self.say_again(said).await {
                    let path = &said.path;
                    error!(path, %error, "what counted before is not back");
                }
            }
            return Err(why);
        }
        Ok(title)
    }

    /// Takes back what somebody decided before, and adds that to `gone`, the
    /// last one first. Then it gives something its new title.
    async fn replace(
        &self,
        mut place: Place,
        subject: Subject,
        title: &ChosenTitle,
        by: Uuid,
        gone: &mut Vec<KeptVerdict>,
    ) -> Result<(), Refusal> {
        let tmdb_id = title.tmdb_id;
        let mut had_none = false;
        // A title can be below the wish to ignore the file.
        while let Some(said) = self.verdicts.about(&place).await? {
            let chosen = said.title.as_ref().map(|(_, title)| title.tmdb_id);
            if chosen == Some(tmdb_id) && is_about_title(&said) {
                return Ok(());
            }
            if said.verdict == Verdict::Choose && said.was.is_none() {
                // It had no title that could come back, so it changes once
                // more, with everything that people did in the meantime.
                let mut others = self.verdicts.counts_for(&said).await?;
                others.retain(|one| said.title_before(&one.path).is_some());
                if !others.is_empty() {
                    self.give_back(&said, &others).await?;
                }
                place = said.place();
                gone.push(said);
                had_none = true;
                break;
            }
            // Nothing of the wrong title may be left.
            let unknown = self.forget(&said).await?;
            // By its name a trailer can stay one until the title is noted, so
            // no scan may come first.
            if said.verdict != Verdict::Trailer {
                for place in &unknown {
                    self.look_at(place).await;
                }
            }
            gone.push(said);
        }
        let place = &place;
        if !had_none && self.verdicts.chosen(place).await? == Some(tmdb_id) {
            // Somebody chose it for another version of the film already.
            self.store_if_behind(place).await?;
            return Ok(());
        }
        let now = self.verdicts.title_now(place).await?;
        let is_right = now.is_some_and(|now| now.tmdb_id == tmdb_id);
        let verdict = if is_right {
            Verdict::Confirm
        } else {
            Verdict::Choose
        };
        self.note(place, subject, verdict, title, Some(by)).await?;
        let stored = if is_right {
            Ok(())
        } else {
            self.store(place, subject).await
        };
        if let Err(error) = stored {
            // Without a title before, this would take it out of the library.
            if !had_none && let Some(said) = self.verdicts.get(place.id).await?
            {
                self.take_back(&said).await?;
            }
            return Err(error.into());
        }
        self.store_others(place).await;
        Ok(())
    }

    /// Decides what somebody had decided before, under their name. If that
    /// does not give it the title at once, it gets it later.
    async fn say_again(&self, said: &KeptVerdict) -> Result<(), MediaError> {
        let place = said.place();
        if said.verdict == Verdict::Trailer {
            let film = said.title.as_ref().map(|(_, title)| title);
            return self.call_trailer(&place, film, said.by).await;
        }
        match &said.title {
            Some((subject, title)) if is_about_title(said) => {
                self.note(&place, *subject, said.verdict, title, said.by)
                    .await?;
                self.store_if_behind(&place).await?;
                self.store_others(&place).await;
                Ok(())
            }
            _ => self.pass_over(&place, said.by).await,
        }
    }

    async fn note(
        &self,
        place: &Place,
        subject: Subject,
        verdict: Verdict,
        title: &ChosenTitle,
        by: Option<Uuid>,
    ) -> Result<(), MediaError> {
        let Place {
            library_id, path, ..
        } = place;
        self.verdicts
            .choose(*library_id, subject, path, verdict, title, by)
            .await
    }

    /// Notes that the title which something has is right.
    pub async fn confirm(
        &self,
        turn: &Turn,
        by: Uuid,
    ) -> Result<ChosenTitle, Refusal> {
        let now = self.verdicts.title_now(&turn.place).await?;
        let now = now.ok_or(Refusal::NoTitle)?;
        self.choose(turn, now.tmdb_id, by).await
    }

    /// Nobody hears of it again, unless the file changes.
    pub async fn ignore(&self, turn: &Turn, by: Uuid) -> Result<(), Refusal> {
        let said = self.verdicts.about(&turn.place).await?;
        if said.is_some_and(|said| said.verdict == Verdict::Trailer) {
            return Err(Refusal::IsTrailer);
        }
        Ok(self.pass_over(&turn.place, Some(by)).await?)
    }

    async fn pass_over(
        &self,
        place: &Place,
        by: Option<Uuid>,
    ) -> Result<(), MediaError> {
        // Whatever is known about the same file on another disk stays.
        let said = self.verdicts.about(place).await?;
        let path = said.map_or_else(|| place.path.clone(), |said| said.path);
        let stamp = stamp_of(&path).await.ok();
        self.verdicts
            .ignore(place.library_id, &path, stamp, by)
            .await?;
        Ok(())
    }

    /// Keeps a film file as a trailer of the film that it was taken for, and
    /// returns that one. Without it, the file belongs to the only film in its
    /// folder, if there is one.
    pub async fn trailer(
        &self,
        turn: &Turn,
        by: Uuid,
    ) -> Result<Option<ChosenTitle>, Refusal> {
        let place = &turn.place;
        let said = self.verdicts.about(place).await?;
        if said
            .as_ref()
            .is_none_or(|said| said.verdict != Verdict::Trailer)
        {
            if place.subject != Some(Subject::Film) {
                return Err(Refusal::NoTrailer);
            }
            // Whoever says what a file is does not ignore it any more.
            let ignored = said.filter(|said| said.verdict == Verdict::Ignore);
            if let Some(ignored) = &ignored {
                self.take_back(ignored).await?;
            }
            if let Err(why) = self.call_trailer(place, None, Some(by)).await {
                if let Some(ignored) = &ignored
                    && let Err(error) = self.say_again(ignored).await
                {
                    let path = &place.path;
                    warn!(path, %error, "nobody ignores it any more");
                }
                return Err(why.into());
            }
        }
        let said = self.verdicts.about(place).await?;
        let title = said.and_then(|said| said.title);
        Ok(title.map(|(_, title)| title))
    }

    /// Notes that somebody calls a file a trailer, and keeps it as one. If the
    /// library does not know its film, that is `film`.
    async fn call_trailer(
        &self,
        place: &Place,
        film: Option<&ChosenTitle>,
        by: Option<Uuid>,
    ) -> Result<(), MediaError> {
        let Place {
            library_id, path, ..
        } = place;
        self.verdicts
            .call_trailer(*library_id, path, film, by)
            .await?;
        let Some(said) = self.verdicts.about(place).await? else {
            return Ok(());
        };
        let film = said.title.as_ref().map(|(_, title)| title.tmdb_id);
        let kept = self.keep_trailer(place, film).await;
        if kept.is_err() {
            self.verdicts.forget(&said, &[]).await?;
        }
        kept
    }

    /// The film loses a file, and plays another one if it has any. The scan
    /// that follows finds out whether its folder has one film alone, which the
    /// trailer belongs to then.
    async fn keep_trailer(
        &self,
        place: &Place,
        film: Option<u64>,
    ) -> Result<(), MediaError> {
        let library = place.library_id;
        let (folder, _) = place.path.rsplit_once('/').unwrap_or_default();
        let trailer = FoundTrailer {
            path: place.path.clone(),
            stamp: stamp_of(&place.path).await?,
            beside: None,
            film,
        };
        let were = self.trailers.add(library, folder, &[trailer]).await?;
        for media in were {
            let model = &self.intelligence;
            let done = model.refresh_media_read_model(library, media, None);
            if let Err(error) = done.await {
                // It is a trailer nevertheless.
                let path = &place.path;
                warn!(path, %error, "searches still know it as a film");
            }
        }
        self.look_at(place).await;
        Ok(())
    }

    /// The number of the film that a short file is a trailer of, if it is one.
    async fn trailer_of(
        &self,
        file: &Decision,
    ) -> Result<Option<u64>, MediaError> {
        let path = Path::new(&file.path);
        let Some(minutes) = file.said.minutes else {
            return Ok(None);
        };
        if let Some(film) = file.choice() {
            let original = film.original_title.as_deref().unwrap_or_default();
            let names = [film.title.as_str(), original];
            let is_one = is_trailer_of(path, minutes, names, film.minutes);
            return Ok(is_one.then_some(film.tmdb_id));
        }
        if file.chosen.is_some() {
            return Ok(None);
        }
        // Nobody found a title, as its name says that it is not the film.
        let film = film_of_trailer(&*self.catalog, path).await?;
        Ok(film.and_then(|film| {
            let title = film.title;
            let names = [title.name.as_str(), title.original_name.as_str()];
            let is_one = is_trailer_of(path, minutes, names, film.minutes);
            is_one.then_some(title.tmdb_id)
        }))
    }

    /// Keeps files as trailers that are called so and are much too short for
    /// the film that they are about. Other extras stay with their film, but it
    /// plays the whole film if the library has that. What is in `others` is no
    /// trailer or could not become one, and is left alone until there is a new
    /// decision about it. Says how much there was to do.
    pub async fn sort_out_trailers(
        &self,
        others: &mut HashSet<(Uuid, DateTime<Utc>)>,
    ) -> Result<u64, MediaError> {
        let (mut done, mut failures) = (0, 0);
        for kept in self.decisions.short_films(LONGEST).await? {
            let (id, decision) = (kept.id, &kept.decision);
            let path = &decision.path;
            let this = (id, kept.decided_at);
            if others.contains(&this) {
                continue;
            }
            let film = match self.trailer_of(decision).await {
                Ok(Some(film)) => film,
                Ok(None) => {
                    // The catalog is not asked again and again.
                    if decision.chosen.is_none() {
                        others.insert(this);
                        failures = 0;
                    }
                    continue;
                }
                Err(error) => {
                    debug!(path, %error, "no film for a trailer yet");
                    failures += 1;
                    if failures == FAILURES {
                        return Err(error);
                    }
                    continue;
                }
            };
            let place = Place {
                id,
                library_id: decision.library_id,
                path: path.clone(),
                subject: Some(Subject::Film),
            };
            let turn = self.turn(place).await?;
            if self.decisions.get(id).await?.as_ref() != Some(&kept) {
                continue;
            }
            match self.keep_trailer(turn.place(), Some(film)).await {
                Ok(()) => {
                    info!(path, "a film turned out to be a trailer");
                    done += 1;
                }
                Err(error) => {
                    warn!(path, %error, "a trailer is still among the films");
                    others.insert(this);
                }
            }
        }
        Ok(done + self.decisions.play_whole_films().await?)
    }

    pub async fn local_metadata(
        &self,
        turn: &Turn,
        item: Uuid,
        stamp: i64,
        tmdb: Option<u64>,
        by: Uuid,
    ) -> Result<(), Refusal> {
        use ferrex_core::database::repositories::match_verdicts::attachments::Attachment;
        let id = turn.place.id;
        let local = self
            .verdicts
            .approved_title(id)
            .await?
            .filter(|local| {
                local.item == item
                    && local.stamp == stamp
                    && local.linked.is_some() != tmdb.is_some()
                    && Some(local.subject) == turn.place.subject
            })
            .ok_or(Refusal::LocalChanged)?;
        let facts = if let Some(number) = tmdb {
            if !(1..=i32::MAX as u64).contains(&number) {
                return Err(Refusal::UnknownTitle);
            }
            if !self.tmdb.is_configured() {
                return Err(Refusal::NoAnswer);
            }
            let (about, plot, date) = self
                .tmdb
                .review_entry(local.subject, number)
                .await
                .map_err(|err| match err {
                    ProviderError::NotFound => Refusal::UnknownTitle,
                    _ => Refusal::NoAnswer,
                })?;
            Some(
                Attachment::new(number, about, plot, date)
                    .ok_or(Refusal::NoAnswer)?,
            )
        } else {
            None
        };
        if !self.verdicts.attach(id, stamp, by, facts.as_ref()).await? {
            return Err(Refusal::LocalChanged);
        }
        Ok(())
    }

    /// Takes back the last thing that somebody decided about it.
    pub async fn undo(&self, turn: &Turn) -> Result<KeptVerdict, Refusal> {
        let said = self.verdicts.about(&turn.place).await?;
        let said = said.ok_or(Refusal::NothingSaid)?;
        if said.verdict == Verdict::Local
            && self
                .verdicts
                .approved_title(said.id)
                .await?
                .is_some_and(|v| v.linked.is_some())
        {
            return Err(Refusal::LocalIdentity);
        }
        self.take_back(&said).await?;
        Ok(said)
    }

    /// The verdict is durable even if the worker is restarting. The scan
    /// rechecks the source and proposal before writing any visible title.
    pub async fn publish_local(
        &self,
        turn: &Turn,
        version: i64,
        by: Uuid,
    ) -> Result<(), Refusal> {
        let place = turn.place();
        if !self.verdicts.approve_local(place.id, version, by).await? {
            return Err(Refusal::LocalChanged);
        }
        self.verdicts.look_again(place).await?;
        self.look_at(place).await;
        Ok(())
    }

    /// Has a scan look at it once more.
    pub async fn look_again(&self, place: &Place) -> Result<(), Refusal> {
        self.verdicts.look_again(place).await?;
        match self.scan(place).await {
            Err(MediaError::InvalidMedia(_) | MediaError::NotFound(_)) => {
                self.look_without_a_scan(place).await
            }
            looked => Ok(looked?),
        }
    }

    /// No scan looks at some places, such as a season beside the series. All
    /// there is to find out then is whether somebody has moved it.
    async fn look_without_a_scan(&self, place: &Place) -> Result<(), Refusal> {
        let id = place.library_id;
        let library = self.libraries.get_library_reference(id.to_uuid());
        let filters = self.scans.file_filters();
        let unplanned = find_unplanned(&library.await?, filters).await?;
        let path = &place.path;
        if let Some(still) = unplanned.iter().find(|one| one.path == *path) {
            return Err(Refusal::Still(still.code));
        }
        self.problems.forget_paths(id, vec![path.clone()]).await?;
        Ok(())
    }

    /// Stores the titles that somebody chose where the library has others,
    /// completes what somebody was taking back when the server stopped, and
    /// says how much there was. What `failed` before is left alone.
    pub async fn catch_up(
        &self,
        failed: &mut HashSet<Uuid>,
    ) -> Result<u64, MediaError> {
        let mut done = 0;
        for said in self.verdicts.half_undone().await? {
            if failed.contains(&said.id) {
                continue;
            }
            // Somebody can be at it right now.
            let _turn = self.turn(said.place()).await?;
            let now = self.verdicts.get(said.id).await?;
            let Some(said) = now.filter(KeptVerdict::goes_back) else {
                continue;
            };
            match self.take_back(&said).await {
                Ok(()) => {
                    info!(path = %said.path, "took a decision back");
                    done += 1;
                }
                Err(error) => {
                    warn!(path = %said.path, %error, "a decision still counts");
                    failed.insert(said.id);
                }
            }
        }
        for place in self.verdicts.behind().await? {
            let Some(subject) = place.subject else {
                continue;
            };
            if failed.contains(&place.id) {
                continue;
            }
            let turn = self.turn(place).await?;
            let place = turn.place();
            if !self.verdicts.is_behind(place).await? {
                continue;
            }
            let path = &place.path;
            match self.store(place, subject).await {
                Ok(()) => {
                    info!(path, "stored the title that was chosen");
                    done += 1;
                }
                Err(error) => {
                    warn!(path, %error, "a chosen title was not stored");
                    failed.insert(place.id);
                }
            }
        }
        Ok(done)
    }

    async fn look_up(
        &self,
        subject: Subject,
        tmdb_id: u64,
    ) -> Result<ChosenTitle, Refusal> {
        match self.catalog.about(subject, tmdb_id).await {
            Ok(about) => Ok(ChosenTitle {
                tmdb_id,
                name: about.title.name,
                year: about.title.year,
            }),
            Err(ProviderError::NotFound) => Err(Refusal::UnknownTitle),
            Err(error) => {
                warn!(tmdb_id, %error, "a chosen title was not looked up");
                Err(Refusal::NoAnswer)
            }
        }
    }

    async fn take_back(&self, said: &KeptVerdict) -> Result<(), Refusal> {
        for place in self.forget(said).await? {
            self.look_at(&place).await;
        }
        Ok(())
    }

    /// Forgets a decision and what came of it. Without a memory of what was
    /// there, a scan has to find out what these are.
    async fn forget(&self, said: &KeptVerdict) -> Result<Vec<Place>, Refusal> {
        let all = self.verdicts.counts_for(said).await?;
        if is_about_title(said) {
            self.give_back(said, &all).await?;
        }
        Ok(self.verdicts.forget(said, &all).await?)
    }

    /// These get back the title that they had before a decision. If that does
    /// not work out for one of them, it still counts for all.
    async fn give_back(
        &self,
        said: &KeptVerdict,
        places: &[Place],
    ) -> Result<(), MediaError> {
        self.verdicts.go_back(said, places).await?;
        for place in places {
            if let Err(error) = self.store_if_behind(place).await {
                self.verdicts.stay(said.id).await?;
                for place in places {
                    self.look_at(place).await;
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// Goes on with everything else that the decision about something counts
    /// for.
    async fn store_others(&self, place: &Place) {
        if let Err(error) = self.try_others(place).await {
            let path = &place.path;
            warn!(path, %error, "the title is stored elsewhere later");
        }
    }

    async fn try_others(&self, place: &Place) -> Result<(), MediaError> {
        let Some(said) = self.verdicts.about(place).await? else {
            return Ok(());
        };
        let others = self.verdicts.counts_for(&said).await?;
        for other in others.iter().filter(|other| other.path != said.path) {
            if other.subject == Some(Subject::Film) {
                // That also writes down why it has this title.
                self.scan(other).await?;
            } else {
                self.store_if_behind(other).await?;
            }
        }
        Ok(())
    }

    async fn store_if_behind(&self, place: &Place) -> Result<(), MediaError> {
        match place.subject {
            Some(subject) if self.verdicts.is_behind(place).await? => {
                self.store(place, subject).await
            }
            _ => Ok(()),
        }
    }

    /// Stores what has another title now.
    async fn store(
        &self,
        place: &Place,
        subject: Subject,
    ) -> Result<(), MediaError> {
        let mut tries = 0;
        loop {
            tries += 1;
            match self.try_to_store(place, subject).await {
                Err(MediaError::Internal(why)) if tries < TRIES => {
                    warn!(path = %place.path, why, "trying again");
                    sleep(Duration::from_millis(200)).await;
                }
                done => return done,
            }
        }
    }

    async fn try_to_store(
        &self,
        place: &Place,
        subject: Subject,
    ) -> Result<(), MediaError> {
        let library = place.library_id;
        let known = self.libraries.get_library_reference(library.to_uuid());
        let known = known.await?;
        let before = self.verdicts.title_now(place).await?;
        match (subject, before) {
            (Subject::Film, before) => {
                let ready = self.titles.store_film(&known, &place.path).await?;
                self.enqueue(work_after(&ready)).await;
                self.verdicts.solve(place).await?;
                let old = before.map(|was| MediaID::Movie(MovieID(was.id)));
                if let Some(old) = old.filter(|old| *old != ready.media_id) {
                    self.intelligence
                        .invalidate_media_catalog_change(
                            library,
                            old,
                            "its files have another title",
                        )
                        .await?;
                }
            }
            (Subject::Series, Some(_)) => {
                let root = SeriesRootPath::try_new(&place.path)?;
                let name = Path::new(&place.path).file_name();
                let name = name.unwrap_or_default().to_string_lossy();
                let hint =
                    DefaultSeriesResolver::derive_hint_from_folder(&name);
                let ready =
                    self.titles.retitle_series(library, &root, &hint).await?;
                self.enqueue(work_after(&ready)).await;
                self.scan(place).await?;
            }
            (Subject::Series, None) => self.scan(place).await?,
        }
        Ok(())
    }

    async fn scan(&self, place: &Place) -> Result<(), MediaError> {
        let id = place.library_id.to_uuid();
        let library = self.libraries.get_library_reference(id).await?;
        let path = Path::new(&place.path);
        let look = plan_another_look(&library, path, Utc::now())?;
        self.scans.enqueue(look).await?;
        Ok(())
    }

    /// Has a scan look at something at once. Another one does so later.
    async fn look_at(&self, place: &Place) {
        if let Err(error) = self.scan(place).await {
            warn!(path = %place.path, %error, "nobody looks at it now");
        }
    }

    /// The title is stored without that as well.
    async fn enqueue(&self, work: Vec<EnqueueRequest>) {
        for one in work {
            if let Err(error) = self.scans.enqueue(one).await {
                warn!(%error, "work that follows a new title is missing");
            }
        }
    }
}

/// Whether somebody said which title it is.
fn is_about_title(said: &KeptVerdict) -> bool {
    matches!(said.verdict, Verdict::Choose | Verdict::Confirm)
}

/// How a file is now.
async fn stamp_of(path: &str) -> Result<FileStamp, MediaError> {
    let file = fs::metadata(path).await?;
    if !file.is_file() {
        return Err(io::Error::from(io::ErrorKind::IsADirectory).into());
    }
    // Scans know nothing older either.
    let since = file.modified()?.duration_since(UNIX_EPOCH);
    let since = since.unwrap_or_default();
    Ok(FileStamp {
        size: file.len(),
        modified: since.as_millis() as i64,
    })
}
