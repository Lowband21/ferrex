use super::*;

async fn episode_fixture(pool: &PgPool) -> Result<(Fixture, MediaID)> {
    let (mut f, _, _) = Box::pin(personal::personal_fixture(pool)).await?;
    let episodes: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM episode_references WHERE tmdb_series_id=700064 ORDER BY season_number,episode_number,id").fetch_all(pool).await?;
    assert_eq!(episodes.len(), 2);
    let request = command(
        &f,
        Action::PlaySelected {
            target: StartTarget::OrdinaryMedia {
                media_id: MediaID::Episode(ferrex_model::EpisodeID(
                    episodes[0],
                )),
                intent: OrdinaryViewingStartIntent::Resume,
            },
            placement: Placement::Now,
        },
    );
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let packet = channel_start::packet(&f, &request).await?;
    let permit = f
        .repo
        .authorize_connected_command(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?;
    personal::started(&mut f, request.operation_id, &permit, packet.snapshot)
        .await?;
    f.repo = f.repo.clone().with_connected_next_episode();
    f.snapshot
        .capabilities
        .actions
        .push(ActionKind::NextEpisode);
    f.snapshot.sequence += 1;
    f.snapshot.position = Some(ConfirmedPosition {
        event_sequence: 1,
        position_ms: 35_000,
        duration_ms: Some(200_000),
    });
    f.repo
        .publish_connected_state(f.receiver, f.incarnation, f.snapshot.clone())
        .await?;
    Ok((f, MediaID::Episode(ferrex_model::EpisodeID(episodes[1]))))
}
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_ordinary_next_episode_captures_strict_successor_rolls_back_and_never_forces_completion(
    pool: PgPool,
) -> Result<()> {
    let (mut f, next) = Box::pin(episode_fixture(&pool)).await?;
    let counts: Option<serde_json::Value> = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(g) ORDER BY canonical_media_key) FROM user_global_watch_state g WHERE owner_id=$1").bind(f.owner).fetch_one(&pool).await?;
    let request = command(&f, Action::NextEpisode);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let captured: serde_json::Value = sqlx::query_scalar("SELECT document->'next_episode' FROM companion_connected_operations WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(captured["target"]["media_id"], serde_json::to_value(next)?);
    assert_ne!(next, f.snapshot.context.as_ref().unwrap().media_id());
    assert_eq!(
        captured["source_key"]["series_id"],
        captured["target_key"]["series_id"]
    );
    assert_eq!(captured["source_key"]["episode_number"], 1);
    assert_eq!(captured["target_key"]["episode_number"], 2);
    let packet =
        channel_start::busy_channel_packet(&pool, &f, &request).await?;
    let before = watch_snapshot(&pool, f.owner).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(next.as_uuid())
        .execute(&pool)
        .await?;
    assert!(matches!(
        f.repo
            .authorize_connected_ordinary_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await,
        Err(CompanionError::Conflict("next_episode_unavailable"))
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    sqlx::query("UPDATE media_files SET is_available=true WHERE media_id=$1")
        .bind(next.as_uuid())
        .execute(&pool)
        .await?;
    sqlx::raw_sql("CREATE FUNCTION ordinary_next_test_abort() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.execution='authorized' AND NEW.document->'prepared_start' IS NOT NULL THEN RAISE EXCEPTION 'fixture Next episode final save'; END IF; RETURN NEW; END $$; CREATE TRIGGER ordinary_next_test_abort BEFORE UPDATE ON companion_connected_operations FOR EACH ROW EXECUTE FUNCTION ordinary_next_test_abort();").execute(&pool).await?;
    assert!(
        f.repo
            .authorize_connected_ordinary_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await
            .is_err()
    );
    assert_eq!(watch_snapshot(&pool, f.owner).await?, before);
    sqlx::raw_sql("DROP TRIGGER ordinary_next_test_abort ON companion_connected_operations; DROP FUNCTION ordinary_next_test_abort();").execute(&pool).await?;
    let OrdinaryReplacementReply::Prepare { permit, .. } = f
        .repo
        .authorize_connected_ordinary_replacement(
            f.receiver,
            &f.corpus,
            request.operation_id,
            packet.clone(),
        )
        .await?
    else {
        unreachable!()
    };
    assert_eq!(permit.action, Action::NextEpisode);
    assert_eq!(permit.prepared.as_ref().unwrap().context().media_id(), next);
    assert_ne!(permit.execution_id, packet.source_execution_id);
    let IdentifiedObservation::Ordinary { request: stopped } = &packet.stopped
    else {
        unreachable!()
    };
    assert_eq!(stopped.terminal, OrdinaryViewingTerminal::Stop);
    let close: serde_json::Value = sqlx::query_scalar("SELECT request#>'{request,request}' FROM companion_connected_domain_attempts WHERE owner_id=$1 AND operation_id=$2 AND phase='finish'").bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(close, serde_json::to_value(stopped)?);
    assert_eq!(sqlx::query_scalar::<_,Option<serde_json::Value>>("SELECT jsonb_agg(to_jsonb(g) ORDER BY canonical_media_key) FROM user_global_watch_state g WHERE owner_id=$1").bind(f.owner).fetch_one(&pool).await?,counts);
    assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM watch_events WHERE owner_id=$1 AND kind='completion'").bind(f.owner).fetch_one(&pool).await?,0);
    let committed = watch_snapshot(&pool, f.owner).await?;
    assert!(matches!(
        f.repo
            .authorize_connected_ordinary_replacement(
                f.receiver,
                &f.corpus,
                request.operation_id,
                packet.clone()
            )
            .await?,
        OrdinaryReplacementReply::Facts { .. }
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    personal::started(&mut f, request.operation_id, &permit, packet.runtime)
        .await?;
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    assert!(matches!(
        f.repo
            .submit_connected_command(
                f.controller,
                &f.corpus,
                command(&f, Action::NextEpisode)
            )
            .await,
        Err(CompanionError::Conflict("next_episode_unavailable"))
    ));
    assert_eq!(watch_snapshot(&pool, f.owner).await?, committed);
    // The DTO's movie restriction remains authoritative before any source pause.
    sqlx::query("UPDATE libraries SET name=name || ' ' || id::text WHERE library_type='movies'").execute(&pool).await?;
    let movie_fixture = fixture(&pool).await?;
    let mut movie_fixture = movie_fixture;
    movie_fixture.repo = movie_fixture.repo.with_connected_next_episode();
    movie_fixture
        .snapshot
        .capabilities
        .actions
        .push(ActionKind::NextEpisode);
    movie_fixture.snapshot.sequence += 1;
    movie_fixture
        .repo
        .publish_connected_state(
            movie_fixture.receiver,
            movie_fixture.incarnation,
            movie_fixture.snapshot.clone(),
        )
        .await?;
    assert!(
        movie_fixture
            .repo
            .submit_connected_command(
                movie_fixture.controller,
                &movie_fixture.corpus,
                command(&movie_fixture, Action::NextEpisode)
            )
            .await
            .is_err()
    );
    Ok(())
}
