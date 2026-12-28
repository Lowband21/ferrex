//! Finds out how far each title in the library can be trusted.
//!
//! A scan only compares names and years. The rest takes longer and happens
//! here: grading titles that were in the library before anybody kept why, and
//! comparing lengths and languages once a file was looked into. What stays
//! doubtful is prepared for people, with everything that tells its candidates
//! apart. No title changes here. All of it goes on after a restart, because
//! what is done is in the database.

use crate::infra::{
    app_state::AppState, corrections::Corrections, demo_mode,
    playback::inspector::Inspector,
};
use ferrex_core::{
    database::repositories::{
        match_decisions::{KeptDecision, MatchDecisions, Undecided},
        match_verdicts::MatchVerdicts,
    },
    domain::scan::{
        actors::provider::{
            choice::Catalog,
            comparison::{Pace, compare},
            decision::{Decision, MatchLog, Measured},
            evidence::{Household, Said, Subject, spoken},
        },
        orchestration::series::DefaultSeriesResolver,
    },
    error::{MediaError, Result},
    infra::media::providers::ProviderError,
    types::LibraryId,
};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fmt,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{fs, sync::Mutex, time::sleep};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// Between two looks for something to do.
const PAUSE: Duration = Duration::from_secs(30);
/// After something failed.
const AGAIN: Duration = Duration::from_secs(5 * 60);
/// How many titles to read from the database at a time.
const BATCH: i64 = 50;
/// Questions to the catalog are this far apart. It allows many more, but those
/// are for scans.
const ASK: Duration = Duration::from_millis(350);
/// So many titles are compared before new ones are looked for.
const COMPARE: i64 = 20;
/// The catalog is probably out of reach then.
pub(super) const FAILURES: u32 = 3;
/// Between two looks for trailers among the films without any news. The catalog
/// did not answer about some of them at first.
const TRAILERS: Duration = Duration::from_secs(60 * 60);

/// Goes on until the server stops.
pub async fn watch(state: AppState, stop: CancellationToken) {
    if demo_mode::is_demo_mode(&state) {
        return;
    }
    let provider = Arc::clone(state.metadata_provider());
    let grader = Grader::new(
        MatchDecisions::new(state.postgres().pool().clone()),
        Arc::clone(&provider) as Arc<dyn Catalog>,
        Arc::clone(state.inspector()),
    );
    let corrections = Corrections::of(&state);
    let verdicts = MatchVerdicts::new(state.postgres().pool().clone());
    let work = async {
        if let Err(error) = verdicts.note_titles().await {
            warn!(%error, "ignored files can lose their titles");
        }
        let (mut failed, mut no_trailers) = (HashSet::new(), HashSet::new());
        // What the last server learned about lengths did not tell it that.
        let (mut may_be_trailers, mut looked) = (true, Instant::now());
        loop {
            let stored = corrections.catch_up(&mut failed).await;
            let graded = grader.round(provider.is_configured()).await;
            may_be_trailers |=
                !matches!(graded, Ok(0)) || looked.elapsed() > TRAILERS;
            let sorted = if may_be_trailers {
                looked = Instant::now();
                corrections.sort_out_trailers(&mut no_trailers).await
            } else {
                Ok(0)
            };
            may_be_trailers = sorted.is_err();
            let done = stored
                .and_then(|stored| Ok(stored + graded?))
                .and_then(|done| Ok(done + sorted?));
            sleep(match done {
                Ok(0) => PAUSE,
                Ok(_) => Duration::from_secs(1),
                Err(error) => {
                    warn!(%error, "titles are not graded for the moment");
                    AGAIN
                }
            })
            .await;
        }
    };
    tokio::select! {
        () = stop.cancelled() => {}
        () = work => {}
    }
}

/// Grades titles, one after the other.
pub struct Grader {
    matches: MatchDecisions,
    catalog: Arc<dyn Catalog>,
    inspector: Arc<Inspector>,
    pace: Mutex<Pace>,
}

impl fmt::Debug for Grader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grader").finish_non_exhaustive()
    }
}

impl Grader {
    /// `catalog` is asked about titles that stay doubtful.
    pub fn new(
        matches: MatchDecisions,
        catalog: Arc<dyn Catalog>,
        inspector: Arc<Inspector>,
    ) -> Self {
        Self {
            matches,
            catalog,
            inspector,
            pace: Mutex::new(Pace::new(ASK)),
        }
    }

    /// Does everything that can be done now, and says how much that was. The
    /// catalog is left alone unless it may be asked.
    pub async fn round(&self, may_ask: bool) -> Result<u64> {
        let mut usual = HashMap::new();
        let mut graded = 0;
        for subject in [Subject::Film, Subject::Series] {
            graded += self.grade_known(subject).await?;
        }
        if graded > 0 {
            info!(titles = graded, "graded titles that the library had");
        }
        let mut done = graded + self.measure(&mut usual).await?;
        if may_ask {
            done += self.compare(&mut usual).await?;
        }
        Ok(done)
    }

