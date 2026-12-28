//! Deliberate navigation uses only the selected file. A supplied interval is
//! never evidence for a reminder, a shared edit or a history write.
use super::{
    AuthorizedCorpus, Cut, Evidence, Played, Result, Span, StoryError,
    StoryRepository, Uuid,
};
use crate::api::types::story::{MAX_PLACE_MS, StoryPoint};

impl Evidence {
    pub fn subtitle_mismatch(&self) -> bool {
        self.subtitle_mismatch
    }

    pub fn one_shot(&self) -> bool {
        self.one_shot
    }
}

impl Cut {
    fn title_id(&self) -> Uuid {
        self.source.series.unwrap_or(self.source.item)
    }

    pub fn position(&self, position_ms: u64) -> StoryPoint {
        StoryPoint {
            file_id: self.file(),
            file_revision: self.file_revision.clone(),
            position_ms,
        }
    }
}

impl StoryRepository {
    /// Resolve caption timing through the same policy as a protected replay.
    /// No previous enrollment or coverage is needed for a manual seek.
    pub async fn navigation_window(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
        window: std::ops::Range<u64>,
        language: Option<&str>,
        transcripts: bool,
    ) -> Result<Played> {
        if window.is_empty() || window.end > MAX_PLACE_MS {
            return Err(StoryError::Invalid);
        }
        let mut evidence = Evidence {
            one_shot: true,
            ..Evidence::default()
        };
        evidence.cuts.insert(current.file(), current.clone());
        let mut spans = vec![Span {
            file: current.file(),
            start_ms: window.start,
            end_ms: window.end,
            cues: vec![],
        }];
        if transcripts && current.previously_indexed() {
            self.dialogue(
                corpus,
                current.source.library,
                &mut spans,
                language.unwrap_or_default(),
                &mut evidence,
            )
            .await?;
        }
        Ok(Played { spans, evidence })
    }

    pub async fn anchor(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
    ) -> Result<Option<StoryPoint>> {
        let Some(generation) = current.source.generation else {
            return Ok(None);
        };
        let Some(row) = sqlx::query_file!(
            "src/database/repositories/story/anchor.sql",
            corpus.account_id(),
            generation,
            current.source.library,
            current.title_id(),
            current.is_movie()
        )
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        let prior = match self.source(corpus, row.file).await {
            Ok(cut) => cut,
            Err(StoryError::Missing | StoryError::Changed) => return Ok(None),
            Err(e) => return Err(e),
        };
        if prior.require(&row.revision).is_err()
            || prior.source.library != current.source.library
            || prior.source.generation != Some(generation)
            || prior.title_id() != current.title_id()
            || prior.is_movie() != current.is_movie()
            || (prior.file() != current.file()
                && (current.is_movie()
                    || !prior
                        .episode_numbers()
                        .zip(current.episode_numbers())
                        .is_some_and(|(a, b)| a.0 > 0 && a.1 > 0 && a < b)))
        {
            return Ok(None);
        }
        Ok(Some(prior.position(row.position as u64)))
    }

    /// A deliberate input replaces one position. A confirmed recovery also
    /// narrows eligible Story hints, atomically with that input.
    pub async fn remember_position(
        &self,
        corpus: &AuthorizedCorpus,
        cut: &Cut,
        position_ms: u64,
        recover: bool,
    ) -> Result<()> {
        let Some(generation) = cut.source.generation else {
            // Unenrolled profiles can browse and start without opting in.
            return if recover {
                Ok(())
            } else {
                Err(StoryError::Changed)
            };
        };
        if position_ms >= MAX_PLACE_MS {
            return Err(StoryError::Invalid);
        }
        let mut tx = self.pool.begin().await?;
        let saved = sqlx::query_file!(
            "src/database/repositories/story/anchor_set.sql",
            corpus.account_id(),
            generation,
            cut.source.library,
            cut.title_id(),
            cut.is_movie(),
            cut.file(),
            &cut.revision,
            position_ms as i64,
            corpus.policy_revision(),
            corpus.server_id(),
            corpus.corpus_revision(),
            cut.source.item
        )
        .execute(&mut *tx)
        .await?;
        if saved.rows_affected() != 1 {
            return Err(StoryError::Changed);
        }
        if recover {
            sqlx::query_file!(
                "src/database/repositories/story/recover.sql",
                corpus.account_id(),
                generation,
                cut.file(),
                position_ms as i64,
                cut.source.library,
                cut.source.item,
                cut.source.series,
                cut.source.season,
                cut.source.episode,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
