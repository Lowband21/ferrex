//! New canonical-selection and Skip invariants on the accepted disposable fixture.
use super::*;
use crate::database::repository_ports::watch_status::WatchStatusRepository;

fn query() -> SelectionActivityQueryV1 {
    SelectionActivityQueryV1 {
        version: Some(1),
        personal_channels_version: Some(1),
        collection_source_version: Some(1),
        ..Default::default()
    }
}
fn only(first: u16, last: u16) -> IndependentSeriesSelectionV1 {
    IndependentSeriesSelectionV1::Only {
        windows: vec![SeriesEpisodeWindowV1 {
            season_number: 1,
            first_episode: Some(first),
            last_episode: Some(last),
        }],
    }
}
#[cfg(test)]
async fn snapshot_all(f: &Fixture) -> Result<Value> {
    let domain = domain_snapshot(f).await?;
    let extra:Value=sqlx::query_scalar("SELECT jsonb_build_object('selectors',(SELECT jsonb_agg(to_jsonb(s) ORDER BY canonical_series_key) FROM channel_independent_selections s WHERE owner_id=$1),'activity',(SELECT jsonb_agg(to_jsonb(a) ORDER BY event_order) FROM channel_activity_facts a WHERE owner_id=$1))").bind(f.owner).fetch_one(&f.pool).await?;
    Ok(json!({"domain":domain,"extra":extra}))
}
async fn accept(
    f: &Fixture,
    repo: &PostgresChannelRepository,
    channel: Option<Uuid>,
    revision: Option<u64>,
    draft: PersonalChannelDraft,
    edits: Vec<IndependentSelectionEditV1>,
) -> Result<PersonalChannelDefinitionV2> {
    let preview = repo
        .selection_preview(
            f.owner,
            SelectionAwarePersonalPreviewRequestV1 {
                version: 1,
                preview: PersonalChannelPreviewRequest {
                    channel_id: channel,
                    expected_definition_revision: revision,
                    draft,
                },
                edits,
            },
            negotiation(),
        )
        .await?;
    if let Some(channel) = channel {
        Ok(repo
            .update_personal(
                f.owner,
                channel,
                UpdateChannelRequest {
                    preview_id: preview.preview.preview_id,
                    command_id: Uuid::now_v7(),
                    expected_revision: revision.unwrap(),
                },
                negotiation(),
            )
            .await?)
    } else {
        Ok(repo
            .save_personal(
                f.owner,
                SaveChannelRequest {
                    preview_id: preview.preview.preview_id,
                    command_id: Uuid::now_v7(),
                },
                negotiation(),
            )
            .await?)
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn canonical_selector_filters_future_overlap_and_preserves_legacy_current_and_cursor(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    another_episode(&mut f, 2).await?;
    another_episode(&mut f, 3).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let device = Uuid::now_v7();
    // Existing preview mode initialization is fixture setup, separate from the
    // display projection's no selector/progress writes.
    let mut tx = domain_tx(&f, &repo).await?;
    repo.lock_mode(f.owner, &mut tx).await?;
    tx.commit().await?;
    PostgresWatchStatusRepository::new(f.pool.clone())
        .update_watch_progress(
            f.owner,
            &UpdateProgressRequest {
                media_id: *f.episode.as_uuid(),
                media_type: VideoMediaType::Episode,
                position: 60.,
                duration: 180.,
                episode: None,
                last_media_uuid: None,
            },
        )
        .await?;
    let direct = SourceEntryDraft {
        source_id: Uuid::now_v7(),
        source: PersonalChannelSource::Series { media_id: f.series },
        collection_processing: CollectionProcessing::AfterTurn,
        progress_policy: ChannelProgressPolicy::Independent,
        independent_start: Some(IndependentStart::FromOrdinary),
        caught_up: CaughtUpBehavior::Wait,
    };
    let collection = SourceEntryDraft {
        source_id: Uuid::now_v7(),
        source: PersonalChannelSource::Collection {
            collection_id: f.collection,
        },
        ..direct.clone()
    };
    let draft = PersonalChannelDraft {
        title: "Shared selector".into(),
        source_order: SourceOrder::Ordered,
        turn_length: TurnLength::EpisodeCount { episodes: 2 },
        sources: vec![direct.clone(), collection.clone()],
    };
    // A collection's authorized Series member remains logical membership even
    // with no episodes. Catalog readability alone must not admit its selector.
    let empty_series = Uuid::now_v7();
    let library: Uuid =
        sqlx::query_scalar("SELECT library_id FROM series WHERE id=$1")
            .bind(f.series.as_uuid())
            .fetch_one(&f.pool)
            .await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,700052,'Empty logical member')").bind(empty_series).bind(library).execute(&f.pool).await?;
    sqlx::query("INSERT INTO collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key) VALUES($1,$2,'series',$3,200)").bind(f.collection.0).bind(format!("series:{empty_series}")).bind(empty_series).execute(&f.pool).await?;
    // The collection overlap is a qualified Episode; the other Series member
    // has no episodes. Neither first-use row may need a client-supplied edit.
    sqlx::query("UPDATE collection_manual_memberships SET item_key=$3,media_type='episode',media_id=$4 WHERE collection_id=$1 AND media_id=$2")
        .bind(f.collection.0).bind(f.series.as_uuid()).bind(format!("episode:{}",f.episode.as_uuid())).bind(f.episode.as_uuid()).execute(&f.pool).await?;
    let mut collection_only = draft.clone();
    collection_only.sources = vec![collection.clone()];
    let before = snapshot_all(&f).await?;
    let episode_qualified = repo
        .selection_preview(
            f.owner,
            SelectionAwarePersonalPreviewRequestV1 {
                version: 1,
                preview: PersonalChannelPreviewRequest {
                    channel_id: None,
                    expected_definition_revision: None,
                    draft: collection_only,
                },
                edits: vec![],
            },
            negotiation(),
        )
        .await?;
    assert_eq!(episode_qualified.selections.len(), 2);
    assert!(episode_qualified.selections.iter().all(|row| row.selection
        == IndependentSeriesSelectionV1::All
        && row.selection_revision == 0
        && row.editable
        && row.series_id.is_some()
        && row.title.is_some()));
    assert_eq!(snapshot_all(&f).await?, before);
    let empty_edit = IndependentSelectionEditV1 {
        series_id: MediaID::Series(SeriesID(empty_series)),
        expected_selection_revision: 0,
        selection: IndependentSeriesSelectionV1::All,
    };
    let logical = repo
        .selection_preview(
            f.owner,
            SelectionAwarePersonalPreviewRequestV1 {
                version: 1,
                preview: PersonalChannelPreviewRequest {
                    channel_id: None,
                    expected_definition_revision: None,
                    draft: draft.clone(),
                },
                edits: vec![],
            },
            negotiation(),
        )
        .await?;
    assert_eq!(logical.selections.len(), 2);
    let primary = logical
        .selections
        .iter()
        .find(|row| row.canonical_series_key.series_id == 700051)
        .unwrap()
        .clone();
    assert!(
        primary.editable
            && primary.series_id.is_some()
            && primary.title.is_some()
    );
    assert_eq!(primary.selection, IndependentSeriesSelectionV1::All);
    assert_eq!(primary.selection_revision, 0);
    let captured:Value=sqlx::query_scalar("SELECT document->'selector_plan' FROM channel_previews WHERE owner_id=$1 AND id=$2").bind(f.owner).bind(logical.preview.preview_id).fetch_one(&f.pool).await?;
    assert_eq!(captured, json!({"base":{},"proposed":{}}));
    assert_eq!(snapshot_all(&f).await?, before);
    // Saving a source-only preview persists no displayed implicit defaults.
    let unfiltered = repo
        .save_personal(
            f.owner,
            SaveChannelRequest {
                preview_id: logical.preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation(),
        )
        .await?;
    let stored_count:i64=sqlx::query_scalar("SELECT count(*) FROM channel_independent_selections WHERE owner_id=$1 AND channel_id=$2").bind(f.owner).bind(unfiltered.id).fetch_one(&f.pool).await?;
    assert_eq!(stored_count, 0);
    let before_read = snapshot_all(&f).await?;
    let first_page = repo
        .independent_selections(
            f.owner,
            unfiltered.id,
            SelectionActivityQueryV1 {
                limit: Some(1),
                ..query()
            },
        )
        .await?;
    assert_eq!(first_page.items.len(), 1);
    assert_eq!(
        first_page.items[0].canonical_series_key,
        primary.canonical_series_key
    );
    assert_eq!(first_page.items[0].selection_revision, 0);
    let old_cursor = first_page.next_cursor.unwrap();
    let second_page = repo
        .independent_selections(
            f.owner,
            unfiltered.id,
            SelectionActivityQueryV1 {
                limit: Some(1),
                cursor: Some(old_cursor.clone()),
                ..query()
            },
        )
        .await?;
    assert_eq!(second_page.items.len(), 1);
    assert_eq!(second_page.items[0].canonical_series_key.series_id, 700052);
    assert_eq!(second_page.items[0].selection_revision, 0);
    assert!(second_page.next_cursor.is_none());
    assert_eq!(snapshot_all(&f).await?, before_read);
    sqlx::query("DELETE FROM collection_manual_memberships WHERE collection_id=$1 AND media_id=$2").bind(f.collection.0).bind(empty_series).execute(&f.pool).await?;
    let before = snapshot_all(&f).await?;
    assert!(
        matches!(repo.independent_selections(f.owner, unfiltered.id, SelectionActivityQueryV1 { limit: Some(1), cursor: Some(old_cursor), ..query() }).await, Err(MediaError::Conflict(code)) if code == "channel_reconcile_required")
    );
    assert_eq!(snapshot_all(&f).await?, before);
    assert!(
        matches!(repo.selection_preview(f.owner, SelectionAwarePersonalPreviewRequestV1 {
        version: 1,
        preview: PersonalChannelPreviewRequest { channel_id: None, expected_definition_revision: None, draft: draft.clone() },
        edits: vec![empty_edit],
    }, negotiation()).await, Err(MediaError::Conflict(code)) if code == "channel_selection_membership_changed")
    );
    // The first Set uses only the server-qualified locator and revision; the
    // existing update Save atomically commits its first stored Only revision.
    let before = snapshot_all(&f).await?;
    let first_only = repo
        .selection_preview(
            f.owner,
            SelectionAwarePersonalPreviewRequestV1 {
                version: 1,
                preview: PersonalChannelPreviewRequest {
                    channel_id: Some(unfiltered.id),
                    expected_definition_revision: Some(unfiltered.revision),
                    draft: draft.clone(),
                },
                edits: vec![IndependentSelectionEditV1 {
                    series_id: primary.series_id.unwrap(),
                    expected_selection_revision: primary.selection_revision,
                    selection: only(2, 3),
                }],
            },
            negotiation(),
        )
        .await?;
    assert_eq!(first_only.selections.len(), 1);
    assert_eq!(
        first_only.selections[0].canonical_series_key,
        primary.canonical_series_key
    );
    assert_eq!(first_only.selections[0].selection_revision, 0);
    assert_eq!(first_only.selections[0].selection, only(2, 3));
    assert_eq!(snapshot_all(&f).await?, before);
    let def = repo
        .update_personal(
            f.owner,
            unfiltered.id,
            UpdateChannelRequest {
                preview_id: first_only.preview.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: unfiltered.revision,
            },
            negotiation(),
        )
        .await?;
    let after = snapshot_all(&f).await?;
    for field in [
        "mode",
        "cursors",
        "items",
        "ordinary",
        "episode",
        "global",
        "events",
        "mutations",
    ] {
        assert_eq!(
            after["domain"]["state"][field], before["domain"]["state"][field],
            "first Only Save changed {field}"
        );
    }
    let selectors = repo
        .independent_selections(f.owner, def.id, query())
        .await?;
    assert_eq!(selectors.items.len(), 1);
    assert_eq!(selectors.items[0].selection_revision, 1);
    assert!(selectors.items[0].editable);
    let started = repo
        .personal_command(
            f.owner,
            PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                expected_mode_revision: 0,
                expected_session_revision: Some(0),
                expected_definition_revision: Some(def.revision),
                device_id: device,
                command: PersonalChannelCommand::Start { channel_id: def.id },
            },
            negotiation(),
        )
        .await?;
    let session = started.session.unwrap();
    let turn = session.current_turn.as_ref().unwrap();
    assert_eq!(
        turn.items
            .iter()
            .map(|item| match item.canonical_media_key {
                CanonicalMediaKey::Episode { episode_number, .. } =>
                    episode_number,
                _ => 0,
            })
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    let cursor:Value=sqlx::query_scalar("SELECT jsonb_build_object('rows',(SELECT jsonb_agg(to_jsonb(c) ORDER BY cursor_id) FROM channel_shared_cursors c WHERE owner_id=$1 AND channel_id=$2),'items',(SELECT jsonb_agg(to_jsonb(p) ORDER BY canonical_media_key) FROM channel_item_progress p WHERE owner_id=$1 AND cursor_id IN (SELECT cursor_id FROM channel_shared_cursors WHERE owner_id=$1 AND channel_id=$2)))").bind(f.owner).bind(def.id).fetch_one(&f.pool).await?;
    assert_eq!(cursor["rows"].as_array().unwrap().len(), 2); // removed empty member stays initialized
    assert_eq!(
        cursor["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["canonical_key"] == "v1:tmdb:series:700051")
            .count(),
        1
    ); // overlap shares one cursor
    assert!(cursor["items"].as_array().unwrap().iter().any(|item| {
        item["canonical_media_key"]
            .as_str()
            .unwrap()
            .ends_with(":1:1")
            && item["position_ms"] == 60_000
    }));
    let before = snapshot_all(&f).await?;
    let edited = accept(
        &f,
        &repo,
        Some(def.id),
        Some(def.revision),
        draft.clone(),
        vec![IndependentSelectionEditV1 {
            series_id: f.series,
            expected_selection_revision: 1,
            selection: only(1, 1),
        }],
    )
    .await?;
    let after = snapshot_all(&f).await?;
    for field in [
        "mode",
        "viewings",
        "cursors",
        "items",
        "ordinary",
        "episode",
        "global",
        "events",
        "mutations",
    ] {
        assert_eq!(
            after["domain"]["state"][field], before["domain"]["state"][field],
            "selector edit changed {field}"
        );
    }
    let current = repo
        .personal_session(f.owner, def.id, negotiation())
        .await?;
    assert_eq!(current.current_turn, session.current_turn);
    assert_eq!(current.ticket, session.ticket);
    let forecast = repo
        .personal_forecast(
            f.owner,
            def.id,
            ChannelForecastQuery {
                personal_channels_version: Some(1),
                collection_source_version: Some(1),
                limit: Some(5),
            },
        )
        .await?;
    assert!(forecast.turns.iter().flat_map(|turn| &turn.items).all(
        |item| matches!(
            item.canonical_media_key,
            CanonicalMediaKey::Episode {
                episode_number: 1,
                ..
            }
        )
    ));
    // An unaware legacy source-only edit cannot erase or reset the selector.
    let legacy = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: Some(def.id),
                expected_definition_revision: Some(edited.revision),
                draft: draft.clone(),
            },
            negotiation(),
        )
        .await?;
    let legacy_def = repo
        .update_personal(
            f.owner,
            def.id,
            UpdateChannelRequest {
                preview_id: legacy.preview_id,
                command_id: Uuid::now_v7(),
                expected_revision: edited.revision,
            },
            negotiation(),
        )
        .await?;
    assert_eq!(
        repo.independent_selections(f.owner, def.id, query())
            .await?
            .items[0]
            .selection_revision,
        2
    );
    // Removing membership retains the setting; an explicit orphan edit refuses.
    let mut empty = draft.clone();
    empty.sources.clear();
    let removed = accept(
        &f,
        &repo,
        Some(def.id),
        Some(legacy_def.revision),
        empty.clone(),
        vec![],
    )
    .await?;
    let retained = repo
        .independent_selections(f.owner, def.id, query())
        .await?;
    assert!(!retained.items[0].editable);
    assert_eq!(retained.items[0].selection_revision, 2);
    let before = snapshot_all(&f).await?;
    assert!(
        matches!(repo.selection_preview(f.owner,SelectionAwarePersonalPreviewRequestV1 {version:1,preview:PersonalChannelPreviewRequest {channel_id:Some(def.id),expected_definition_revision:Some(removed.revision),draft:empty},edits:vec![IndependentSelectionEditV1 {series_id:f.series,expected_selection_revision:2,selection:IndependentSeriesSelectionV1::All}]},negotiation()).await,Err(MediaError::Conflict(code)) if code=="channel_selection_membership_changed")
    );
    assert_eq!(snapshot_all(&f).await?, before);
    // An authorized physical alias uses the one retained canonical setting.
    let alias = Uuid::now_v7();
    let library = Uuid::now_v7();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$2,'tvshows',ARRAY['/fixture/qualified-alias'],false,false)")
        .bind(library).bind(format!("Qualified {library}")).execute(&f.pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,700051,'Qualified alias')").bind(alias).bind(library).execute(&f.pool).await?;
    let reintroduced = accept(
        &f,
        &repo,
        Some(def.id),
        Some(removed.revision),
        draft.clone(),
        vec![IndependentSelectionEditV1 {
            series_id: MediaID::Series(ferrex_model::SeriesID(alias)),
            expected_selection_revision: 2,
            selection: IndependentSeriesSelectionV1::All,
        }],
    )
    .await?;
    let all = repo
        .independent_selections(f.owner, def.id, query())
        .await?;
    assert_eq!(all.items.len(), 1);
    assert_eq!(all.items[0].selection_revision, 3);
    assert!(all.items[0].editable);
    assert_eq!(
        repo.personal_session(f.owner, def.id, negotiation())
            .await?
            .current_turn,
        session.current_turn
    );
    // Same provider aliases with contradictory proposals do not use source order.
    assert!(
        matches!(repo.selection_preview(f.owner,SelectionAwarePersonalPreviewRequestV1 {version:1,preview:PersonalChannelPreviewRequest {channel_id:Some(def.id),expected_definition_revision:Some(reintroduced.revision),draft},edits:vec![IndependentSelectionEditV1 {series_id:f.series,expected_selection_revision:3,selection:only(1,1)},IndependentSelectionEditV1 {series_id:MediaID::Series(ferrex_model::SeriesID(alias)),expected_selection_revision:3,selection:only(2,2)}]},negotiation()).await,Err(MediaError::Conflict(code)) if code=="channel_selection_alias_conflict")
    );
    // Empty selection suppresses only future candidates, including Repeat.
    // A protected unfinished turn resumes intact after an explicit Skip.
    let mut repeat = reintroduced.clone();
    for source in &mut repeat.sources {
        source.caught_up = CaughtUpBehavior::Repeat;
    }
    let before = snapshot_all(&f).await?;
    let empty = accept(
        &f,
        &repo,
        Some(def.id),
        Some(reintroduced.revision),
        PersonalChannelDraft {
            title: repeat.title,
            source_order: repeat.source_order,
            turn_length: repeat.turn_length,
            sources: repeat.sources,
        },
        vec![IndependentSelectionEditV1 {
            series_id: f.series,
            expected_selection_revision: 3,
            selection: IndependentSeriesSelectionV1::Only { windows: vec![] },
        }],
    )
    .await?;
    let current = repo
        .personal_session(f.owner, def.id, negotiation())
        .await?;
    assert!(current.future.turns.is_empty());
    assert_eq!(current.current_turn, session.current_turn);
    assert_eq!(
        snapshot_all(&f).await?["domain"]["state"]["cursors"],
        before["domain"]["state"]["cursors"]
    );
    let skipped = repo
        .personal_command(
            f.owner,
            PersonalChannelCommandRequest {
                command_id: Uuid::now_v7(),
                expected_mode_revision: started.mode.revision,
                expected_session_revision: Some(current.revision),
                expected_definition_revision: Some(empty.revision),
                device_id: device,
                command: PersonalChannelCommand::SkipTurn {
                    ticket: current.ticket.unwrap(),
                    observation: None,
                },
            },
            negotiation(),
        )
        .await?;
    assert_eq!(skipped.session.unwrap().current_turn, session.current_turn);
    assert_eq!(
        snapshot_all(&f).await?["domain"]["state"]["cursors"],
        before["domain"]["state"]["cursors"]
    );
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn canonical_skip_activity_is_atomic_factual_deduplicated_and_authority_safe(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    another_episode(&mut f, 2).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let device = Uuid::now_v7();
    let context = channel(&f, true, 2, device).await?;
    let (ticket, mode, session) = match context {
        DomainContext::Personal {
            ticket,
            mode_revision,
            session_revision,
            ..
        } => (ticket, mode_revision, session_revision),
        _ => unreachable!(),
    };
    let request = PersonalChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode,
        expected_session_revision: Some(session),
        expected_definition_revision: Some(1),
        device_id: device,
        command: PersonalChannelCommand::SkipTurn {
            ticket: ticket.clone(),
            observation: None,
        },
    };
    let before = snapshot_all(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    repo.personal_command_in_transaction(
        &mut tx,
        f.owner,
        request.clone(),
        negotiation(),
    )
    .await?;
    tx.rollback().await?;
    assert_eq!(snapshot_all(&f).await?, before);
    let first = repo
        .personal_command(f.owner, request.clone(), negotiation())
        .await?;
    let after = snapshot_all(&f).await?;
    assert_eq!(after["extra"]["activity"].as_array().unwrap().len(), 1);
    for field in [
        "ordinary",
        "episode",
        "completed",
        "global",
        "events",
        "items",
        "mutations",
        "watch_fence",
    ] {
        assert_eq!(
            after["domain"]["state"][field], before["domain"]["state"][field],
            "no-sample Skip changed {field}"
        );
    }
    repo.personal_command(f.owner, request, negotiation())
        .await?;
    assert_eq!(snapshot_all(&f).await?, after);
    let page = repo
        .channel_activity(f.owner, ticket.ticket.channel_id, query())
        .await?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].kind, ChannelActivityKindV1::Skipped);
    assert_eq!(page.items[0].occurrence_id, ticket.ticket.occurrence_id);
    assert_eq!(page.items[0].turn_id, Some(ticket.viewing_binding.turn_id));
    assert_eq!(snapshot_all(&f).await?, after);
    assert!(
        !after["extra"]["activity"]
            .as_array()
            .unwrap()
            .iter()
            .any(|fact| fact["kind"] == "played")
    );
    let next = first.directive.unwrap();
    repo.personal_command(
        f.owner,
        PersonalChannelCommandRequest {
            command_id: Uuid::now_v7(),
            expected_mode_revision: first.mode.revision,
            expected_session_revision: first.receipt.session_revision,
            expected_definition_revision: Some(1),
            device_id: device,
            command: PersonalChannelCommand::SkipTurn {
                ticket: next,
                observation: None,
            },
        },
        negotiation(),
    )
    .await?;
    let first_page = repo
        .channel_activity(
            f.owner,
            ticket.ticket.channel_id,
            SelectionActivityQueryV1 {
                limit: Some(1),
                ..query()
            },
        )
        .await?;
    assert_eq!(first_page.items.len(), 1);
    assert!(first_page.next_cursor.is_some());
    let second_page = repo
        .channel_activity(
            f.owner,
            ticket.ticket.channel_id,
            SelectionActivityQueryV1 {
                limit: Some(1),
                cursor: first_page.next_cursor,
                ..query()
            },
        )
        .await?;
    assert_eq!(second_page.items.len(), 1);
    assert_ne!(first_page.items[0].event_id, second_page.items[0].event_id);
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&f.pool).await?;
    let before = snapshot_all(&f).await?;
    let hidden = repo
        .channel_activity(f.owner, ticket.ticket.channel_id, query())
        .await?;
    assert_eq!(hidden.items.len(), 2);
    assert!(hidden.items.iter().all(|item| item.item.is_none()));
    assert_eq!(snapshot_all(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        sqlx::query("DELETE FROM channel_activity_facts WHERE owner_id=$1")
            .bind(f.owner)
            .execute(&mut *tx)
            .await
            .is_err()
    );
    tx.rollback().await?;
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn finite_skip_activity_uses_original_occurrence_and_receipt_atomically(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let device = Uuid::now_v7();
    let context = channel(&f, false, 1, device).await?;
    let (ticket, mode, session) = match context {
        DomainContext::Finite {
            ticket,
            mode_revision,
            session_revision,
            ..
        } => (ticket, mode_revision, session_revision),
        _ => unreachable!(),
    };
    let request = ChannelCommandRequest {
        command_id: Uuid::now_v7(),
        expected_mode_revision: mode,
        expected_session_revision: Some(session),
        expected_definition_revision: Some(1),
        device_id: device,
        command: ChannelCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::UserSkip,
            observation: None,
        },
    };
    let before = snapshot_all(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    repo.command_with_source_in_transaction(
        &mut tx,
        f.owner,
        request.clone(),
        Some(1),
    )
    .await?;
    tx.rollback().await?;
    assert_eq!(snapshot_all(&f).await?, before);
    let accepted = repo
        .command_qualified(f.owner, request.clone(), Some(1))
        .await?;
    assert!(accepted.directive.is_none());
    let after = snapshot_all(&f).await?;
    for field in [
        "ordinary",
        "episode",
        "completed",
        "global",
        "events",
        "items",
        "mutations",
        "watch_fence",
    ] {
        assert_eq!(
            after["domain"]["state"][field], before["domain"]["state"][field],
            "finite no-sample Skip changed {field}"
        );
    }
    repo.command_qualified(f.owner, request.clone(), Some(1))
        .await?;
    assert_eq!(snapshot_all(&f).await?, after);
    let page = repo
        .channel_activity(f.owner, ticket.channel_id, query())
        .await?;
    assert_eq!(page.items.len(), 1);
    let fact = &page.items[0];
    assert_eq!(fact.kind, ChannelActivityKindV1::Skipped);
    assert_eq!(fact.occurrence_id, ticket.occurrence_id);
    assert!(fact.viewing_id.is_some());
    assert!(fact.turn_id.is_none() && fact.source_id.is_none());
    assert_eq!(fact.item.as_ref().unwrap().media_id, f.episode);
    assert_eq!(
        after["extra"]["activity"][0]["lineup_id"],
        before["domain"]["state"]["viewings"][0]["finite_lineup_id"]
    );
    assert_eq!(
        after["extra"]["activity"][0]["channel_command_id"],
        json!(request.command_id)
    );
    assert_eq!(snapshot_all(&f).await?, after);
    Ok(())
}
