//! Actual authenticated sockets, roster-based admissions and viewing
//! receipts. Exercise the same schedule before and after a host change.
use super::*;
use ferrex_core::database::repositories::channels::{
    PrivateChannelChange, PrivateProgramme,
};
use ferrex_remote_core::devices::{DeviceOperation, DeviceRoute, DeviceSource};

async fn player(console: &Console, user: &str) -> Result<(Screen, DeviceKey)> {
    let mut screen = Screen::connect(console, user, party_protocol()).await?;
    let ServerFrame::Welcome {
        you, party_version, ..
    } = screen.frame().await?
    else {
        anyhow::bail!("missing welcome")
    };
    assert_eq!(party_version, Some(party_protocol()));
    Ok((screen, you))
}

async fn tune(screen: &mut Screen, channel: Uuid) -> Result<PartySnapshot> {
    screen
        .request(PartyRequest::WatchChannel {
            channel,
            alone: false,
        })
        .await?;
    let joined = screen
        .snapshot(|s| s.live().is_some_and(|l| l.channel == channel))
        .await?;
    assert!(joined.code.is_none() && joined.can_control() && joined.shared);
    Ok(joined)
}

fn route(
    source: &PartySnapshot,
    from: DeviceKey,
    to: DeviceKey,
    action: DeviceOperation,
) -> PartyRequest {
    PartyRequest::Route {
        route: DeviceRoute {
            from,
            to,
            action,
            replacing: None,
            source: DeviceSource::Group {
                room: source.room,
                member: source.members.iter().find(|m| m.yours).unwrap().id,
                occurrence: source.occurrence(),
            },
        },
    }
}

async fn ready(screen: &mut Screen, snapshot: &PartySnapshot) -> Result<()> {
    screen
        .request(PartyRequest::Report {
            room: snapshot.room,
            revision: snapshot.revision,
            health: PartyHealth::Ready,
        })
        .await
}

