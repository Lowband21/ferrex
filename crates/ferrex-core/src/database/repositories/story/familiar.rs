//! A viewer can confirm earlier episodes or a movie's opening for one request.
//! It never becomes coverage, an edit, or evidence shared with other viewers.

use super::{
    AuthorizedCorpus, BTreeSet, Cut, Evidence, Played, Result, Span,
    StoryError, StoryRepository, Uuid, story,
};
use std::cmp::Reverse;

const MAX_MEDIA_MS: u64 = 7 * 24 * 60 * 60 * 1_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Familiar {
    Earlier {
        current: Uuid,
        earlier: BTreeSet<Uuid>,
    },
    Movie(Uuid),
}

impl Evidence {
    /// This result used a request-local confirmation and cannot seed edits.
    pub fn has_familiar(&self) -> bool {
        self.familiar.is_some()
    }

    pub fn confirmed_episode(&self, file: Uuid) -> bool {
        matches!(&self.familiar, Some(Familiar::Earlier { earlier, .. }) if earlier.contains(&file))
    }
}

impl Cut {
    fn regular(&self) -> Option<(u16, u16)> {
        self.episode_numbers()
            .filter(|&(season, episode)| season > 0 && episode > 0)
    }

    fn earlier_than(&self, current: &Cut) -> bool {
        self.file() != current.file()
            && self.source.generation.is_some()
            && self.source.generation == current.source.generation
            && self.source.library == current.source.library
            && self.source.series.is_some()
            && self.source.series == current.source.series
            && self
                .regular()
                .zip(current.regular())
                .is_some_and(|(prior, here)| prior < here)
    }
}

impl StoryRepository {
    /// Bound the number of extra sources inspected on a confirmed request.
    pub const MAX_EARLIER: usize = 6;

    async fn earlier_ids(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
    ) -> Result<Vec<Uuid>> {
        if current.regular().is_none() || current.source.generation.is_none() {
            return Ok(Vec::new());
        }
        Ok(sqlx::query_file!(
            "src/database/repositories/story/familiar.sql",
            current.source.series,
            current.source.library,
            current.source.season,
            current.source.episode,
            corpus.account_id(),
            Self::MAX_EARLIER as i64
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|row| row.file)
        .collect())
    }

    /// Newest first. A menu needs just the first accessible file and no
    /// probe. Use the normal resolver for ACLs, identity and availability.
    pub async fn earlier_episodes(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
        limit: usize,
        allowed: impl Fn(Uuid) -> bool,
    ) -> Result<Vec<Cut>> {
        let ids = self.earlier_ids(corpus, current).await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut sources = self.sources(corpus, &ids).await?;
        sources.sort_by_key(|s| Reverse((s.season, s.episode)));
        let mut cuts = Vec::new();
        for source in sources {
            if cuts.len() >= limit {
                break;
            }
            if allowed(source.file)
                && let Ok(cut) = source.resolve().await
                && cut.earlier_than(current)
            {
                cuts.push(cut);
            }
        }
        Ok(cuts)
    }

    /// The caller supplies durations from the media inspector, never from
    /// the client. Load captions once, under the usual combined budget.
    pub async fn familiar_played(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
        position_ms: u64,
        language: Option<&str>,
        transcripts: bool,
        earlier: Vec<(Cut, u64)>,
    ) -> Result<Played> {
        let mut played = self
            .played(corpus, current, position_ms, language, false)
            .await?;
        played.include_earlier(current, earlier)?;
        self.confirmed_dialogue(corpus, current, language, transcripts, played)
            .await
    }

    /// A separate, one-shot movie recap. The playhead has already been
    /// checked against the inspected duration. Resolve the current cut and
    /// enrollment exactly as for an ordinary replay.
    pub async fn movie_so_far(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
        position_ms: u64,
        language: Option<&str>,
        transcripts: bool,
    ) -> Result<Played> {
        if !current.is_movie() || !(1..=MAX_MEDIA_MS).contains(&position_ms) {
            return Err(StoryError::Invalid);
        }
        let mut played = self
            .played(corpus, current, position_ms, language, false)
            .await?;
        played.spans = vec![Span {
            file: current.file(),
            start_ms: 0,
            end_ms: position_ms,
            cues: Vec::new(),
        }];
        played.evidence.familiar = Some(Familiar::Movie(current.file()));
        self.confirmed_dialogue(corpus, current, language, transcripts, played)
            .await
    }

