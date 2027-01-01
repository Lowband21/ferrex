//! A listing is checked through the real authenticated sockets. No reader
//! sees a programme, room or member until the second check has succeeded.
use super::*;

async fn two_movies(
    console: &Console,
    pool: &PgPool,
) -> Result<(Uuid, Uuid, Uuid, u64)> {
    catalog::seed(pool, catalog::Libraries::new(), 2, 0, false).await?;
    catalog::refresh(pool).await?;
    let (owner, reader) = accounts(console, pool).await?;
    let collection = Uuid::new_v4();
    sqlx::query("INSERT INTO ferrex.collection_definitions(id, stable_key, title, owner_type, owner_user_id, kind, source, scope, visibility)
        VALUES($1,$2,'Group','user',$3,'manual','manual','user','shared')")
        .bind(collection).bind(format!("manual-{collection}")).bind(owner).execute(pool).await?;
    sqlx::query("INSERT INTO ferrex.collection_listening(collection_id, record_listens) VALUES ($1, false)")
        .bind(collection).execute(pool).await?;
    for i in 1..=2 {
        let movie = catalog::id(i);
        sqlx::query("INSERT INTO ferrex.collection_manual_memberships(collection_id,item_key,media_type,media_id,position_key)
            VALUES($1,$2,'movie',$3,$4::bigint)")
            .bind(collection).bind(format!("movie:{movie}")).bind(movie).bind(i as i64).execute(pool).await?;
    }
    let revision: i64 = sqlx::query_scalar(
        "SELECT revision FROM ferrex.collection_definitions WHERE id=$1",
    )
    .bind(collection)
    .fetch_one(pool)
    .await?;
    let revision = u64::try_from(revision)?;
    Ok((owner, reader, collection, revision))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn private_schedule_moves_only_from_its_installed_screen_and_keeps_the_next_film(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::{
        channels::programme::*, collections::CollectionId,
    };
    use ferrex_core::database::repositories::channels::ProgrammeSeat;
    let console = Console::open(&pool).await?;
    let (owner, _, collection, revision) = two_movies(&console, &pool).await?;
    let corpus = console
        .state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let run = |action| repo.programme(&corpus, Default::default(), action);
    let ProgrammeReply::Preview(preview) =
        run(ProgrammeAction::Preview(ProgrammeSelection {
            title: "Evening".into(),
            collection: CollectionId(collection),
            revision,
            offset: 0,
            limit: 50,
            independent: false,
        }))
        .await?
    else {
        anyhow::bail!("preview")
    };
    assert_eq!(preview.entries.len(), 2);
    assert!(preview.independent() && !preview.source.record_history);
    let ProgrammeReply::Saved(version) = run(ProgrammeAction::Publish {
        change: Uuid::new_v4(),
        preview: preview.id,
        content_hash: preview.content_hash,
        accept_subset: false,
        replace: None,
    })
    .await?
    else {
        anyhow::bail!("publish")
    };
    let channel = version.channel;
    let read = || run(ProgrammeAction::Read { channel });
    let ProgrammeReply::Programme(start) = read().await? else {
        anyhow::bail!("start view")
    };
    let mut host =
        Screen::connect(&console, "anna", SCHEDULED_ROOM_VERSION).await?;
    let mut other =
        Screen::connect(&console, "anna", SCHEDULED_ROOM_VERSION).await?;
    let ServerFrame::Welcome {
        you,
        party_version: Some(SCHEDULED_ROOM_VERSION),
        ..
    } = host.frame().await?
    else {
        anyhow::bail!("no programme renderer")
    };
    let ProgrammeReply::Controlled(active) = run(ProgrammeAction::Control {
        channel,
        stop_at_boundary: false,
        request: ProgrammeControl {
            command_id: Uuid::new_v4(),
            device_id: you.client_device_id,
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
        anyhow::bail!("start")
    };
    let directive = active.directive.context("local directive")?.directive_id;
    let transfer = PartyRequest::ShareProgramme {
        add: None,
        channel,
        directive,
        position_us: 250_000,
        playing: false,
        prior_credit: None,
    };
    // Being signed into the same account does not confer renderer ownership.
    unavailable(&mut other, transfer.clone()).await?;
    let preview = repo
        .programme_seats(
            &corpus,
            Default::default(),
            channel,
            Uuid::new_v4(),
            ProgrammeSeat::Preview {
                device: you.client_device_id,
                directive,
            },
        )
        .await
        .context("installed renderer")?;
    assert_eq!(preview.playing, Some(preview.entries[0].0));
    host.request(transfer).await?;
    let first = host.snapshot(|_| true).await.context("owner handoff")?;
    let room = first.room;
    assert!(first.host() && first.code.is_none());
    assert!(!first.order().context("programme")?.record_history);
    assert_eq!(first.target().context("first film")?.item, catalog::id(1));
    assert_eq!(first.timeline.position_us, 250_000);
    let current = || {
        repo.programme_seats(
            &corpus,
            Default::default(),
            channel,
            room,
            ProgrammeSeat::Current,
        )
    };
    let slots = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(result) = current().await {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("transfer commit")?;
    assert_eq!(slots.playing, Some(slots.entries[0].0));
    host.request(first.order_step(OrderAction::Next).context("next film")?)
        .await?;
    let second = host
        .snapshot(|s| s.occurrence() != first.occurrence())
        .await
        .context("scheduled advance")?;
    assert_eq!(second.target().context("second film")?.item, catalog::id(2));
    host.request(PartyRequest::Stop {
        room,
        revision: second.revision,
    })
    .await?;
    host.wait_for_exit(room).await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(ProgrammeReply::Programme(point)) = read().await
                && point.mode.active_channel_id.is_none()
                && point.session.ticket.is_none()
            {
                assert_eq!(point.session.cursor, 1);
                assert_eq!(point.session.position_ms, 0);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .context("release stored the scheduled cursor")?;
    assert!(current().await.is_err());
    disconnect([host, other], console, pool).await
}

async fn unavailable(screen: &mut Screen, request: PartyRequest) -> Result<()> {
    screen.request(request).await?;
    let response = screen.wait_for(|_| true).await?;
    assert!(matches!(
        response,
        PartyEvent::Refused {
            problem: PartyProblem::Unavailable,
            ..
        }
    ));
    Ok(())
}

async fn find(
    screen: &mut Screen,
    request: PartyRequest,
) -> Result<PartyRequest> {
    screen.request(request).await?;
    let PartyEvent::CollectionOffer { groups, .. } =
        screen.wait_for(|_| true).await?
    else {
        anyhow::bail!("expected a title-free offer");
    };
    assert_eq!(groups.len(), 1);
    assert!(!groups[0].partial);
    assert_eq!(groups[0].listening, 1);
    Ok(PartyRequest::JoinCollection {
        ticket: groups[0].ticket,
    })
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_listing_checks_readers_again_and_ends_with_its_host(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (owner, reader, collection, revision) =
        two_movies(&console, &pool).await?;
    let mut host =
        Screen::connect(&console, "anna", SCHEDULED_ROOM_VERSION).await?;
    let mut guest = Screen::connect(&console, "ben", LISTED_VERSION).await?;
    let lookup = PartyRequest::FindCollection {
        collection,
        revision,
    };
    unavailable(&mut guest, lookup.clone()).await?;
    host.request(PartyRequest::ListCollection {
        collection,
        revision,
    })
    .await?;
    let first = host.snapshot(|_| true).await.context("listing")?;
    assert!(first.listed() && first.host() && first.code.is_none());
    assert_eq!(first.target().unwrap().item, catalog::id(1));
    assert!(!first.order().unwrap().record_history);
    host.request(PartyRequest::Report {
        room: first.room,
        revision: first.revision,
        health: PartyHealth::Ready,
    })
    .await?;
    let playing = host
        .snapshot(|s| s.timeline.rate_ppm > 0)
        .await
        .context("ready")?;
    unavailable(&mut guest, lookup.clone()).await?;
    let allow = async || {
        sqlx::query("INSERT INTO ferrex.collection_recipients(collection_id,user_id) VALUES ($1,$2)")
        .bind(collection).bind(reader).execute(&pool).await
    };
    allow().await?;
    // A history change closes discovery even when readership still matches.
    sqlx::query("UPDATE ferrex.collection_listening SET record_listens=true WHERE collection_id=$1")
        .bind(collection).execute(&pool).await?;
    unavailable(&mut guest, lookup.clone()).await?;
    sqlx::query("UPDATE ferrex.collection_listening SET record_listens=false WHERE collection_id=$1")
        .bind(collection).execute(&pool).await?;
    // Discovery follows the collection, while the playing order stays frozen.
    let newer:i64=sqlx::query_scalar("UPDATE ferrex.collection_definitions SET title='Renamed',revision=revision+1 WHERE id=$1 RETURNING revision").bind(collection).fetch_one(&pool).await?;
    sqlx::query("UPDATE ferrex.collection_manual_memberships SET position_key=position_key+5 WHERE collection_id=$1 AND media_id=$2").bind(collection).bind(catalog::id(1)).execute(&pool).await?;
    let lookup = PartyRequest::FindCollection {
        collection,
        revision: newer.try_into()?,
    };
    let offer = find(&mut guest, lookup.clone())
        .await
        .context("reordered source")?;
    sqlx::query(
        "DELETE FROM ferrex.collection_recipients WHERE collection_id=$1",
    )
    .bind(collection)
    .execute(&pool)
    .await?;
    unavailable(&mut guest, offer).await?;
    allow().await?;
    // A one-time addition changes the scope of the access preview. A v10
    // reader can still join after a new check. Its snapshot omits the list.
    let stale = find(&mut guest, lookup.clone())
        .await
        .context("before insertion")?;
    let library: Uuid = sqlx::query_scalar(
        "SELECT library_id FROM ferrex.movie_references WHERE id=$1",
    )
    .bind(catalog::id(2))
    .fetch_one(&pool)
    .await?;
    host.request(PartyRequest::OrderInsert {
        room: playing.room,
        revision: playing.revision,
        occurrence: playing.occurrence().unwrap(),
        library,
        item: catalog::id(2),
        version: None,
        episode: Some(false),
    })
    .await?;
    let queued = host
        .snapshot(|s| s.programme.as_ref().is_some_and(|p| p.queue.len() == 1))
        .await
        .context("insertion")?;
    assert_eq!(queued.occurrence(), first.occurrence());
    unavailable(&mut guest, stale).await?;
    let offer = find(&mut guest, lookup.clone())
        .await
        .context("after insertion")?;
    guest.request(offer).await?;
    let joined = guest
        .snapshot(|s| s.members.len() == 2)
        .await
        .context("reader")?;
    assert!(joined.listed() && joined.code.is_none() && !joined.host());
    assert_eq!(joined.occurrence(), first.occurrence());
    assert_eq!(joined.target(), first.target());
    assert!(joined.programme.as_ref().unwrap().queue.is_empty());
    guest
        .request(PartyRequest::Report {
            room: joined.room,
            revision: joined.revision,
            health: PartyHealth::Ready,
        })
        .await?;
    host.snapshot(|s| {
        s.members
            .iter()
            .any(|m| !m.yours && m.health == PartyHealth::Ready)
    })
    .await?;
    host.request(
        queued
            .order_step(OrderAction::Next)
            .context("play the request")?,
    )
    .await?;
    let inserted = host
        .snapshot(|s| s.occurrence() != first.occurrence())
        .await?;
    let heard = guest
        .snapshot(|s| s.occurrence() == inserted.occurrence())
        .await?;
    assert_eq!(heard.target().unwrap().item, catalog::id(2));
    assert!(heard.programme.as_ref().unwrap().queue.is_empty());
    host.request(
        inserted
            .order_step(OrderAction::Next)
            .context("return to source")?,
    )
    .await?;
    let scheduled = host
        .snapshot(|s| s.occurrence() != inserted.occurrence())
        .await?;
    assert_eq!(scheduled.target(), inserted.target());
    assert!(scheduled.listed());
    host.request(PartyRequest::Leave { room: first.room })
        .await?;
    guest.wait_for_exit(first.room).await?;
    unavailable(&mut guest, lookup).await?;
    disconnect([host, guest], console, pool).await
}

async fn ready(screen: &mut Screen, item: &PartySnapshot) -> Result<()> {
    screen
        .request(PartyRequest::Report {
            room: item.room,
            revision: item.revision,
            health: PartyHealth::Ready,
        })
        .await
}

async fn decide(
    host: &mut Screen,
    item: PartySnapshot,
    action: OrderAction,
) -> Result<()> {
    host.request(item.order_step(OrderAction::Next).context("next")?)
        .await?;
    let paused = host
        .snapshot(|s| s.programme.as_ref().is_some_and(|p| p.blocked))
        .await?;
    assert_eq!(paused.timeline.rate_ppm, 0);
    assert!(
        paused.order().unwrap().can_continue,
        "host must have access to the next item"
    );
    assert_eq!(paused.occurrence(), item.occurrence());
    host.request(paused.order_step(action).context("host decision")?)
        .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_invitation_pauses_skips_and_restores_a_restricted_guest(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::{
        api::types::catalog as queue,
        database::repositories::catalog::PostgresCatalogRepository,
        types::EpisodeID,
    };
    let console = Console::open(&pool).await?;
    let libraries = catalog::Libraries::new();
    catalog::seed(&pool, libraries, 3, 1, false).await?;
    let episode = catalog::episode(1, 1);
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number) VALUES ($1,3000001,'Private pilot',1,1),($2,3000002,'Private second',1,2)")
        .bind(episode).bind(catalog::episode(1,2)).execute(&pool).await?;
    catalog::refresh(&pool).await?;
    let (owner, reader) = accounts(&console, &pool).await?;
    console.server.put(&format!("/api/v1/admin/users/{reader}/content-access"))
        .add_header("authorization",&console.bearer)
        .json(&serde_json::json!({"expected_revision":1,"all_libraries":false,"library_ids":[libraries.movies]}))
        .await.assert_status_ok();
    let film = |i| MediaID::Movie(MovieID(catalog::id(i)));
    let entries: Vec<_> = [
        (libraries.movies, film(1)),
        (libraries.series, MediaID::Episode(EpisodeID(episode))),
        (libraries.movies, film(2)),
        (
            libraries.series,
            MediaID::Episode(EpisodeID(catalog::episode(1, 2))),
        ),
        (libraries.movies, film(3)),
    ]
    .into_iter()
    .map(|(library, id)| queue::PlayEntry {
        target: queue::PlayTarget::video(queue::LibraryId(library), id)
            .unwrap(),
        occurrence: Uuid::new_v4(),
        start: queue::EntryStart::Beginning,
        block: None,
        source_entry: None,
        priority: false,
    })
    .collect();
    let play = Uuid::new_v4();
    let order = Uuid::new_v4();
    let saved = queue::WorkingOrder {
        id: order,
        source: None,
        repeat: queue::QueueRepeat::Off,
        blocks: vec![],
        original: entries.iter().map(|e| e.occurrence).collect(),
        cursor: Some(queue::PlayCursor {
            occurrence: entries[0].occurrence,
            play,
            finished: false,
            position_ms: 0,
        }),
        entries,
    };
    let repo = PostgresCatalogRepository::new(pool.clone());
    let corpus = console
        .state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let reply = repo
        .working_order(
            &corpus,
            queue::OrderAction::Store {
                change: Uuid::new_v4(),
                output: Uuid::new_v4(),
                active: true,
                expected: 0,
                order: saved.clone(),
            },
        )
        .await?;
    assert_eq!(reply, queue::OrderReply::Stored { revision: 1 });
    let mut host = Screen::connect(&console, "anna", LISTED_VERSION).await?;
    let mut guest = Screen::connect(&console, "ben", LISTED_VERSION).await?;
    host.request(PartyRequest::ShareOrder {
        add: None,
        prior_credit: None,
        order,
        revision: 1,
        play,
        position_us: 0,
        playing: true,
    })
    .await?;
    let first = host.snapshot(|_| true).await.context("share")?;
    ready(&mut host, &first).await?;
    host.snapshot(|s| s.timeline.rate_ppm > 0).await?;
    let code = first.code.context("invitation")?;
    guest
        .request(PartyRequest::Join { code: code.clone() })
        .await?;
    assert!(matches!(
        guest.wait_for(|_| true).await?,
        PartyEvent::Refused {
            problem: PartyProblem::CannotShare,
            ..
        }
    ));
    guest.request(PartyRequest::JoinOrder { code }).await?;
    let joined = guest
        .snapshot(|_| true)
        .await
        .context("confirm limited access")?;
    ready(&mut guest, &joined).await?;
    let both_ready = |s: &PartySnapshot| {
        s.members.len() == 2
            && s.members.iter().all(|m| m.health == PartyHealth::Ready)
            && s.timeline.rate_ppm > 0
    };
    let first = host
        .snapshot(both_ready)
        .await
        .context("both screens admitted")?;
    decide(&mut host, first, OrderAction::Skip)
        .await
        .context("skip pilot")?;
    let second = |s: &PartySnapshot| {
        s.target().is_some_and(|t| t.item == catalog::id(2))
    };
    let skipped = host.snapshot(second).await.context("host after skip")?;
    ready(&mut host, &skipped).await?;
    // Starting the clock after the first Ready changes the transport
    // revision. The second screen reports against that newer snapshot.
    let visible = guest
        .snapshot(|s| second(s) && s.timeline.rate_ppm > 0)
        .await
        .context("guest after skip")?;
    ready(&mut guest, &visible).await?;
    let next = host
        .snapshot(both_ready)
        .await
        .context("both screens after skip")?;
    decide(&mut host, next, OrderAction::Continue)
        .await
        .context("continue")?;
    let waiting = guest
        .snapshot(|s| s.order().is_some_and(|o| o.waiting_for_access))
        .await
        .context("redaction")?;
    assert!(
        waiting.media.is_none()
            && waiting.occurrence().is_none()
            && waiting.listening().is_none()
    );
    let payload = serde_json::to_string(&waiting)?;
    assert!(
        !payload.contains("Private second")
            && !payload.contains(&catalog::episode(1, 2).to_string())
    );
    let hidden = host
        .snapshot(|s| {
            s.target().is_some_and(|t| t.item == catalog::episode(1, 2))
        })
        .await
        .context("restricted host playback")?;
    ready(&mut host, &hidden).await?;
    let running = host
        .snapshot(|s| s.timeline.rate_ppm > 0)
        .await
        .context("resume")?;
    host.request(running.order_step(OrderAction::Next).context("return")?)
        .await?;
    let last = guest
        .snapshot(|s| s.target().is_some_and(|t| t.item == catalog::id(3)))
        .await
        .context("rejoin")?;
    assert!(!last.order().unwrap().waiting_for_access);
    assert_eq!(repo.group_order(&corpus, order, 1, play).await?, saved);
    disconnect([host, guest], console, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn mixed_order_shared_rule_uses_each_starter_and_rechecks_their_access(
    pool: PgPool,
) -> Result<()> {
    use ferrex_core::api::types::collections::*;
    let console = Console::open(&pool).await?;
    catalog::seed(&pool, catalog::Libraries::new(), 2, 0, false).await?;
    catalog::refresh(&pool).await?;
    let (owner, reader) = accounts(&console, &pool).await?;
    for (account, n) in [(owner, 1), (reader, 2)] {
        sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1")
            .bind(account).execute(&pool).await?;
        catalog::movie_progress(
            &pool,
            account,
            catalog::id(n),
            50.,
            100.,
            1234,
            0,
        )
        .await?;
    }
    let collection = Uuid::new_v4();
    let rule = DynamicCollectionRule {
        predicate: CollectionRulePredicate::All {
            clauses: vec![CollectionRulePredicate::Field {
                field: CollectionRuleField::WatchStatus,
                operator: CollectionRuleOperator::In,
                value: CollectionRuleValue::WatchStatus(
                    CollectionWatchStatusRuleValue {
                        user_id: owner,
                        statuses: vec![CollectionWatchStatus::InProgress],
                    },
                ),
            }],
        },
        ..Default::default()
    };
    sqlx::query("INSERT INTO ferrex.collection_definitions(id,stable_key,title,owner_type,owner_user_id,kind,source,scope,visibility)
        VALUES($1,$2,'In progress','user',$3,'dynamic_rule','dynamic_rule','user','shared')")
        .bind(collection).bind(CollectionId(collection).stable_key()).bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO ferrex.collection_dynamic_rules(collection_id,rule_json,rule_hash) VALUES($1,$2,'watch')")
        .bind(collection).bind(serde_json::to_value(rule)?).execute(&pool).await?;
    sqlx::query("INSERT INTO ferrex.collection_recipients(collection_id,user_id) VALUES ($1,$2)")
        .bind(collection).bind(reader).execute(&pool).await?;
    let revision: i64 = sqlx::query_scalar(
        "SELECT revision FROM ferrex.collection_definitions WHERE id=$1",
    )
    .bind(collection)
    .fetch_one(&pool)
    .await?;
    let revision = u64::try_from(revision)?;
    let start = PartyRequest::ListCollection {
        collection,
        revision,
    };
    let lookup = PartyRequest::FindCollection {
        collection,
        revision,
    };
    let mut ben = Screen::connect(&console, "ben", LISTED_VERSION).await?;
    let mut anna = Screen::connect(&console, "anna", LISTED_VERSION).await?;
    let mut visitor = Screen::connect(&console, "anna", LISTED_VERSION).await?;
    ben.request(start.clone()).await?;
    let one = ben.snapshot(|_| true).await.context("reader start")?;
    assert_eq!(one.target().unwrap().item, catalog::id(2));
    ready(&mut ben, &one).await?;
    ben.snapshot(|s| s.timeline.rate_ppm > 0).await?;
    find(&mut visitor, lookup.clone()).await?;
    anna.request(start).await?;
    let two = anna
        .snapshot(|_| true)
        .await
        .context("parallel owner start")?;
    assert_ne!(one.room, two.room);
    assert_eq!(two.target().unwrap().item, catalog::id(1));
    ready(&mut anna, &two).await?;
    anna.snapshot(|s| s.timeline.rate_ppm > 0).await?;
    visitor.request(lookup.clone()).await?;
    let PartyEvent::CollectionOffer { groups, .. } =
        visitor.wait_for(|_| true).await?
    else {
        anyhow::bail!("expected two choices")
    };
    assert_eq!(groups.len(), 2);
    assert_ne!(groups[0].ticket, groups[1].ticket);
    assert!(groups.iter().all(|g| g.listening == 1));
    let selected = groups
        .iter()
        .find(|g| g.host.as_str().eq_ignore_ascii_case("ben"))
        .context("reader displayed")?;
    let original = PartyRequest::JoinCollection {
        ticket: selected.ticket,
    };
    sqlx::query(
        "DELETE FROM ferrex.collection_recipients WHERE collection_id=$1",
    )
    .bind(collection)
    .execute(&pool)
    .await?;
    unavailable(&mut visitor, original).await?;
    let other = find(&mut visitor, lookup).await?;
    visitor.request(other).await?;
    let joined = visitor
        .snapshot(|_| true)
        .await
        .context("remaining group")?;
    assert_eq!(joined.room, two.room);
    assert_eq!(joined.occurrence(), two.occurrence());
    disconnect([ben, anna, visitor], console, pool).await
}
