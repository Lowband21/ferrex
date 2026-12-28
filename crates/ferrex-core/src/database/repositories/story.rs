//! Per-viewer story evidence. This is deliberately separate from progress.
//! The first file observation and every later range read use the same source
//! resolver. Missing, ambiguous, revoked or replaced sources have no evidence.

use crate::{
    api::types::story::{
        MAX_REPORT_MS, MAX_SPANS_PER_REPORT, MIN_REPORT_MS, StoryCoverage,
        StorySource,
    },
    application::story::{self, Cue, Span},
    domain::content_access::AuthorizedCorpus,
};
use chrono::{DateTime, Utc};
use ferrex_transcode::inspect::Stamp;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use uuid::Uuid;

pub mod edit;
mod familiar;
mod navigation;

#[derive(Debug, thiserror::Error)]
pub enum StoryError {
    #[error("This file is unavailable for story playback.")]
    Missing,
    #[error("The file or your story settings changed. Open the film again.")]
    Changed,
    #[error("Invalid story playback intervals.")]
    Invalid,
    #[error("Story history could not be accessed.")]
    Store(#[from] sqlx::Error),
}
type Result<T> = std::result::Result<T, StoryError>;

#[derive(Clone, Debug)]
pub struct StoryRepository {
    pool: PgPool,
}

/// Private source identity. In particular the server path never travels in
/// a plan or certificate sent to the player.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Source {
    file: Uuid,
    library: Uuid,
    item: Uuid,
    is_movie: bool,
    path: String,
    series: Option<Uuid>,
    season: Option<i16>,
    episode: Option<i16>,
    external_id: Option<i64>,
    indexed: bool,
    generation: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cut {
    source: Source,
    stamp: Stamp,
    changed_ms: i64,
    file_revision: String,
    revision: String,
}

impl Source {
    async fn resolve(self) -> Result<Cut> {
        let metadata = tokio::fs::metadata(Path::new(&self.path))
            .await
            .map_err(|_| StoryError::Missing)?;
        let stamp =
            Stamp::from_metadata(&metadata).map_err(|_| StoryError::Missing)?;
        let mut hash = Sha256::new();
        hash.update(b"ferrex-story-v1\0");
        hash.update(self.file.as_bytes());
        hash.update(self.library.as_bytes());
        hash.update(self.item.as_bytes());
        hash.update(self.series.unwrap_or_default().as_bytes());
        hash.update(self.season.unwrap_or(-1).to_be_bytes());
        hash.update(self.episode.unwrap_or(-1).to_be_bytes());
        hash.update(self.external_id.unwrap_or(-1).to_be_bytes());
        hash.update(stamp.size.to_be_bytes());
        hash.update(stamp.modified_ms.to_be_bytes());
        // A replacement can keep an imported file's original size and mtime.
        // Include the local file identity and change time when available.
        let changed_ms = stamp.modified_ms;
        #[cfg(unix)]
        let changed_ms = {
            use std::os::unix::fs::MetadataExt;
            hash.update(metadata.dev().to_be_bytes());
            hash.update(metadata.ino().to_be_bytes());
            hash.update(metadata.mtime_nsec().to_be_bytes());
            hash.update(metadata.ctime().to_be_bytes());
            hash.update(metadata.ctime_nsec().to_be_bytes());
            changed_ms.max(
                metadata
                    .ctime()
                    .saturating_mul(1000)
                    .saturating_add(metadata.ctime_nsec() / 1_000_000),
            )
        };
        hash.update(self.path.as_bytes());
        // A viewer can enable Story after opening the video. Keep a
        // separate, stable comparison key for the already-open decoder
        // when consent changes while the disk file is being replaced.
        let file_revision = format!("{:x}", hash.clone().finalize());
        hash.update(self.generation.unwrap_or_default().as_bytes());
        Ok(Cut {
            source: self,
            stamp,
            changed_ms,
            file_revision,
            revision: format!("{:x}", hash.finalize()),
        })
    }
}

impl Cut {
    pub fn file(&self) -> Uuid {
        self.source.file
    }

    pub fn path(&self) -> &Path {
        Path::new(&self.source.path)
    }

    pub fn stamp(&self) -> Stamp {
        self.stamp
    }

