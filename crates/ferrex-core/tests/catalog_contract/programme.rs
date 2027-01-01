use super::*;
use ferrex_core::{
    api::types::{
        channels::{programme::*, *},
        collections::CollectionId,
    },
    database::repositories::{
        catalog::CatalogFeatures, channels::PostgresChannelRepository,
    },
};

fn features() -> CatalogFeatures {
    CatalogFeatures {
        music: true,
        ..Default::default()
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn reviewed_collection_channel_keeps_repeats_scope_and_exact_cursor(
    pool: PgPool,
) {
    let library = library(&pool, LibraryFamily::Music).await;
    let song = item(&pool, library, ItemKind::Recording, "One recording").await;
    let edition = edition(&pool, song).await;
    rendition(&pool, song, edition, Content::Audio, &[PartId::generate()])
        .await;
    let owner = account(&pool, "playlist_owner").await;
    let reader = account(&pool, "other_account").await;
    let channels = PostgresChannelRepository::new(pool.clone());
    let list = PostgresCatalogRepository::new(pool.clone())
        .with_features(features())
        .playlists(
            &owner,
            library,
            &PlaylistAction::Create {
                name: "Repeats".into(),
                items: vec![song.item; 54],
                rule: None,
            },
        )
        .await
        .unwrap()
        .lists
        .remove(0);
    let request = ProgrammeAction::Preview(ProgrammeSelection {
        title: "At home".into(),
        collection: CollectionId(list.key.id),
        revision: list.key.revision as u64,
        offset: 0,
        limit: 50,
        independent: true,
    });
    assert!(
        channels
            .programme(&owner, Default::default(), request.clone())
            .await
            .is_err()
    );
    assert!(
        channels
            .programme(&reader, features(), request.clone())
            .await
            .is_err()
    );
    let run = |action| channels.programme(&owner, features(), action);
    let ProgrammeReply::Preview(preview) = run(request).await.unwrap() else {
        panic!("expected a review")
    };
    assert!(preview.subset() && preview.more);
    assert_eq!(preview.entries.len(), 50);
    assert_eq!(preview.cards.len(), preview.entries.len());
    for (card, item) in preview.cards.iter().zip(&preview.entries) {
        assert_eq!(card.id, item.occurrence_id);
        assert_eq!(card.title, item.title);
        assert_eq!(card.catalog_kind.as_deref(), Some("music.recording"));
        assert!(card.music.is_some());
    }
    let stored: serde_json::Value = sqlx::query_scalar(
        "SELECT document FROM ferrex.channel_previews WHERE id=$1",
    )
    .bind(preview.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(stored["preview"].get("cards").is_none());
    assert!(
        preview
            .entries
            .iter()
            .all(|e| e.media_id == PlayTarget::catalog(song))
    );
    assert_ne!(
        preview.entries[0].occurrence_id,
        preview.entries[1].occurrence_id
    );
    assert_ne!(
        preview.entries[0].source_media_id,
        preview.entries[1].source_media_id
    );
    let change = Uuid::new_v4();
    let publish = |accept_subset| ProgrammeAction::Publish {
        change,
        preview: preview.id,
        content_hash: preview.content_hash.clone(),
        accept_subset,
        replace: None,
    };
    assert!(run(publish(false)).await.is_err());
    let ProgrammeReply::Saved(version) = run(publish(true)).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(
        run(publish(true)).await.unwrap(),
        ProgrammeReply::Saved(version)
    );
    let channel = version.channel;
    let read = ProgrammeAction::Read { channel };
    assert!(
        channels
            .programme(&reader, features(), read.clone())
            .await
            .is_err()
    );
    let ProgrammeReply::Programme(start) = run(read.clone()).await.unwrap()
    else {
        panic!()
    };
    assert!(start.summary.independent);
    assert_eq!(start.cards.len(), 50);
    assert!(start.cards.iter().zip(&start.session.lineup.entries).all(
        |(card, entry)| card.id == entry.occurrence_id
            && card.title == entry.title
            && card.music.is_some()
    ));
    assert!(start.mode.active_channel_id.is_none());
    let device = Uuid::new_v4();
    let control = |mode: &ChannelMode, session: &ProgrammeSession, command| {
        ProgrammeAction::Control {
            stop_at_boundary: false,
            channel,
            request: ProgrammeControl {
                command_id: Uuid::new_v4(),
                device_id: device,
                command,
                expected_mode_revision: mode.revision,
                expected_definition_revision: Some(version.revision),
                expected_session_revision: Some(session.revision),
            },
        }
    };
    let ProgrammeReply::Controlled(active) = run(control(
        &start.mode,
        &start.session,
        ProgrammeCommand::Start {
            channel_id: channel,
        },
    ))
    .await
    .unwrap() else {
        panic!()
    };
    let ticket = active.directive.clone().unwrap();
    let insert = ProgrammeInsertion {
        change: Uuid::new_v4(),
        device,
        ticket: ticket.clone(),
        mode_revision: active.mode.revision,
        session_revision: active.session.as_ref().unwrap().revision,
        definition_revision: version.revision,
        item: PlayTarget::catalog(song),
    };
    let mut wrong = insert.clone();
    wrong.device = Uuid::new_v4();
    assert!(run(ProgrammeAction::Insert(wrong)).await.is_err());
    let step = control(
        &active.mode,
        active.session.as_ref().unwrap(),
        ProgrammeCommand::Advance {
            ticket: ticket.clone(),
            reason: ChannelAdvanceReason::Eof,
            observation: Some(ProgrammeObservation {
                ticket: ticket.clone(),
                local_engine_generation: 1,
                event_sequence: 1,
                position_ms: 42000,
                duration_ms: Some(42000),
            }),
        },
    );
    let next_due = active.session.as_ref().unwrap().lineup.entries[1].clone();
    let once = ProgrammeAction::Insert(insert.clone());
    let changed = run(once.clone()).await.unwrap();
    assert_eq!(run(once).await.unwrap(), changed);
    let ProgrammeReply::Controlled(inserted) = changed else {
        panic!()
    };
    let queued = inserted.session.as_ref().unwrap();
    assert_eq!(queued.lineup.entries.len(), 51);
    let extra = queued.lineup.entries[1].occurrence_id;
    assert_eq!(
        queued.lineup.entries[1].source_media_id,
        ProgrammeMember::Once
    );
    assert_eq!(queued.ticket.as_ref(), Some(&ticket));
    assert!(inserted.directive.is_none());
    assert!(run(step.clone()).await.is_err());
    let ProgrammeAction::Control { request, .. } = step else {
        panic!()
    };
    let step = control(&inserted.mode, queued, request.command);
    let answer = run(step.clone()).await.unwrap();
    assert_eq!(run(step).await.unwrap(), answer);
    let ProgrammeReply::Controlled(next) = answer else {
        panic!()
    };
    let session = next.session.as_ref().unwrap();
    assert_eq!(session.cursor, 1);
    assert_ne!(
        next.directive.as_ref().unwrap().occurrence_id,
        ticket.occurrence_id
    );
    assert!(
        run(control(
            &next.mode,
            session,
            ProgrammeCommand::NextItem {
                ticket,
                observation: None
            }
        ))
        .await
        .is_err()
    );
    assert_eq!(next.directive.as_ref().unwrap().occurrence_id, extra);
    let ProgrammeReply::Controlled(resumed) = run(control(
        &next.mode,
        session,
        ProgrammeCommand::NextItem {
            ticket: next.directive.clone().unwrap(),
            observation: None,
        },
    ))
    .await
    .unwrap() else {
        panic!()
    };
    let lineup = &resumed.session.as_ref().unwrap().lineup;
    assert_eq!(lineup.entries.len(), 50);
    // Next is deliberate navigation and renews the occurrence. It must
    // still land on the exact saved member, even across repeated tracks.
    let returned = resumed.directive.as_ref().unwrap();
    assert_ne!(returned.occurrence_id, next_due.occurrence_id);
    assert_eq!(returned.occurrence_id, lineup.entries[1].occurrence_id);
    assert_eq!(lineup.entries[1].source_media_id, next_due.source_media_id);
    assert!(
        lineup.entries.iter().all(|row| matches!(
            row.source_media_id,
            ProgrammeMember::Saved(_)
        ))
    );
    assert!(
        run(ProgrammeAction::Insert(ProgrammeInsertion {
            change: Uuid::new_v4(),
            ..insert
        }))
        .await
        .is_err()
    );
    // Natural completion, in contrast, keeps the planned occurrence.
    let planned = lineup.entries[2].clone();
    let after = ProgrammeAction::Insert(ProgrammeInsertion {
        change: Uuid::new_v4(),
        device,
        ticket: returned.clone(),
        mode_revision: resumed.mode.revision,
        session_revision: resumed.session.as_ref().unwrap().revision,
        definition_revision: version.revision,
        item: PlayTarget::catalog(song),
    });
    let ProgrammeReply::Controlled(mut reply) = run(after).await.unwrap()
    else {
        panic!()
    };
    for _ in 0..2 {
        let session = reply.session.as_ref().unwrap();
        let ticket = session.ticket.clone().unwrap();
        let action = control(
            &reply.mode,
            session,
            ProgrammeCommand::Advance {
                ticket: ticket.clone(),
                reason: ChannelAdvanceReason::Eof,
                observation: Some(ProgrammeObservation {
                    ticket,
                    local_engine_generation: 2,
                    event_sequence: 1,
                    position_ms: 42000,
                    duration_ms: Some(42000),
                }),
            },
        );
        let ProgrammeReply::Controlled(next) = run(action).await.unwrap()
        else {
            panic!()
        };
        reply = next;
    }
    let ended = reply.session.as_ref().unwrap();
    assert_eq!(ended.lineup.entries.len(), 50);
    assert_eq!(ended.cursor, 2);
    assert_eq!(
        ended.lineup.entries[2].source_media_id,
        planned.source_media_id
    );
    assert_eq!(
        reply.directive.as_ref().unwrap().occurrence_id,
        planned.occurrence_id
    );
    let old = channels.mode(owner.account_id()).await.unwrap();
    assert!(!old.sessions.iter().any(|s| s.channel_id == channel));
    // The live channel changes hands only after a matching active device and
    // play have been revalidated. Confirming a room should invalidate every
    // outstanding copy of the solo directive, even from this same account.
    use ferrex_core::database::repositories::channels::ProgrammeSeat::*;
    let room = Uuid::new_v4();
    let other = Uuid::new_v4();
    let seats =
        |id, op| channels.programme_seats(&owner, features(), channel, id, op);
    let directive = reply.directive.as_ref().unwrap().directive_id;
    let peek = seats(room, Preview { device, directive }).await.unwrap();
    assert_eq!(peek.playing, Some(planned.occurrence_id));
    assert!(peek.independent);
    assert!(
        seats(
            room,
            Attach {
                device: Uuid::new_v4(),
                directive
            }
        )
        .await
        .is_err()
    );
    assert!(
        channels
            .programme_seats(
                &reader,
                features(),
                channel,
                room,
                Attach { device, directive }
            )
            .await
            .is_err()
    );
    let group = seats(room, Attach { device, directive }).await.unwrap();
    assert_eq!(group.entries, peek.entries);
    assert!(seats(other, Attach { device, directive }).await.is_err());
    assert!(seats(other, Current).await.is_err());
    assert!(
        run(control(
            &reply.mode,
            ended,
            ProgrammeCommand::Exit { observation: None }
        ))
        .await
        .is_err()
    );
    use ferrex_core::database::repositories::channels::ProgrammeReport;
    let sample = ProgrammeReport {
        owner: owner.account_id(),
        room,
        channel,
        session: group.session,
        entry: group.playing,
        sequence: 2,
        position_ms: Some(9600),
        release: false,
    };
    let save = |sample| channels.report_programme(sample);
    assert!(save(sample).await.unwrap());
    assert!(
        save(ProgrammeReport {
            sequence: 1,
            position_ms: Some(0),
            ..sample
        })
        .await
        .unwrap()
    );
    assert_eq!(seats(room, Current).await.unwrap().position_ms, 9600);
    assert!(
        !save(ProgrammeReport {
            room: other,
            ..sample
        })
        .await
        .unwrap()
    );
    assert!(
        !save(ProgrammeReport {
            session: Uuid::new_v4(),
            ..sample
        })
        .await
        .unwrap()
    );
    assert!(
        !save(ProgrammeReport {
            entry: None,
            ..sample
        })
        .await
        .unwrap()
    );

    // A stalled write can be superseded by a later slot. Landing a live
    // insertion or pause without a sample must not credit it to that slot.
    let waiting = ProgrammeReport {
        entry: Some(ended.lineup.entries[5].occurrence_id),
        sequence: 6,
        position_ms: None,
        ..sample
    };
    assert!(save(waiting).await.unwrap());
    let next = seats(room, Current).await.unwrap();
    assert_eq!(next.playing, waiting.entry);
    assert_eq!(next.entries, peek.entries);
    let position = ProgrammeReport {
        sequence: 9,
        position_ms: Some(3200),
        ..waiting
    };
    // A rejected restart snapshot cannot leave a newer bookmark behind.
    let parties =
        ferrex_core::database::repositories::watch_parties::WatchParties::new(
            pool.clone(),
        );
    let bad = std::collections::BTreeMap::from([((1u8, 2u8), true)]);
    assert!(parties.save_programme(position, Some(&bad)).await.is_err());
    assert_eq!(
        seats(room, Current).await.unwrap().position_ms,
        next.position_ms
    );
    let restart = serde_json::json!({"slot":5});
    parties
        .save_programme(position, Some(&restart))
        .await
        .unwrap();
    assert_eq!(
        parties.load::<serde_json::Value>().await.unwrap(),
        vec![restart]
    );

    assert!(save(waiting).await.unwrap());
    assert!(
        !save(ProgrammeReport {
            release: true,
            ..sample
        })
        .await
        .unwrap()
    );
    channels
        .release_private_channel(owner.account_id(), other)
        .await
        .unwrap();
    let kept = seats(room, Current).await.unwrap();
    assert_eq!(kept.playing, next.playing);
    assert_eq!(kept.position_ms, 3200);
    parties
        .save_programme::<serde_json::Value>(
            ProgrammeReport {
                release: true,
                ..position
            },
            None,
        )
        .await
        .unwrap();
    assert!(
        parties
            .load::<serde_json::Value>()
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!save(position).await.unwrap());
    assert!(seats(room, Current).await.is_err());
    let ProgrammeReply::Programme(released) = run(read.clone()).await.unwrap()
    else {
        panic!()
    };
    assert!(
        released.session.ticket.is_none()
            && released.mode.active_channel_id.is_none()
    );
    assert_eq!(released.session.status, ChannelSessionStatus::Paused);
    assert_eq!(released.session.cursor, 5);
    assert_eq!(released.session.position_ms, 3200);

    let restart = control(
        &released.mode,
        &released.session,
        ProgrammeCommand::Start {
            channel_id: channel,
        },
    );
    let ProgrammeReply::Controlled(solo) = run(restart).await.unwrap() else {
        panic!()
    };
    let ticket = solo.directive.unwrap();
    let directive = ticket.directive_id;
    let before_pause = solo.session.as_ref().unwrap();
    let pause = control(
        &solo.mode,
        before_pause,
        ProgrammeCommand::Pause {
            observation: ProgrammeObservation {
                ticket,
                local_engine_generation: 8,
                event_sequence: 1,
                position_ms: 4300,
                duration_ms: Some(42000),
            },
        },
    );
    run(pause).await.unwrap();
    assert!(
        seats(
            other,
            Preview {
                device,
                directive: Uuid::new_v4()
            }
        )
        .await
        .is_err()
    );
    let paused = seats(other, Preview { device, directive }).await.unwrap();
    assert_eq!(paused.position_ms, 4300);
    // Until the room accepts, a cancelled or superseded invitation
    // cannot retire the private renderer. A failed durable write also
    // puts the original selection back.
    let prepare = || {
        channels.prepare_programme_transfer(
            &owner,
            features(),
            channel,
            other,
            (device, directive),
            &paused,
        )
    };
    let offer = prepare().await.unwrap();
    assert!(offer.matches(
        owner.account_id(),
        channel,
        paused.session,
        paused.playing
    ));
    assert!(!offer.matches(owner.account_id(), channel, paused.session, None));
    drop(offer);
    assert!(seats(other, Current).await.is_err());
    assert!(prepare().await.unwrap().commit(&bad).await.is_err());
    assert_eq!(
        seats(other, Preview { device, directive })
            .await
            .unwrap()
            .position_ms,
        4300
    );
    let snapshot = serde_json::json!({"entry":paused.playing});
    prepare().await.unwrap().commit(&snapshot).await.unwrap();
    assert_eq!(
        parties.load::<serde_json::Value>().await.unwrap(),
        vec![snapshot]
    );
    let joined = seats(other, Current).await.unwrap();
    assert_eq!(joined.position_ms, 4300);
    assert_eq!(joined.playing, position.entry);
    let end = ProgrammeReport {
        room: other,
        entry: None,
        sequence: 50,
        position_ms: None,
        release: true,
        ..sample
    };
    let tail = ProgrammeReport {
        release: false,
        ..end
    };
    assert!(save(tail).await.unwrap());
    let waiting = seats(other, Current).await.unwrap();
    assert_eq!(waiting.playing, None);
    assert_eq!(waiting.position_ms, 0);
    assert_eq!(waiting.entries.len(), 50);
    assert!(
        save(tail).await.unwrap(),
        "a final insertion may span multiple saves"
    );
    assert!(
        !save(ProgrammeReport {
            position_ms: Some(400),
            ..tail
        })
        .await
        .unwrap()
    );
    assert!(
        !save(ProgrammeReport {
            room: other,
            ..position
        })
        .await
        .unwrap()
    );
    parties
        .save_programme::<serde_json::Value>(end, None)
        .await
        .unwrap();
    assert!(
        parties
            .load::<serde_json::Value>()
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!save(end).await.unwrap());
    let ProgrammeReply::Programme(finished) = run(read).await.unwrap() else {
        panic!()
    };
    assert!(finished.mode.active_channel_id.is_none());
    assert_eq!(finished.session.status, ChannelSessionStatus::Exhausted);
    assert_eq!(finished.session.cursor, 50);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn ordinary_movie_programming_works_with_experimental_libraries_off(
    pool: PgPool,
) -> anyhow::Result<()> {
    use ferrex_core::api::types::collections::{
        CollectionTarget, EditOrderedCollection, OrderedCollectionEdit,
    };
    use ferrex_core::database::repositories::collections::PostgresCollectionRepository;
    let video = library(&pool, LibraryFamily::Movies).await;
    let viewer = account(&pool, "film-owner").await;
    let account = viewer.account_id();
    let media = Uuid::now_v7();
    let file = Uuid::now_v7();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie',$4,'order.mkv',100)").bind(file).bind(video.0).bind(media).bind(format!("/{media}/order.mkv")).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,7001,'Film',1)").bind(media).bind(video.0).bind(file).execute(&pool).await?;
    let id = CollectionId::new();
    sqlx::query("INSERT INTO collection_definitions(id,stable_key,title,owner_type,owner_user_id) VALUES($1,$2,'Collection','user',$3)")
        .bind(id.0).bind(id.stable_key()).bind(account).execute(&pool).await?;
    let repo = PostgresCollectionRepository::new(pool.clone());
    let features = CatalogFeatures::default();
    let read = async || repo.ordered_page(account, id, 0, features).await;
    let write =
        async |request| repo.edit_ordered(account, id, request, features).await;
    let target = CollectionTarget::Video {
        library: video,
        media_id: ferrex_model::MediaID::Movie(media.into()),
    };
    let base = read().await?;
    let saved = write(EditOrderedCollection {
        operation_id: Uuid::now_v7(),
        expected_revision: base.revision,
        observation: base.observation,
        edits: vec![OrderedCollectionEdit::Save { target }],
        keep_all: false,
    })
    .await?;
    let channels = PostgresChannelRepository::new(pool.clone());
    let run = |action| channels.programme(&viewer, features, action);
    let ProgrammeReply::Preview(preview) =
        run(ProgrammeAction::Preview(ProgrammeSelection {
            title: "Movie night".into(),
            collection: id,
            revision: saved.revision,
            offset: 0,
            limit: 50,
            independent: false,
        }))
        .await?
    else {
        panic!()
    };
    assert!(!preview.subset());
    let film = preview.entries[0].media_id;
    assert_eq!(film.kind, QueueMedia::Movie);
    assert_eq!(film.reference.item.0, media);
    let ProgrammeReply::Saved(version) = run(ProgrammeAction::Publish {
        change: Uuid::new_v4(),
        preview: preview.id,
        content_hash: preview.content_hash,
        accept_subset: false,
        replace: None,
    })
    .await?
    else {
        panic!()
    };
    let channel = version.channel;
    let ProgrammeReply::Programme(start) =
        run(ProgrammeAction::Read { channel }).await?
    else {
        panic!()
    };
    let ProgrammeReply::Controlled(active) = run(ProgrammeAction::Control {
        channel,
        stop_at_boundary: false,
        request: ProgrammeControl {
            command_id: Uuid::now_v7(),
            device_id: Uuid::now_v7(),
            command: ProgrammeCommand::Start {
                channel_id: channel,
            },
            expected_mode_revision: start.mode.revision,
            expected_definition_revision: Some(version.revision),
            expected_session_revision: Some(start.session.revision),
        },
    })
    .await?
    else {
        panic!()
    };
    assert_eq!(active.directive.unwrap().media_id, film);
    assert_eq!(read().await?.revision, saved.revision);
    Ok(())
}