async fn accept(screen: &mut Screen, room: Uuid) -> Result<PartySnapshot> {
    let event = screen
        .wait_for(|e| matches!(e, PartyEvent::PrepareDevice { .. }))
        .await?;
    let PartyEvent::PrepareDevice { prompt } = event else {
        unreachable!()
    };
    assert!(!prompt.hosting);
    screen
        .request(PartyRequest::AcceptDevice {
            ticket: prompt.ticket,
            host: None,
        })
        .await?;
    let seat = screen.snapshot(|s| s.room == room).await?;
    assert!(seat.can_control() && seat.live().is_some());
    Ok(seat)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn private_lineup_keeps_the_ticket_across_route_and_direct_joins(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let libraries = catalog::Libraries::new();
    catalog::seed(&pool, libraries, 2, 0, false).await?;
    catalog::refresh(&pool).await?;
    let (owner, _) = accounts(&console, &pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let film = |n| MediaID::Movie(MovieID(catalog::id(n)));
    let preview = repo
        .preview(
            owner,
            ChannelPreviewRequest {
                title: "Weekend".into(),
                library_id: LibraryId(libraries.movies),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![film(2), film(1)],
                },
                policy: Default::default(),
            },
        )
        .await?;
    let channel = repo
        .save(
            owner,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::new_v4(),
            },
        )
        .await?
        .id;
    let (mut phone, phone_key) = player(&console, "anna").await?;
    let (mut tv, tv_key) = player(&console, "anna").await?;
    let (mut laptop, laptop_key) = player(&console, "anna").await?;
    let (mut stranger, _) = player(&console, "ben").await?;
    let first = tune(&mut phone, channel).await?;
    let room = first.room;
    assert!(first.host() && first.live().unwrap().next);
    ready(&mut phone, &first).await?;
    let playing = phone.snapshot(|s| s.timeline.rate_ppm > 0).await?;
    let occurrence = playing.occurrence().unwrap();
    let ticket = repo.session(owner, channel).await?.ticket.unwrap();
    phone.observe(&console, film(2), 19_000, occurrence).await?;
    assert_eq!(repo.session(owner, channel).await?.position_ms, 19_000);
    let mut late = phone.sample(&console, film(2), 7_000, occurrence).await;
    late.terminal = OrdinaryViewingTerminal::Stop;
    phone
        .request(PartyRequest::Control {
            room,
            revision: playing.revision,
            action: Action::Pause,
        })
        .await?;
    let paused = phone
        .snapshot(|s| s.revision > playing.revision && s.timeline.rate_ppm == 0)
        .await?;
    phone
        .request(route(&paused, phone_key, tv_key, DeviceOperation::Add))
        .await?;
    let second = accept(&mut tv, room).await?;
    assert_eq!(second.occurrence(), Some(occurrence));
    assert_eq!(second.timeline.position_us, paused.timeline.position_us);
    ready(&mut tv, &second).await?;
    phone
        .wait_for(|e| matches!(e, PartyEvent::Routed { .. }))
        .await?;
    tv.observe(&console, film(2), 25_000, occurrence).await?;
    assert_eq!(repo.session(owner, channel).await?.position_ms, 19_000);
    stranger
        .request(PartyRequest::WatchChannel {
            channel,
            alone: false,
        })
        .await?;
    stranger
        .wait_for(|e| {
            matches!(
                e,
                PartyEvent::Refused {
                    problem: PartyProblem::Unavailable,
                    ..
                }
            )
        })
        .await?;
    tv.request(PartyRequest::Control {
        room,
        revision: second.revision,
        action: Action::Play,
    })
    .await?;
    let playing = phone
        .snapshot(|s| s.revision > second.revision && s.timeline.rate_ppm > 0)
        .await?;
    phone
        .request(route(
            &playing,
            phone_key,
            laptop_key,
            DeviceOperation::Move,
        ))
        .await?;
    let third = accept(&mut laptop, room).await?;
    assert_eq!(third.occurrence(), Some(occurrence));
    assert_eq!(third.members.len(), 3);
    // The original host's HTTP Stop is already authenticated but waiting
    // for the account lock when the replacement reports sync. It can close
    // the physical delivery but no longer owns the channel checkpoint.
    let mut fence = pool.begin().await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid() FROM catalog_index_watch_sequence WHERE account_id=$1 FOR UPDATE")
        .bind(owner).fetch_one(&mut *fence).await?;
    let ((), moved) = tokio::join!(phone.record(&console, &late), async {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM pg_stat_activity WHERE datname=current_database() AND $1 = ANY(pg_blocking_pids(pid)))")
                    .bind(pid).fetch_one(&pool).await?;
                if waiting {
                    return Ok::<_, anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.context("Stop never reached the account lock")??;
        ready(&mut laptop, &third).await?;
        let moved = laptop
            .snapshot(|s| s.host() && s.members.len() == 2)
            .await?;
        fence.commit().await?;
        Ok::<_, anyhow::Error>(moved)
    });
    let moved = moved?;
    phone
        .wait_for(|e| matches!(e, PartyEvent::ReleaseDevice { stop: true, .. }))
        .await?;
    assert_eq!(repo.session(owner, channel).await?.position_ms, 19_000);
    assert_eq!(moved.timeline.rate_ppm, 1_000_000);
    laptop
        .observe(&console, film(2), 73_000, occurrence)
        .await?;
    phone.record(&console, &late).await;
    let after = repo.session(owner, channel).await?;
    assert_eq!(after.position_ms, 73_000);
    assert_eq!(after.ticket, Some(ticket));
    tv.request(route(
        &moved,
        laptop_key,
        laptop_key,
        DeviceOperation::Remove,
    ))
    .await?;
    laptop
        .wait_for(|e| matches!(e, PartyEvent::ReleaseDevice { stop: true, .. }))
        .await?;
    let remaining = tv.snapshot(|s| s.host() && s.members.len() == 1).await?;
    assert_eq!(remaining.timeline.rate_ppm, 1_000_000);
    assert_eq!(remaining.occurrence(), Some(occurrence));
    let back = tune(&mut phone, channel).await?;
    assert_eq!(back.room, room);
    assert!(!back.host());
    ready(&mut phone, &back).await?;
    let mut eof = tv.sample(&console, film(2), 600_000, occurrence).await;
    eof.terminal = OrdinaryViewingTerminal::Eof;
    tv.request(PartyRequest::Finished {
        room,
        revision: back.revision,
        occurrence,
    })
    .await?;
    tv.record(&console, &eof).await;
    tv.record(&console, &eof).await;
    let next = phone
        .snapshot(|s| s.occurrence() != Some(occurrence))
        .await?;
    assert!(next.live().unwrap().previous);
    assert_eq!(next.media.as_ref().unwrap().item, catalog::id(1));
    let advanced = repo.session(owner, channel).await?;
    assert_eq!(advanced.cursor, 1);
    // If the initiating link failed just after committing, the hub can use
    // another seat's authorization to recover that same title exactly once.
    let viewer = console
        .state
        .unit_of_work()
        .content_access
        .resolve_corpus(owner)
        .await?;
    let replay = repo
        .private_channel(
            &viewer,
            channel,
            room,
            PrivateChannelChange::Finished(occurrence),
        )
        .await?;
    assert!(
        matches!(replay, PrivateProgramme::Playing { occurrence: replayed, .. } if Some(replayed) == next.occurrence())
    );
    assert_eq!(repo.session(owner, channel).await?.ticket, advanced.ticket);
    let completions = sqlx::query_scalar::<_, Uuid>(
        "SELECT owner_id FROM watch_events WHERE kind='completion'",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(completions, vec![owner]);
    phone
        .request(PartyRequest::ChannelStep {
            room,
            revision: next.revision,
            occurrence: next.occurrence().unwrap(),
            previous: true,
        })
        .await?;
    let previous = tv
        .snapshot(|s| {
            s.occurrence() != next.occurrence()
                && s.occurrence() != Some(occurrence)
        })
        .await?;
    assert_eq!(previous.media.unwrap().item, catalog::id(2));
    assert_eq!(repo.session(owner, channel).await?.cursor, 0);
    drop(repo);
    disconnect([phone, tv, laptop, stranger], console, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn independent_series_keeps_one_cursor_after_the_first_screen_leaves(
    pool: PgPool,
) -> Result<()> {
    use ferrex_model::EpisodeID;
    let console = Console::open(&pool).await?;
    seed_series(&pool).await?;
    let (owner, _) = accounts(&console, &pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let (definition, negotiation) = personal_channel(&repo, owner).await?;
    let channel = definition.id;
    let episode = |n| MediaID::Episode(EpisodeID(catalog::episode(1, n)));
    let (mut phone, _) = player(&console, "anna").await?;
    let (mut tv, _) = player(&console, "anna").await?;
    // Two simultaneous guide taps must agree on the first committed turn.
    let (a, b) =
        tokio::try_join!(tune(&mut phone, channel), tune(&mut tv, channel))?;
    assert_eq!(a.room, b.room);
    assert_eq!(a.occurrence(), b.occurrence());
    assert_ne!(a.host(), b.host());
    let (mut host, mut other) =
        if a.host() { (phone, tv) } else { (tv, phone) };
    let room = a.room;
    let occurrence = a.occurrence().unwrap();
    ready(&mut host, &a).await?;
    let playing = other
        .snapshot(|s| s.timeline.rate_ppm > 0 && s.members.len() == 2)
        .await?;
    ready(&mut other, &playing).await?;
    host.observe(&console, episode(1), 51_800, occurrence)
        .await?;
    let before = repo.personal_session(owner, channel, negotiation).await?;
    assert_eq!(before.position_ms, 51_800);
    host.request(PartyRequest::Leave { room }).await?;
    host.wait_for_exit(room).await?;
    let alone = other.snapshot(|s| s.host() && s.members.len() == 1).await?;
    assert_eq!(alone.timeline.rate_ppm, 1_000_000);
    other
        .observe(&console, episode(1), 91_000, occurrence)
        .await?;
    let after = repo.personal_session(owner, channel, negotiation).await?;
    assert_eq!(after.position_ms, 91_000);
    assert_eq!(before.ticket, after.ticket);
    other.request(PartyRequest::Leave { room }).await?;
    other.wait_for_exit(room).await?;
    let resumed = tune(&mut host, channel).await?;
    assert_ne!(resumed.room, room);
    assert_ne!(resumed.occurrence(), Some(occurrence));
    assert_eq!(resumed.timeline.position_us, 91_000_000);
    // The old room's deferred cleanup must not clear the new delivery.
    repo.release_private_channel(owner, room).await?;
    assert_eq!(
        repo.channel_presence(owner).await?.unwrap().room,
        Some(resumed.room)
    );
    ready(&mut host, &resumed).await?;
    let playing = host.snapshot(|s| s.timeline.rate_ppm > 0).await?;
    let occurrence = playing.occurrence().unwrap();
    let mut eof = host.sample(&console, episode(1), 600_000, occurrence).await;
    eof.terminal = OrdinaryViewingTerminal::Eof;
    host.record(&console, &eof).await;
    host.request(PartyRequest::Finished {
        room: playing.room,
        revision: playing.revision,
        occurrence,
    })
    .await?;
    let next = host
        .snapshot(|s| s.occurrence() != Some(occurrence))
        .await?;
    assert_eq!(next.media.as_ref().unwrap().item, catalog::episode(1, 2));
    let turn = live_channel_command(&next, LiveNavigation::NextTurn)
        .context("next turn offered by the server")?;
    host.request(turn).await?;
    let skipped = host
        .snapshot(|s| {
            s.occurrence() != next.occurrence()
                && s.occurrence() != Some(occurrence)
        })
        .await?;
    // A single-source schedule resumes the suspended turn. A new delivery
    // for that episode cannot accidentally complete it or skip the title.
    assert_eq!(skipped.media.as_ref().unwrap().item, catalog::episode(1, 2));
    let history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_episode_state WHERE user_id=$1",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(history, 0);
    drop(repo);
    disconnect([host, other], console, pool).await
}
