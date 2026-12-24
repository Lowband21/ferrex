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
    // Directory authorization differs from whether a Home card can play now.
    let preview = repo
        .collection_preview(
            f.owner,
            CollectionChannelPreviewRequest {
                title: "Finite source access".into(),
                collection_id: f.collection,
                policy: ChannelPolicy::default(),
            },
            Some(1),
        )
        .await?;
    let collection_finite = repo
        .save_qualified(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            Some(1),
        )
        .await?;
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft: PersonalChannelDraft {
                    title: "Personal source access".into(),
                    source_order: SourceOrder::Ordered,
                    turn_length: TurnLength::OneItem,
                    sources: vec![SourceEntryDraft {
                        source_id: Uuid::now_v7(),
                        source: PersonalChannelSource::Collection {
                            collection_id: f.collection,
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
    let collection_personal = repo
        .save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation(),
        )
        .await?;
    let ids = vec![
        fresh.id,
        foreign_channel.id,
        collection_personal.id,
        Uuid::now_v7(),
        empty.id,
        finite.id,
        collection_finite.id,
    ];
    let helper_before = domain_snapshot(&f).await?;
    // A second pool transaction would stall on the fixture's sole connection.
    let mut tx = f.pool.begin().await?;
    let allowed = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        repo.authorized_channel_ids_in_transaction(&mut tx, &f.corpus, &ids),
    )
    .await??;
    assert_eq!(
        allowed,
        vec![
            fresh.id,
            collection_personal.id,
            empty.id,
            finite.id,
            collection_finite.id
        ]
    );
    let mut window = vec![finite.id];
    window.extend((0..19).map(|_| Uuid::now_v7()));
    assert_eq!(
        repo.authorized_channel_ids_in_transaction(&mut tx, &f.corpus, &window)
            .await?,
        vec![finite.id]
    );
    window.push(Uuid::now_v7());
    for invalid_ids in [window, vec![finite.id, finite.id], vec![Uuid::nil()]] {
        assert!(matches!(
            repo.authorized_channel_ids_in_transaction(
                &mut tx,
                &f.corpus,
                &invalid_ids
            )
            .await,
            Err(crate::error::MediaError::InvalidMedia(_))
        ));
    }
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, helper_before);
    // Finite directory metadata survives an unavailable collection source;
    // a personal authored reference still requires current source access.
    sqlx::query(
        "UPDATE collection_definitions SET archived_at=now() WHERE id=$1",
    )
    .bind(f.collection.0)
    .execute(&f.pool)
    .await?;
    f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
    let helper_before = domain_snapshot(&f).await?;
    let mut tx = f.pool.begin().await?;
    assert_eq!(
        repo.authorized_channel_ids_in_transaction(&mut tx, &f.corpus, &ids)
            .await?,
        vec![fresh.id, empty.id, finite.id, collection_finite.id]
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, helper_before);
    let guide = repo.directory(f.owner).await?;
    assert!(
        guide
            .entries
            .iter()
            .all(|entry| entry.id != collection_personal.id
                && entry.id != foreign_channel.id)
    );
    let lineup = guide
        .entries
        .iter()
        .find(|entry| entry.id == collection_finite.id)
        .unwrap();
    assert_eq!(lineup.state, ChannelDirectoryStateV1::CollectionUnavailable);
    assert_eq!(domain_snapshot(&f).await?, helper_before);
    assert_eq!(
        repo.get_qualified(f.owner, collection_finite.id, Some(1))
            .await?
            .collection_source_state,
        Some(CollectionSourceState::Unavailable)
    );
    assert!(matches!(
        repo.personal_get(f.owner, collection_personal.id, negotiation())
            .await,
        Err(crate::error::MediaError::NotFound(_))
    ));
    sqlx::query(
        "UPDATE collection_definitions SET archived_at=NULL WHERE id=$1",
    )
    .bind(f.collection.0)
    .execute(&f.pool)
    .await?;
    f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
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
    let directory = repo.directory(f.owner).await?;
    assert!(
        directory
            .entries
            .iter()
            .all(|entry| entry.id != finite.id && entry.id != fresh.id)
    );
    let retained = directory
        .entries
        .iter()
        .find(|entry| entry.id == empty.id)
        .unwrap();
    assert_eq!(retained.state, ChannelDirectoryStateV1::NeedsAttention);
    assert!(!serde_json::to_string(&directory)?.contains("Connected episode"));
    assert_eq!(domain_snapshot(&f).await?, revoked_before);

    let helper_before = domain_snapshot(&f).await?;
    let mut tx = f.pool.begin().await?;
    assert!(
        matches!(repo.authorized_channel_ids_in_transaction(&mut tx, &f.corpus, &ids).await,
        Err(crate::error::MediaError::Conflict(code)) if code == "channel_home_authority_changed")
    );
    let current_corpus = corpus_on(&mut tx, f.owner).await?;
    assert_eq!(
        repo.authorized_channel_ids_in_transaction(
            &mut tx,
            &current_corpus,
            &ids
        )
        .await?,
        vec![collection_personal.id, empty.id]
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, helper_before);
    // The collection reference is readable even with no authorized members;
    // the protected zero-future channel remains owned despite hidden items.
    assert_eq!(
        repo.personal_get(f.owner, collection_personal.id, negotiation())
            .await?
            .id,
        collection_personal.id
    );
    // Remove future sources from a never-started definition using the normal
    // existing-empty update path: this is a genuinely empty owned channel.
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: Some(fresh.id),
                expected_definition_revision: Some(fresh.revision),
                draft: PersonalChannelDraft {
                    title: fresh.title.clone(),
                    source_order: fresh.source_order,
                    turn_length: fresh.turn_length,
                    sources: vec![],
                },
            },
            negotiation(),
        )
        .await?;
    repo.update_personal(
        f.owner,
        fresh.id,
        UpdateChannelRequest {
            preview_id: preview.preview_id,
            command_id: Uuid::now_v7(),
            expected_revision: fresh.revision,
        },
        negotiation(),
    )
    .await?;
    let truly_empty_before = domain_snapshot(&f).await?;
    let mut tx = f.pool.begin().await?;
    assert_eq!(
        repo.authorized_channel_ids_in_transaction(
            &mut tx,
            &current_corpus,
            &[fresh.id, empty.id]
        )
        .await?,
        vec![fresh.id, empty.id]
    );
    tx.commit().await?;
    assert_eq!(domain_snapshot(&f).await?, truly_empty_before);
    let fresh_document = truly_empty_before["state"]["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(fresh.id))
        .unwrap();
    assert!(
        fresh_document["document"]["definition"]["sources"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(fresh_document["document"]["session"]["current_turn"].is_null());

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
    let mut tx = f.pool.begin().await?;
    let untouched_corpus = corpus_on(&mut tx, untouched).await?;
    assert!(
        repo.authorized_channel_ids_in_transaction(
            &mut tx,
            &untouched_corpus,
            &[]
        )
        .await?
        .is_empty()
    );
    assert!(
        repo.authorized_channel_ids_in_transaction(
            &mut tx,
            &untouched_corpus,
            &[fresh.id]
        )
        .await?
        .is_empty()
    );
    tx.commit().await?;
    let after_rows: (i64, i64) = sqlx::query_as("SELECT (SELECT count(*) FROM channel_modes WHERE owner_id=$1),(SELECT count(*) FROM watch_viewings WHERE owner_id=$1)").bind(untouched).fetch_one(&f.pool).await?;
    assert_eq!(after_rows, rows);
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn directory_preserves_active_progress_and_archived_lineups_without_starting_playback(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let DomainContext::Personal { ticket, .. } =
        channel(&f, true, 1, Uuid::now_v7()).await?
    else {
        unreachable!()
    };
    let personal_id = ticket.ticket.channel_id;
    // The older personal channel must still follow all finite lineups.
    let finite = finite_card_definition(&f).await?;
    repo.archive_qualified(
        f.owner,
        finite.id,
        ArchiveChannelRequest {
            expected_revision: finite.revision,
            archived: true,
        },
        Some(1),
    )
    .await?;
    sqlx::query("UPDATE channels SET document=jsonb_set(document,'{session,position_ms}','42000') WHERE id=$1")
        .bind(personal_id).execute(&f.pool).await?;

    let before = domain_snapshot(&f).await?;
    let guide = repo.directory(f.owner).await?;
    assert_eq!(guide.entries.len(), 2);
    let first = &guide.entries[0];
    assert_eq!(first.id, finite.id);
    assert!(first.archived && !first.selected);
    let second = &guide.entries[1];
    assert_eq!(second.id, personal_id);
    assert!(second.selected);
    assert!(matches!(&second.state,ChannelDirectoryStateV1::Current {
        media_id, title, position_ms:42000, ..
    } if media_id==&f.episode && title=="Connected episode"));
    assert_eq!(domain_snapshot(&f).await?, before);
    let json = serde_json::to_string(&guide)?;
    for forbidden in [
        "device_id",
        "viewing_id",
        "ticket",
        "forecast",
        "canonical_media_key",
        "session_id",
    ] {
        assert!(!json.contains(forbidden));
    }
    // A notice on another copy of this occurrence must redact the guide too.
    sqlx::query(
        "UPDATE channels SET document=jsonb_set(document,'{session,previous_item}',
         jsonb_set(document#>'{session,current_turn,items,0}', '{notice}',
            jsonb_build_object('code','withdrawn','message','Unavailable'))) WHERE id=$1"
    ).bind(personal_id).execute(&f.pool).await?;
    let withdrawn = repo.directory(f.owner).await?;
    let row = withdrawn
        .entries
        .iter()
        .find(|r| r.id == personal_id)
        .unwrap();
    assert_eq!(row.state, ChannelDirectoryStateV1::NeedsAttention);
    // A stored title and progress are not displayable after a provider
    // identity changes even when the original series remains authorized.
    sqlx::query("UPDATE channels SET document=jsonb_set(document #- '{session,previous_item}', '{session,current_turn,items,0,canonical_media_key,series_id}','9999999') WHERE id=$1")
        .bind(personal_id).execute(&f.pool).await?;
    let changed = repo.directory(f.owner).await?;
    let row = changed
        .entries
        .iter()
        .find(|r| r.id == personal_id)
        .unwrap();
    assert_eq!(row.state, ChannelDirectoryStateV1::NeedsAttention);
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn automatic_covers_skip_denied_images_without_mixing_rows(
    pool: PgPool,
) -> Result<()> {
    use crate::database::repositories::artwork::PostgresArtworkRepository;
    let f = fixture(&pool).await?;
    let second = fixture(&pool).await?;
    let third = fixture(&pool).await?;
    let mut ids = [
        *f.series.as_uuid(),
        *second.series.as_uuid(),
        *third.series.as_uuid(),
    ];
    ids.sort_unstable();
    let [hidden, middle, last] = ids;
    let posters = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
    for (i, (series, iid)) in ids.into_iter().zip(posters).enumerate() {
        sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) VALUES($1,'poster',$2,$3,'series',100,150,0,0)")
            .bind(iid).bind(format!("/directory-{i}.jpg")).bind(series).execute(&f.pool).await?;
        sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,$2,'Cover fixture',$3)")
            .bind(series).bind(700051+i as i64).bind(iid).execute(&f.pool).await?;
    }
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1")
        .bind(f.owner).execute(&f.pool).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) SELECT $1,library_id FROM series WHERE id<>$2")
        .bind(f.owner).bind(hidden).execute(&f.pool).await?;
    let corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
    // One fallback is not preferred by any other row. Another has
    // already been checked for a different row. One has no allowed art.
    let mut page = [
        (Default::default(), vec![last, middle, hidden]),
        (Default::default(), vec![last]),
        (Default::default(), vec![hidden]),
        (Default::default(), vec![hidden, last]),
    ];
    PostgresArtworkRepository::new(f.pool.clone())
        .project_many_from_media(&corpus, &mut page)
        .await?;
    assert_eq!(
        page.map(|(art, _)| art.poster.map(|p| p.iid)),
        [Some(posters[1]), Some(posters[2]), None, Some(posters[2])]
    );
    Ok(())
}