    pub fn previously_indexed(&self) -> bool {
        self.source.indexed
    }

    /// Read from the catalog each time a source or replay is verified.
    pub fn is_movie(&self) -> bool {
        self.source.is_movie
    }

    pub fn episode_numbers(&self) -> Option<(u16, u16)> {
        Some((
            self.source.season?.try_into().ok()?,
            self.source.episode?.try_into().ok()?,
        ))
    }

    pub fn describe(&self, can_manage: bool) -> StorySource {
        StorySource {
            can_manage,
            pause_context: true,
            tools: true,
            file_id: self.file(),
            file_revision: self.file_revision.clone(),
            enabled: self.source.generation.is_some(),
            revision: self.revision.clone(),
        }
    }

    pub fn require(&self, revision: &str) -> Result<()> {
        if self.source.generation.is_none() || self.revision != revision {
            return Err(StoryError::Changed);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Evidence {
    cuts: BTreeMap<Uuid, Cut>,
    tracks: BTreeMap<Uuid, DateTime<Utc>>,
    /// A server configuration change retires transient dialogue, including
    /// its redaction and language policy. Never written with coverage.
    pub dialogue_revision: Option<u64>,
    edit: Option<Uuid>,
    familiar: Option<familiar::Familiar>,
    one_shot: bool,
    subtitle_mismatch: bool,
}

impl Evidence {
    pub fn files(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.cuts.keys().copied()
    }

    pub fn cut(&self, file: Uuid) -> Option<&Cut> {
        self.cuts.get(&file)
    }

    /// A delivery only needs the sources that are in the reel plus the
    /// paused film. Keep track identities too, so a purge retires the reel.
    pub fn retain(&mut self, files: &[Uuid]) {
        self.cuts.retain(|file, _| files.contains(file));
    }
}

#[derive(Debug)]
pub struct Played {
    pub spans: Vec<Span>,
    pub evidence: Evidence,
}

impl StoryRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Available from account settings even without a playable file.
    pub async fn enabled(&self, corpus: &AuthorizedCorpus) -> Result<bool> {
        Ok(sqlx::query_file!(
            "src/database/repositories/story/enabled.sql",
            corpus.account_id()
        )
        .fetch_one(&self.pool)
        .await?
        .enabled)
    }

    pub async fn set_enabled(
        &self,
        corpus: &AuthorizedCorpus,
        enabled: bool,
    ) -> Result<()> {
        if enabled {
            sqlx::query_file!(
                "src/database/repositories/story/enable.sql",
                corpus.account_id()
            )
            .execute(&self.pool)
            .await?;
        } else {
            sqlx::query_file!(
                "src/database/repositories/story/disable.sql",
                corpus.account_id()
            )
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    async fn sources(
        &self,
        corpus: &AuthorizedCorpus,
        files: &[Uuid],
    ) -> Result<Vec<Source>> {
        let libraries = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        Ok(sqlx::query_file_as!(
            Source,
            "src/database/repositories/story/sources.sql",
            corpus.account_id(),
            corpus.policy_revision(),
            corpus.server_id(),
            corpus.corpus_revision(),
            files,
            &libraries
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn source(
        &self,
        corpus: &AuthorizedCorpus,
        file: Uuid,
    ) -> Result<Cut> {
        self.sources(corpus, &[file])
            .await?
            .pop()
            .ok_or(StoryError::Missing)?
            .resolve()
            .await
    }

    pub async fn record(
        &self,
        corpus: &AuthorizedCorpus,
        cut: &Cut,
        report: &StoryCoverage,
        duration_ms: u64,
    ) -> Result<()> {
        cut.require(&report.revision)?;
        if report.file_id != cut.file()
            || report.spans.is_empty()
            || report.spans.len() > MAX_SPANS_PER_REPORT
            || report.spans.iter().any(|span| {
                let len = span.end_ms.saturating_sub(span.start_ms);
                !(MIN_REPORT_MS..=MAX_REPORT_MS).contains(&len)
                    || span.end_ms > duration_ms
                    || span.end_ms > i64::MAX as u64
            })
        {
            return Err(StoryError::Invalid);
        }
        let (starts, ends): (Vec<_>, Vec<_>) = report
            .spans
            .iter()
            .map(|span| (span.start_ms as i64, span.end_ms as i64))
            .unzip();
        let written = sqlx::query_file!(
            "src/database/repositories/story/record.sql",
            corpus.account_id(),
            cut.source.generation,
            cut.file(),
            &cut.revision,
            &starts,
            &ends,
            corpus.policy_revision(),
            corpus.server_id(),
            corpus.corpus_revision(),
            cut.source.item,
            cut.source.library
        )
        .execute(&self.pool)
        .await?;
        if written.rows_affected() != 1 {
            return Err(StoryError::Changed);
        }
        Ok(())
    }

    /// Only inspect files with matching evidence. A lookup never scans the
    /// entire library or consults a title synopsis, watch flag or future cue.
    pub async fn played(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
        position_ms: u64,
        language: Option<&str>,
        transcripts: bool,
    ) -> Result<Played> {
        Ok(self
            .common(&[(corpus, current)], position_ms, language, transcripts)
            .await?
            .0)
    }

    /// A repeat of the current moment cannot depend on any older file.
    /// Keep the same enrollment, source revision and time intersection as
    /// other replays without resolving prior episodes or fetching text.
    pub async fn played_current(
        &self,
        corpus: &AuthorizedCorpus,
        current: &Cut,
        position_ms: u64,
    ) -> Result<Played> {
        Ok(self
            .load_played(&[(corpus, current)], position_ms, None, false, false)
            .await?
            .0)
    }

    /// Resolve every participant's authorization and exact source version.
    /// The first account supplies the render inputs. Others retain their own
    /// proofs so later reads can revalidate the entire group.
    pub async fn common(
        &self,
        viewers: &[(&AuthorizedCorpus, &Cut)],
        position_ms: u64,
        language: Option<&str>,
        transcripts: bool,
    ) -> Result<(Played, BTreeMap<Uuid, Evidence>)> {
        self.load_played(viewers, position_ms, language, transcripts, true)
            .await
    }

    async fn load_played(
        &self,
        viewers: &[(&AuthorizedCorpus, &Cut)],
        position_ms: u64,
        language: Option<&str>,
        transcripts: bool,
        include_series: bool,
    ) -> Result<(Played, BTreeMap<Uuid, Evidence>)> {
        let &(corpus, current) = viewers.first().ok_or(StoryError::Invalid)?;
        if viewers.len() > 10
            || viewers.iter().any(|(_, cut)| {
                cut.file() != current.file()
                    || cut.source.library != current.source.library
                    || cut.stamp() != current.stamp()
            })
        {
            return Err(StoryError::Invalid);
        }
        let accounts = viewers
            .iter()
            .map(|(auth, _)| auth.account_id())
            .collect::<Vec<_>>();
        let generations = viewers
            .iter()
            .map(|(_, cut)| cut.source.generation.ok_or(StoryError::Changed))
            .collect::<Result<Vec<_>>>()?;
        let rows = sqlx::query_file!(
            "src/database/repositories/story/played.sql",
            &accounts,
            &generations,
            current.source.library,
            current.file(),
            i64::try_from(position_ms).map_err(|_| StoryError::Invalid)?,
            if include_series {
                current.source.series
            } else {
                None
            },
            current.source.season,
            current.source.episode,
            story::MAX_SPANS as i64
        )
        .fetch_all(&self.pool)
        .await?;

        let mut files = BTreeSet::from([current.file()]);
        for row in &rows {
            if files.len() >= story::MAX_FILES {
                break;
            }
            files.insert(row.file_id);
        }
        let ids = files.into_iter().collect::<Vec<_>>();
        let mut group = BTreeMap::new();
        for (auth, paused) in viewers {
            let mut proof = Evidence::default();
            for source in self.sources(auth, &ids).await? {
                if source.generation == paused.source.generation
                    && source.library == current.source.library
                    && (source.file == current.file()
                        || source.series.is_some()
                            && source.series == current.source.series
                            && (source.season, source.episode)
                                < (
                                    current.source.season,
                                    current.source.episode,
                                ))
                    && let Ok(cut) = source.resolve().await
                {
                    proof.cuts.insert(cut.file(), cut);
                }
            }
            if proof.cut(current.file()) != Some(*paused)
                || group.insert(auth.account_id(), proof).is_some()
            {
                return Err(StoryError::Changed);
            }
        }
        let mut spans = Vec::with_capacity(rows.len());
        for row in rows.into_iter().rev() {
            if row.revisions.len() == accounts.len()
                && accounts.iter().zip(&row.revisions).all(
                    |(account, revision)| {
                        group[account]
                            .cut(row.file_id)
                            .is_some_and(|cut| cut.revision == *revision)
                    },
                )
            {
                spans.push(Span {
                    file: row.file_id,
                    start_ms: row.start_ms as u64,
                    end_ms: row.end_ms as u64,
                    cues: vec![],
                });
            }
        }
        let mut evidence = group
            .remove(&corpus.account_id())
            .ok_or(StoryError::Changed)?;
        if transcripts && !spans.is_empty() {
            self.dialogue(
                corpus,
                current.source.library,
                &mut spans,
                language.unwrap_or(""),
                &mut evidence,
            )
            .await?;
        }
        Ok((Played { evidence, spans }, group))
    }

    async fn dialogue(
        &self,
        corpus: &AuthorizedCorpus,
        library: Uuid,
        spans: &mut [Span],
        language: &str,
        evidence: &mut Evidence,
    ) -> Result<()> {
        let files = spans.iter().map(|s| s.file).collect::<Vec<_>>();
        let starts =
            spans.iter().map(|s| s.start_ms as i64).collect::<Vec<_>>();
        let ends = spans.iter().map(|s| s.end_ms as i64).collect::<Vec<_>>();
        let changed = spans
            .iter()
            .map(|s| {
                evidence
                    .cut(s.file)
                    .map(|cut| cut.changed_ms)
                    .ok_or(StoryError::Changed)
            })
            .collect::<Result<Vec<_>>>()?;
        let short =
            ferrex_transcode::language::short(language).unwrap_or_default();
        let long = ferrex_transcode::language::code(short).unwrap_or_default();
        let cues = sqlx::query_file!(
            "src/database/repositories/story/dialogue.sql",
            &files,
            &starts,
            &ends,
            library,
            corpus.account_id(),
            language,
            story::MAX_CUES as i64,
            story::MAX_TEXT_BYTES as i64,
            &changed,
            short,
            long,
            evidence.one_shot
        )
        .fetch_all(&self.pool)
        .await?;
        for row in cues {
            if evidence.one_shot
                && !language.is_empty()
                && !ferrex_transcode::language::short(&row.language)
                    .is_some_and(|actual| actual.eq_ignore_ascii_case(short))
            {
                evidence.subtitle_mismatch = !row.has_language;
                continue;
            }
            let span = spans
                .get_mut((row.ord - 1) as usize)
                .ok_or(StoryError::Changed)?;
            span.cues.push(Cue {
                start_ms: row.start_ms as u64,
                end_ms: row.end_ms as u64,
                text: row.cue_text,
            });
            evidence.tracks.insert(row.source, row.extracted_at);
        }
        Ok(())
    }

    pub async fn verify(
        &self,
        corpus: &AuthorizedCorpus,
        evidence: &Evidence,
        transcripts: bool,
    ) -> Result<()> {
        let ids = evidence.files().collect::<Vec<_>>();
        let rows = self.sources(corpus, &ids).await?;
        if rows.len() != ids.len() || rows.is_empty() {
            return Err(StoryError::Missing);
        }
        for source in rows {
            let cut = source.resolve().await?;
            if evidence.cut(cut.file()) != Some(&cut) {
                return Err(StoryError::Changed);
            }
        }
        if let Some(id) = evidence.edit {
            self.require_edit(corpus, id).await?;
        }
        self.verify_familiar(corpus, evidence).await?;
        if !evidence.tracks.is_empty() {
            let (ids, times): (Vec<_>, Vec<_>) =
                evidence.tracks.iter().map(|(id, at)| (*id, *at)).unzip();
            if !transcripts
                || !sqlx::query_file!(
                    "src/database/repositories/story/captions_current.sql",
                    &ids,
                    &times
                )
                .fetch_one(&self.pool)
                .await?
                .current
            {
                return Err(StoryError::Changed);
            }
        }
        Ok(())
    }
}
