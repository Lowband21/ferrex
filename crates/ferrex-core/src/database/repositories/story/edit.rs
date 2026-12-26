//! Account-owned story instructions. A stored binding is a comparison key,
//! never playback authority. Resolve it again for every page and read.
use super::{Cut, Evidence, Played, Result, StoryError, StoryRepository};
use crate::{
    api::types::story::edit::{
        Binding, MAX_DOCUMENT, MAX_NAME, MAX_SOURCES, Manifest, Save, Saved,
        Work,
    },
    application::story::{self, Span},
    domain::content_access::AuthorizedCorpus,
};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Debug)]
pub struct Edit {
    pub summary: Saved,
    pub manifest: Manifest,
    pub sources: Vec<Binding>,
}

impl Cut {
    pub fn binding(&self) -> Binding {
        Binding {
            file_id: self.file(),
            revision: self.revision.clone(),
        }
    }

    pub fn work(&self) -> Work {
        let Some(external) = self.source.external_id.filter(|id| *id > 0)
        else {
            return Work::Unknown {};
        };
        match (self.source.season, self.source.episode) {
            (None, None) => Work::Movie { tmdb_id: external },
            (Some(season), Some(episode)) if season >= 0 && episode >= 0 => {
                Work::Episode {
                    series_tmdb_id: external,
                    season: season as u16,
                    episode: episode as u16,
                }
            }
            _ => Work::Unknown {},
        }
    }
}

impl Evidence {
    pub fn edit(&self) -> Option<Uuid> {
        self.edit
    }

    fn check_links(&self, save: &Save) -> Result<()> {
        let scene = |index| {
            let span = save
                .manifest
                .instructions
                .scene(index)
                .ok_or(StoryError::Invalid)?;
            let source = save
                .sources
                .get(span.source as usize)
                .ok_or(StoryError::Invalid)?;
            let cut = self.cut(source.file_id).ok_or(StoryError::Missing)?;
            Ok::<_, StoryError>((span, &cut.source))
        };
        for link in &save.manifest.instructions.links {
            let (cue, here) = scene(link.trigger)?;
            for index in link.replay.iter().chain(&link.requires) {
                let (part, there) = scene(*index)?;
                let earlier = if here.file == there.file {
                    part.end_ms <= cue.start_ms
                } else {
                    there.series.is_some()
                        && there.series == here.series
                        && there.library == here.library
                        && (there.season, there.episode)
                            < (here.season, here.episode)
                };
                if !earlier {
                    return Err(StoryError::Invalid);
                }
            }
        }
        Ok(())
    }
}

