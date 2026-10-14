//! Authorized display reads on existing state, with no execution or persistence.
use super::*;

async fn finite_card_definition(f: &Fixture) -> Result<ChannelDefinition> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let library: Uuid =
        sqlx::query_scalar("SELECT library_id FROM series WHERE id=$1")
            .bind(f.series.as_uuid())
            .fetch_one(&f.pool)
            .await?;
    let preview = repo
        .preview(
            f.owner,
            ChannelPreviewRequest {
                title: "Private finite card".into(),
                library_id: LibraryId(library),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![f.episode],
                },
                policy: ChannelPolicy::default(),
            },
        )
        .await?;
    Ok(repo
        .save_qualified(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?)
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn home_summaries_disclose_current_authority_and_leave_persisted_state_unchanged(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let foreign = fixture(&pool).await?;
    another_episode(&mut f, 2).await?;
    let foreign_channel = finite_card_definition(&foreign).await?;
    let finite = finite_card_definition(&f).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let device = Uuid::now_v7();
    let context = channel(&f, true, 2, device).await?;
    let ticket = match &context {
        DomainContext::Personal { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    let definition = repo
        .personal_get(f.owner, ticket.ticket.channel_id, negotiation())
        .await?;
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: Some(definition.id),
                expected_definition_revision: Some(definition.revision),
                draft: PersonalChannelDraft {
                    title: definition.title.clone(),
                    source_order: definition.source_order,
                    turn_length: definition.turn_length,
                    sources: vec![],
                },
            },
            negotiation(),
        )
        .await?;
    let empty = repo
        .update_personal(
            f.owner,
            definition.id,
            UpdateChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: definition.revision,
            },
            negotiation(),
        )
        .await?;
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Fresh forecast".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::OneItem,
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Series {
                            media_id: f.series,
                        },
                        collection_processing: CollectionProcessing::AfterTurn,
                        progress_policy: ChannelProgressPolicy::Independent,
                        independent_start: Some(IndependentStart::Beginning),
                        caught_up: CaughtUpBehavior::Wait,
                    }],
                },
            },
            negotiation(),
        )
        .await?;
    let fresh = repo
        .save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation(),
        )
        .await?;
    let request = HomeChannelSummariesRequestV1 {
        version: 1,
        channel_ids: vec![finite.id, empty.id, fresh.id, foreign_channel.id],
    };
    let before = domain_snapshot(&f).await?;
    let response = repo
        .home_channel_summaries(f.owner, request.clone(), negotiation())
        .await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    assert_eq!(response.unavailable_channel_ids, vec![foreign_channel.id]);
    assert_eq!(
        response
            .cards
            .iter()
            .map(|card| card.channel_id)
            .collect::<Vec<_>>(),
        vec![finite.id, empty.id, fresh.id]
    );
    let personal = &response.cards[1];
    assert!(personal.future_empty && personal.source_count == 0);
    assert_eq!(personal.definition_revision, empty.revision);
    assert_eq!(
        personal.current.as_ref().unwrap().title,
        "Connected episode"
    );
    assert_eq!(
        personal.next_preview.as_ref().unwrap().title,
        "Continued episode"
    );
    assert_eq!(
        personal.current.as_ref().unwrap().turn_id,
        personal.next_preview.as_ref().unwrap().turn_id
    );
    assert!(
        personal
            .current
            .as_ref()
            .unwrap()
            .canonical_media_key
            .is_some()
    );
    assert!(!personal.preview_stale);
    assert!(
        response.cards[0].current.is_none()
            && response.cards[0].next_preview.is_some()
    );
    assert!(
        !response.cards[2].preview_stale
            && response.cards[2].next_preview.is_some()
    );
    assert!(
        response.cards[2]
            .next_preview
            .as_ref()
            .unwrap()
            .occurrence_id
            .is_none()
    );
    let wire = serde_json::to_value(&response)?;
    assert_eq!(
        wire["cards"][1]["server_state"],
        json!({"personal":"playing"})
    );
    assert_eq!(wire["cards"][0]["server_state"], json!({"finite":"paused"}));

    // An expired forecast cannot be presented as fresh; committed remainder stays.
    sqlx::query("UPDATE channels SET document=jsonb_set(document,'{session,future,evaluated_at}','0'::jsonb) WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(fresh.id).execute(&f.pool).await?;
    let before_stale = domain_snapshot(&f).await?;
    let stale = repo
        .home_channel_summaries(f.owner, request.clone(), negotiation())
        .await?;
    assert_eq!(domain_snapshot(&f).await?, before_stale);
    assert!(
        stale.cards[2].preview_stale
            && stale.cards[2].next_preview.is_none()
            && stale.cards[2].preview_revision.is_none()
    );
    assert!(
        stale.cards[1]
            .next_preview
            .as_ref()
            .unwrap()
            .occurrence_id
            .is_some()
    );

    // Current library authority is resolved again; cached labels are never reused.
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(f.owner).execute(&f.pool).await?;
    let revoked_before = domain_snapshot(&f).await?;
    let revoked = repo
        .home_channel_summaries(f.owner, request, negotiation())
        .await?;
    assert_eq!(domain_snapshot(&f).await?, revoked_before);
    assert_eq!(
        revoked.unavailable_channel_ids,
        vec![finite.id, foreign_channel.id]
    );
    assert!(revoked.cards.iter().all(|card| card.current.is_none()
        && card.next_preview.is_none()
        && card.preview_stale));
    assert!(revoked.cards[0].future_empty);
    assert!(!serde_json::to_string(&revoked)?.contains("Connected episode"));

    // Zero visible cards does not initialize a mode or issue a viewing.
    let untouched = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Empty summary owner')").bind(untouched).bind(format!("summary-{untouched}")).execute(&f.pool).await?;
    let empty = repo
        .home_channel_summaries(
            untouched,
            HomeChannelSummariesRequestV1 {
                version: 1,
                channel_ids: vec![],
            },
            negotiation(),
        )
        .await?;
    assert_eq!(empty.mode, ChannelMode::default());
    assert!(empty.cards.is_empty() && empty.unavailable_channel_ids.is_empty());
    let rows: (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM channel_modes WHERE owner_id=$1),(SELECT count(*) FROM watch_viewings WHERE owner_id=$1)").bind(untouched).fetch_one(&f.pool).await?;
    assert_eq!(rows, (0, 0));
    Ok(())
}
