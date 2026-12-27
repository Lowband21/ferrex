//! Two real device logins and sockets, one paused server clock.
use super::*;
use anyhow::Context;
use ferrex_core::{
    api::{routes::v1, types::story::together::*},
    domain::users::auth::device::Platform,
};
use ferrex_remote_core::{party::*, wire::*};
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

#[path = "../fixtures/home_rows.rs"]
#[allow(dead_code)]
mod catalog;

struct Screen {
    auth: String,
    socket: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
}

// WebSocket tasks can outlive the HTTP server. Disconnect both screens
// and close the pool before SQLx removes this test's database.
async fn disconnect(
    mut screens: [Screen; 2],
    console: Console,
    pool: PgPool,
) -> Result<()> {
    console.state.context().remote().shutdown();
    for screen in &mut screens {
        // Let both upgrade tasks finish. A permission change can have
        // closed a link before the server's shutdown signal arrives.
        tokio::time::timeout(Duration::from_secs(3), async {
            while let Some(Ok(frame)) = screen.socket.next().await {
                if frame.is_close() {
                    break;
                }
            }
        })
        .await
        .context("test server did not close a party socket")?;
        let _ = screen.socket.close(None).await;
    }
    drop(screens);
    finish_server(console, pool).await
}

pub(super) async fn device_login(c: &Console, user: &str) -> Result<String> {
    let id = Uuid::new_v4();
    let answer = c.server.post(v1::auth::device::LOGIN)
            .add_header("user-agent","FerrexAndroid/1.0 (Android TV)")
            .json(&json!({"username":user,"password":"Password#123","remember_device":false,
                "device_info":{
                    "device_id":id,"device_name":"Story screen","platform":Platform::Android,
                    "app_version":"2.3.4","hardware_id":format!("screen-{user}")
                }})).await;
    answer.assert_status_ok();
    let body: Value = answer.json();
    Ok(format!(
        "Bearer {}",
        body["data"]["access_token"].as_str().context("login")?
    ))
}

impl Screen {
    async fn connect(c: &Console, user: &str) -> Result<Self> {
        let auth = device_login(c, user).await?;
        let mut url = c.server.server_address().unwrap();
        url.set_scheme("ws").unwrap();
        url.set_path("/api/v1/remote");
        let mut request = url.as_str().into_client_request()?;
        request.headers_mut().insert("Authorization", auth.parse()?);
        let (socket, _) = connect_async(request).await?;
        let mut screen = Self { auth, socket };
        screen
            .send(ClientFrame::Hello(Hello {
                protocol: PROTOCOL,
                party_version: Some(PARTY_VERSION),
                run: Uuid::new_v4(),
                roles: Limited::new(vec![
                    LinkRole::Controller,
                    LinkRole::Output,
                ])
                .unwrap(),
                platform: Text::new("desktop").unwrap(),
                caps: Caps {
                    video: true,
                    audio: true,
                },
                state: DeviceState {
                    name: Text::new("Screen").unwrap(),
                    accepts_remote_start: true,
                    background: false,
                    volume_ppm: 1_000_000,
                    session: None,
                    last_intents: Limited::default(),
                },
            }))
            .await?;
        Ok(screen)
    }

    async fn send(&mut self, frame: ClientFrame) -> Result<()> {
        self.socket
            .send(Message::Text(serde_json::to_string(&frame)?.into()))
            .await?;
        Ok(())
    }

    async fn request(&mut self, request: PartyRequest) -> Result<()> {
        self.send(ClientFrame::Intent {
            id: Uuid::new_v4(),
            intent: Intent::Party { request },
        })
        .await
    }

