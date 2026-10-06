//! Transactional live collection heads. Network/model work happens before commit.
use crate::application::intelligence_runtime::semantic_discovery::validate_discovery_request;
use crate::{
    api::types::{
        collections::CollectionId, live_collections::*,
        semantic_discovery::DiscoveryProposal,
    },
    domain::content_access::AuthorizedCorpus,
    error::{MediaError, Result},
};
use chrono::Utc;
use ferrex_model::{MediaID, MovieID, SeriesID};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

mod creation;

#[derive(Debug, Clone)]
pub struct LiveCollectionRepository {
    pool: PgPool,
}

fn conflict() -> MediaError {
    MediaError::Conflict(
        "Live collection changed; reload before applying this operation".into(),
    )
}
fn absent() -> MediaError {
    MediaError::NotFound("Live collection".into())
}
fn hash(value: &impl serde::Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn kind_id(media: MediaID) -> Result<(&'static str, Uuid)> {
    match media {
        MediaID::Movie(id) => Ok(("movie", id.0)),
        MediaID::Series(id) => Ok(("series", id.0)),
        _ => Err(MediaError::InvalidMedia(
            "Live discovery collections contain movies and series".into(),
        )),
    }
}

impl LiveCollectionRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn refresh_job(
        &self,
        owner: Uuid,
        request: Uuid,
    ) -> Result<Option<LiveRefreshJob>> {
        let row=sqlx::query!("SELECT collection_id,expected,proposal_id,run_id,lease_id,status,error FROM live_collection_refresh_jobs WHERE owner_id=$1 AND request_id=$2",owner,request).fetch_optional(&self.pool).await?;
        row.map(|row| {
            Ok(LiveRefreshJob {
                request_id: request,
                collection_id: CollectionId(row.collection_id),
                expected: serde_json::from_value(row.expected)?,
                proposal_id: row.proposal_id,
                run_id: row.run_id,
                lease_id: row.lease_id,
                status: row.status,
                error: row.error,
            })
        })
        .transpose()
    }

    pub async fn record_job(
        &self,
        owner: Uuid,
        job: &LiveRefreshJob,
    ) -> Result<()> {
        sqlx::query!("INSERT INTO live_collection_refresh_jobs(owner_id,request_id,collection_id,expected,proposal_id,run_id,lease_id) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(owner_id,request_id) DO NOTHING",owner,job.request_id,job.collection_id.0,serde_json::to_value(job.expected)?,job.proposal_id,job.run_id,job.lease_id).execute(&self.pool).await?;
        let existing = self
            .refresh_job(owner, job.request_id)
            .await?
            .ok_or_else(absent)?;
        if existing.collection_id != job.collection_id
            || existing.expected != job.expected
            || existing.proposal_id != job.proposal_id
            || existing.run_id != job.run_id
            || existing.lease_id != job.lease_id
        {
            return Err(conflict());
        }
        Ok(())
    }

    pub async fn finish_job(
        &self,
        owner: Uuid,
        request: Uuid,
        succeeded: bool,
    ) -> Result<()> {
        let status = if succeeded { "succeeded" } else { "failed" };
        let error = if succeeded {
            None
        } else {
            Some(
                "Refresh could not be committed; retained the previous collection",
            )
        };
        sqlx::query!("UPDATE live_collection_refresh_jobs SET status=$3,error=$4,finished_at=now() WHERE owner_id=$1 AND request_id=$2 AND status='running'",owner,request,status,error).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn pending_jobs(&self) -> Result<Vec<(Uuid, Uuid)>> {
        Ok(sqlx::query!("SELECT owner_id,request_id FROM live_collection_refresh_jobs WHERE status='running' ORDER BY created_at LIMIT 100").fetch_all(&self.pool).await?.into_iter().map(|row|(row.owner_id,row.request_id)).collect())
    }

    pub async fn refresh_request(
        &self,
        corpus: &AuthorizedCorpus,
        collection: CollectionId,
        request: RefreshLiveCollectionRequest,
    ) -> Result<crate::api::types::semantic_discovery::DiscoveryRequest> {
        let state = self.state(corpus.account_id(), collection).await?;
        if state.archived || state.version != request.expected {
            return Err(conflict());
        }
        let mut discovery = state.policy.discovery;
        if discovery.pipeline.is_some() {
            return Err(MediaError::InvalidMedia("Experimental paid collection refresh requires a separate enabled budget policy".into()));
        }
        discovery.request_id = request.request_id;
        let mut tx = self.pool.begin().await?;
        Self::verify_authority(&mut tx, corpus).await?;
        discovery.pinned_media_ids =
            Self::eligible(&mut tx, corpus, &state.pinned).await?;
        for id in state.excluded {
            if !discovery.filters.exclude_media_ids.contains(&id) {
                discovery.filters.exclude_media_ids.push(id);
            }
        }
        validate_discovery_request(&discovery)?;
        Ok(discovery)
    }

    pub async fn state(
        &self,
        owner: Uuid,
        collection: CollectionId,
    ) -> Result<LiveCollectionState> {
        let row = sqlx::query!(r#"SELECT h.policy_revision,h.membership_revision,h.overlay_revision,
            h.policy,h.pinned,h.excluded,h.members,h.next_refresh_at,d.archived_at
            FROM live_collection_heads h JOIN collection_definitions d ON d.id=h.collection_id
            WHERE h.collection_id=$1 AND h.owner_id=$2 AND d.deleted_at IS NULL"#, collection.0,owner)
            .fetch_optional(&self.pool).await?.ok_or_else(absent)?;
        Ok(LiveCollectionState {
            collection_id: collection,
            version: LiveCollectionVersion {
                policy: row.policy_revision,
                membership: row.membership_revision,
                overlay: row.overlay_revision,
            },
            policy: serde_json::from_value(row.policy)?,
            pinned: serde_json::from_value(row.pinned)?,
            excluded: serde_json::from_value(row.excluded)?,
            members: serde_json::from_value(row.members)?,
            archived: row.archived_at.is_some(),
            next_refresh_at: row.next_refresh_at,
        })
    }

    pub async fn exists(&self, collection: CollectionId) -> Result<bool> {
        Ok(sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM live_collection_heads WHERE collection_id=$1)",collection.0)
            .fetch_one(&self.pool).await?.unwrap_or(false))
    }

    async fn lock_collection(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        collection: CollectionId,
    ) -> Result<i64> {
        let row=sqlx::query!("SELECT revision,archived_at,owner_user_id,kind,visibility FROM collection_definitions WHERE id=$1 AND deleted_at IS NULL FOR UPDATE",collection.0)
            .fetch_optional(&mut **tx).await?.ok_or_else(absent)?;
        if row.owner_user_id != Some(owner) {
            return Err(absent());
        }
        if row.archived_at.is_some() {
            return Err(MediaError::Conflict(
                "Archived collection refresh is paused".into(),
            ));
        }
        if row.kind != "manual" || row.visibility != "private" {
            return Err(MediaError::InvalidMedia(
                "Live policy requires an owned private movie/series collection"
                    .into(),
            ));
        }
        Ok(row.revision)
    }

    async fn verify_authority(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
    ) -> Result<()> {
        // Share locks fence administrator policy updates and library deletion until
        // the membership revision has been published atomically.
        let user = sqlx::query!(
            "SELECT is_active FROM users WHERE id=$1 FOR SHARE",
            corpus.account_id()
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(absent)?;
        if !user.is_active {
            return Err(absent());
        }
        let policy=sqlx::query!("SELECT revision FROM account_content_policies WHERE account_id=$1 FOR SHARE",corpus.account_id())
            .fetch_optional(&mut **tx).await?.ok_or_else(absent)?;
        let server=sqlx::query!("SELECT server_id,corpus_revision FROM content_access_server WHERE singleton=true FOR SHARE")
            .fetch_one(&mut **tx).await?;
        if policy.revision != corpus.policy_revision()
            || server.server_id != corpus.server_id()
            || server.corpus_revision != corpus.corpus_revision()
        {
            return Err(MediaError::Conflict(
                "Library access changed during refresh".into(),
            ));
        }
        Ok(())
    }

    async fn replay(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        request: Uuid,
        collection: CollectionId,
        payload_hash: &str,
    ) -> Result<Option<LiveCollectionReceipt>> {
        if let Some(row)=sqlx::query!("SELECT collection_id,payload_hash,receipt FROM live_collection_receipts WHERE owner_id=$1 AND request_id=$2",owner,request)
            .fetch_optional(&mut **tx).await? {
            if row.collection_id!=collection.0 || row.payload_hash!=payload_hash { return Err(conflict()); }
            let mut receipt:LiveCollectionReceipt=serde_json::from_value(row.receipt)?;
            receipt.replayed=true;
            return Ok(Some(receipt));
        }
        Ok(None)
    }

    async fn receipt(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        payload_hash: &str,
        receipt: &LiveCollectionReceipt,
    ) -> Result<()> {
        let body = serde_json::to_value(receipt)?;
        sqlx::query!("INSERT INTO live_collection_receipts(owner_id,request_id,collection_id,payload_hash,receipt) VALUES($1,$2,$3,$4,$5)",owner,receipt.request_id,receipt.collection_id.0,payload_hash,body)
            .execute(&mut **tx).await?;
        Ok(())
    }

    pub async fn accept_policy(
        &self,
        corpus: &AuthorizedCorpus,
        collection: CollectionId,
        request: AcceptLivePolicyRequest,
    ) -> Result<LiveCollectionReceipt> {
        validate_discovery_request(&request.policy.discovery)?;
        if request.policy.discovery.pipeline.is_some() {
            return Err(MediaError::InvalidMedia("Experimental paid collection policy refresh requires a separate enabled budget policy".into()));
        }
        if !(15..=43_200).contains(&request.policy.refresh_interval_minutes) {
            return Err(MediaError::InvalidMedia(
                "Invalid live policy prompt, target or refresh interval".into(),
            ));
        }
        if request.policy.discovery.use_watch_history {
            return Err(MediaError::InvalidMedia("Live refresh does not retain watch-history consent; use an explicit interactive discovery request".into()));
        }
        if !request.policy.discovery.pinned_media_ids.is_empty() {
            return Err(MediaError::InvalidMedia("Use durable collection pins instead of embedding pins in a live policy".into()));
        }
        if !request
            .policy
            .discovery
            .library_ids
            .iter()
            .all(|id| corpus.permits_library(*id))
        {
            return Err(absent());
        }
        let owner = corpus.account_id();
        let payload_hash = hash(&("accept", collection, &request))?;
        let mut tx = self.pool.begin().await?;
        let revision =
            Self::lock_collection(&mut tx, owner, collection).await?;
        if let Some(receipt) = Self::replay(
            &mut tx,
            owner,
            request.request_id,
            collection,
            &payload_hash,
        )
        .await?
        {
            return Ok(receipt);
        }
        Self::verify_authority(&mut tx, corpus).await?;
        if revision != request.expected_collection_revision {
            return Err(conflict());
        }
        let current=sqlx::query!("SELECT policy_revision,membership_revision,overlay_revision FROM live_collection_heads WHERE collection_id=$1 FOR UPDATE",collection.0)
            .fetch_optional(&mut *tx).await?;
        let current = current
            .map(|r| LiveCollectionVersion {
                policy: r.policy_revision,
                membership: r.membership_revision,
                overlay: r.overlay_revision,
            })
            .unwrap_or_default();
        if current != request.expected {
            return Err(conflict());
        }
        let initial = if current.policy == 0 {
            let rows=sqlx::query!("SELECT media_type::text AS kind,media_id FROM collection_manual_memberships WHERE collection_id=$1 ORDER BY position_key,id",collection.0).fetch_all(&mut *tx).await?;
            rows.into_iter()
                .map(|r| match r.kind.as_deref().unwrap_or("") {
                    "movie" => Ok(MediaID::Movie(MovieID(r.media_id))),
                    "series" => Ok(MediaID::Series(SeriesID(r.media_id))),
                    _ => Err(MediaError::InvalidMedia(
                        "Only movie/series collections can become live".into(),
                    )),
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let existing_pins = if current.policy == 0 {
            initial.clone()
        } else {
            let row=sqlx::query!("SELECT pinned FROM live_collection_heads WHERE collection_id=$1",collection.0).fetch_one(&mut *tx).await?;
            serde_json::from_value(row.pinned)?
        };
        if existing_pins.len() > request.policy.discovery.target_count {
            return Err(MediaError::InvalidMedia(
                "Target count must accommodate every explicit pin".into(),
            ));
        }
        let mut effective = request.policy.discovery.clone();
        effective.pinned_media_ids = existing_pins;
        if current.policy > 0 {
            let row=sqlx::query!("SELECT excluded FROM live_collection_heads WHERE collection_id=$1",collection.0).fetch_one(&mut *tx).await?;
            let excluded: Vec<MediaID> = serde_json::from_value(row.excluded)?;
            for id in excluded {
                if !effective.filters.exclude_media_ids.contains(&id) {
                    effective.filters.exclude_media_ids.push(id);
                }
            }
        }
        validate_discovery_request(&effective)?;
        self.validate_pins(&mut tx, corpus, &effective).await?;
        let (previous, previous_generated): (Vec<MediaID>, Vec<MediaID>) =
            if current.policy == 0 {
                (initial.clone(), vec![])
            } else {
                let row=sqlx::query!("SELECT members,generated_members FROM live_collection_heads WHERE collection_id=$1",collection.0).fetch_one(&mut *tx).await?;
                (
                    serde_json::from_value(row.members)?,
                    serde_json::from_value(row.generated_members)?,
                )
            };
        let mut members = self
            .filter_member_ids(&mut tx, corpus, &effective, &previous)
            .await?;
        members.truncate(effective.target_count);
        // Keep generated identities separately so clearing an overlay can
        // restore a still-valid selection, but never resurrect a hard violation.
        let generated = self
            .filter_member_ids(
                &mut tx,
                corpus,
                &request.policy.discovery,
                &previous_generated,
            )
            .await?;
        let changed = members != previous;
        let version = LiveCollectionVersion {
            policy: current.policy + 1,
            membership: current.membership + i64::from(changed),
            ..current
        };
        let policy = serde_json::to_value(&request.policy)?;
        sqlx::query!("INSERT INTO live_collection_heads(collection_id,owner_id,policy_revision,policy) VALUES($1,$2,$3,$4) ON CONFLICT(collection_id) DO UPDATE SET policy_revision=EXCLUDED.policy_revision,policy=EXCLUDED.policy,next_refresh_at=now(),lease_id=NULL,lease_until=NULL,updated_at=now()",collection.0,owner,version.policy,policy)
            .execute(&mut *tx).await?;
        if current.policy == 0 {
            let pins = serde_json::to_value(&initial)?;
            sqlx::query!("UPDATE live_collection_heads SET pinned=$2,members=$2 WHERE collection_id=$1",collection.0,pins).execute(&mut *tx).await?;
            sqlx::query!("INSERT INTO live_collection_overlay_versions(collection_id,revision,pinned,excluded) VALUES($1,0,$2,'[]')",collection.0,pins).execute(&mut *tx).await?;
        }
        sqlx::query!("INSERT INTO live_collection_policy_versions(collection_id,revision,owner_id,policy) VALUES($1,$2,$3,$4)",collection.0,version.policy,owner,policy)
            .execute(&mut *tx).await?;
        sqlx::query!("UPDATE live_collection_heads SET membership_revision=$2,members=$3,generated_members=$4 WHERE collection_id=$1",collection.0,version.membership,serde_json::to_value(&members)?,serde_json::to_value(&generated)?).execute(&mut *tx).await?;
        if changed {
            Self::publish_members(
                &mut tx, corpus, collection, version, &members, None,
            )
            .await?;
        } else {
            sqlx::query!("UPDATE collection_definitions SET revision=revision+1,etag='collection:'||id::text||':v'||(revision+1)::text,updated_at=now() WHERE id=$1",collection.0).execute(&mut *tx).await?;
        }
        let receipt = LiveCollectionReceipt {
            request_id: request.request_id,
            collection_id: collection,
            version,
            added: vec![],
            removed: previous
                .iter()
                .filter(|id| !members.contains(id))
                .copied()
                .collect(),
            withheld_pins: effective
                .pinned_media_ids
                .iter()
                .filter(|id| !members.contains(id))
                .count(),
            reason: "Accepted live policy".into(),
            replayed: false,
        };
        Self::receipt(&mut tx, owner, &payload_hash, &receipt).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn update_overlay(
        &self,
        corpus: &AuthorizedCorpus,
        collection: CollectionId,
        request: UpdateLiveOverlayRequest,
    ) -> Result<LiveCollectionReceipt> {
        kind_id(request.media_id)?;
        let owner = corpus.account_id();
        let payload_hash = hash(&("overlay", collection, &request))?;
        let mut tx = self.pool.begin().await?;
        let collection_revision =
            Self::lock_collection(&mut tx, owner, collection).await?;
        if let Some(receipt) = Self::replay(
            &mut tx,
            owner,
            request.request_id,
            collection,
            &payload_hash,
        )
        .await?
        {
            return Ok(receipt);
        }
        if request
            .expected_collection_revision
            .is_some_and(|expected| expected != collection_revision)
        {
            return Err(conflict());
        }
        Self::verify_authority(&mut tx, corpus).await?;
        let row=sqlx::query!("SELECT policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members,generated_members,lease_id,lease_until FROM live_collection_heads WHERE collection_id=$1 AND owner_id=$2 FOR UPDATE",collection.0,owner)
            .fetch_optional(&mut *tx).await?.ok_or_else(absent)?;
        let mut version = LiveCollectionVersion {
            policy: row.policy_revision,
            membership: row.membership_revision,
            overlay: row.overlay_revision,
        };
        if version != request.expected {
            return Err(conflict());
        }
        let mut pinned: Vec<MediaID> = serde_json::from_value(row.pinned)?;
        let already_pinned = pinned.contains(&request.media_id);
        let mut excluded: Vec<MediaID> = serde_json::from_value(row.excluded)?;
        let previous: Vec<MediaID> = serde_json::from_value(row.members)?;
        let eligible =
            Self::eligible(&mut tx, corpus, &[request.media_id]).await?;
        if request.action != LiveOverlayAction::Clear && eligible.is_empty() {
            return Err(absent());
        }
        pinned.retain(|id| *id != request.media_id);
        excluded.retain(|id| *id != request.media_id);
        match request.action {
            LiveOverlayAction::Pin => pinned.push(request.media_id),
            LiveOverlayAction::Exclude => excluded.push(request.media_id),
            LiveOverlayAction::Clear => {}
        }
        let policy: LiveCollectionPolicy = serde_json::from_value(row.policy)?;
        let mut effective = policy.discovery.clone();
        effective.pinned_media_ids = pinned.clone();
        for id in &excluded {
            if !effective.filters.exclude_media_ids.contains(id) {
                effective.filters.exclude_media_ids.push(*id);
            }
        }
        validate_discovery_request(&effective)?;
        if request.action == LiveOverlayAction::Pin {
            self.validate_pins(&mut tx, corpus, &effective).await?;
        }
        let generated: Vec<MediaID> =
            serde_json::from_value(row.generated_members)?;
        let mut members = pinned.clone();
        for id in generated {
            if !members.contains(&id) && !excluded.contains(&id) {
                members.push(id);
            }
        }
        members = self
            .filter_member_ids(&mut tx, corpus, &effective, &members)
            .await?;
        members.truncate(policy.discovery.target_count);
        version.overlay += 1;
        version.membership += 1;
        sqlx::query!("UPDATE live_collection_heads SET overlay_revision=$2,membership_revision=$3,pinned=$4,excluded=$5,members=$6,next_refresh_at=now(),updated_at=now() WHERE collection_id=$1",collection.0,version.overlay,version.membership,serde_json::to_value(&pinned)?,serde_json::to_value(&excluded)?,serde_json::to_value(&members)?).execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO live_collection_overlay_versions(collection_id,revision,pinned,excluded) VALUES($1,$2,$3,$4)",collection.0,version.overlay,serde_json::to_value(&pinned)?,serde_json::to_value(&excluded)?).execute(&mut *tx).await?;
        Self::publish_members(
            &mut tx, corpus, collection, version, &members, None,
        )
        .await?;
        let receipt = Self::membership_receipt(
            request.request_id,
            collection,
            version,
            &previous,
            &members,
            pinned.iter().filter(|id| !members.contains(id)).count(),
            match request.action {
                LiveOverlayAction::Pin if already_pinned => {
                    "Title was already pinned"
                }
                LiveOverlayAction::Pin => "Pinned title",
                LiveOverlayAction::Exclude => "Excluded title",
                LiveOverlayAction::Clear => "Cleared explicit pin/exclusion",
            },
        );
        Self::receipt(&mut tx, owner, &payload_hash, &receipt).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    /// Bridge the original one-title Save/Undo contract to live overlays. The
    /// expected definition revision makes retries recover the same receipt.
    pub async fn legacy_overlay(
        &self,
        corpus: &AuthorizedCorpus,
        collection: CollectionId,
        expected_revision: i64,
        media_id: MediaID,
        action: LiveOverlayAction,
    ) -> Result<LiveCollectionReceipt> {
        let digest = Sha256::digest(serde_json::to_vec(&(
            "legacy_overlay",
            corpus.account_id(),
            collection,
            expected_revision,
            media_id,
            action,
        ))?);
        let mut bytes = [0_u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        let request_id = Uuid::from_bytes(bytes);
        let state = self.state(corpus.account_id(), collection).await?;
        let row = sqlx::query!("SELECT receipt FROM live_collection_receipts WHERE owner_id=$1 AND request_id=$2 AND collection_id=$3",corpus.account_id(),request_id,collection.0)
            .fetch_optional(&self.pool).await?;
        if let Some(row) = row {
            let mut receipt: LiveCollectionReceipt =
                serde_json::from_value(row.receipt)?;
            receipt.replayed = true;
            return Ok(receipt);
        }
        self.update_overlay(
            corpus,
            collection,
            UpdateLiveOverlayRequest {
                request_id,
                expected: state.version,
                media_id,
                action,
                expected_collection_revision: Some(expected_revision),
            },
        )
        .await
    }

    /// Accept only a server-persisted, validated proposal. HTTP callers cannot
    /// supply a membership list to this boundary.
    pub async fn commit_refresh(
        &self,
        corpus: &AuthorizedCorpus,
        collection: CollectionId,
        request_id: Uuid,
        expected: LiveCollectionVersion,
        proposal: &DiscoveryProposal,
        lease: Option<Uuid>,
    ) -> Result<LiveCollectionReceipt> {
        if proposal.owner_id != corpus.account_id()
            || proposal.policy_revision != corpus.policy_revision()
            || proposal.corpus_revision != corpus.corpus_revision()
        {
            return Err(conflict());
        }
        let owner = corpus.account_id();
        let payload_hash =
            hash(&("refresh", collection, expected, proposal.id))?;
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
            .execute(&mut *tx)
            .await?;
        // Acquire before the first snapshot read. These short, bounded commit
        // locks also fence missing metadata rows and genre insertion/deletion.
        // Provider work and corpus retrieval happen outside this transaction.
        sqlx::query!("SET LOCAL lock_timeout = '2s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query!("LOCK TABLE movie_references,movie_metadata,movie_genres,series,series_metadata,series_genres,episode_references,media_files IN SHARE MODE").execute(&mut *tx).await?;
        Self::lock_collection(&mut tx, owner, collection).await?;
        if let Some(receipt) =
            Self::replay(&mut tx, owner, request_id, collection, &payload_hash)
                .await?
        {
            return Ok(receipt);
        }
        Self::verify_authority(&mut tx, corpus).await?;
        let persisted=sqlx::query!("SELECT proposal FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2 AND status='succeeded'",proposal.id,owner).fetch_optional(&mut *tx).await?.ok_or_else(absent)?;
        if persisted.proposal != Some(serde_json::to_value(proposal)?) {
            return Err(conflict());
        }
        super::semantic_discovery::SemanticDiscoveryRepository::new(
            self.pool.clone(),
        )
        .revalidate_proposal_in_transaction(&mut tx, corpus, proposal)
        .await?;
        let row=sqlx::query!("SELECT policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members,lease_id,lease_until FROM live_collection_heads WHERE collection_id=$1 AND owner_id=$2 FOR UPDATE",collection.0,owner)
            .fetch_optional(&mut *tx).await?.ok_or_else(absent)?;
        let mut version = LiveCollectionVersion {
            policy: row.policy_revision,
            membership: row.membership_revision,
            overlay: row.overlay_revision,
        };
        if version != expected {
            return Err(conflict());
        }
        if let Some(lease) = lease {
            if row.lease_id != Some(lease)
                || row.lease_until.is_none_or(|until| until <= Utc::now())
            {
                return Err(conflict());
            }
        }
        let policy: LiveCollectionPolicy = serde_json::from_value(row.policy)?;
        let pins: Vec<MediaID> = serde_json::from_value(row.pinned)?;
        let excluded: Vec<MediaID> = serde_json::from_value(row.excluded)?;
        let previous: Vec<MediaID> = serde_json::from_value(row.members)?;
        let mut expected_request = policy.discovery.clone();
        expected_request.request_id = proposal.request.request_id;
        expected_request.pinned_media_ids =
            Self::eligible(&mut tx, corpus, &pins).await?;
        for id in &excluded {
            if !expected_request.filters.exclude_media_ids.contains(id) {
                expected_request.filters.exclude_media_ids.push(*id);
            }
        }
        if serde_json::to_value(&expected_request)?
            != serde_json::to_value(&proposal.request)?
        {
            return Err(MediaError::Conflict(
                "Proposal does not match the accepted live policy and overlays"
                    .into(),
            ));
        }
        let mut proposed = pins.clone();
        for choice in &proposal.choices {
            if !proposed.contains(&choice.media_id) {
                proposed.push(choice.media_id);
            }
        }
        proposed.retain(|id| !excluded.contains(id));
        let members = Self::eligible(&mut tx, corpus, &proposed).await?;
        let generated: Vec<MediaID> = proposal
            .choices
            .iter()
            .map(|choice| choice.media_id)
            .filter(|id| !pins.contains(id))
            .collect();
        version.membership += 1;
        let next = Utc::now()
            + chrono::Duration::minutes(i64::from(
                policy.refresh_interval_minutes,
            ));
        sqlx::query!("UPDATE live_collection_heads SET membership_revision=$2,members=$3,next_refresh_at=$4,generated_members=$5,lease_id=NULL,lease_until=NULL,updated_at=now() WHERE collection_id=$1",collection.0,version.membership,serde_json::to_value(&members)?,next,serde_json::to_value(&generated)?).execute(&mut *tx).await?;
        Self::publish_members(
            &mut tx,
            corpus,
            collection,
            version,
            &members,
            Some(proposal.id),
        )
        .await?;
        let receipt = Self::membership_receipt(
            request_id,
            collection,
            version,
            &previous,
            &members,
            pins.iter().filter(|id| !members.contains(id)).count(),
            "Refreshed under accepted live policy",
        );
        Self::receipt(&mut tx, owner, &payload_hash, &receipt).await?;
        sqlx::query!("UPDATE live_collection_refresh_jobs SET status='succeeded',error=NULL,finished_at=now() WHERE owner_id=$1 AND request_id=$2 AND collection_id=$3 AND proposal_id=$4 AND status='running'",owner,request_id,collection.0,proposal.id).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    fn membership_receipt(
        request_id: Uuid,
        collection_id: CollectionId,
        version: LiveCollectionVersion,
        previous: &[MediaID],
        members: &[MediaID],
        withheld_pins: usize,
        reason: &str,
    ) -> LiveCollectionReceipt {
        LiveCollectionReceipt {
            request_id,
            collection_id,
            version,
            added: members
                .iter()
                .filter(|id| !previous.contains(id))
                .copied()
                .collect(),
            removed: previous
                .iter()
                .filter(|id| !members.contains(id))
                .copied()
                .collect(),
            withheld_pins,
            reason: reason.into(),
            replayed: false,
        }
    }

    async fn filter_member_ids(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        request: &crate::api::types::semantic_discovery::DiscoveryRequest,
        ids: &[MediaID],
    ) -> Result<Vec<MediaID>> {
        let evidence =
            super::semantic_discovery::SemanticDiscoveryRepository::new(
                self.pool.clone(),
            )
            .evidence_for_ids_in_transaction(
                tx,
                corpus,
                &request.library_ids,
                ids,
                false,
            )
            .await?;
        let allowed:std::collections::HashSet<_>=evidence.into_iter()
            .filter(|row|crate::application::intelligence_runtime::semantic_discovery::matches_hard_filters(&request.filters,&row.evidence.metadata))
            .map(|row|row.evidence.metadata.media_id).collect();
        Ok(ids
            .iter()
            .copied()
            .filter(|id| allowed.contains(id))
            .collect())
    }

    async fn validate_pins(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        request: &crate::api::types::semantic_discovery::DiscoveryRequest,
    ) -> Result<()> {
        let pins =
            Self::eligible(tx, corpus, &request.pinned_media_ids).await?;
        let evidence =
            super::semantic_discovery::SemanticDiscoveryRepository::new(
                self.pool.clone(),
            )
            .evidence_for_ids_in_transaction(
                tx,
                corpus,
                &request.library_ids,
                &pins,
                false,
            )
            .await?;
        if evidence.len()!=pins.len() || evidence.iter().any(|row|!crate::application::intelligence_runtime::semantic_discovery::matches_hard_filters(&request.filters,&row.evidence.metadata)){
            return Err(MediaError::InvalidMedia("Explicit pins must satisfy the accepted library and exact content filters".into()));
        }
        Ok(())
    }

    async fn eligible(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        ids: &[MediaID],
    ) -> Result<Vec<MediaID>> {
        let libraries: Vec<Uuid> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let movie_ids: Vec<Uuid> = ids
            .iter()
            .filter_map(|id| {
                if let MediaID::Movie(id) = id {
                    Some(id.0)
                } else {
                    None
                }
            })
            .collect();
        let series_ids: Vec<Uuid> = ids
            .iter()
            .filter_map(|id| {
                if let MediaID::Series(id) = id {
                    Some(id.0)
                } else {
                    None
                }
            })
            .collect();
        let movies=sqlx::query_scalar!("SELECT mr.id FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id WHERE mr.id=ANY($1) AND mr.library_id=ANY($2) AND mf.is_available AND mf.tombstoned_at IS NULL",&movie_ids,&libraries).fetch_all(&mut **tx).await?;
        let series=sqlx::query_scalar!("SELECT s.id FROM series s WHERE s.id=ANY($1) AND s.library_id=ANY($2) AND EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL)",&series_ids,&libraries).fetch_all(&mut **tx).await?;
        Ok(ids
            .iter()
            .filter(|id| match id {
                MediaID::Movie(id) => movies.contains(&id.0),
                MediaID::Series(id) => series.contains(&id.0),
                _ => false,
            })
            .copied()
            .collect())
    }

    async fn publish_members(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        collection: CollectionId,
        version: LiveCollectionVersion,
        members: &[MediaID],
        proposal: Option<Uuid>,
    ) -> Result<()> {
        sqlx::query!("INSERT INTO live_collection_membership_versions(collection_id,revision,policy_revision,overlay_revision,access_revision,corpus_revision,members,source_proposal_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",collection.0,version.membership,version.policy,version.overlay,corpus.policy_revision(),corpus.corpus_revision(),serde_json::to_value(members)?,proposal).execute(&mut **tx).await?;
        // The legacy browse projection changes in the same transaction. Channels
        // retain their already materialized occurrence IDs and are never touched.
        let writer = format!("{}:{}", collection.0, version.membership);
        sqlx::query!(
            "SELECT set_config('ferrex.live_membership_writer',$1,true)",
            writer
        )
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query!(
            "DELETE FROM collection_manual_memberships WHERE collection_id=$1",
            collection.0
        )
        .execute(&mut **tx)
        .await?;
        for (position, media) in members.iter().enumerate() {
            let (kind, id) = kind_id(*media)?;
            let key = format!("{kind}:{id}");
            let position = position as i64;
            sqlx::query!("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key,added_by,metadata) VALUES($1,$2,$3::text::media_type,$4,$5::bigint::numeric,$6,$7)",collection.0,key,kind,id,position,corpus.account_id(),json!({"live_membership_revision":version.membership})).execute(&mut **tx).await?;
        }
        sqlx::query!("UPDATE collection_definitions SET revision=revision+1,etag='collection:'||id::text||':v'||(revision+1)::text,updated_at=now() WHERE id=$1",collection.0).execute(&mut **tx).await?;
        Ok(())
    }

    pub async fn history(
        &self,
        owner: Uuid,
        collection: CollectionId,
        before: Option<LiveHistoryCursor>,
    ) -> Result<LiveCollectionHistoryPage> {
        self.state(owner, collection).await?;
        let before_at = before.as_ref().map(|cursor| cursor.at);
        let before_id = before.as_ref().map(|cursor| cursor.request_id);
        let rows=sqlx::query!("SELECT created_at,request_id,receipt FROM live_collection_receipts WHERE owner_id=$1 AND collection_id=$2 AND ($3::timestamptz IS NULL OR (created_at,request_id)<($3,$4::uuid)) ORDER BY created_at DESC,request_id DESC LIMIT 101",owner,collection.0,before_at,before_id)
            .fetch_all(&self.pool).await?;
        let next_cursor = if rows.len() > 100 {
            rows.get(99).map(|row| LiveHistoryCursor {
                at: row.created_at,
                request_id: row.request_id,
            })
        } else {
            None
        };
        let entries = rows
            .into_iter()
            .take(100)
            .map(|row| {
                Ok(LiveCollectionHistoryEntry {
                    at: row.created_at,
                    receipt: serde_json::from_value(row.receipt)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(LiveCollectionHistoryPage {
            entries,
            next_cursor,
        })
    }

    /// One durable lease across all server workers. Interactive work is reserved
    /// separately before dispatch; an expired lease allows safe restart recovery.
    pub async fn claim_due(
        &self,
    ) -> Result<Option<(Uuid, CollectionId, Uuid)>> {
        let lease = Uuid::now_v7();
        let mut tx = self.pool.begin().await?;
        sqlx::query!("UPDATE live_refresh_dispatch SET nonce=nonce+1 WHERE singleton=true").execute(&mut *tx).await?;
        let row=sqlx::query!(r#"UPDATE live_collection_heads h SET lease_id=$1,lease_until=now()+interval '5 minutes'
            WHERE h.collection_id=(SELECT c.collection_id FROM live_collection_heads c
            JOIN collection_definitions d ON d.id=c.collection_id
            WHERE d.archived_at IS NULL AND d.deleted_at IS NULL AND (c.policy->>'automatic')::boolean
            AND c.next_refresh_at<=now() AND (c.lease_until IS NULL OR c.lease_until<now())
            AND NOT EXISTS(SELECT 1 FROM live_collection_heads other WHERE other.lease_until>=now())
            ORDER BY c.next_refresh_at,c.collection_id FOR UPDATE OF c SKIP LOCKED LIMIT 1)
            RETURNING h.owner_id,h.collection_id"#,lease).fetch_optional(&mut *tx).await?;
        tx.commit().await?;
        Ok(row
            .map(|row| (row.owner_id, CollectionId(row.collection_id), lease)))
    }

    pub async fn defer_lease(
        &self,
        collection: CollectionId,
        lease: Uuid,
    ) -> Result<()> {
        sqlx::query!("UPDATE live_collection_heads SET lease_id=NULL,lease_until=NULL,next_refresh_at=now()+interval '15 minutes' WHERE collection_id=$1 AND lease_id=$2",collection.0,lease).execute(&self.pool).await?;
        Ok(())
    }
}