    /// Grades what the library has and nobody kept a decision about.
    async fn grade_known(&self, subject: Subject) -> Result<u64> {
        let mut graded = 0;
        let mut after = String::new();
        loop {
            let titles = match subject {
                Subject::Film => {
                    self.matches.undecided_films(&after, BATCH).await?
                }
                Subject::Series => {
                    self.matches.undecided_series(&after, BATCH).await?
                }
            };
            let Some(last) = titles.last() else {
                return Ok(graded);
            };
            after.clone_from(&last.path);
            for title in titles {
                let started = Instant::now();
                // Without its disk, nobody knows what is beside a file.
                if matches!(fs::try_exists(&title.path).await, Ok(true)) {
                    let mut said = what_is_said(subject, &title).await;
                    said.add_hint(self.matches.hinted(&title.path).await?);
                    let Undecided {
                        library_id,
                        path,
                        media_id,
                        about,
                        ..
                    } = title;
                    let mut decision = Decision::of_known(
                        library_id, subject, path, media_id, said, &about,
                    );
                    decision.recall(&self.matches).await?;
                    self.matches.add(&decision).await?;
                    graded += 1;
                }
                // Leaves the disk idle for half of the time.
                sleep(started.elapsed().min(Duration::from_secs(1))).await;
            }
        }
    }

    /// Takes in what the inspection of files has found meanwhile.
    async fn measure(&self, usual: &mut Usual) -> Result<u64> {
        let mut measured = 0;
        loop {
            let found = self.matches.unmeasured(BATCH).await?;
            if found.is_empty() {
                return Ok(measured);
            }
            for (id, found) in found {
                if let Some(mut kept) = self.matches.get(id).await? {
                    let library = kept.decision.library_id;
                    let household = self.household(usual, library).await?;
                    kept.decision.measure(found, household);
                    self.matches.refine(&kept).await?;
                    measured += 1;
                }
            }
        }
    }

    /// Prepares what stays doubtful for people.
    async fn compare(&self, usual: &mut Usual) -> Result<u64> {
        let mut compared = 0;
        let mut failures = 0;
        for id in self.matches.uncompared(COMPARE).await? {
            let Some(mut kept) = self.matches.get(id).await? else {
                continue;
            };
            let library = kept.decision.library_id;
            let household = self.household(usual, library).await?;
            match self.compare_one(&mut kept, household).await {
                Ok(()) => {
                    self.matches.refine(&kept).await?;
                    (compared, failures) = (compared + 1, 0);
                }
                Err(error) => {
                    debug!(path = %kept.decision.path, %error, "not compared");
                    failures += 1;
                    if failures == FAILURES {
                        return Err(MediaError::Internal(format!(
                            "the catalog does not answer: {error}"
                        )));
                    }
                }
            }
        }
        Ok(compared)
    }

    async fn compare_one(
        &self,
        kept: &mut KeptDecision,
        household: &Household,
    ) -> std::result::Result<(), ProviderError> {
        let decision = &mut kept.decision;
        // The inspection only looks at files that have a title.
        let untitled =
            decision.subject == Subject::Film && decision.media_id.is_none();
        if untitled && !decision.measured {
            let found = self.look_into(Path::new(&decision.path)).await;
            decision.measure(found, household);
        }
        let mut pace = self.pace.lock().await;
        compare(&*self.catalog, decision, household, &mut pace).await
    }

    async fn look_into(&self, path: &Path) -> Measured {
        let Ok(facts) = self.inspector.look(path).await else {
            return Measured::default();
        };
        let tracks = facts.audio.iter().map(|track| &track.label);
        let mut languages: Vec<_> = tracks
            .filter(|label| !label.commentary)
            .filter_map(|label| spoken(label.language.as_deref()?))
            .collect();
        languages.sort_unstable();
        languages.dedup();
        Measured {
            minutes: facts.duration.map(|long| (long / 60.0).round() as u32),
            spoken: languages,
            episode: None,
        }
    }

    async fn household<'a>(
        &self,
        usual: &'a mut Usual,
        library: LibraryId,
    ) -> Result<&'a Household> {
        Ok(match usual.entry(library) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => {
                new.insert(self.matches.household(library).await?)
            }
        })
    }
}

/// What is usually spoken in each library, for one round.
type Usual = HashMap<LibraryId, Household>;

/// A file beside a title that makes no sense is left out, as a scan has said
/// so already.
async fn what_is_said(subject: Subject, title: &Undecided) -> Said {
    let path = Path::new(&title.path);
    let own_folder = title.own_folder;
    match subject {
        Subject::Film => match Said::of_film(path, own_folder).await {
            Ok(said) => said,
            Err(_) => Said::of_film_name(path, own_folder).unwrap_or_default(),
        },
        Subject::Series => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let hint = DefaultSeriesResolver::derive_hint_from_folder(&name);
            Said::of_series(path, &hint).await.unwrap_or_default()
        }
    }
}
