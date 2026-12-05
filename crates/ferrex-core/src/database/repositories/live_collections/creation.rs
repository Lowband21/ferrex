use super::*;
use crate::{
    api::types::{collections::*, semantic_discovery::*},
    application::discovery_refinement::{
        DiscoveryRuleRequest, proposal_revision, unique_works,
    },
    database::repositories::{
        collections::PostgresCollectionRepository,
        semantic_discovery::{
            SemanticDiscoveryRepository, require_context_pipelines,
        },
    },
};

fn invalid(message: &str) -> MediaError {
    MediaError::InvalidMedia(message.into())
}

fn authority(corpus: &AuthorizedCorpus) -> DiscoveryAuthority {
    DiscoveryAuthority {
        owner_id: corpus.account_id(),
        server_id: corpus.server_id(),
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
    }
}

pub(super) fn verify_stored_proposal_authority(
    payload: &serde_json::Value,
    corpus: &AuthorizedCorpus,
) -> Result<()> {
    let stored: DiscoveryAuthority = serde_json::from_value(json!({
        "owner_id": payload["owner_id"],
        "server_id": payload["server_id"],
        "policy_revision": payload["policy_revision"],
        "corpus_revision": payload["corpus_revision"],
    }))?;
    if stored != authority(corpus) {
        return Err(conflict());
    }
    Ok(())
}

pub(super) async fn verify_stored_run_authority(
    tx: &mut Transaction<'_, Postgres>,
    corpus: &AuthorizedCorpus,
    id: Uuid,
) -> Result<()> {
    let stored = sqlx::query!("SELECT run_id,status,proposal,error,policy_revision,corpus_revision,server_id FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2", id, corpus.account_id()).fetch_optional(&mut **tx).await?.ok_or_else(absent)?;
    if stored.server_id != corpus.server_id()
        || stored.policy_revision != corpus.policy_revision()
        || stored.corpus_revision != corpus.corpus_revision()
    {
        return Err(conflict());
    }
    Ok(())
}

