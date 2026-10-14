use super::*;

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn existing_empty_update_is_acknowledged_without_reset_and_creation_stays_nonempty(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let next = another_episode(&mut f, 2).await?;
    let device = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let c = channel(&f, true, 2, device).await?;
    let original = match &c {
        DomainContext::Personal { ticket, .. } => ticket.clone(),
        _ => unreachable!(),
    };
    let request = match progress(&c, device, false, 100_000) {
        ProgressIdentity::Personal { request, .. } => request,
        _ => unreachable!(),
    };
    repo.personal_command(f.owner, request, negotiation())
        .await?;
    let def = repo
        .personal_get(f.owner, original.ticket.channel_id, negotiation())
        .await?;
    let draft = PersonalChannelDraft {
        title: def.title.clone(),
        source_order: def.source_order,
        turn_length: def.turn_length,
        sources: vec![],
    };
    let rejected = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: draft.clone(),
            },
            negotiation(),
        )
        .await
        .unwrap_err();
    assert!(
        rejected
            .to_string()
            .contains("channel_personal_definition_invalid")
    );
    let before = domain_snapshot(&f).await?;
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: Some(def.id),
                expected_definition_revision: Some(def.revision),
                draft: draft.clone(),
            },
            negotiation(),
        )
        .await?;
    assert!(
        preview.source_evidence.is_empty()
            && preview.initialization.is_empty()
            && preview.forecast.turns.is_empty()
    );
    let saved = repo
        .update_personal(
            f.owner,
            def.id,
            UpdateChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: def.revision,
            },
            negotiation(),
        )
        .await?;
    assert!(saved.sources.is_empty() && !saved.archived);
    assert_eq!(saved.id, def.id);
    assert_eq!(saved.title, def.title);
    assert_eq!(saved.source_order, def.source_order);
    assert_eq!(saved.turn_length, def.turn_length);
    assert_eq!(saved.follow_role, def.follow_role);
    let after = domain_snapshot(&f).await?;
    for field in [
        "mode",
        "turns",
        "execution",
        "cursors",
        "items",
        "sources",
        "viewings",
        "events",
        "global",
        "ordinary",
        "completed",
        "episode",
        "mutations",
        "watch_fence",
        "watch_receipts",
    ] {
        assert_eq!(
            after["state"][field], before["state"][field],
            "{field} changed on empty update"
        );
    }
    let old = &before["state"]["channels"][0]["document"]["session"];
    let new = &after["state"]["channels"][0]["document"]["session"];
    for field in [
        "id",
        "revision",
        "status",
        "current_turn",
        "item_index",
        "ticket",
        "position_ms",
        "duration_ms",
        "source_states",
    ] {
        assert_eq!(new[field], old[field], "session {field} changed");
    }
    assert!(new["future"]["turns"].as_array().unwrap().is_empty());
    // Save cannot turn an existing empty-edit preview into empty new creation.
    let forged = Uuid::now_v7();
    let mut value: Value = sqlx::query_scalar(
        "SELECT document FROM channel_previews WHERE owner_id=$1 AND id=$2",
    )
    .bind(f.owner)
    .bind(preview.preview_id)
    .fetch_one(&f.pool)
    .await?;
    value["preview"]["channel_id"] = Value::Null;
    value["preview"]["expected_definition_revision"] = Value::Null;
    value["preview"]["preview_id"] = json!(forged);
    sqlx::query("INSERT INTO channel_previews(id,owner_id,document,expires_at) VALUES($1,$2,$3,now()+interval '5 minutes')").bind(forged).bind(f.owner).bind(value).execute(&f.pool).await?;
    assert!(
        repo.save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: forged,
                command_id: Uuid::now_v7()
            },
            negotiation()
        )
        .await
        .is_err()
    );
    assert_eq!(domain_snapshot(&f).await?, after);
    // Retain/resume the already committed remainder even with future sources empty.
    let mut tx = domain_tx(&f, &repo).await?;
    let current = repo
        .current_domain_context_in_transaction(&mut tx, &f.corpus, device, &c)
        .await?;
    tx.rollback().await?;
    let mut eof = progress(&current, device, true, 600_000);
    if let ProgressIdentity::Personal { request, .. } = &mut eof {
        if let PersonalChannelCommand::CompleteItem { observation, .. } =
            &mut request.command
        {
            observation.event_sequence = 2;
        }
    }
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &FinishRequest {
                command_id: Uuid::now_v7(),
                source_device_id: device,
                expected: current,
                eof,
            },
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, p) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: device,
                continuation: held.continuation.unwrap(),
            },
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let c = context_from_prepared(p.unwrap());
    let resumed = match &c {
        DomainContext::Personal { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    assert_eq!(resumed.ticket.media_id, next);
    assert_eq!(
        resumed.viewing_binding.turn_id,
        original.viewing_binding.turn_id
    );
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &FinishRequest {
                command_id: Uuid::now_v7(),
                source_device_id: device,
                eof: progress(&c, device, true, 600_000),
                expected: c,
            },
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let (waiting, p) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: device,
                continuation: held.continuation.unwrap(),
            },
            negotiation(),
        )
        .await?,
    );
    assert_eq!(waiting.outcome, DomainOutcome::Waiting);
    assert!(p.is_none());
    tx.commit().await?;
    assert!(
        repo.personal_get(f.owner, def.id, negotiation())
            .await?
            .sources
            .is_empty()
    );
    let state = domain_snapshot(&f).await?;
    assert_eq!(state["state"]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(
        state["state"]["global"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["completion_count"].as_i64().unwrap())
            .sum::<i64>(),
        2
    );
    Ok(())
}
