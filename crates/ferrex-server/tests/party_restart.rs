//! A watch party outlasts its server. Real sockets, accounts and playback
//! receipts meet one database and two servers, one after the other.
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
    api::routes::v1,
    domain::watch::*,
    types::{MediaID, MovieID},
};
use ferrex_remote_core::{devices::DeviceStart, party::*, wire::*};
use screens::{Screen, disconnect};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

const SECOND: u64 = 1_000_000;

fn film() -> MediaID {
    MediaID::Movie(MovieID(catalog::id(1)))
}

async fn guest(console: &Console, pool: &PgPool) -> Result<Uuid> {
    let anna: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
            .fetch_one(pool)
            .await?;
    let (ben, _) =
        common::create_test_account(&console.server, &console.state, "ben")
            .await?;
    allow(console, ben, anna, true).await?;
    Ok(ben)
}

async fn allow(
    console: &Console,
    user: Uuid,
    by: Uuid,
    allowed: bool,
) -> Result<()> {
    let rbac = &console.state.unit_of_work().rbac;
    for permission in ["sync:create", "sync:join", "media:stream"] {
        rbac.override_user_permission(user, permission, allowed, by, None)
            .await?;
    }
    Ok(())
}

/// What the database has of parties, once it is what was expected.
async fn saved(
    pool: &PgPool,
    accept: impl Fn(&[serde_json::Value]) -> bool,
) -> Result<Vec<serde_json::Value>> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let rows: Vec<serde_json::Value> =
                sqlx::query_scalar("SELECT saved FROM watch_parties")
                    .fetch_all(pool)
                    .await?;
            if accept(&rows) {
                return Ok(rows);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("the parties were not saved")?
}