impl LiveCollectionRepository {
    async fn visible_creation_receipt(
        tx: &mut Transaction<'_, Postgres>,
        corpus: &AuthorizedCorpus,
        payload: serde_json::Value,
    ) -> Result<CreatedLiveCollectionReceipt> {
        let stored_authority: DiscoveryAuthority =
            serde_json::from_value(payload["authority"].clone())?;
        if stored_authority != authority(corpus) {
            return Err(conflict());
        }
        require_pipeline(&payload["rule"])?;
        let mut receipt: CreatedLiveCollectionReceipt =
            serde_json::from_value(payload)?;
        let ids: Vec<_> = receipt
            .members
            .iter()
            .chain(&receipt.rule.reference_media_ids)
            .chain(&receipt.excluded)
            .chain(&receipt.rule.filters.exclude_media_ids)
            .copied()
            .collect();
        if Self::eligible(tx, corpus, &ids).await?.len() != ids.len() {
            return Err(MediaError::Conflict("Created operation contains content no longer available; reload authorized collection state".into()));
        }
        receipt.collection_available = sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM collection_definitions WHERE id=$1 AND owner_user_id=$2 AND deleted_at IS NULL) AS \"exists!\"", receipt.collection_id.0, corpus.account_id()).fetch_one(&mut **tx).await?;
        receipt.replayed = true;
        Ok(receipt)
    }

    /// Original Save recovery; nothing in this path creates a collection or runs
    /// a provider. The receipt survives deletion of its original result.
    pub async fn read_creation(
        &self,
        corpus: &AuthorizedCorpus,
        request_id: Uuid,
    ) -> Result<CreatedLiveCollectionReceipt> {
        let mut tx = self.pool.begin().await?;
        Self::verify_authority(&mut tx, corpus).await?;
        let row = sqlx::query!("SELECT receipt FROM live_collection_creation_requests WHERE owner_id=$1 AND request_id=$2", corpus.account_id(), request_id)
            .fetch_optional(&mut *tx).await?.ok_or_else(|| MediaError::NotFound("Live collection creation operation".into()))?;
        let receipt =
            Self::visible_creation_receipt(&mut tx, corpus, row.receipt)
                .await?;
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn create_from_proposal(
        &self,
        corpus: &AuthorizedCorpus,
        request: CreateLiveCollectionFromProposalRequest,
    ) -> Result<CreatedLiveCollectionReceipt> {
        if request.authority != authority(corpus) {
            return Err(conflict());
        }
        if request.request_id.is_nil()
            || request.title.trim().is_empty()
            || request.title.trim().len() > 512
            || request.reviewed_media_ids.is_empty()
            || request.reviewed_media_ids.len() > 100_000
            || !unique_works(&request.reviewed_media_ids)
            || !unique_works(&request.pinned_media_ids)
            || !unique_works(&request.excluded_media_ids)
            || request.excluded_media_ids.len() > 256
            || !(15..=43_200).contains(&request.refresh_interval_minutes)
            || request
                .pinned_media_ids
                .iter()
                .any(|id| !request.reviewed_media_ids.contains(id))
            || request
                .excluded_media_ids
                .iter()
                .any(|id| request.reviewed_media_ids.contains(id))
        {
            return Err(invalid(
                "Invalid reviewed membership, overlays, title or refresh interval",
            ));
        }
        let payload_hash = hash(&request)?;
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET LOCAL lock_timeout='2s'")
            .execute(&mut *tx)
            .await?;
        // Serialize a logical operation before inspecting its receipt. Read
        // committed sees the prior transaction after waiting for this lock.
        let digest = Sha256::digest(
            format!(
                "live-create:{}:{}",
                corpus.account_id(),
                request.request_id
            )
            .as_bytes(),
        );
        let key =
            i64::from_be_bytes(digest[..8].try_into().expect("eight bytes"));
        sqlx::query!("SELECT pg_advisory_xact_lock($1)", key)
            .execute(&mut *tx)
            .await?;
        // Same metadata fence as commit_refresh: metadata cannot change between
        // evidence validation and publishing the exact reviewed membership.
        sqlx::query!("LOCK TABLE movie_references,movie_metadata,movie_genres,series,series_metadata,series_genres,episode_references,media_files IN SHARE MODE").execute(&mut *tx).await?;
        Self::verify_authority(&mut tx, corpus).await?;
        if let Some(row) = sqlx::query!("SELECT payload_hash,receipt FROM live_collection_creation_requests WHERE owner_id=$1 AND request_id=$2", corpus.account_id(), request.request_id).fetch_optional(&mut *tx).await? {
            if row.payload_hash != payload_hash { return Err(conflict()); }
            let receipt = Self::visible_creation_receipt(&mut tx, corpus, row.receipt).await?;
            tx.commit().await?;
            return Ok(receipt);
        }
        let stored = sqlx::query!("SELECT proposal,request,refinement,comparison FROM semantic_discovery_runs WHERE id=$1 AND owner_id=$2 AND (status='succeeded' OR (status IN ('failed','cancelled') AND proposal->'query_plan'->>'version'='2' AND proposal->'evaluation'->>'complete'='false')) AND NOT background", request.proposal_id, corpus.account_id())
            .fetch_optional(&mut *tx).await?.ok_or_else(|| MediaError::NotFound("Reviewed discovery proposal".into()))?;
        verify_stored_run_authority(&mut tx, corpus, request.proposal_id)
            .await?;
        let proposal_payload = stored.proposal.ok_or_else(conflict)?;
        verify_stored_proposal_authority(&proposal_payload, corpus)?;
        require_proposal_pipeline(&proposal_payload)?;
        require_pipeline(&stored.request)?;
        require_context_pipelines(
            stored.refinement.as_ref(),
            stored.comparison.as_ref(),
        )?;
        let proposal: DiscoveryProposal =
            serde_json::from_value(proposal_payload)?;
        let original: DiscoveryRequest =
            serde_json::from_value(stored.request)?;
        let context: Option<crate::application::discovery_plan_edit::DiscoveryStoredRefinementContext> =
            stored.refinement.map(serde_json::from_value).transpose()?;
        let comparison: Option<DiscoveryComparisonContext> =
            stored.comparison.map(serde_json::from_value).transpose()?;
        let rule = context
            .map(|c| c.rule().clone())
            .or_else(|| comparison.map(|c| c.rule))
            .unwrap_or_else(|| DiscoveryRule::from_request(&original))
            .with_eligibility(&proposal);
        if request.proposal_revision != proposal_revision(&proposal, &rule)?
            || serde_json::to_value(&request.rule)?
                != serde_json::to_value(&rule)?
        {
            return Err(conflict());
        }
        let discovery = rule.to_request(proposal.request.request_id)?;
        validate_discovery_request(&discovery)?;
        if discovery
            .library_ids
            .iter()
            .any(|id| !corpus.permits_library(*id))
        {
            return Err(invalid(
                "The accepted live rule must use currently authorized libraries",
            ));
        }
        if discovery.use_watch_history {
            return Err(invalid(
                "Live collections do not retain watch-history consent; review a proposal without history first",
            ));
        }
        let repository = SemanticDiscoveryRepository::new(self.pool.clone());
        repository
            .revalidate_proposal_in_transaction(&mut tx, corpus, &proposal)
            .await?;
        repository
            .revalidate_reviewed_for_save_in_transaction(
                &mut tx,
                corpus,
                &proposal,
                &request.reviewed_media_ids,
                request.evidence_revision.as_deref(),
            )
            .await?;
        if request.automatic {
            return Err(invalid(
                "Automatic collection discovery requires its own enabled budget policy; save with automatic refresh disabled",
            ));
        }
        if self
            .filter_member_ids(
                &mut tx,
                corpus,
                &discovery,
                &request.reviewed_media_ids,
            )
            .await?
            != request.reviewed_media_ids
            || Self::eligible(&mut tx, corpus, &request.excluded_media_ids)
                .await?
                != request.excluded_media_ids
        {
            return Err(conflict());
        }
        let collection_id = CollectionId::new();
        let definition: CreateCollectionRequest = serde_json::from_value(
            json!({
                "title":request.title.trim(), "kind":"manual", "source":"manual", "visibility":"private",
                "owner":{"owner_type":"user", "user_id":corpus.account_id()}
            }),
        )?;
        PostgresCollectionRepository::insert_collection_definition(
            &mut tx,
            collection_id,
            &definition,
        )
        .await?;
        let version = LiveCollectionVersion {
            policy: 1,
            membership: 1,
            overlay: 1,
        };
        let policy = LiveCollectionPolicy {
            discovery,
            refresh_interval_minutes: request.refresh_interval_minutes,
            automatic: request.automatic,
        };
        let policy_json = serde_json::to_value(&policy)?;
        let members = serde_json::to_value(&request.reviewed_media_ids)?;
        let pinned = serde_json::to_value(&request.pinned_media_ids)?;
        let excluded = serde_json::to_value(&request.excluded_media_ids)?;
        let generated: Vec<_> = request
            .reviewed_media_ids
            .iter()
            .copied()
            .filter(|id| !request.pinned_media_ids.contains(id))
            .collect();
        let next_refresh_at = Utc::now()
            + chrono::Duration::minutes(i64::from(
                request.refresh_interval_minutes,
            ));
        sqlx::query!("INSERT INTO live_collection_heads(collection_id,owner_id,policy_revision,membership_revision,overlay_revision,policy,pinned,excluded,members,generated_members,next_refresh_at) VALUES($1,$2,1,1,1,$3,$4,$5,$6,$7,$8)", collection_id.0, corpus.account_id(), policy_json, pinned, excluded, members, serde_json::to_value(generated)?, next_refresh_at).execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO live_collection_policy_versions(collection_id,revision,owner_id,policy) VALUES($1,1,$2,$3)", collection_id.0, corpus.account_id(), policy_json).execute(&mut *tx).await?;
        sqlx::query!("INSERT INTO live_collection_overlay_versions(collection_id,revision,pinned,excluded) VALUES($1,1,$2,$3)", collection_id.0, pinned, excluded).execute(&mut *tx).await?;
        Self::publish_members(
            &mut tx,
            corpus,
            collection_id,
            version,
            &request.reviewed_media_ids,
            Some(request.proposal_id),
        )
        .await?;
        let receipt = CreatedLiveCollectionReceipt {
            request_id: request.request_id,
            authority: authority(corpus),
            collection_id,
            collection_revision: 1,
            version,
            proposal_id: request.proposal_id,
            proposal_revision: request.proposal_revision,
            rule,
            members: request.reviewed_media_ids,
            pinned: request.pinned_media_ids,
            excluded: request.excluded_media_ids,
            replayed: false,
            collection_available: true,
        };
        let history = LiveCollectionReceipt {
            request_id: request.request_id,
            collection_id,
            version,
            added: receipt.members.clone(),
            removed: Vec::new(),
            withheld_pins: 0,
            reason: "Created from the exact reviewed discovery proposal".into(),
            replayed: false,
        };
        Self::receipt(&mut tx, corpus.account_id(), &payload_hash, &history)
            .await?;
        sqlx::query!("INSERT INTO live_collection_creation_requests(owner_id,request_id,payload_hash,receipt) VALUES($1,$2,$3,$4)", corpus.account_id(), request.request_id, payload_hash, serde_json::to_value(&receipt)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(receipt)
    }
}