impl StoryRepository {
    pub async fn candidates(
        &self,
        corpus: &AuthorizedCorpus,
        work: Work,
    ) -> Result<Vec<Uuid>> {
        let (key, season, episode) = match work {
            Work::Movie { tmdb_id } => (tmdb_id, None, None),
            Work::Episode {
                series_tmdb_id,
                season,
                episode,
            } => (
                series_tmdb_id,
                Some(i16::try_from(season).map_err(|_| StoryError::Invalid)?),
                Some(i16::try_from(episode).map_err(|_| StoryError::Invalid)?),
            ),
            Work::Unknown {} => return Ok(vec![]),
        };
        let libraries = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let rows = sqlx::query_file!(
            "src/database/repositories/story/edit_candidates.sql",
            corpus.account_id(),
            &libraries,
            key,
            season,
            episode
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|row| row.id).collect())
    }

    pub async fn bind(
        &self,
        corpus: &AuthorizedCorpus,
        bindings: &[Binding],
    ) -> Result<Evidence> {
        if bindings.is_empty() || bindings.len() > MAX_SOURCES {
            return Err(StoryError::Invalid);
        }
        let ids = bindings.iter().map(|b| b.file_id).collect::<Vec<_>>();
        let rows = self.sources(corpus, &ids).await?;
        if rows.len() != ids.len() {
            return Err(StoryError::Missing);
        }
        let mut proof = Evidence::default();
        for source in rows {
            let cut = source.resolve().await?;
            let binding = bindings
                .iter()
                .find(|b| b.file_id == cut.file())
                .ok_or(StoryError::Missing)?;
            cut.require(&binding.revision)?;
            proof.cuts.insert(cut.file(), cut);
        }
        Ok(proof)
    }

    pub async fn save_edit(
        &self,
        corpus: &AuthorizedCorpus,
        save: &Save,
    ) -> Result<Saved> {
        let duration_ms =
            save.manifest.duration_ms().ok_or(StoryError::Invalid)?;
        let name = save.name.trim();
        if name.is_empty()
            || name.len() > MAX_NAME
            || name.chars().any(char::is_control)
            || save.sources.len() != save.manifest.editions.len()
        {
            return Err(StoryError::Invalid);
        }
        let proof = self.bind(corpus, &save.sources).await?;
        proof.check_links(save)?;
        let generation = proof
            .cuts
            .values()
            .next()
            .and_then(|c| c.source.generation)
            .ok_or(StoryError::Changed)?;
        let document = serde_json::to_value(&save.manifest)
            .map_err(|_| StoryError::Invalid)?;
        if document.to_string().len() > MAX_DOCUMENT {
            return Err(StoryError::Invalid);
        }
        let (ids, revisions): (Vec<_>, Vec<_>) = save
            .sources
            .iter()
            .map(|b| (b.file_id, b.revision.clone()))
            .unzip();
        let links = save.manifest.instructions.links.len() as u16;
        let account = corpus.account_id();
        let mut tx = self.pool.begin().await?;
        // Lock the enrollment before counting. An opt-out or a simultaneous
        // save must not escape the per-account quota.
        sqlx::query_file!(
            "src/database/repositories/story/edit_lock.sql",
            account,
            generation
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(StoryError::Changed)?;
        let row = sqlx::query_file!(
            "src/database/repositories/story/edit_save.sql",
            account,
            generation,
            name,
            document,
            &ids,
            &revisions,
            duration_ms as i64,
            links != 0
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(StoryError::Invalid)?;
        tx.commit().await?;
        Ok(Saved {
            id: row.id,
            name: name.to_owned(),
            duration_ms,
            links,
            position_ms: 0,
            revision: 0,
        })
    }

    pub async fn remove_edit(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<()> {
        let removed = sqlx::query_file!(
            "src/database/repositories/story/edit_remove.sql",
            corpus.account_id(),
            id
        )
        .execute(&self.pool)
        .await?;
        if removed.rows_affected() == 0 {
            return Err(StoryError::Missing);
        }
        Ok(())
    }

    pub(super) async fn require_edit(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<()> {
        let row = sqlx::query_file!(
            "src/database/repositories/story/edit_active.sql",
            corpus.account_id(),
            id
        )
        .fetch_one(&self.pool)
        .await?;
        if !row.active {
            return Err(StoryError::Missing);
        }
        Ok(())
    }

    pub async fn checkpoint(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
        expected: u64,
        position_ms: u64,
    ) -> Result<u64> {
        let expected =
            i64::try_from(expected).map_err(|_| StoryError::Invalid)?;
        let position =
            i64::try_from(position_ms).map_err(|_| StoryError::Invalid)?;
        let row = sqlx::query_file!(
            "src/database/repositories/story/edit_checkpoint.sql",
            corpus.account_id(),
            id,
            expected,
            position
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoryError::Changed)?;
        Ok(row.revision as u64)
    }

    async fn edits(
        &self,
        corpus: &AuthorizedCorpus,
        id: Option<Uuid>,
        file: Option<Uuid>,
        links: bool,
    ) -> Result<Vec<Edit>> {
        let libraries = corpus
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let rows = sqlx::query_file!(
            "src/database/repositories/story/edits.sql",
            corpus.account_id(),
            id,
            file,
            links,
            &libraries
        )
        .fetch_all(&self.pool)
        .await?;
        let mut edits = Vec::new();
        for row in rows {
            let Ok(manifest) = serde_json::from_value::<Manifest>(row.document)
            else {
                continue;
            };
            let duration_ms = row.duration_ms as u64;
            if manifest.duration_ms() != Some(duration_ms)
                || row.file_ids.len() != manifest.editions.len()
                || row.file_ids.len() != row.revisions.len()
            {
                continue;
            }
            let sources = row
                .file_ids
                .into_iter()
                .zip(row.revisions)
                .map(|(file_id, revision)| Binding { file_id, revision })
                .collect();
            edits.push(Edit {
                summary: Saved {
                    id: row.id,
                    name: row.name,
                    duration_ms,
                    links: manifest.instructions.links.len() as u16,
                    position_ms: row.position_ms as u64,
                    revision: row.revision as u64,
                },
                manifest,
                sources,
            });
        }
        Ok(edits)
    }

    pub async fn list(
        &self,
        corpus: &AuthorizedCorpus,
        file: Option<Uuid>,
    ) -> Result<Vec<Saved>> {
        Ok(self
            .edits(corpus, None, file, false)
            .await?
            .into_iter()
            .map(|edit| edit.summary)
            .collect())
    }

    pub async fn edit(
        &self,
        corpus: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<Edit> {
        self.edits(corpus, Some(id), None, false)
            .await?
            .pop()
            .ok_or(StoryError::Missing)
    }

    pub async fn authored_callback(
        &self,
        corpus: &AuthorizedCorpus,
        current: Uuid,
        at: u64,
        played: &mut Played,
    ) -> Result<Option<story::Reel>> {
        let mut best = None;
        let mut latest = None;
        for edit in self.edits(corpus, None, Some(current), true).await? {
            // Only compare participating sources. A later, unseen episode in
            // a longer edit cannot affect eligibility of this specific link.
            let available = edit
                .sources
                .iter()
                .filter_map(|b| {
                    played
                        .evidence
                        .cut(b.file_id)
                        .filter(|cut| cut.revision == b.revision)
                        .map(|_| b.file_id)
                })
                .collect::<BTreeSet<_>>();
            let visible = played
                .spans
                .iter()
                .filter(|s| available.contains(&s.file))
                .map(|s| Span {
                    file: s.file,
                    start_ms: s.start_ms,
                    end_ms: s.end_ms,
                    cues: vec![],
                })
                .collect::<Vec<_>>();
            if let Some((trigger, reel)) = story::edit::callback(
                &edit.manifest,
                &edit.sources,
                &visible,
                current,
                at,
            ) && latest.is_none_or(|end| trigger > end)
            {
                latest = Some(trigger);
                played.evidence.edit = Some(edit.summary.id);
                best = Some(reel);
            }
        }
        Ok(best)
    }

    /// The explicit play action has its own authorization and does not use
    /// or update the viewer's played intervals. The corresponding spans are
    /// exactly the cut's page, ready for the same rendering checks.
    pub async fn explicit_page(
        &self,
        corpus: &AuthorizedCorpus,
        edit: &Edit,
        page: &story::edit::Page,
        subtitles: bool,
        language: Option<&str>,
    ) -> Result<Played> {
        let mut evidence = self.bind(corpus, &edit.sources).await?;
        evidence.edit = Some(edit.summary.id);
        let mut spans: Vec<Span> = page
            .reel
            .clips
            .iter()
            .map(|c| Span {
                file: c.file,
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                cues: vec![],
            })
            .collect();
        let ids = spans.iter().map(|s| s.file).collect::<Vec<_>>();
        evidence.retain(&ids);
        if subtitles {
            let libraries = evidence
                .cuts
                .values()
                .map(|c| c.source.library)
                .collect::<BTreeSet<_>>();
            for library in libraries {
                self.dialogue(
                    corpus,
                    library,
                    &mut spans,
                    language.unwrap_or(""),
                    &mut evidence,
                )
                .await?;
            }
        }
        Ok(Played { spans, evidence })
    }
}
