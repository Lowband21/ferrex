use super::*;
use crate::{
    api::types::channels::{
        CanonicalMediaKey, CanonicalProvider, ChannelProgressPolicy,
    },
    database::repositories::channels::continuation::{
        DomainContext, DomainOutcome, ProgressIdentity,
    },
    database::{
        repositories::content_access::PostgresContentAccessRepository,
        repository_ports::content_access::ContentAccessRepository,
    },
    domain::watch::{
        OrdinaryViewingBinding, OrdinaryViewingObservationRequest,
        OrdinaryViewingTerminal,
    },
};
use ferrex_model::{MediaID, MovieID};

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_phase_negotiation_is_immutable_in_pending_capture_and_factual_replay(
    pool: PgPool,
) -> anyhow::Result<()> {
    let owner = Uuid::now_v7();
    let operation = Uuid::now_v7();
    let command = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Negotiation reference fixture')")
        .bind(owner).bind(format!("phase-negotiation-{owner}")).execute(&pool).await?;
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(owner)
        .await?;
    // Metadata-only replay fixture. There is deliberately no viewing below:
    // completed replay must never invoke a domain hook or issue prepared output.
    sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until) VALUES($1,$2,$3,$3,$3,$3,'{}',$4,'{}','observed',clock_timestamp()+interval '30 seconds',clock_timestamp()+interval '7 days')")
        .bind(owner).bind(operation).bind(Uuid::now_v7()).bind("0".repeat(64)).execute(&pool).await?;
    let binding = OrdinaryViewingBinding {
        version: 1,
        viewing_id: Uuid::now_v7(),
        media_id: MediaID::Movie(MovieID(Uuid::now_v7())),
        canonical_media_key: CanonicalMediaKey::Movie {
            provider: CanonicalProvider::Tmdb,
            movie_id: 550,
        },
        device_id: Uuid::now_v7(),
        delivery_id: Uuid::now_v7(),
        server_generation: 1,
        revision: 1,
        progress_policy: ChannelProgressPolicy::Ordinary,
    };
    let request = FinishRequest {
        command_id: command,
        source_device_id: binding.device_id,
        expected: DomainContext::Ordinary {
            binding: binding.clone(),
            viewing_revision: 3,
        },
        eof: ProgressIdentity::Ordinary {
            request: OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding,
                local_engine_generation: 1,
                event_sequence: 2,
                position_ms: 100_000,
                duration_ms: Some(100_000),
                terminal: OrdinaryViewingTerminal::Eof,
                expected_viewing_revision: 3,
            },
            receipt: None,
        },
    };
    let negotiation = ChannelNegotiation {
        collection_source_version: Some(1),
        personal_channels_version: Some(1),
    };
    let changed = ChannelNegotiation {
        collection_source_version: None,
        ..negotiation
    };
    let captured = NegotiatedPhase {
        request: request.clone(),
        negotiation,
    };
    let altered = NegotiatedPhase {
        request: request.clone(),
        negotiation: changed,
    };
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id=$1 FOR UPDATE")
        .bind(owner)
        .fetch_one(&mut *tx)
        .await?;
    assert!(
        PostgresCompanionRepository::capture_connected_phase(
            &mut tx, owner, operation, &captured
        )
        .await?
        .is_none()
    );
    assert!(matches!(
        PostgresCompanionRepository::capture_connected_phase(
            &mut tx, owner, operation, &altered
        )
        .await,
        Err(CompanionError::Conflict("domain_phase_changed"))
    ));
    let (saved, fact) = PostgresCompanionRepository::load_connected_phase::<
        NegotiatedPhase<FinishRequest>,
    >(&mut tx, owner, operation)
    .await?;
    assert_eq!(saved.negotiation, negotiation);
    assert_eq!(saved.request, request);
    assert!(fact.is_none());
    let receipt = DomainReceipt {
        command_id: command,
        outcome: DomainOutcome::Exhausted,
        observation_command_id: None,
        continuation: None,
        issued: None,
    };
    sqlx::query("INSERT INTO watch_command_receipts(owner_id,command_id,request,request_hash,response,policy_revision,corpus_revision) VALUES($1,$2,$3,$4,$5,$6,$7)")
        .bind(owner).bind(command).bind(serde_json::json!({"phase_replay_reference_fixture":command})).bind("0".repeat(64)).bind(serde_json::to_value(&receipt)?).bind(corpus.policy_revision()).bind(corpus.corpus_revision()).execute(&mut *tx).await?;
    PostgresCompanionRepository::complete_connected_phase(
        &mut tx, owner, operation, &captured, &receipt,
    )
    .await?;
    let repository = PostgresCompanionRepository::new(pool.clone());
    let replay = repository
        .apply_connected_domain_phase(
            &mut tx,
            &corpus,
            operation,
            &request,
            None,
            negotiation,
        )
        .await?;
    assert!(
        matches!(replay, PhaseOutcome::Replayed { receipt:r } if r==receipt)
    );
    assert!(matches!(
        repository
            .apply_connected_domain_phase(
                &mut tx, &corpus, operation, &request, None, changed
            )
            .await,
        Err(CompanionError::Conflict("domain_phase_changed"))
    ));
    tx.commit().await?;
    let viewings: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_viewings WHERE owner_id=$1",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(viewings, 0);
    Ok(())
}
