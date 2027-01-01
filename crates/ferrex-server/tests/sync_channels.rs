//! Authenticated sockets, publication and the real watch handlers. No room
//! code, trusted host identity or history policy is supplied by a client.
#[path = "fixtures/home_rows.rs"]
#[allow(dead_code)]
mod catalog;
mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/screens.rs"]
mod screens;

use anyhow::{Context, Result};
use console::{Console, data};
use ferrex_core::{
    api::{
        routes::v1,
        types::{channels::*, sharing::*},
    },
    database::repositories::channels::PostgresChannelRepository,
    domain::watch::*,
    types::{LibraryId, MediaID, MovieID},
};
use ferrex_remote_core::{party::*, wire::*};
use screens::{Screen, disconnect};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

impl Screen {
    async fn wait_for(
        &mut self,
        accept: impl Fn(&PartyEvent) -> bool,
    ) -> Result<PartyEvent> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let ServerFrame::Party(event) = self.frame().await? {
                    if accept(&event) {
                        return Ok(event);
                    }
                    if let PartyEvent::Refused { problem, .. } = event {
                        anyhow::bail!("unexpected channel refusal {problem:?}");
                    }
                }
            }
        })
        .await?
    }

    async fn wait_for_exit(&mut self, expected: Uuid) -> Result<()> {
        self.wait_for(|event| {
            matches!(event, PartyEvent::Left { room, .. } if *room == expected)
        })
        .await?;
        Ok(())
    }

    async fn wait_for_presentation(&mut self, expected: Uuid) -> Result<()> {
        self.wait_for(|event| {
            matches!(
                event,
                PartyEvent::ChannelReady { channel, publish: true, .. }
                    if *channel == expected
            )
        })
        .await?;
        Ok(())
    }

    async fn observe(
        &self,
        console: &Console,
        media_id: MediaID,
        position_ms: u64,
        occurrence: Uuid,
    ) -> Result<Uuid> {
        let sample = self
            .sample(console, media_id, position_ms, occurrence)
            .await;
        let device = sample.binding.device_id;
        self.record(console, &sample).await;
        Ok(device)
    }

    async fn sample(
        &self,
        console: &Console,
        media_id: MediaID,
        position_ms: u64,
        occurrence: Uuid,
    ) -> OrdinaryViewingObservationRequest {
        let begin = console
            .server
            .post(v1::watch::VIEWINGS)
            .add_header("authorization", &self.auth)
            .add_query_param("channel_occurrence", &occurrence.to_string())
            .json(&BeginOrdinaryViewingRequest {
                command_id: Uuid::new_v4(),
                media_id,
                intent: OrdinaryViewingStartIntent::Resume,
                resume_viewing_id: None,
            })
            .await;
        begin.assert_status_ok();
        let binding: OrdinaryViewingBinding = data(begin.json());
        OrdinaryViewingObservationRequest {
            command_id: Uuid::new_v4(),
            expected_viewing_revision: binding.revision,
            binding,
            local_engine_generation: 1,
            event_sequence: 1,
            position_ms,
            duration_ms: Some(600_000),
            terminal: OrdinaryViewingTerminal::Heartbeat,
        }
    }

    async fn record(
        &self,
        console: &Console,
        sample: &OrdinaryViewingObservationRequest,
    ) {
        let path = v1::watch::VIEWING_OBSERVATIONS
            .replace("{viewing_id}", &sample.binding.viewing_id.to_string());
        console
            .server
            .post(&path)
            .add_header("authorization", &self.auth)
            .json(sample)
            .await
            .assert_status_ok();
    }
}

#[path = "sync_channels/group_listing.rs"]
mod group_listing;
#[path = "sync_channels/private_devices.rs"]
mod private_devices;

async fn seed_series(pool: &PgPool) -> Result<()> {
    catalog::seed(pool, catalog::Libraries::new(), 0, 1, false).await?;
    // Home has the series and its file references. Sync Play also loads
    // the playable episode for each screen through the media repository.
    sqlx::query(
        "INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number)
         VALUES ($1,3000001,'Pilot',1,1),($2,3000002,'Journey',1,2),($3,3000003,'Finale',1,3)",
    )
    .bind(catalog::episode(1, 1))
    .bind(catalog::episode(1, 2))
    .bind(catalog::episode(1, 3))
    .execute(pool)
    .await?;
    catalog::refresh(pool).await?;
    Ok(())
}

