//! New domain persistence/mutation checks; reuse the accepted disposable fixture.
mod channel_recovery;
mod channel_start;
mod composed_locks;
mod existing_empty;
mod selection_activity;
mod standard_desktop;
mod unstarted_viewing_cancel;
use super::*;
use crate::database::repositories::{
    channels::continuation::*, watch_status::ledger,
};
use sqlx::Row;

#[cfg(test)]
async fn another_episode(f: &mut Fixture, number: i16) -> Result<MediaID> {
    let episode = Uuid::now_v7();
    let file = Uuid::now_v7();
    let (series,season,library):(Uuid,Uuid,Uuid)=sqlx::query_as("SELECT er.series_id,er.season_id,mf.library_id FROM episode_references er JOIN media_files mf ON mf.id=er.file_id WHERE er.id=$1")
        .bind(f.episode.as_uuid()).fetch_one(&f.pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode',$4,'continued.mkv',100)")
        .bind(file).bind(library).bind(episode).bind(format!("/fixture/connected/{episode}.mkv")).execute(&f.pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,700051)")
        .bind(episode).bind(series).bind(season).bind(file).bind(number).execute(&f.pool).await?;
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,runtime) VALUES($1,$2,'Continued episode',10)")
        .bind(episode).bind(700051000_i64+number as i64).execute(&f.pool).await?;
    f.corpus = corpus_on(&mut *f.pool.acquire().await?, f.owner).await?;
    Ok(MediaID::Episode(EpisodeID(episode)))
}
async fn domain_tx<'a>(
    f: &Fixture,
    repo: &'a PostgresChannelRepository,
) -> Result<Transaction<'a, Postgres>> {
    let mut tx = repo.source_command_transaction().await?;
    outer_owner_lock(&mut tx, f.owner).await?;
    Ok(tx)
}
#[cfg(test)]
async fn domain_snapshot(f: &Fixture) -> Result<Value> {
    let mut c = f.pool.acquire().await?;
    let state = snapshot(&mut c, f.owner).await?;
    let tokens: Value=sqlx::query_scalar("SELECT COALESCE(jsonb_agg(to_jsonb(t) ORDER BY token_id),'[]'::jsonb) FROM playback_continuations t WHERE owner_id=$1").bind(f.owner).fetch_one(&mut *c).await?;
    Ok(json!({"state":state,"tokens":tokens}))
}
#[cfg(test)]
async fn row_revision(f: &Fixture, id: Uuid) -> Result<u64> {
    Ok(sqlx::query_scalar::<_,i64>("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(id).fetch_one(&f.pool).await? as u64)
}
fn applied(
    result: DomainHookResult,
) -> (DomainReceipt, Option<PreparedDomainPlayback>) {
    match result {
        DomainHookResult::Applied { receipt, prepared } => (receipt, prepared),
        _ => panic!("expected first application"),
    }
}
async fn ordinary(f: &Fixture, device: Uuid) -> Result<DomainContext> {
    let binding = PostgresWatchStatusRepository::new(f.pool.clone())
        .begin_ordinary_viewing_authorized(
            &f.corpus,
            device,
            &BeginOrdinaryViewingRequest {
                command_id: Uuid::now_v7(),
                media_id: f.episode,
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            },
        )
        .await?;
    let viewing_revision = row_revision(f, binding.viewing_id).await?;
    Ok(DomainContext::Ordinary {
        binding,
        viewing_revision,
    })
}
#[cfg(test)]
async fn channel(
    f: &Fixture,
    personal: bool,
    items: u16,
    device: Uuid,
) -> Result<DomainContext> {
    let repo = PostgresChannelRepository::new(f.pool.clone());
    if personal {
        let preview = repo
            .personal_preview(
                f.owner,
                PersonalChannelPreviewRequest {
                    channel_id: None,
                    expected_definition_revision: None,
                    draft: PersonalChannelDraft {
                        title: "Domain retained".into(),
                        source_order: SourceOrder::Ordered,
                        turn_length: TurnLength::EpisodeCount {
                            episodes: items,
                        },
                        sources: vec![SourceEntryDraft {
                            source_id: Uuid::now_v7(),
                            source: PersonalChannelSource::Series {
                                media_id: f.series,
                            },
                            collection_processing:
                                CollectionProcessing::AfterTurn,
                            progress_policy: ChannelProgressPolicy::Independent,
                            independent_start: Some(
                                IndependentStart::Beginning,
                            ),
                            caught_up: CaughtUpBehavior::Wait,
                        }],
                    },
                },
                negotiation(),
            )
            .await?;
        let def = repo
            .save_personal(
                f.owner,
                SaveChannelRequest {
                    preview_id: preview.preview_id,
                    command_id: Uuid::now_v7(),
                },
                negotiation(),
            )
            .await?;
        let started = repo
            .personal_command(
                f.owner,
                PersonalChannelCommandRequest {
                    command_id: Uuid::now_v7(),
                    expected_mode_revision: 0,
                    expected_session_revision: Some(0),
                    expected_definition_revision: Some(def.revision),
                    device_id: device,
                    command: PersonalChannelCommand::Start {
                        channel_id: def.id,
                    },
                },
                negotiation(),
            )
            .await?;
        let ticket = started.directive.unwrap();
        let viewing_revision =
            row_revision(f, ticket.viewing_binding.viewing_id).await?;
        Ok(DomainContext::Personal {
            ticket,
            mode_revision: started.mode.revision,
            session_revision: started.receipt.session_revision.unwrap(),
            viewing_revision,
        })
    } else {
        let preview = repo
            .collection_preview(
                f.owner,
                CollectionChannelPreviewRequest {
                    title: "Domain finite".into(),
                    collection_id: f.collection,
                    policy: ChannelPolicy::default(),
                },
                Some(1),
            )
            .await?;
        let def = repo
            .save_qualified(
                f.owner,
                SaveChannelRequest {
                    preview_id: preview.preview_id,
                    command_id: Uuid::now_v7(),
                },
                Some(1),
            )
            .await?;
        let started = repo
            .command_qualified(
                f.owner,
                ChannelCommandRequest {
                    command_id: Uuid::now_v7(),
                    expected_mode_revision: 0,
                    expected_session_revision: Some(0),
                    expected_definition_revision: Some(def.revision),
                    device_id: device,
                    command: ChannelCommand::Start { channel_id: def.id },
                },
                Some(1),
            )
            .await?;
        let ticket = started.directive.unwrap();
        let session = started.session.unwrap();
        let viewing_revision=sqlx::query_scalar::<_,i64>("SELECT revision FROM watch_viewings WHERE owner_id=$1 AND finite_session_id=$2 AND finite_lineup_id=$3 AND finite_occurrence_id=$4").bind(f.owner).bind(session.id).bind(session.lineup.id).bind(ticket.occurrence_id).fetch_one(&f.pool).await? as u64;
        Ok(DomainContext::Finite {
            ticket,
            mode_revision: started.mode.revision,
            session_revision: session.revision,
            viewing_revision,
        })
    }
}
fn progress(
    c: &DomainContext,
    device: Uuid,
    eof: bool,
    position: u64,
) -> ProgressIdentity {
    match c {
        DomainContext::Ordinary {
            binding,
            viewing_revision,
        } => ProgressIdentity::Ordinary {
            request: OrdinaryViewingObservationRequest {
                command_id: Uuid::now_v7(),
                binding: binding.clone(),
                expected_viewing_revision: *viewing_revision,
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: position,
                duration_ms: Some(600_000),
                terminal: if eof {
                    OrdinaryViewingTerminal::Eof
                } else {
                    OrdinaryViewingTerminal::Heartbeat
                },
            },
            receipt: None,
        },
        DomainContext::Finite {
            ticket,
            mode_revision,
            session_revision,
            ..
        } => {
            let o = ChannelPlaybackObservation {
                ticket: ticket.clone(),
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: position,
                duration_ms: Some(600_000),
            };
            ProgressIdentity::Finite {
                request: ChannelCommandRequest {
                    command_id: Uuid::now_v7(),
                    expected_mode_revision: *mode_revision,
                    expected_session_revision: Some(*session_revision),
                    expected_definition_revision: None,
                    device_id: device,
                    command: if eof {
                        ChannelCommand::Advance {
                            ticket: ticket.clone(),
                            reason: ChannelAdvanceReason::Eof,
                            observation: Some(o),
                        }
                    } else {
                        ChannelCommand::Checkpoint { observation: o }
                    },
                },
                receipt: None,
            }
        }
        DomainContext::Personal {
            ticket,
            mode_revision,
            session_revision,
            ..
        } => {
            let o = PersonalChannelPlaybackObservation {
                ticket: ticket.clone(),
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: position,
                duration_ms: Some(600_000),
            };
            ProgressIdentity::Personal {
                request: PersonalChannelCommandRequest {
                    command_id: Uuid::now_v7(),
                    expected_mode_revision: *mode_revision,
                    expected_session_revision: Some(*session_revision),
                    expected_definition_revision: None,
                    device_id: device,
                    command: if eof {
                        PersonalChannelCommand::CompleteItem {
                            ticket: ticket.clone(),
                            observation: o,
                            reason: PersonalCompletionReason::Eof,
                        }
                    } else {
                        PersonalChannelCommand::Checkpoint { observation: o }
                    },
                },
                receipt: None,
            }
        }
    }
}
fn context_from_prepared(p: PreparedDomainPlayback) -> DomainContext {
    match p {
        PreparedDomainPlayback::Ordinary {
            binding,
            initial_viewing_revision,
            ..
        } => DomainContext::Ordinary {
            binding,
            viewing_revision: initial_viewing_revision,
        },
        PreparedDomainPlayback::Finite {
            ticket,
            mode_revision,
            session_revision,
            initial_viewing_revision,
            ..
        } => DomainContext::Finite {
            ticket,
            mode_revision,
            session_revision,
            viewing_revision: initial_viewing_revision,
        },
        PreparedDomainPlayback::Personal {
            ticket,
            mode_revision,
            session_revision,
            initial_viewing_revision,
            ..
        } => DomainContext::Personal {
            ticket,
            mode_revision,
            session_revision,
            viewing_revision: initial_viewing_revision,
        },
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_domain_ordinary_suspend_resume_transfer_link_and_rollback(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let source = Uuid::now_v7();
    let dest = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let expected = ordinary(&f, source).await?;
    let old = match &expected {
        DomainContext::Ordinary { binding, .. } => binding.clone(),
        _ => unreachable!(),
    };
    let suspend = SuspendRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        heartbeat: progress(&expected, source, false, 100_000),
        expected: expected.clone(),
    };
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.suspend_open_in_transaction(
            &mut tx,
            &f.corpus,
            &suspend,
            negotiation(),
        )
        .await?,
    );
    assert!(held.continuation.is_some());
    assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.suspend_open_in_transaction(
            &mut tx,
            &f.corpus,
            &suspend,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let row=sqlx::query("SELECT playback_closed,delivery_id,position_ms FROM watch_viewings WHERE owner_id=$1 AND viewing_id=$2").bind(f.owner).bind(old.viewing_id).fetch_one(&f.pool).await?;
    assert!(!row.try_get::<bool, _>("playback_closed")?);
    assert!(row.try_get::<Option<Uuid>, _>("delivery_id")?.is_none());
    assert_eq!(row.try_get::<i64, _>("position_ms")?, 100_000);
    let resume = ResumeRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: source,
        continuation: held.continuation.unwrap(),
    };
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, prepared) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &resume,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let c = context_from_prepared(prepared.unwrap());
    let binding = match &c {
        DomainContext::Ordinary { binding, .. } => binding,
        _ => unreachable!(),
    };
    assert_eq!(binding.viewing_id, old.viewing_id);
    assert_ne!(binding.delivery_id, old.delivery_id);
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(matches!(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &resume,
            negotiation()
        )
        .await?,
        DomainHookResult::Replayed { .. }
    ));
    let mut reused = resume.clone();
    reused.command_id = Uuid::now_v7();
    assert!(matches!(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &reused,
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Consumed
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let heartbeat = match progress(&c, source, false, 575_000) {
        ProgressIdentity::Ordinary { request, .. } => request,
        _ => unreachable!(),
    };
    let admitted = PostgresWatchStatusRepository::new(f.pool.clone())
        .observe_ordinary_viewing_authorized(
            &f.corpus,
            source,
            binding.viewing_id,
            &heartbeat,
        )
        .await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let resolved = repo
        .current_domain_context_in_transaction(&mut tx, &f.corpus, source, &c)
        .await?;
    tx.rollback().await?;
    let transfer = TransferRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        destination_device_id: dest,
        expected: resolved,
        quiescent_heartbeat: ProgressIdentity::Ordinary {
            request: heartbeat.clone(),
            receipt: Some(admitted),
        },
        retained_continuation: None,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, prepared) = applied(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let c = context_from_prepared(prepared.unwrap());
    let fresh = match &c {
        DomainContext::Ordinary { binding, .. } => binding,
        _ => unreachable!(),
    };
    assert_eq!(fresh.viewing_id, old.viewing_id);
    assert_eq!(fresh.device_id, dest);
    let state = domain_snapshot(&f).await?;
    assert_eq!(state["state"]["global"][0]["completion_count"], 1);
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(matches!(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation()
        )
        .await?,
        DomainHookResult::Replayed { .. }
    ));
    let mut old_write = heartbeat;
    old_write.command_id = Uuid::now_v7();
    old_write.event_sequence = 2;
    assert!(
        ledger::observe_ordinary_viewing_in_transaction(
            &mut tx,
            &f.corpus,
            source,
            old.viewing_id,
            &old_write
        )
        .await
        .is_err()
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, state);
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_domain_finite_eof_retains_lineup_and_open_transfer_is_strict(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let next = another_episode(&mut f, 2).await?;
    let source = Uuid::now_v7();
    let dest = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let c = channel(&f, false, 2, source).await?;
    let first = match &c {
        DomainContext::Finite { ticket, .. } => ticket.clone(),
        _ => unreachable!(),
    };
    let finish = FinishRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        eof: progress(&c, source, true, 600_000),
        expected: c,
    };
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &finish,
            negotiation(),
        )
        .await?,
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, p) = applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &finish,
            negotiation(),
        )
        .await?,
    );
    assert!(p.is_none());
    tx.commit().await?;
    let state = domain_snapshot(&f).await?;
    assert_eq!(state["state"]["viewings"].as_array().unwrap().len(), 1);
    assert_eq!(state["state"]["viewings"][0]["playback_closed"], true);
    assert_eq!(
        state["state"]["mode"]["document"]["active_channel_id"],
        Value::Null
    );
    let resume = ResumeRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: source,
        continuation: held.continuation.unwrap(),
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, p) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &resume,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let c = context_from_prepared(p.unwrap());
    let second = match &c {
        DomainContext::Finite { ticket, .. } => ticket.clone(),
        _ => unreachable!(),
    };
    assert_eq!(second.media_id, next);
    assert_eq!(second.session_id, first.session_id);
    assert_ne!(second.occurrence_id, first.occurrence_id);
    let transfer = TransferRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        destination_device_id: dest,
        quiescent_heartbeat: progress(&c, source, false, 100_000),
        expected: c,
        retained_continuation: None,
    };
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(f.owner).execute(&mut *tx).await?;
    assert!(matches!(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Unsupported
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    sqlx::query("UPDATE watch_viewings SET playback_closed=true WHERE owner_id=$1 AND finite_occurrence_id=$2").bind(f.owner).bind(second.occurrence_id).execute(&mut *tx).await?;
    assert!(matches!(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Unsupported
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    sqlx::query("DELETE FROM watch_viewings WHERE owner_id=$1 AND finite_occurrence_id=$2").bind(f.owner).bind(second.occurrence_id).execute(&mut *tx).await?;
    assert!(matches!(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Unsupported
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, p) = applied(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let fresh = match p.unwrap() {
        PreparedDomainPlayback::Finite { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    assert_eq!(fresh.session_id, second.session_id);
    assert_eq!(fresh.occurrence_id, second.occurrence_id);
    assert_ne!(fresh.directive_id, second.directive_id);
    let after = domain_snapshot(&f).await?;
    assert_eq!(after["state"]["viewings"].as_array().unwrap().len(), 2);
    assert_eq!(after["state"]["global"][0]["completion_count"], 1);
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_domain_personal_eof_remainder_accepts_harmless_edit_and_moves_with_oneoff(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let next = another_episode(&mut f, 2).await?;
    let source = Uuid::now_v7();
    let dest = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let c = channel(&f, true, 2, source).await?;
    let first = match &c {
        DomainContext::Personal { ticket, .. } => ticket.clone(),
        _ => unreachable!(),
    };
    let finish = FinishRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        eof: progress(&c, source, true, 600_000),
        expected: c,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, p) = applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &finish,
            negotiation(),
        )
        .await?,
    );
    assert!(p.is_none());
    tx.commit().await?;
    let old = held.continuation.unwrap();
    let def = repo
        .personal_get(f.owner, first.ticket.channel_id, negotiation())
        .await?;
    let preview = repo
        .personal_preview(
            f.owner,
            PersonalChannelPreviewRequest {
                channel_id: Some(def.id),
                expected_definition_revision: Some(def.revision),
                draft: PersonalChannelDraft {
                    title: "Harmless future title".into(),
                    source_order: def.source_order,
                    turn_length: TurnLength::OneItem,
                    sources: def.sources,
                },
            },
            negotiation(),
        )
        .await?;
    repo.update_personal(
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
    let c = ordinary(&f, source).await?;
    let transfer = TransferRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        destination_device_id: dest,
        quiescent_heartbeat: progress(&c, source, false, 100_000),
        expected: c,
        retained_continuation: Some(old),
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (moved, p) = applied(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation(),
        )
        .await?,
    );
    assert!(matches!(p, Some(PreparedDomainPlayback::Ordinary { .. })));
    tx.commit().await?;
    let successor = moved.continuation.unwrap();
    assert_ne!(successor, old);
    // The one-off has its own ordinary EOF/count, before channel continuation.
    let oneoff = context_from_prepared(p.unwrap());
    let mut tx = domain_tx(&f, &repo).await?;
    let (ended, prepared) = applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &FinishRequest {
                command_id: Uuid::now_v7(),
                source_device_id: dest,
                eof: progress(&oneoff, dest, true, 600_000),
                expected: oneoff,
            },
            negotiation(),
        )
        .await?,
    );
    assert!(ended.continuation.is_none() && prepared.is_none());
    tx.commit().await?;
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, p) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: dest,
                continuation: successor,
            },
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let next_ticket = match p.unwrap() {
        PreparedDomainPlayback::Personal { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    assert_eq!(next_ticket.ticket.media_id, next);
    assert_eq!(
        next_ticket.viewing_binding.turn_id,
        first.viewing_binding.turn_id
    );
    assert_eq!(
        next_ticket.viewing_binding.source_id,
        first.viewing_binding.source_id
    );
    assert_eq!(
        next_ticket.viewing_binding.cursor_id,
        first.viewing_binding.cursor_id
    );
    assert_eq!(
        next_ticket.viewing_binding.cursor_cycle,
        first.viewing_binding.cursor_cycle
    );
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.finish_and_retain_in_transaction(&mut tx,&f.corpus,&finish,negotiation()).await?,DomainHookResult::Replayed{receipt} if receipt.continuation==Some(old))
    );
    assert!(matches!(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &ResumeRequest {
                command_id: Uuid::now_v7(),
                destination_device_id: source,
                continuation: old
            },
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Consumed
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    assert_eq!(
        before["state"]["global"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["completion_count"].as_i64().unwrap())
            .sum::<i64>(),
        2
    );
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_domain_personal_open_item_fences_mutation_then_resume_transfer_keeps_identity(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let source = Uuid::now_v7();
    let dest = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let c = channel(&f, true, 1, source).await?;
    let old = match &c {
        DomainContext::Personal { ticket, .. } => ticket.clone(),
        _ => unreachable!(),
    };
    let suspend = SuspendRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        heartbeat: progress(&c, source, false, 100_000),
        expected: c,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.suspend_open_in_transaction(
            &mut tx,
            &f.corpus,
            &suspend,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let resume = ResumeRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: source,
        continuation: held.continuation.unwrap(),
    };
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    sqlx::query("INSERT INTO watch_ordinary_mutations(owner_id,canonical_media_key,revision) VALUES($1,$2,1) ON CONFLICT(owner_id,canonical_media_key) DO UPDATE SET revision=watch_ordinary_mutations.revision+1").bind(f.owner).bind(old.viewing_binding.canonical_media_key.storage_key()).execute(&mut *tx).await?;
    assert!(matches!(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &resume,
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Superseded
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, p) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &resume,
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
    assert_eq!(resumed.viewing_binding, old.viewing_binding);
    assert_ne!(resumed.ticket.directive_id, old.ticket.directive_id);
    assert_eq!(resumed.ticket.resume_position_ms, 100_000);
    let transfer = TransferRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        destination_device_id: dest,
        quiescent_heartbeat: progress(&c, source, false, 575_000),
        expected: c,
        retained_continuation: None,
    };
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    applied(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation(),
        )
        .await?,
    );
    assert!(sqlx::query("SELECT 1/0").execute(&mut *tx).await.is_err());
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, p) = applied(
        repo.transfer_open_in_transaction(
            &mut tx,
            &f.corpus,
            &transfer,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let fresh = match p.unwrap() {
        PreparedDomainPlayback::Personal { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    assert_eq!(fresh.viewing_binding, old.viewing_binding);
    assert_eq!(fresh.ticket.occurrence_id, old.ticket.occurrence_id);
    assert_ne!(fresh.ticket.directive_id, old.ticket.directive_id);
    let state = domain_snapshot(&f).await?;
    assert_eq!(state["state"]["global"][0]["completion_count"], 1);
    assert!(state["state"]["ordinary"].is_null());
    assert_eq!(state["state"]["execution"][0]["state"], "pending");
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        ledger::observe_on(
            &mut tx,
            &f.corpus,
            old.viewing_binding.viewing_id,
            &ledger::ConfirmedObservation {
                device_id: source,
                delivery_id: old.ticket.directive_id,
                server_generation: old.ticket.server_generation,
                local_engine_generation: 1,
                event_sequence: 2,
                position_ms: 600_000,
                duration_ms: Some(600_000),
                intent: crate::domain::watch::WatchObservationIntent::Eof
            }
        )
        .await
        .is_err()
    );
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, state);
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_domain_turn_boundary_defers_programming_then_waits_and_retains_immutable_successor(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    let source = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let c = channel(&f, true, 1, source).await?;
    let old = match &c {
        DomainContext::Personal { ticket, .. } => ticket.clone(),
        _ => unreachable!(),
    };
    let finish = FinishRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        eof: progress(&c, source, true, 600_000),
        expected: c,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &finish,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let first = held.continuation.unwrap();
    let snapshot = domain_snapshot(&f).await?;
    assert_eq!(snapshot["state"]["turns"].as_array().unwrap().len(), 1);
    assert_eq!(
        snapshot["state"]["channels"][0]["document"]["session"]["current_turn"],
        Value::Null
    );
    let waiting = ResumeRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: source,
        continuation: first,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (wait, p) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &waiting,
            negotiation(),
        )
        .await?,
    );
    assert_eq!(wait.outcome, DomainOutcome::Waiting);
    assert!(p.is_none());
    tx.commit().await?;
    let successor = wait.continuation.unwrap();
    assert_ne!(successor, first);
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(
        matches!(repo.resume_continuation_in_transaction(&mut tx,&f.corpus,&waiting,negotiation()).await?,DomainHookResult::Replayed{receipt} if receipt.continuation==Some(successor))
    );
    tx.rollback().await?;
    for sql in [
        "UPDATE playback_continuations SET payload='{}' WHERE owner_id=$1",
        "DELETE FROM playback_continuations WHERE owner_id=$1",
        "DELETE FROM watch_command_receipts WHERE owner_id=$1 AND request ? 'playback_domain'",
    ] {
        let mut tx = domain_tx(&f, &repo).await?;
        assert!(
            sqlx::query(sql)
                .bind(f.owner)
                .execute(&mut *tx)
                .await
                .is_err()
        );
        tx.rollback().await?;
    }
    let next = another_episode(&mut f, 2).await?;
    let resume = ResumeRequest {
        command_id: Uuid::now_v7(),
        destination_device_id: source,
        continuation: successor,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (_, p) = applied(
        repo.resume_continuation_in_transaction(
            &mut tx,
            &f.corpus,
            &resume,
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let next_ticket = match p.unwrap() {
        PreparedDomainPlayback::Personal { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    assert_eq!(next_ticket.ticket.media_id, next);
    assert_ne!(
        next_ticket.viewing_binding.turn_id,
        old.viewing_binding.turn_id
    );
    assert_ne!(
        next_ticket.viewing_binding.viewing_id,
        old.viewing_binding.viewing_id
    );
    let state = domain_snapshot(&f).await?;
    assert_eq!(state["state"]["turns"].as_array().unwrap().len(), 2);
    assert!(
        state["state"]["viewings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["viewing_id"]
                == old.viewing_binding.viewing_id.to_string())
            .unwrap()["playback_closed"]
            .as_bool()
            .unwrap()
    );
    Ok(())
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn connected_domain_finite_open_resume_preserves_viewing_and_normal_eof_cannot_be_retained(
    pool: PgPool,
) -> Result<()> {
    let mut f = fixture(&pool).await?;
    another_episode(&mut f, 2).await?;
    let source = Uuid::now_v7();
    let repo = PostgresChannelRepository::new(f.pool.clone());
    let c = channel(&f, false, 2, source).await?;
    let old = match &c {
        DomainContext::Finite { ticket, .. } => ticket.clone(),
        _ => unreachable!(),
    };
    let old_viewing: Uuid=sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND finite_occurrence_id=$2").bind(f.owner).bind(old.occurrence_id).fetch_one(&f.pool).await?;
    let suspend = SuspendRequest {
        command_id: Uuid::now_v7(),
        source_device_id: source,
        heartbeat: progress(&c, source, false, 100_000),
        expected: c,
    };
    let mut tx = domain_tx(&f, &repo).await?;
    let (held, _) = applied(
        repo.suspend_open_in_transaction(
            &mut tx,
            &f.corpus,
            &suspend,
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
                destination_device_id: source,
                continuation: held.continuation.unwrap(),
            },
            negotiation(),
        )
        .await?,
    );
    tx.commit().await?;
    let c = context_from_prepared(p.unwrap());
    let ticket = match &c {
        DomainContext::Finite { ticket, .. } => ticket,
        _ => unreachable!(),
    };
    assert_eq!(ticket.occurrence_id, old.occurrence_id);
    assert_ne!(ticket.directive_id, old.directive_id);
    assert_eq!(ticket.resume_position_ms, 100_000);
    let id: Uuid=sqlx::query_scalar("SELECT viewing_id FROM watch_viewings WHERE owner_id=$1 AND finite_occurrence_id=$2").bind(f.owner).bind(ticket.occurrence_id).fetch_one(&f.pool).await?;
    assert_eq!(id, old_viewing);
    let eof = progress(&c, source, true, 600_000);
    let request = match &eof {
        ProgressIdentity::Finite { request, .. } => request.clone(),
        _ => unreachable!(),
    };
    let normal = repo.command_qualified(f.owner, request, Some(1)).await?;
    assert!(normal.directive.is_some());
    let before = domain_snapshot(&f).await?;
    let mut tx = domain_tx(&f, &repo).await?;
    assert!(matches!(
        repo.finish_and_retain_in_transaction(
            &mut tx,
            &f.corpus,
            &FinishRequest {
                command_id: Uuid::now_v7(),
                source_device_id: source,
                expected: c,
                eof
            },
            negotiation()
        )
        .await
        .unwrap_err(),
        DomainHookError::Superseded
    ));
    tx.rollback().await?;
    assert_eq!(domain_snapshot(&f).await?, before);
    Ok(())
}
