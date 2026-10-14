//! Original lost no-load reply plus real Full renewal through the factual GET.
use super::*;
use ferrex_core::api::types::channels::{
    ChannelPolicy, ChannelPreviewRequest, ChannelSource, SaveChannelRequest,
};

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_retired_selected_opt_in_preserves_lost_channel_source_no_load_and_original_correlation(
    pool: PgPool,
) -> Result<()> {
    let (f, channels, _) =
        Box::pin(channel_source::fixture_source(&pool)).await?;
    let c = crypto()?;
    let refresh = refresh_token(&pool, &c, f.receiver).await?;
    let target_media = boundary::movie(&pool, &f, 591).await?;
    let library = sqlx::query_scalar::<_, Uuid>(
        "SELECT library_id FROM movie_references WHERE id=$1",
    )
    .bind(target_media.as_uuid())
    .fetch_one(&pool)
    .await?;
    let preview = channels
        .preview(
            f.owner,
            ChannelPreviewRequest {
                title: "Lost canonical no-load reply".into(),
                library_id: ferrex_model::LibraryId(library),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![target_media],
                },
                policy: ChannelPolicy::default(),
            },
        )
        .await?;
    let target = channels
        .save(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
        )
        .await?;
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::FiniteChannel {
                channel_id: target.id,
            },
            placement: Placement::Now,
        },
    );
    Box::pin(f.repo.submit_connected_command(
        f.controller,
        &f.corpus,
        request.clone(),
    ))
    .await?;
    let packet = Box::pin(channel_source::source_packet(&f, &request)).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(target_media.as_uuid())
        .execute(&pool)
        .await?;
    // Commit the actual source Checkpoint/suspension and canonical no-load Start.
    // The native caller loses this first reply; only the server retains it.
    let ChannelStartReply::Facts {
        receipt,
        outcome: Some(outcome),
        ..
    } = Box::pin(f.repo.authorize_connected_channel_source_replacement(
        f.receiver,
        &f.corpus,
        request.operation_id,
        packet.clone(),
    ))
    .await?
    else {
        panic!("unavailable canonical target must produce no-load facts")
    };
    assert_eq!(outcome, ChannelStartOutcome::NeedsAttention);
    assert_eq!(receipt.execution, Execution::Observed);
    assert!(receipt.observed.is_none());
    assert_eq!(receipt.execution_id, Some(packet.source_execution_id));
    let renewed = rotate(&pool, c, &refresh).await?;
    assert_ne!(renewed.auth_session_id, f.receiver.auth_session_id);
    let before =
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?;
    let legacy = Box::pin(f.repo.recover_connected_command(
        renewed,
        &f.corpus,
        request.operation_id,
        locator(f.receiver),
    ))
    .await?;
    assert_eq!(legacy.channel_start_outcome, None);
    let old_json = serde_json::to_value(&legacy)?;
    assert!(
        !old_json
            .as_object()
            .unwrap()
            .contains_key("channel_start_outcome")
    );
    let query = ReadRetiredCommandFacts {
        original_auth_session_id: f.receiver.auth_session_id,
        channel_start_outcome_version: Some(1),
    };
    let facts = Box::pin(f.repo.read_retired_connected_command_facts(
        renewed,
        &f.corpus,
        request.operation_id,
        query.clone(),
    ))
    .await?;
    assert_eq!(facts.channel_start_outcome, Some(outcome));
    assert_eq!(facts.last_receipt, receipt);
    assert_eq!(facts.last_receipt.expected, request.expected);
    assert_eq!(facts.last_receipt.action, request.action);
    assert_eq!(facts.last_receipt.operation_id, request.operation_id);
    assert_eq!(
        facts.last_receipt.execution_id,
        Some(packet.source_execution_id)
    );
    assert_eq!(facts.original_auth_session_id, f.receiver.auth_session_id);
    assert_eq!(facts.endpoint, RecoveredEndpoint::Receiver);
    assert!(
        facts.authority_retired
            && facts.requires_fresh_selection
            && !facts.effect_unknown
    );
    let mut new_json = serde_json::to_value(&facts)?;
    assert_eq!(
        new_json
            .as_object_mut()
            .unwrap()
            .remove("channel_start_outcome"),
        Some(serde_json::json!("needs_attention"))
    );
    assert_eq!(new_json, old_json);
    // Factual opt-in does not repair old grants or admit the original authorizer.
    assert!(matches!(
        Box::pin(
            f.repo
                .connected_channel_start_facts(renewed, request.operation_id)
        )
        .await,
        Err(CompanionError::NotFound)
    ));
    for invalid in [
        ReadRetiredCommandFacts {
            original_auth_session_id: f.controller.auth_session_id,
            ..query.clone()
        },
        ReadRetiredCommandFacts {
            channel_start_outcome_version: Some(2),
            ..query.clone()
        },
    ] {
        assert!(
            Box::pin(f.repo.read_retired_connected_command_facts(
                renewed,
                &f.corpus,
                request.operation_id,
                invalid
            ))
            .await
            .is_err()
        );
    }
    assert!(
        Box::pin(f.repo.read_retired_connected_command_facts(
            renewed,
            &f.corpus,
            Uuid::now_v7(),
            query.clone()
        ))
        .await
        .is_err()
    );
    assert_eq!(
        Box::pin(f.repo.read_retired_connected_command_facts(
            renewed,
            &f.corpus,
            request.operation_id,
            query
        ))
        .await?,
        facts
    );
    assert_eq!(
        Box::pin(queue_resume::return_mutation_facts(&pool, &f)).await?,
        before
    );
    Ok(())
}
