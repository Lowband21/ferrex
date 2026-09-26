//! Owner-scoped durable Lab evidence; transcript retention never touches these tables.
use crate::application::lab_selection;
use crate::{
    api::types::lab::*,
    error::{MediaError, Result},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct LabRepository {
    pool: PgPool,
}

fn owner_matches(owner: Uuid, actual: Uuid) -> Result<()> {
    if owner != actual {
        return Err(MediaError::NotFound("Lab artifact".into()));
    }
    Ok(())
}
fn revision(value: u64) -> Result<i64> {
    i64::try_from(value).ok().filter(|v| *v > 0).ok_or_else(|| {
        MediaError::InvalidMedia("Invalid recipe revision".into())
    })
}
fn payload<T: Serialize>(value: &T, max: usize) -> Result<Value> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > max {
        return Err(MediaError::InvalidMedia(
            "Lab payload exceeds limit".into(),
        ));
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn decode<T: DeserializeOwned>(value: Value) -> Result<T> {
    Ok(serde_json::from_value(value)?)
}
fn absent() -> MediaError {
    MediaError::NotFound("Lab artifact".into())
}
fn page(limit: i64, offset: i64) -> Result<(i64, i64)> {
    if !(1..=100).contains(&limit) || offset < 0 {
        return Err(MediaError::InvalidMedia("Invalid Lab page".into()));
    }
    Ok((limit, offset))
}
fn status(value: ProposalStatus) -> &'static str {
    match value {
        ProposalStatus::Queued => "queued",
        ProposalStatus::Running => "running",
        ProposalStatus::Succeeded => "succeeded",
        ProposalStatus::Failed => "failed",
        ProposalStatus::Cancelled => "cancelled",
    }
}
impl LabRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    /// Capture only canonical database metadata. Callers authorize library access.
    /// The single bounded statement observes one PostgreSQL MVCC snapshot.
    pub async fn capture_snapshot(
        &self,
        owner: Uuid,
        library_id: ferrex_model::LibraryId,
        title: String,
    ) -> Result<Snapshot> {
        if sqlx::query!("SELECT id FROM libraries WHERE id=$1", library_id.0)
            .fetch_optional(&self.pool)
            .await?
            .is_none()
        {
            return Err(MediaError::NotFound("Library".into()));
        }
        let rows = sqlx::query!(r#"
            SELECT id AS "id!", kind AS "kind!", title AS "title!", year, summary, runtime_minutes,
                   genres AS "genres!", available AS "available!"
            FROM (
                SELECT mr.id, 'movie'::text AS kind, COALESCE(mm.title, mr.title) AS title,
                       EXTRACT(YEAR FROM mm.release_date)::int AS year, mm.overview AS summary,
                       mm.runtime AS runtime_minutes,
                       ARRAY(SELECT mg.name FROM movie_genres mg WHERE mg.movie_id=mr.id ORDER BY mg.name) AS genres,
                       EXISTS(SELECT 1 FROM media_files mf WHERE mf.id=mr.file_id AND mf.library_id=mr.library_id AND mf.is_available AND mf.tombstoned_at IS NULL) AS available
                FROM movie_references mr LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id AND mm.library_id=mr.library_id
                WHERE mr.library_id=$1
                UNION ALL
                SELECT sr.id, 'series'::text, COALESCE(sm.name, sr.title),
                       EXTRACT(YEAR FROM sm.first_air_date)::int, sm.overview, NULL::int,
                       ARRAY(SELECT sg.name FROM series_genres sg WHERE sg.series_id=sr.id ORDER BY sg.name),
                       EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id
                              WHERE er.series_id=sr.id AND mf.library_id=sr.library_id AND mf.is_available AND mf.tombstoned_at IS NULL)
                FROM series sr LEFT JOIN series_metadata sm ON sm.series_id=sr.id WHERE sr.library_id=$1
            ) metadata ORDER BY kind, id LIMIT 2001
        "#, library_id.0).fetch_all(&self.pool).await?;
        if rows.len() > SNAPSHOT_LIMIT {
            return Err(MediaError::InvalidMedia(
                "Library exceeds bounded snapshot limit".into(),
            ));
        }
        let rows = rows
            .into_iter()
            .map(|row| SnapshotRow {
                media_id: if row.kind == "movie" {
                    ferrex_model::MediaID::Movie(ferrex_model::MovieID(row.id))
                } else {
                    ferrex_model::MediaID::Series(ferrex_model::SeriesID(
                        row.id,
                    ))
                },
                title: row.title,
                year: row.year,
                genres: row.genres,
                summary: row.summary,
                runtime_minutes: row
                    .runtime_minutes
                    .and_then(|v| u32::try_from(v).ok()),
                available: row.available,
                synthetic_fields: Vec::new(),
            })
            .collect();
        let snapshot = crate::application::lab_selection::create_snapshot(
            owner,
            SnapshotCreateRequest {
                library_id,
                title,
                rows,
            },
        )?;
        self.create_snapshot(owner, &snapshot).await?;
        Ok(snapshot)
    }

    pub async fn get_snapshot(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> Result<Snapshot> {
        let row = sqlx::query!(
            "SELECT payload FROM lab_snapshots WHERE owner_id = $1 AND id = $2",
            owner,
            id
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(absent)?;
        let value: Snapshot = decode(row.payload)?;
        owner_matches(owner, value.owner_id)?;
        Ok(value)
    }
    pub async fn get_candidates(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> Result<CandidateCheckpoint> {
        let row = sqlx::query!("SELECT payload FROM lab_candidates WHERE owner_id = $1 AND id = $2", owner, id)
            .fetch_optional(&self.pool).await?.ok_or_else(absent)?;
        let value: CandidateCheckpoint = decode(row.payload)?;
        owner_matches(owner, value.owner_id)?;
        Ok(value)
    }
    pub async fn get_proposal(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> Result<Proposal> {
        let row = sqlx::query!(
            "SELECT payload FROM lab_proposals WHERE owner_id = $1 AND id = $2",
            owner,
            id
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(absent)?;
        let value: Proposal = decode(row.payload)?;
        owner_matches(owner, value.owner_id)?;
        Ok(value)
    }
    pub async fn list_snapshots(
        &self,
        owner: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Snapshot>> {
        let (limit, offset) = page(limit, offset)?;
        sqlx::query!("SELECT payload FROM lab_snapshots WHERE owner_id = $1 ORDER BY created_at DESC, id LIMIT $2 OFFSET $3", owner, limit, offset)
            .fetch_all(&self.pool).await?.into_iter().map(|row| decode(row.payload)).collect()
    }
    pub async fn list_proposals(
        &self,
        owner: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Proposal>> {
        let (limit, offset) = page(limit, offset)?;
        sqlx::query!("SELECT payload FROM lab_proposals WHERE owner_id = $1 ORDER BY created_at DESC, id LIMIT $2 OFFSET $3", owner, limit, offset)
            .fetch_all(&self.pool).await?.into_iter().map(|row| decode(row.payload)).collect()
    }
    pub async fn create_snapshot(
        &self,
        owner: Uuid,
        value: &Snapshot,
    ) -> Result<()> {
        owner_matches(owner, value.owner_id)?;
        lab_selection::validate_snapshot(value)?;
        let data = payload(value, 16 * 1024 * 1024)?;
        sqlx::query!("INSERT INTO lab_snapshots (owner_id,id,library_id,payload) VALUES ($1,$2,$3,$4)", owner, value.id, value.library_id.0, data)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn create_recipe(
        &self,
        owner: Uuid,
        value: &Recipe,
    ) -> Result<()> {
        owner_matches(owner, value.owner_id)?;
        lab_selection::validate_recipe(value)?;
        if value.revision != 1 {
            return Err(MediaError::InvalidMedia(
                "Initial recipe revision must be one".into(),
            ));
        }
        let data = payload(value, 1024 * 1024)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query!("INSERT INTO lab_recipe_heads (owner_id,id,revision) VALUES ($1,$2,1)", owner, value.id)
            .execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO lab_recipe_versions (owner_id,id,revision,snapshot_id,payload) VALUES ($1,$2,1,$3,$4)", owner, value.id, value.snapshot_id, data)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn update_recipe(
        &self,
        owner: Uuid,
        expected_revision: u64,
        value: &Recipe,
    ) -> Result<()> {
        owner_matches(owner, value.owner_id)?;
        lab_selection::validate_recipe(value)?;
        let expected = revision(expected_revision)?;
        let next = revision(value.revision)?;
        if expected.checked_add(1) != Some(next) {
            return Err(MediaError::InvalidMedia(
                "Recipe revision must increment once".into(),
            ));
        }
        let data = payload(value, 1024 * 1024)?;
        let mut tx = self.pool.begin().await?;
        let changed = sqlx::query!("UPDATE lab_recipe_heads SET revision = $3, updated_at = now() WHERE owner_id = $1 AND id = $2 AND revision = $4", owner, value.id, next, expected)
            .execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(MediaError::Conflict(
                "Recipe revision changed or recipe unavailable".into(),
            ));
        }
        sqlx::query!("INSERT INTO lab_recipe_versions (owner_id,id,revision,snapshot_id,payload) VALUES ($1,$2,$3,$4,$5)", owner, value.id, next, value.snapshot_id, data)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn get_recipe(&self, owner: Uuid, id: Uuid) -> Result<Recipe> {
        let row = sqlx::query!("SELECT v.payload FROM lab_recipe_versions v JOIN lab_recipe_heads h USING (owner_id,id,revision) WHERE v.owner_id = $1 AND v.id = $2", owner, id)
            .fetch_optional(&self.pool).await?.ok_or_else(absent)?;
        decode(row.payload)
    }
    pub async fn get_recipe_revision(
        &self,
        owner: Uuid,
        id: Uuid,
        version: u64,
    ) -> Result<Recipe> {
        let version = revision(version)?;
        let row = sqlx::query!("SELECT payload FROM lab_recipe_versions WHERE owner_id = $1 AND id = $2 AND revision = $3", owner, id, version)
            .fetch_optional(&self.pool).await?.ok_or_else(absent)?;
        decode(row.payload)
    }
    pub async fn list_recipes(
        &self,
        owner: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Recipe>> {
        let (limit, offset) = page(limit, offset)?;
        sqlx::query!("SELECT v.payload FROM lab_recipe_versions v JOIN lab_recipe_heads h USING (owner_id,id,revision) WHERE v.owner_id = $1 ORDER BY h.updated_at DESC, h.id LIMIT $2 OFFSET $3", owner, limit, offset)
            .fetch_all(&self.pool).await?.into_iter().map(|row| decode(row.payload)).collect()
    }
    pub async fn create_candidates(
        &self,
        owner: Uuid,
        value: &CandidateCheckpoint,
    ) -> Result<()> {
        owner_matches(owner, value.owner_id)?;
        let recipe = self
            .get_recipe_revision(owner, value.recipe_id, value.recipe_revision)
            .await?;
        let snapshot = self.get_snapshot(owner, value.snapshot_id).await?;
        lab_selection::validate_checkpoint(owner, &recipe, value)?;
        if lab_selection::build_candidates(owner, &recipe, &snapshot)?
            .content_hash
            != value.content_hash
        {
            return Err(MediaError::InvalidMedia(
                "Checkpoint does not reproduce snapshot eligibility".into(),
            ));
        }
        let version = revision(value.recipe_revision)?;
        let data = payload(value, 16 * 1024 * 1024)?;
        sqlx::query!("INSERT INTO lab_candidates (owner_id,id,snapshot_id,recipe_id,recipe_revision,payload) VALUES ($1,$2,$3,$4,$5,$6)", owner, value.id, value.snapshot_id, value.recipe_id, version, data)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn insert_proposal(
        &self,
        owner: Uuid,
        value: &Proposal,
    ) -> Result<()> {
        owner_matches(owner, value.owner_id)?;
        let version = revision(value.recipe_revision)?;
        let recipe = self
            .get_recipe_revision(owner, value.recipe_id, value.recipe_revision)
            .await?;
        let candidate = self.get_candidates(owner, value.candidate_id).await?;
        lab_selection::validate_checkpoint(owner, &recipe, &candidate)?;
        if value.candidate_hash != candidate.content_hash
            || value.snapshot_hash != candidate.snapshot_hash
            || value.policy != recipe.policy
        {
            return Err(MediaError::InvalidMedia(
                "Proposal checkpoint or policy mismatch".into(),
            ));
        }
        // Also rejects impossible locks/exclusions before reserving durable work.
        lab_selection::deterministic_selection(
            owner,
            &recipe,
            &candidate,
            &value.locked_refs,
            &value.excluded_refs,
        )?;
        if matches!(
            value.status,
            ProposalStatus::Queued | ProposalStatus::Running
        ) && (!value.items.is_empty()
            || !value.alternates.is_empty()
            || !value.selection_hash.is_empty())
        {
            return Err(MediaError::InvalidMedia(
                "Pending proposal must not contain a selection".into(),
            ));
        }
        if let Some(parent_id) = value.parent_id {
            let parent = self.get_proposal(owner, parent_id).await?;
            lab_selection::validate_fork(
                owner,
                &parent,
                &ProposalForkRequest {
                    expected_parent_hash: parent.selection_hash.clone(),
                    mode: value.mode,
                    locked_refs: value.locked_refs.clone(),
                    excluded_refs: value.excluded_refs.clone(),
                    items: (value.status == ProposalStatus::Succeeded
                        && value.mode == ProposalMode::Manual)
                        .then(|| {
                            value
                                .items
                                .iter()
                                .map(|i| i.reference.clone())
                                .collect()
                        }),
                },
            )?;
            if parent.candidate_id != value.candidate_id
                || parent.recipe_id != value.recipe_id
                || parent.recipe_revision != value.recipe_revision
            {
                return Err(MediaError::InvalidMedia(
                    "Fork must retain checkpoint and recipe revision".into(),
                ));
            }
        }
        let state = status(value.status);
        let data = payload(value, 1024 * 1024)?;
        if value.status == ProposalStatus::Succeeded {
            self.validate_accepted(owner, value).await?;
        }
        sqlx::query!("INSERT INTO lab_proposals (owner_id,id,recipe_id,recipe_revision,candidate_id,parent_id,status,payload) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)", owner, value.id, value.recipe_id, version, value.candidate_id, value.parent_id, state, data)
            .execute(&self.pool).await?;
        Ok(())
    }
    /// Compare-and-swap one execution state. Terminal attempts cannot be rewritten.
    pub async fn finish_proposal(
        &self,
        owner: Uuid,
        value: &Proposal,
    ) -> Result<()> {
        owner_matches(owner, value.owner_id)?;
        if matches!(
            value.status,
            ProposalStatus::Queued | ProposalStatus::Running
        ) {
            return Err(MediaError::InvalidMedia(
                "Expected terminal proposal".into(),
            ));
        }
        let previous = self.get_proposal(owner, value.id).await?;
        let mut immutable = value.clone();
        immutable.status = previous.status;
        immutable.items = previous.items.clone();
        immutable.alternates = previous.alternates.clone();
        immutable.selection_hash = previous.selection_hash.clone();
        immutable.error = previous.error.clone();
        if serde_json::to_value(&immutable)? != serde_json::to_value(&previous)?
        {
            return Err(MediaError::InvalidMedia(
                "Proposal execution identity changed".into(),
            ));
        }
        if value.status == ProposalStatus::Succeeded {
            self.validate_accepted(owner, value).await?;
        }
        let data = payload(value, 1024 * 1024)?;
        let state = status(value.status);
        let changed = sqlx::query!("UPDATE lab_proposals SET status=$3,payload=$4 WHERE owner_id=$1 AND id=$2 AND status IN ('queued','running')", owner, value.id, state, data)
            .execute(&self.pool).await?.rows_affected();
        if changed != 1 {
            return Err(MediaError::Conflict(
                "Proposal is already terminal".into(),
            ));
        }
        Ok(())
    }
    async fn validate_accepted(
        &self,
        owner: Uuid,
        proposal: &Proposal,
    ) -> Result<AcceptedSelection> {
        let recipe = self
            .get_recipe_revision(
                owner,
                proposal.recipe_id,
                proposal.recipe_revision,
            )
            .await?;
        // A removed library detaches the live FK while retaining immutable payload provenance.
        // That evidence remains readable, but can no longer authorize channel adoption.
        let scope = sqlx::query!(
            "SELECT library_id FROM lab_snapshots WHERE owner_id=$1 AND id=$2",
            owner,
            recipe.snapshot_id
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(absent)?;
        if scope.library_id.is_none() {
            return Err(MediaError::NotFound(
                "Snapshot library is no longer available".into(),
            ));
        }
        let snapshot = self.get_snapshot(owner, recipe.snapshot_id).await?;
        let candidate =
            self.get_candidates(owner, proposal.candidate_id).await?;
        if proposal.mode == ProposalMode::ModelChoice {
            let run_id = proposal.run_id.ok_or_else(|| {
                MediaError::InvalidMedia(
                    "Model proposal lacks execution evidence".into(),
                )
            })?;
            let run = sqlx::query!("SELECT status,library_id,metadata FROM intelligence_runs WHERE id=$1 AND user_id=$2", run_id, owner)
                .fetch_optional(&self.pool).await?.ok_or_else(absent)?;
            let checkpoint =
                &run.metadata["request_metadata"]["lab_checkpoint"];
            if run.status != "succeeded"
                || run.library_id != Some(snapshot.library_id.0)
                || checkpoint["candidate_id"].as_str()
                    != Some(candidate.id.to_string().as_str())
                || checkpoint["candidate_hash"].as_str()
                    != Some(candidate.content_hash.as_str())
                || checkpoint["schema_version"].as_u64() != Some(1)
                || checkpoint["recipe_id"].as_str()
                    != Some(recipe.id.to_string().as_str())
                || checkpoint["recipe_revision"].as_u64()
                    != Some(recipe.revision)
                || checkpoint["snapshot_hash"].as_str()
                    != Some(snapshot.content_hash.as_str())
                || checkpoint["selection_mode"].as_str() != Some("model_choice")
            {
                return Err(MediaError::InvalidMedia(
                    "Model execution does not match accepted checkpoint".into(),
                ));
            }
        }
        crate::application::lab_selection::accepted_selection(
            owner, &recipe, &snapshot, &candidate, proposal,
        )
    }
    pub async fn accepted_selection(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> Result<AcceptedSelection> {
        let proposal = self.get_proposal(owner, id).await?;
        self.validate_accepted(owner, &proposal).await
    }
    pub async fn insert_feedback(
        &self,
        owner: Uuid,
        value: &Feedback,
    ) -> Result<()> {
        owner_matches(owner, value.owner_id)?;
        let proposal =
            self.get_proposal(owner, value.request.proposal_id).await?;
        lab_selection::validate_feedback(&value.request, &proposal)?;
        for reference in value
            .request
            .keep_refs
            .iter()
            .chain(&value.request.remove_refs)
        {
            if !proposal
                .items
                .iter()
                .chain(&proposal.alternates)
                .any(|item| &item.reference == reference)
            {
                return Err(MediaError::InvalidMedia(
                    "Feedback reference is outside proposal".into(),
                ));
            }
        }
        if value
            .request
            .relevance
            .is_some_and(|n| !(1..=5).contains(&n))
            || value
                .request
                .cohesion
                .is_some_and(|n| !(1..=5).contains(&n))
            || value.request.note.len() > 4096
        {
            return Err(MediaError::InvalidMedia(
                "Invalid feedback ratings or note".into(),
            ));
        }
        let data = payload(value, 1024 * 1024)?;
        sqlx::query!("INSERT INTO lab_feedback (owner_id,id,proposal_id,compared_proposal_id,payload) VALUES ($1,$2,$3,$4,$5)", owner, value.id, value.request.proposal_id, value.request.compared_proposal_id, data)
            .execute(&self.pool).await?;
        Ok(())
    }
    pub async fn list_feedback(
        &self,
        owner: Uuid,
        proposal: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<Feedback>> {
        let (limit, offset) = page(limit, offset)?;
        sqlx::query!("SELECT payload FROM lab_feedback WHERE owner_id=$1 AND proposal_id=$2 ORDER BY created_at, id LIMIT $3 OFFSET $4", owner, proposal, limit, offset)
            .fetch_all(&self.pool).await?.into_iter().map(|row| decode(row.payload)).collect()
    }
}