async fn personal_channel(
    repo: &PostgresChannelRepository,
    author: Uuid,
) -> Result<(PersonalChannelDefinitionV2, ChannelNegotiation)> {
    use ferrex_model::SeriesID;
    let negotiation = ChannelNegotiation {
        personal_channels_version: Some(1),
        collection_source_version: Some(1),
    };
    let draft = PersonalChannelDraft {
        title: "Reruns".into(),
        source_order: SourceOrder::Ordered,
        turn_length: TurnLength::OneItem,
        sources: vec![SourceEntry {
            source_id: Uuid::now_v7(),
            source: PersonalChannelSource::Series {
                media_id: MediaID::Series(SeriesID(catalog::id(1))),
            },
            collection_processing: CollectionProcessing::AfterEpisode,
            progress_policy: ChannelProgressPolicy::Independent,
            independent_start: Some(IndependentStart::Beginning),
            caught_up: CaughtUpBehavior::Wait,
        }],
    };
    let preview = repo
        .personal_preview(
            author,
            PersonalChannelPreviewRequest {
                channel_id: None,
                expected_definition_revision: None,
                draft,
            },
            negotiation,
        )
        .await?;
    let definition = repo
        .save_personal(
            author,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::now_v7(),
            },
            negotiation,
        )
        .await?;
    Ok((definition, negotiation))
}