/// The database could not delete a party that ended earlier. Its row comes
/// first in the table and names the same devices.
async fn leave_an_older_row(
    pool: &PgPool,
    party: &serde_json::Value,
) -> Result<()> {
    let mut older = party.clone();
    older["room"] = serde_json::json!(Uuid::from_u128(1));
    sqlx::query("DELETE FROM watch_parties")
        .execute(pool)
        .await?;
    for (saved, hours) in [(&older, 1), (party, 0)] {
        sqlx::query(
            "INSERT INTO watch_parties (room, saved, saved_at)
             VALUES (($1->>'room')::uuid, $1, now() - make_interval(hours => $2))",
        )
        .bind(saved)
        .bind(hours)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Anna hosts on the TV and watches on a tablet as well. Ben is a guest.
struct Evening {
    console: Console,
    screens: [Screen; 3],
    party: PartySnapshot,
    target: PartyTarget,
    ben: Uuid,
}

impl Evening {
    async fn begin(pool: &PgPool) -> Result<Self> {
        let console = Console::open(pool).await?;
        catalog::seed(pool, catalog::Libraries::new(), 2, 0, false).await?;
        catalog::refresh(pool).await?;
        let ben = guest(&console, pool).await?;
        let file: Uuid = sqlx::query_scalar(
            "SELECT file_id FROM movie_references WHERE id=$1",
        )
        .bind(catalog::id(1))
        .fetch_one(pool)
        .await?;
        let target = PartyTarget {
            item: catalog::id(1),
            file,
            episode: false,
        };
        let mut tv = Screen::connect(&console, "anna", RETURN_VERSION).await?;
        let mut tablet =
            Screen::connect(&console, "anna", RETURN_VERSION).await?;
        let mut phone =
            Screen::connect(&console, "ben", RETURN_VERSION).await?;
        tv.request(PartyRequest::Create {
            target,
            position_us: 42 * SECOND,
            shared: true,
        })
        .await?;
        let code = tv.snapshot(|s| s.code.is_some()).await?.code.unwrap();
        for guest in [&mut tablet, &mut phone] {
            guest
                .request(PartyRequest::Join { code: code.clone() })
                .await?;
        }
        let party = tv.snapshot(|s| s.members.len() == 3).await?;
        tv.request(PartyRequest::Control {
            room: party.room,
            revision: party.revision,
            action: Action::Play,
        })
        .await?;
        let party = tv.snapshot(|s| s.timeline.rate_ppm > 0).await?;
        Ok(Self {
            console,
            screens: [tv, tablet, phone],
            party,
            target,
            ben,
        })
    }

    /// The server stops as it does for an update. Every device stays signed in.
    async fn stop(&mut self) -> Result<Vec<String>> {
        let remote = self.console.state.context().remote();
        remote.shutdown();
        tokio::time::timeout(Duration::from_secs(5), remote.stopped())
            .await
            .context("the hub did not stop")?;
        Ok(self.screens.iter().map(|s| s.auth.clone()).collect())
    }

    fn start(&self, position_us: u64, playing: bool) -> Option<DeviceStart> {
        Some(DeviceStart {
            target: self.target,
            position_us,
            playing,
        })
    }
}

/// The run of the server, as an app without a party learns of it.
async fn boot(console: &Console, screen: &Screen) -> Result<Uuid> {
    let answer = console
        .server
        .get("/api/v1/users/me")
        .add_header("authorization", &screen.auth)
        .await;
    answer.assert_status_ok();
    Ok(answer.header("x-ferrex-boot").to_str()?.parse()?)
}

/// An app that tells the server how the film goes, as every player does.
async fn watch(console: &Console, screen: &Screen) -> OrdinaryViewingBinding {
    let begin = console
        .server
        .post(v1::watch::VIEWINGS)
        .add_header("authorization", &screen.auth)
        .json(&BeginOrdinaryViewingRequest {
            command_id: Uuid::new_v4(),
            media_id: film(),
            intent: OrdinaryViewingStartIntent::Resume,
            resume_viewing_id: None,
        })
        .await;
    begin.assert_status_ok();
    data(begin.json())
}

async fn finish(
    console: &Console,
    screen: &Screen,
    binding: &OrdinaryViewingBinding,
) {
    let path = v1::watch::VIEWING_OBSERVATIONS
        .replace("{viewing_id}", &binding.viewing_id.to_string());
    console
        .server
        .post(&path)
        .add_header("authorization", &screen.auth)
        .json(&OrdinaryViewingObservationRequest {
            command_id: Uuid::new_v4(),
            expected_viewing_revision: binding.revision,
            binding: binding.clone(),
            local_engine_generation: 1,
            event_sequence: 1,
            position_ms: 600_000,
            duration_ms: Some(600_000),
            terminal: OrdinaryViewingTerminal::Eof,
        })
        .await
        .assert_status_ok();
}

async fn refusal(screen: &mut Screen) -> Result<PartyProblem> {
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let ServerFrame::Party(PartyEvent::Refused { problem, .. }) =
                screen.frame().await?
            {
                return Ok(problem);
            }
        }
    })
    .await?
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_party_and_its_receipts_go_on_with_the_next_server(
    pool: PgPool,
) -> Result<()> {
    let mut evening = Evening::begin(&pool).await?;
    assert_eq!(
        boot(&evening.console, &evening.screens[0]).await?,
        evening.party.timeline.clock_id
    );
    let (tv_view, tablet_view) = (
        watch(&evening.console, &evening.screens[0]).await,
        watch(&evening.console, &evening.screens[1]).await,
    );
    let playing = saved(
        &pool,
        |rows| matches!(rows, [party] if party["playing"] == true),
    )
    .await?;
    let logins = evening.stop().await?;
    // The last thing that it writes is where the film is now.
    let last = saved(&pool, |rows| rows.len() == 1).await?;
    let seen = |rows: &[serde_json::Value]| {
        rows[0]["seen"]["at_unix_ms"].as_u64().unwrap()
    };
    assert!(seen(&last) > seen(&playing));
    leave_an_older_row(&pool, &last[0]).await?;
    // The film plays on from what the players have loaded.
    let Evening {
        console,
        screens,
        party: before,
        target,
        ben,
    } = evening;
    drop(screens);
    let console = console.restart(&pool).await?;
    let mut evening = Evening {
        screens: [
            Screen::again(&console, logins[0].clone(), RETURN_VERSION).await?,
            Screen::again(&console, logins[1].clone(), RETURN_VERSION).await?,
            Screen::again(&console, logins[2].clone(), RETURN_VERSION).await?,
        ],
        console,
        party: before.clone(),
        target,
        ben,
    };
    // The TV stood still since then, and is the first one back.
    let place = last[0]["seen"]["position_us"].as_u64().unwrap();
    for i in 0..3 {
        if i == 1 {
            // The player of the tablet reports before the app is back.
            finish(&evening.console, &evening.screens[1], &tablet_view).await;
        }
        let start = evening.start(place + i as u64 * SECOND, true);
        evening.screens[i]
            .request(PartyRequest::Return {
                room: before.room,
                start,
            })
            .await?;
        let room = evening.screens[i].snapshot(|_| true).await?;
        assert_eq!(room.room, before.room);
        assert_eq!(room.occurrence(), before.occurrence());
        assert_eq!(room.media, before.media);
        assert_eq!(room.members.len(), 3);
        assert_eq!(room.host(), i == 0);
        assert_eq!(room.timeline.rate_ppm, 1_000_000);
        assert_ne!(room.timeline.clock_id, before.timeline.clock_id);
        assert_eq!(
            boot(&evening.console, &evening.screens[i]).await?,
            room.timeline.clock_id
        );
        if i == 0 {
            assert_eq!(room.code, before.code);
            let at = room.timeline.position_us;
            assert!((place..place + 2 * SECOND).contains(&at), "{at}");
        }
    }
    // Two screens of one account watched one film together, although the
    // server that saw them begin is gone.
    finish(&evening.console, &evening.screens[0], &tv_view).await;
    let counted: i64 = sqlx::query_scalar(
        "SELECT completion_count FROM user_global_watch_state w
         JOIN users u ON u.id = w.owner_id WHERE u.username = 'anna'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(counted, 1);
    saved(&pool, |rows| {
        matches!(rows, [party] if party["room"] == before.room.to_string())
    })
    .await?;

    evening.screens[0]
        .request(PartyRequest::End { room: before.room })
        .await?;
    saved(&pool, |rows| rows.is_empty()).await?;
    disconnect(evening.screens, evening.console, pool).await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn only_a_clear_answer_decides_about_a_seat(pool: PgPool) -> Result<()> {
    let mut evening = Evening::begin(&pool).await?;
    saved(
        &pool,
        |rows| matches!(rows, [party] if party["playing"] == true),
    )
    .await?;
    let room = evening.party.room;
    let logins = evening.stop().await?;
    let Evening {
        console,
        screens,
        ben,
        ..
    } = evening;
    drop(screens);
    let anna: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username='anna'")
            .fetch_one(&pool)
            .await?;
    let console = console.restart(&pool).await?;
    allow(&console, ben, anna, false).await?;
    let mut tv =
        Screen::again(&console, logins[0].clone(), RETURN_VERSION).await?;
    let mut tablet =
        Screen::again(&console, logins[1].clone(), RETURN_VERSION).await?;
    let mut phone =
        Screen::again(&console, logins[2].clone(), RETURN_VERSION).await?;
    let back = PartyRequest::Return { room, start: None };

    // Ben may no longer watch, and a restart does not change that.
    phone.request(back.clone()).await?;
    assert_eq!(refusal(&mut phone).await?, PartyProblem::Unavailable);

    // The database cannot tell about Anna. That is no reason to stop.
    sqlx::query(
        "ALTER TABLE ferrex.account_content_policies RENAME TO out_of_reach",
    )
    .execute(&pool)
    .await?;
    tv.request(back.clone()).await?;
    let kept = tv.snapshot(|_| true).await?;
    assert_eq!(kept.room, room);
    assert!(kept.host());
    sqlx::query(
        "ALTER TABLE ferrex.out_of_reach RENAME TO account_content_policies",
    )
    .execute(&pool)
    .await?;
    tablet.request(back).await?;
    assert_eq!(tablet.snapshot(|_| true).await?.members.len(), 2);
    disconnect([tv, tablet, phone], console, pool).await
}