    async fn snapshot(
        &mut self,
        accept: impl Fn(&PartySnapshot) -> bool,
    ) -> Result<PartySnapshot> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let frame =
                    self.socket.next().await.context("room closed")??;
                match serde_json::from_str::<ServerFrame>(frame.to_text()?)? {
                    ServerFrame::Party(
                        PartyEvent::Changed { snapshot }
                        | PartyEvent::Joined { snapshot, .. },
                    ) if accept(&snapshot) => return Ok(snapshot),
                    ServerFrame::Party(PartyEvent::Refused {
                        problem, ..
                    }) => anyhow::bail!("room admission failed {problem:?}"),
                    _ => {}
                }
            }
        })
        .await?
    }

    async fn join_story(
        &self,
        c: &Console,
        snapshot: &PartySnapshot,
        src: &StorySource,
    ) -> Shared {
        self.story(
            c,
            Together::Join {
                room: snapshot.room,
                revision: snapshot.revision,
                file_id: src.file_id,
                source_revision: src.revision.clone(),
                position_ms: snapshot.timeline.position_us / 1000,
                selection: Selection::Recap,
            },
        )
        .await
    }

    async fn story(&self, c: &Console, command: Together) -> Shared {
        let response = c
            .server
            .post("/api/v1/story/together")
            .add_header("authorization", &self.auth)
            .json(&command)
            .await;
        response.assert_status_ok();
        data(response.json())
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn two_screens_share_only_the_intersection_and_end_on_room_transport(
    pool: PgPool,
) -> Result<()> {
    two_screens(pool, Trial::Resume).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn final_ready_checks_the_guest_role_even_if_the_guest_can_host(
    pool: PgPool,
) -> Result<()> {
    two_screens(pool, Trial::Revoke).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "run scripts/dev/story-playback.sh with a disposable database"]
async fn story_desktop_trial_two_screens(pool: PgPool) -> Result<()> {
    two_screens(pool, Trial::Desktop).await
}

enum Trial {
    Resume,
    Revoke,
    Desktop,
}

async fn two_screens(pool: PgPool, trial: Trial) -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("party.mkv");
    film(&path)?;
    let mut c = Console::with_story(&pool).await?;
    let libraries = catalog::Libraries::new();
    catalog::seed(&pool, libraries, 2, 0, false).await?;
    let file = catalog::movie_file(2);
    sqlx::query(
        "UPDATE media_files SET file_path=$1, file_size=$2 WHERE id=$3",
    )
    .bind(path.to_str().unwrap())
    .bind(path.metadata()?.len() as i64)
    .bind(file)
    .execute(&pool)
    .await?;
    catalog::refresh(&pool).await?;

    let (ben, token) =
        common::create_test_account(&c.server, &c.state, "ben").await?;
    let rbac = &c.state.unit_of_work().rbac;
    for permission in ["sync:join", "media:stream"] {
        rbac.override_user_permission(ben, permission, true, ben, None)
            .await?;
    }
    settings(&c, true).await;
    let endpoint = format!("/api/v1/story/source/{file}");
    let src_a: StorySource = c.get(&endpoint).await;
    record(&c, &src_a, &[(0, 8000), (12_000, 18_000)])
        .await
        .assert_status_ok();
    c.bearer = format!("Bearer {token}");
    settings(&c, true).await;
    let src_b: StorySource = c.get(&endpoint).await;
    record(&c, &src_b, &[(3000, 11_000)])
        .await
        .assert_status_ok();
    let before = ordinary(&pool).await?;

    let mut host = Screen::connect(&c, "anna").await?;
    let mut guest = Screen::connect(&c, "ben").await?;
    let create = PartyRequest::Create {
        target: PartyTarget {
            item: catalog::id(2),
            file,
            episode: false,
        },
        position_us: 18_000_000,
        shared: true,
    };
    host.request(create.clone()).await?;
    let initial = host.snapshot(|_| true).await?;
    let join = PartyRequest::Join {
        code: initial.code.context("missing invitation")?,
    };
    guest.request(join.clone()).await?;
    let both = guest.snapshot(|s| s.members.len() == 2).await?;
    let (room, revision) = (both.room, both.revision);
    for screen in [&mut host, &mut guest] {
        screen
            .request(PartyRequest::Report {
                room,
                revision,
                health: PartyHealth::Ready,
            })
            .await?;
    }
    let ready = host
        .snapshot(|s| {
            s.members.len() == 2
                && s.members.iter().all(|m| m.health == PartyHealth::Ready)
        })
        .await?;
    assert_eq!(ready.timeline.rate_ppm, 0);
    if matches!(trial, Trial::Desktop) {
        let other = guest
            .snapshot(|s| {
                s.members.len() == 2
                    && s.members.iter().all(|m| m.health == PartyHealth::Ready)
            })
            .await?;
        let anna: Uuid =
            sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
                .fetch_one(&pool)
                .await?;
        let work = folder.path().canonicalize()?;
        let dirs = [work.join("host"), work.join("guest")];
        let endpoint = c.server.server_address().context("party server")?;
        let launch = async |i: usize,
                            screen: &Screen,
                            account: Uuid,
                            action: PartyRequest,
                            snapshot: PartySnapshot| {
            desktop(
                &dirs[i],
                "story_live_party",
                (
                    endpoint.as_str().trim_end_matches('/'),
                    account,
                    screen
                        .auth
                        .strip_prefix("Bearer ")
                        .context("throwaway login")?,
                    action,
                    snapshot,
                ),
            )
            .await
        };
        let mut players = [
            launch(0, &host, anna, create, ready).await?,
            launch(1, &guest, ben, join, other).await?,
        ];
        let mut screens = [host, guest];
        let mut last_ping = tokio::time::Instant::now();
        let mut parked = None;
        for phase in ["parked", "returned"] {
            let deadline =
                tokio::time::Instant::now() + Duration::from_secs(90);
            while !dirs.iter().all(|dir| dir.join(phase).exists()) {
                for player in &mut players {
                    anyhow::ensure!(
                        player.try_wait()?.is_none(),
                        "party player stopped before {phase}"
                    );
                }
                if last_ping.elapsed() >= Duration::from_secs(1) {
                    for screen in &mut screens {
                        screen
                            .send(ClientFrame::Ping {
                                c0: 1,
                                rtt_us: None,
                            })
                            .await?;
                    }
                    last_ping = tokio::time::Instant::now();
                }
                anyhow::ensure!(
                    tokio::time::Instant::now() < deadline,
                    "party stalled before {phase}"
                );
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
            let now = ordinary(&pool).await?;
            if let Some(previous) = parked.take() {
                assert_eq!(now, previous);
            } else {
                parked = Some(now);
            }
            for dir in &dirs {
                // Seed each client's clock at its local barrier. Voting,
                // readiness and playback then run over the Story protocol.
                std::fs::write(
                    dir.join("time"),
                    c.state.context().remote().now_us().to_string(),
                )?;
                std::fs::rename(
                    dir.join("time"),
                    dir.join(format!("{phase}.ok")),
                )?;
            }
        }
        for player in &mut players {
            let status =
                tokio::time::timeout(Duration::from_secs(15), player.wait())
                    .await??;
            anyhow::ensure!(status.success(), "party player failed");
        }
        let observed = |i: usize| -> Result<(Uuid, u64, u64)> {
            Ok(serde_json::from_slice(&std::fs::read(
                dirs[i].join("observed"),
            )?)?)
        };
        let (id, host_start, host_return) = observed(0)?;
        let (other, guest_start, guest_return) = observed(1)?;
        assert_eq!(id, other);
        let drift = host_start.abs_diff(guest_start) / 1000;
        let delay = host_return.abs_diff(guest_return) / 1000;
        eprintln!(
            "Story party first moving positions differ by {drift}ms, returns by {delay}ms"
        );
        assert!(drift < 500 && delay < 1800);
        let route = format!("/api/v1/story/reels/{id}");
        for screen in &screens {
            read(&c, &route, &screen.auth)
                .await
                .assert_status_not_found();
        }
        return disconnect(screens, c, pool).await;
    }
    let one = host.join_story(&c, &ready, &src_a).await;
    assert_eq!(one.phase, Phase::Waiting);
    assert!(one.reel.is_none());
    let id = one.id;
    let both = guest.join_story(&c, &ready, &src_b).await;
    assert_eq!(both.id, id);
    assert_eq!(both.phase, Phase::Preparing);
    let loading = tokio::time::timeout(Duration::from_secs(50), async {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            for screen in [&mut host, &mut guest] {
                screen
                    .send(ClientFrame::Ping {
                        c0: 1,
                        rtt_us: None,
                    })
                    .await?;
                let view = screen.story(&c, Together::Poll { id }).await;
                match view.phase {
                    Phase::Preparing => {}
                    Phase::Loading => return Ok::<Shared, anyhow::Error>(view),
                    state => anyhow::bail!("unexpected state {state:?}"),
                }
            }
        }
    })
    .await??;
    let reel = loading.reel.context("missing shared reel")?;
    assert_eq!(reel.duration_ms, 5000);
    assert_eq!(reel.clips, 1);
    let route = format!("/api/v1/story/reels/{id}");
    // Ben's other login did not volunteer this screen.
    read(&c, &route, &c.bearer).await.assert_status_not_found();
    let (a, b) = tokio::join!(
        read(&c, &route, &host.auth),
        read(&c, &route, &guest.auth)
    );
    a.assert_status(StatusCode::PARTIAL_CONTENT);
    b.assert_status(StatusCode::PARTIAL_CONTENT);
    assert_eq!(a.as_bytes(), b.as_bytes());
    c.server
        .get(&format!("/api/v1/story/edits/from-replay/{id}"))
        .add_header("authorization", &host.auth)
        .await
        .assert_status_not_found();

    let waiting = guest.story(&c, Together::Ready { id }).await;
    assert_eq!(waiting.phase, Phase::Loading);
    assert!(waiting.start_us.is_none());
    if matches!(trial, Trial::Revoke) {
        rbac.override_user_permission(ben, "sync:create", true, ben, None)
            .await?;
        rbac.override_user_permission(ben, "sync:join", false, ben, None)
            .await?;
        let final_ready = c
            .server
            .post("/api/v1/story/together")
            .add_header("authorization", &host.auth)
            .json(&Together::Ready { id })
            .await;
        final_ready.assert_status_not_found();
        read(&c, &route, &host.auth).await.assert_status_not_found();
        read(&c, &route, &guest.auth)
            .await
            .assert_status_not_found();
        assert_eq!(ordinary(&pool).await?, before);
        return disconnect([host, guest], c, pool).await;
    }
    // The guest starts buffering. A still-live socket is insufficient.
    assert_eq!(
        guest.story(&c, Together::Poll { id }).await.phase,
        Phase::Loading
    );
    assert_eq!(
        host.story(&c, Together::Ready { id }).await.phase,
        Phase::Loading
    );
    let playing = guest.story(&c, Together::Ready { id }).await;
    assert_eq!(playing.phase, Phase::Playing);
    assert!(playing.start_us.is_some());
    assert_eq!(guest.story(&c, Together::Poll { id }).await, playing);
    assert_eq!(playing.clock_id, ready.timeline.clock_id);

    host.request(PartyRequest::Control {
        room,
        revision: ready.revision,
        action: Action::Play,
    })
    .await?;
    let ordinary_clock = guest.snapshot(|s| s.timeline.rate_ppm > 0).await?;
    assert_eq!(ordinary_clock.timeline.position_us, 18_000_000);
    read(&c, &route, &guest.auth)
        .await
        .assert_status_not_found();
    read(&c, &route, &host.auth).await.assert_status_not_found();
    assert_eq!(ordinary(&pool).await?, before);
    disconnect([host, guest], c, pool).await
}