async fn accounts(console: &Console, pool: &PgPool) -> Result<(Uuid, Uuid)> {
    let author: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
            .fetch_one(pool)
            .await?;
    let (guest, _) =
        common::create_test_account(&console.server, &console.state, "ben")
            .await?;
    for permission in ["sync:create", "sync:join", "media:stream"] {
        console
            .state
            .unit_of_work()
            .rbac
            .override_user_permission(guest, permission, true, author, None)
            .await?;
    }
    Ok((author, guest))
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn published_screen_joins_without_a_code_and_loses_access_when_removed(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let libraries = catalog::Libraries::new();
    catalog::seed(&pool, libraries, 2, 0, false).await?;
    catalog::refresh(&pool).await?;
    let (author, guest) = accounts(&console, &pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let film = |n| MediaID::Movie(MovieID(catalog::id(n)));
    let preview = repo
        .preview(
            author,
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
            author,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::new_v4(),
            },
        )
        .await?
        .id;
    let saved = repo.session(guest, channel).await;
    assert!(saved.is_err());
    let mut host = Screen::connect(&console, "anna", CHANNEL_VERSION).await?;
    let mut viewer = Screen::connect(&console, "ben", CHANNEL_VERSION).await?;
    let path = v1::sharing::CHANNEL.replace("{id}", &channel.to_string());
    let owner = host.auth.clone();
    let share = |visibility, expected_revision, channel_progress| {
        console
            .server
            .put(&path)
            .add_header("authorization", &owner)
            .json(&SetVisibilityRequest {
                record_listens: None,
                music_assistant: None,
                expected_revision,
                visibility,
                channel_progress,
                shared_user_ids: if visibility == SharingVisibility::Shared {
                    vec![guest]
                } else {
                    vec![]
                },
            })
    };
    let settings = share(SharingVisibility::Shared, 1, None).await;
    settings.assert_status_ok();
    assert_eq!(
        data::<SharingSettings>(settings.json()).channel_progress,
        Some(ChannelProgress::Shared)
    );
    let personal = repo.session(guest, channel).await?;
    let watch = PartyRequest::WatchChannel {
        channel,
        alone: false,
    };
    host.request(watch.clone()).await?;
    let first = host.snapshot(|_| true).await?;
    assert!(first.code.is_none() && first.shared && first.host());
    assert_eq!(
        first.live().context("published programme")?.channel,
        channel
    );
    assert_eq!(first.media.as_ref().unwrap().item, catalog::id(2));
    // The very next watcher is a second login on the first viewer's
    // account. It gets a seat without a PIN, handoff or new programme.
    let mut tablet = Screen::connect(&console, "anna", CHANNEL_VERSION).await?;
    tablet.request(watch.clone()).await?;
    let second = tablet.snapshot(|s| s.members.len() == 2).await?;
    assert_eq!(second.room, first.room);
    assert_eq!(second.occurrence(), first.occurrence());
    assert!(second.code.is_none() && !second.host() && second.can_control());
    assert_eq!(second.members.iter().filter(|m| m.yours).count(), 1);
    assert!(host.snapshot(|s| s.members.len() == 2).await?.host());
    viewer.request(watch.clone()).await?;
    let joined = viewer.snapshot(|s| s.members.len() == 3).await?;
    assert_eq!(joined.room, first.room);
    assert_eq!(joined.occurrence(), first.occurrence());
    assert!(joined.can_control() && !joined.host());
    let library_seconds = |user: Uuid| {
        sqlx::query_scalar::<_, f32>(
            "SELECT position FROM user_watch_progress WHERE user_id=$1 AND media_uuid=$2",
        )
        .bind(user)
        .bind(catalog::id(2))
        .fetch_optional(&pool)
    };
    assert_eq!(library_seconds(guest).await?, None);
    let device = host
        .observe(&console, film(2), 19_000, first.occurrence().unwrap())
        .await?;
    let tablet_device = tablet
        .observe(&console, film(2), 19_000, second.occurrence().unwrap())
        .await?;
    assert_ne!(device, tablet_device);
    viewer
        .observe(&console, film(2), 18_900, joined.occurrence().unwrap())
        .await?;
    assert_eq!(library_seconds(author).await?, Some(19.0));
    assert_eq!(library_seconds(guest).await?, Some(18.9));
    for user in [guest, author] {
        let guide = repo.directory(user).await?;
        assert!(matches!(
            guide.entries[0].state,
            ChannelDirectoryStateV1::Current {
                position_ms: 19_000,
                ..
            }
        ));
    }
    viewer
        .request(PartyRequest::ChannelStep {
            room: joined.room,
            revision: joined.revision,
            occurrence: joined.occurrence().unwrap(),
            previous: false,
        })
        .await?;
    let next = host
        .snapshot(|s| s.occurrence() != first.occurrence())
        .await?;
    assert_eq!(next.media.as_ref().unwrap().item, catalog::id(1));
    let synced = tablet
        .snapshot(|s| s.occurrence() == next.occurrence())
        .await?;
    assert_eq!(synced.room, first.room);
    assert!(synced.can_control());
    // Both devices finish the same screening. Only the watching account
    // earns a completion, and it earns it once.
    for screen in [&host, &tablet] {
        screen
            .observe(&console, film(1), 599_500, synced.occurrence().unwrap())
            .await?;
    }
    let completions = sqlx::query_scalar::<_, Uuid>(
        "SELECT owner_id FROM watch_events WHERE kind='completion'",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(completions, vec![author]);
    let stale = console
        .server
        .post(v1::watch::VIEWINGS)
        .add_header("authorization", &viewer.auth)
        .add_query_param(
            "channel_occurrence",
            &joined.occurrence().unwrap().to_string(),
        )
        .json(&BeginOrdinaryViewingRequest {
            command_id: Uuid::new_v4(),
            media_id: film(2),
            intent: OrdinaryViewingStartIntent::Resume,
            resume_viewing_id: None,
        })
        .await;
    stale.assert_status(axum::http::StatusCode::CONFLICT);
    let error = &stale.json::<serde_json::Value>()["error"];
    assert_eq!(error["code"], "watch_channel_play_changed");
    assert_eq!(error["status"], 409);
    assert_eq!(error["delivery"], "rejected");
    assert_eq!(repo.session(guest, channel).await?, personal);

    // The same publication can instead follow the first screen's own
    // authenticated programme. A mode change must retire the former group.
    share(
        SharingVisibility::Public,
        2,
        Some(ChannelProgress::Individual),
    )
    .await
    .assert_status_ok();
    for screen in [&mut host, &mut tablet, &mut viewer] {
        screen.wait_for_exit(first.room).await?;
    }
    host.request(watch.clone()).await?;
    host.wait_for_presentation(channel).await?;
    let session = repo.session(author, channel).await?;
    let ticket = repo
        .command(
            author,
            ChannelCommandRequest {
                command_id: Uuid::new_v4(),
                device_id: device,
                expected_mode_revision: ChannelMode::default().revision,
                expected_definition_revision: None,
                expected_session_revision: Some(session.revision),
                command: ChannelCommand::Start {
                    channel_id: channel,
                },
            },
        )
        .await?
        .directive
        .context("native channel start")?;
    let original = repo.mode(author).await?;
    assert_eq!(original.mode.device_id, Some(device));
    assert_eq!(original.mode.active_channel_id, Some(channel));
    let target = PartyTarget {
        item: catalog::id(2),
        file: catalog::movie_file(2),
        episode: false,
    };
    host.request(PartyRequest::ChannelPlayback {
        output: Some(ChannelOutput {
            channel,
            launch: ticket.directive_id,
            target,
            position_us: 35_000_000,
            playing: false,
        }),
    })
    .await?;
    // Individual progress has a native ticket on the account. Another
    // screen should follow that ticket without moving it or updating it.
    tablet.request(watch.clone()).await?;
    let second = tablet.snapshot(|s| !s.shared).await?;
    assert_eq!(second.timeline.position_us, 35_000_000);
    assert!(second.code.is_none() && !second.host() && !second.can_control());
    let before = library_seconds(author).await?;
    let observing = tablet
        .observe(&console, film(2), 35_900, second.occurrence().unwrap())
        .await?;
    assert_eq!(observing, tablet_device);
    assert_eq!(library_seconds(author).await?, before);
    assert_eq!(repo.mode(author).await?, original);
    viewer.request(watch.clone()).await?;
    let followed = viewer.snapshot(|s| !s.shared).await?;
    assert_eq!(followed.room, second.room);
    assert_eq!(followed.occurrence(), second.occurrence());
    assert_eq!(followed.members.len(), 3);
    assert_eq!(followed.timeline.position_us, 35_000_000);
    assert!(!followed.can_control());
    viewer
        .request(PartyRequest::Control {
            room: followed.room,
            revision: followed.revision,
            action: Action::Play,
        })
        .await?;
    viewer
        .wait_for(|event| {
            matches!(
                event,
                PartyEvent::Refused {
                    problem: PartyProblem::HostOnly,
                    ..
                }
            )
        })
        .await?;
    viewer
        .observe(&console, film(2), 36_000, followed.occurrence().unwrap())
        .await?;
    assert_eq!(repo.session(guest, channel).await?, personal);
    assert_eq!(library_seconds(guest).await?, Some(36.0));
    assert_eq!(repo.mode(author).await?, original);

    // The host goes on to its next title. Until its player says so, nobody
    // loses a seat who comes back just then.
    let session = repo.session(author, channel).await?;
    let next = repo
        .command(
            author,
            ChannelCommandRequest {
                command_id: Uuid::new_v4(),
                device_id: device,
                expected_mode_revision: original.mode.revision,
                expected_definition_revision: None,
                expected_session_revision: Some(session.revision),
                command: ChannelCommand::NextItem {
                    ticket,
                    observation: None,
                },
            },
        )
        .await?
        .directive
        .context("next native title")?;
    viewer =
        Screen::again(&console, viewer.auth.clone(), CHANNEL_VERSION).await?;
    viewer
        .request(PartyRequest::Resume {
            room: followed.room,
        })
        .await?;
    let back = viewer.snapshot(|_| true).await?;
    assert_eq!(back.room, followed.room);
    assert_eq!(back.occurrence(), followed.occurrence());
    host.request(PartyRequest::ChannelPlayback {
        output: Some(ChannelOutput {
            channel,
            launch: next.directive_id,
            target: PartyTarget {
                item: catalog::id(1),
                file: catalog::movie_file(1),
                episode: false,
            },
            position_us: 1_000_000,
            playing: true,
        }),
    })
    .await?;
    let moved = viewer
        .snapshot(|s| s.occurrence() != followed.occurrence())
        .await?;
    assert_eq!(moved.room, followed.room);
    assert_eq!(moved.media.as_ref().unwrap().item, catalog::id(1));

    share(SharingVisibility::Private, 3, None)
        .await
        .assert_status_ok();
    viewer.wait_for_exit(followed.room).await?;
    viewer.request(watch).await?;
    viewer
        .wait_for(|event| {
            matches!(
                event,
                PartyEvent::Refused {
                    problem: PartyProblem::Unavailable,
                    ..
                }
            )
        })
        .await?;
    drop(repo);
    disconnect([host, tablet, viewer], console, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn one_recipient_can_start_a_personal_channel_and_the_owner_can_follow(
    pool: PgPool,
) -> Result<()> {
    use ferrex_model::EpisodeID;
    let console = Console::open(&pool).await?;
    seed_series(&pool).await?;
    let (author, guest) = accounts(&console, &pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let (definition, negotiation) = personal_channel(&repo, author).await?;
    let channel = definition.id;
    let mut recipient =
        Screen::connect(&console, "ben", CHANNEL_VERSION).await?;
    let mut owner = Screen::connect(&console, "anna", CHANNEL_VERSION).await?;
    let path = v1::sharing::CHANNEL.replace("{id}", &channel.to_string());
    let auth = owner.auth.clone();
    let share = |expected_revision, channel_progress| {
        console
            .server
            .put(&path)
            .add_header("authorization", &auth)
            .json(&SetVisibilityRequest {
                record_listens: None,
                music_assistant: None,
                expected_revision,
                visibility: SharingVisibility::Shared,
                channel_progress,
                shared_user_ids: vec![guest],
            })
    };
    share(1, None).await.assert_status_ok();
    let watch = PartyRequest::WatchChannel {
        channel,
        alone: false,
    };
    let episode = MediaID::Episode(EpisodeID(catalog::episode(1, 1)));
    recipient.request(watch.clone()).await?;
    let group = recipient
        .snapshot(|s| s.shared)
        .await
        .context("recipient starts shared playback")?;
    assert_eq!(group.media.as_ref().unwrap().item, *episode.as_uuid());
    assert!(group.host() && group.code.is_none());
    owner.request(watch.clone()).await?;
    let joined = owner
        .snapshot(|s| s.shared && s.members.len() == 2)
        .await
        .context("owner joins shared playback")?;
    assert_eq!(joined.room, group.room);
    let occurrence = group.occurrence().unwrap();
    let device = recipient
        .observe(&console, episode, 52_000, occurrence)
        .await?;
    owner.observe(&console, episode, 51_800, occurrence).await?;
    share(2, Some(ChannelProgress::Individual))
        .await
        .assert_status_ok();
    for screen in [&mut owner, &mut recipient] {
        screen.wait_for_exit(group.room).await?;
    }
    let saved = repo.personal_session(author, channel, negotiation).await?;
    // The forecast is evaluated at read time. Compare the committed turn
    // and its native ticket, including ownership and the saved position.
    let assert_preserved =
        |before: &PersonalChannelSessionV2,
         after: &PersonalChannelSessionV2| {
            assert_eq!(
                (after.id, after.revision, after.position_ms),
                (before.id, before.revision, before.position_ms)
            );
            assert_eq!(after.current_turn, before.current_turn);
            assert_eq!(after.ticket, before.ticket);
        };
    recipient.request(watch.clone()).await?;
    recipient.wait_for_presentation(channel).await?;
    let version = "personal_channels_version=1&collection_source_version=1";
    let current = console
        .server
        .get(&format!("/api/v1/channel-mode?{version}"))
        .add_header("authorization", &recipient.auth)
        .await;
    current.assert_status_ok();
    let mode: NegotiatedChannelModeResponse = data(current.json());
    let revision = mode
        .sessions
        .iter()
        .find_map(|s| match s {
            ChannelSessionDocument::Personal(s) if s.channel_id == channel => {
                Some(s.revision)
            }
            _ => None,
        })
        .context("recipient session in the negotiated guide")?;
    let start = console
        .server
        .post(&format!("/api/v1/channel-mode/commands?{version}"))
        .add_header("authorization", &recipient.auth)
        .json(&PersonalChannelCommandRequest {
            command_id: Uuid::now_v7(),
            device_id: device,
            expected_mode_revision: mode.mode.revision,
            expected_session_revision: Some(revision),
            expected_definition_revision: Some(definition.revision),
            command: PersonalChannelCommand::Start {
                channel_id: channel,
            },
        })
        .await;
    start.assert_status_ok();
    let response: NegotiatedChannelCommandResponse = data(start.json());
    let Some(ChannelPlaybackDirective::Personal(ticket)) = response.directive
    else {
        anyhow::bail!("missing recipient playback directive")
    };
    assert_eq!(ticket.ticket.media_id, episode);
    assert_eq!(ticket.ticket.resume_position_ms, 0);
    recipient
        .request(PartyRequest::ChannelPlayback {
            output: Some(ChannelOutput {
                channel,
                launch: ticket.ticket.directive_id,
                target: PartyTarget {
                    item: catalog::episode(1, 1),
                    file: catalog::episode_file(1, 1),
                    episode: true,
                },
                position_us: 9_000_000,
                playing: true,
            }),
        })
        .await?;
    let mut phone = Screen::connect(&console, "ben", CHANNEL_VERSION).await?;
    phone.request(watch.clone()).await?;
    let mirrored = phone.snapshot(|s| !s.shared).await?;
    assert!(mirrored.code.is_none() && !mirrored.can_control());
    assert_eq!(mirrored.members.len(), 2);
    let source = repo.personal_session(guest, channel, negotiation).await?;
    phone
        .observe(&console, episode, 10_000, mirrored.occurrence().unwrap())
        .await?;
    assert_preserved(
        &source,
        &repo.personal_session(guest, channel, negotiation).await?,
    );
    owner.request(watch).await?;
    let follow = owner
        .snapshot(|s| !s.shared)
        .await
        .context("owner follows the recipient’s personal turn")?;
    assert!(!follow.can_control());
    assert_eq!(follow.room, mirrored.room);
    assert_eq!(follow.occurrence(), mirrored.occurrence());
    assert!(follow.timeline.position_us >= 9_000_000);
    owner
        .observe(&console, episode, 11_000, follow.occurrence().unwrap())
        .await?;
    let after = repo.personal_session(author, channel, negotiation).await?;
    assert_preserved(&saved, &after);
    let history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_episode_state WHERE user_id IN ($1,$2)",
    )
    .bind(author)
    .bind(guest)
    .fetch_one(&pool)
    .await?;
    assert_eq!(history, 0);
    drop(repo);
    disconnect([owner, recipient, phone], console, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn private_channel_waits_for_a_solo_player_then_recovers_and_accepts_another_screen(
    pool: PgPool,
) -> Result<()> {
    let console = Console::open(&pool).await?;
    let libraries = catalog::Libraries::new();
    catalog::seed(&pool, libraries, 2, 0, false).await?;
    catalog::refresh(&pool).await?;
    let (author, _) = accounts(&console, &pool).await?;
    let repo = PostgresChannelRepository::new(pool.clone());
    let preview = repo
        .preview(
            author,
            ChannelPreviewRequest {
                title: "Private".into(),
                library_id: LibraryId(libraries.movies),
                additional_library_ids: vec![],
                source: ChannelSource::Manual {
                    media_ids: vec![MediaID::Movie(MovieID(catalog::id(2)))],
                },
                policy: Default::default(),
            },
        )
        .await?;
    let channel = repo
        .save(
            author,
            SaveChannelRequest {
                preview_id: preview.preview_id,
                command_id: Uuid::new_v4(),
            },
        )
        .await?
        .id;
    let mut tv = Screen::connect(&console, "anna", PRESENCE_VERSION).await?;
    let mut phone = Screen::connect(&console, "anna", PRESENCE_VERSION).await?;
    let mut outsider =
        Screen::connect(&console, "ben", PRESENCE_VERSION).await?;
    let mut devices = Vec::new();
    for screen in [&mut tv, &mut phone] {
        let ServerFrame::Welcome {
            you,
            party_version: Some(PRESENCE_VERSION),
            ..
        } = screen.frame().await?
        else {
            anyhow::bail!("presence negotiation failed")
        };
        assert_eq!(you.account_id, author);
        devices.push(you.client_device_id);
    }
    let watch = PartyRequest::WatchChannel {
        channel,
        alone: false,
    };
    tv.request(PartyRequest::WatchChannel {
        channel,
        alone: true,
    })
    .await?;
    tv.wait_for(|e| {
        matches!(
            e,
            PartyEvent::ChannelReady {
                idle: true,
                publish: false,
                ..
            }
        )
    })
    .await?;
    let command =
        |device_id,
         mode: &ChannelMode,
         session: &ferrex_core::api::types::channels::ChannelSession,
         command| ChannelCommandRequest {
            command_id: Uuid::new_v4(),
            device_id,
            expected_mode_revision: mode.revision,
            expected_session_revision: Some(session.revision),
            expected_definition_revision: None,
            command,
        };
    let started = repo
        .command(
            author,
            command(
                devices[0],
                &ChannelMode::default(),
                &repo.session(author, channel).await?,
                ChannelCommand::Start {
                    channel_id: channel,
                },
            ),
        )
        .await?;
    let launch = started.directive.as_ref().unwrap().directive_id;
    phone.request(watch.clone()).await?;
    let mut interval = tokio::time::interval(Duration::from_millis(1100));
    {
        let result =
            phone.wait_for(|e| matches!(e, PartyEvent::ChannelReady { .. }));
        tokio::pin!(result);
        loop {
            tokio::select! {
                event = &mut result => {
                    assert!(matches!(event?, PartyEvent::ChannelReady { idle: false, .. }));
                    break;
                }
                _ = interval.tick() => tv.request(PartyRequest::ChannelPulse { channel, launch }).await?,
            }
        }
    }
    // No automatic transfer, new watch record, clock or feed from a pulse.
    assert_eq!(repo.mode(author).await?.mode, started.mode);
    let claim = ChannelCommand::AcquireIdle {
        channel_id: channel,
    };
    assert!(
        repo.command(
            author,
            command(
                devices[1],
                &started.mode,
                started.session.as_ref().unwrap(),
                claim.clone()
            )
        )
        .await
        .is_err()
    );
    phone
        .request(PartyRequest::ChannelPlayback { output: None })
        .await?;
    phone
        .wait_for(|e| matches!(e, PartyEvent::ChannelDetached { .. }))
        .await?;
    // Rotate the ticket to fence any queued signals, then model a process
    // disappearing before a single frame or Exit was delivered.
    let lost = repo
        .command(
            author,
            command(
                devices[0],
                &started.mode,
                started.session.as_ref().unwrap(),
                ChannelCommand::Resume {
                    channel_id: channel,
                },
            ),
        )
        .await?;
    sqlx::query("UPDATE channel_modes SET document=jsonb_set(document,'{renderer,until}','0') WHERE owner_id=$1")
        .bind(author).execute(&pool).await?;
    phone.request(watch.clone()).await?;
    phone
        .wait_for(|e| {
            matches!(
                e,
                PartyEvent::ChannelReady {
                    idle: true,
                    publish: true,
                    ..
                }
            )
        })
        .await?;
    let joined = repo
        .command(
            author,
            command(
                devices[1],
                &lost.mode,
                lost.session.as_ref().unwrap(),
                claim,
            ),
        )
        .await?;
    let ticket = joined.directive.unwrap();
    assert_eq!(
        ticket.occurrence_id,
        started.directive.unwrap().occurrence_id
    );
    phone
        .request(PartyRequest::ChannelPlayback {
            output: Some(ChannelOutput {
                channel,
                launch: ticket.directive_id,
                playing: false,
                position_us: 19_000_000,
                target: PartyTarget {
                    item: catalog::id(2),
                    file: catalog::movie_file(2),
                    episode: false,
                },
            }),
        })
        .await?;
    tv.request(watch.clone()).await?;
    let paused = tv.snapshot(|s| !s.shared).await?;
    assert_eq!(paused.timeline.position_us, 19_000_000);
    assert!(!paused.can_control() && paused.code.is_none());
    outsider.request(watch).await?;
    outsider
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
    assert_eq!(repo.mode(author).await?.mode, joined.mode);
    drop(repo);
    disconnect([tv, phone, outsider], console, pool).await
}

#[path = "fixtures/playlist_listening.rs"]
mod playlist_listening;