    async fn confirmed_dialogue(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
        language: Option<&str>,
        transcripts: bool,
        mut played: Played,
    ) -> Result<Played> {
        if transcripts && !played.spans.is_empty() {
            self.dialogue(
                corpus,
                current.source.library,
                &mut played.spans,
                language.unwrap_or(""),
                &mut played.evidence,
            )
            .await?;
        }
        Ok(played)
    }

    pub(super) async fn verify_familiar(
        &self,
        corpus: &AuthorizedCorpus,
        evidence: &Evidence,
    ) -> Result<()> {
        // The caller has just compared every source, including its catalog
        // type, with a fresh lookup under the current account's permissions.
        match &evidence.familiar {
            Some(Familiar::Earlier { current, earlier }) => {
                let cut = evidence.cut(*current).ok_or(StoryError::Changed)?;
                let ids = self.earlier_ids(corpus, cut).await?;
                if !earlier.iter().all(|id| ids.contains(id)) {
                    return Err(StoryError::Changed);
                }
            }
            Some(Familiar::Movie(file)) => {
                if !evidence.cut(*file).is_some_and(Cut::is_movie) {
                    return Err(StoryError::Changed);
                }
            }
            None => {}
        }
        Ok(())
    }
}

impl Played {
    /// Require at least one second of additional material. Rounding at
    /// the beginning and the end isn't a reason to ask about spoilers.
    pub fn can_extend(&self, file: Uuid, until_ms: u64) -> bool {
        let covered: u64 = self
            .spans
            .iter()
            .filter(|s| s.file == file)
            .map(|s| s.end_ms.min(until_ms).saturating_sub(s.start_ms))
            .sum();
        until_ms.saturating_sub(covered) >= 1_000
    }

    fn include_earlier(
        &mut self,
        current: &Cut,
        earlier: Vec<(Cut, u64)>,
    ) -> Result<()> {
        if earlier.len() > StoryRepository::MAX_EARLIER
            || current.regular().is_none()
        {
            return Err(StoryError::Invalid);
        }
        let mut added = BTreeSet::new();
        for (cut, end_ms) in earlier {
            if !cut.earlier_than(current)
                || !(1..=MAX_MEDIA_MS).contains(&end_ms)
            {
                return Err(StoryError::Invalid);
            }
            let file = cut.file();
            if self.evidence.cut(file).is_some_and(|old| old != &cut) {
                return Err(StoryError::Changed);
            }
            if !self.can_extend(file, end_ms) {
                continue;
            }
            self.spans.retain(|span| span.file != file);
            self.spans.push(Span {
                file,
                start_ms: 0,
                end_ms,
                cues: Vec::new(),
            });
            self.evidence.cuts.insert(file, cut);
            added.insert(file);
        }
        if added.is_empty() {
            return Ok(());
        }

        // Match played.sql's newest-first budget, reserving the current
        // file even at position zero. Return chronological, disjoint spans.
        self.spans.sort_by_key(|span| {
            let source = &self.evidence.cuts[&span.file].source;
            (
                Reverse(span.file == current.file()),
                Reverse((source.season, source.episode)),
                span.file,
                Reverse(span.start_ms),
            )
        });
        self.spans.truncate(story::MAX_SPANS);
        let mut files = BTreeSet::from([current.file()]);
        self.spans.retain(|span| {
            files.contains(&span.file)
                || (files.len() < story::MAX_FILES && files.insert(span.file))
        });
        self.spans.reverse();
        self.evidence.cuts.retain(|id, _| files.contains(id));
        added.retain(|id| files.contains(id));
        if !added.is_empty() {
            self.evidence.familiar = Some(Familiar::Earlier {
                current: current.file(),
                earlier: added,
            });
        }
        Ok(())
    }
}
