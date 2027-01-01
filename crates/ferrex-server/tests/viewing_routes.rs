//! What was watched is written down once, and adds up for whoever may see it.

use anyhow::Result;
use axum::http::StatusCode;
use chrono::Utc;
use console::Console;
use ferrex_console::{
    libraries::REMEMBERED_DAYS,
    viewing::{self, History, Statistics},
};
use ferrex_core::{
    database::repositories::{
        known_titles,
        playbacks::Viewer,
        viewings::{Seen, Viewings},
    },
    types::LibraryId,
};
use ferrex_server::infra::upkeep::clean;
use sqlx::PgPool;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/home_rows.rs"]
#[allow(dead_code)]
mod home;

struct Story {
    viewings: Viewings,
    pool: PgPool,
}

impl Story {
    /// Somebody is at a place in a file, twenty seconds after the last time.
    async fn at(
        &self,
        (user, file): (Uuid, Uuid),
        position: f64,
        why: Option<&str>,
    ) -> Result<()> {
        let viewer = Viewer {
            user_id: user,
            device_session_id: None,
            media_file_id: file,
        };
        let plays = why.map_or("Original", |_| "1080p");
        let seen = Seen {
            viewer,
            file,
            position: Some(position),
            duration: Some(5_400.0),
            plays: plays.into(),
            converted: why.is_some(),
            why: why.map(String::from),
            bit_rate: None,
        };
        self.viewings.record(&seen, 20.0).await?;
        Ok(())
    }

    /// Moves everything that was written down so far back in time.
    async fn hours_later(&self, hours: i32) -> Result<()> {
        sqlx::query(
            "UPDATE playback_history SET \
                 started_at = started_at - make_interval(hours => $1), \
                 ended_at = ended_at - make_interval(hours => $1)",
        )
        .bind(hours)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// They are there for a while already.
    async fn began_earlier(&self) -> Result<()> {
        sqlx::query(
            "UPDATE playback_history \
             SET started_at = started_at - interval '10 minutes'",
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn what_was_watched_is_listed_and_added_up(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    home::seed(&pool, home::Libraries::new(), 9, 2, false).await?;
    let server = &console.server;
    let (ben, viewer) =
        common::create_test_account(server, &console.state, "ben").await?;
    let anna: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE username = 'anna'")
            .fetch_one(&pool)
            .await?;
    let story = Story {
        viewings: Viewings::new(pool.clone()),
        pool,
    };

    // Ben watches an episode, pauses, and jumps ahead.
    let episode = (ben, home::episode_file(2, 3));
    story.at(episode, 100.0, None).await?;
    story.began_earlier().await?;
    for position in [120.0, 130.0, 160.0, 160.0, 160.0, 2_000.0, 2_020.0] {
        story.at(episode, position, None).await?;
    }
    let seconds = 20.0 + 10.0 + 30.0 + 0.0 + 0.0 + 20.0 + 20.0;
    let all: History = console.get(viewing::HISTORY).await;
    let [one] = all.viewings.as_slice() else {
        panic!("{all:?}")
    };
    assert_eq!((one.title.as_str(), one.seconds), ("alpha", seconds));
    assert_eq!(one.episode.as_deref(), Some("S01E03"));
    assert_eq!(one.done, Some((2_020.0_f64 / 5_400.0) as f32));

    // Once more the next evening, and Anna watches a film.
    story.hours_later(24).await?;
    let film = (anna, home::movie_file(3));
    let slow = Some("The connection carries 18 Mb/s");
    story.at(film, 0.0, slow).await?;
    story.at(episode, 2_020.0, None).await?;
    story.began_earlier().await?;
    story.at(film, 40.0, slow).await?;
    story.at(episode, 2_030.0, None).await?;

    let titles = |history: &History| {
        let all = history.viewings.iter();
        all.map(|one| (one.title.clone(), one.seconds))
            .collect::<Vec<_>>()
    };
    let all: History = console.get(viewing::HISTORY).await;
    let film_seen = ("Movie 00003".to_owned(), 40.0);
    let again = ("alpha".to_owned(), 10.0);
    let first = ("alpha".to_owned(), seconds);
    assert_eq!(
        titles(&all),
        [again.clone(), film_seen.clone(), first.clone()]
    );
    assert!(!all.more);
    let find = |query: String| format!("{}?{query}", viewing::HISTORY);
    let older = format!("before={}", all.viewings[0].id);
    let older: History = console.get(&find(older)).await;
    assert_eq!(titles(&older), [film_seen.clone(), first.clone()]);
    let some: History = console.get(&find("person=Anna".into())).await;
    assert_eq!(titles(&some), [film_seen]);
    let some: History = console.get(&find("title=ALPH%25".into())).await;
    assert_eq!(titles(&some), [again, first]);

    let sums: Statistics = console.get(viewing::STATISTICS).await;
    let named = |counted: &[viewing::Counted]| {
        let counted = counted.iter();
        let one =
            |one: &viewing::Counted| (one.name.clone(), one.seconds, one.times);
        counted.map(one).collect::<Vec<_>>()
    };
    let whole = seconds + 10.0;
    let ben = named(&sums.people)[0].clone();
    assert_eq!((ben.1, ben.2), (whole, 2));
    assert_eq!(named(&sums.titles)[0], ("alpha".into(), whole, 2));
    assert_eq!(
        named(&sums.reasons),
        [
            ("Original".into(), whole, 2),
            (slow.unwrap().into(), 40.0, 1)
        ]
    );
    assert_eq!(
        named(&sums.devices),
        [("Unknown device".into(), whole + 40.0, 3)]
    );
    let days: f64 = sums.by_day.iter().map(|day| day.original).sum();
    assert_eq!((sums.by_day.len(), days), (2, whole));
    let hours: f64 = sums.by_hour.iter().map(|hour| hour.seconds).sum();
    assert_eq!(hours, whole + 40.0);

    // Scanning a library from the start keeps what was watched there. So
    // does deleting it, for as long as it can come back.
    let pool = &story.pool;
    let own_folder =
        "UPDATE libraries SET paths = ARRAY[name::text] RETURNING id";
    let ids: Vec<Uuid> = sqlx::query_scalar(own_folder).fetch_all(pool).await?;
    for id in &ids {
        let mut one = pool.acquire().await?;
        assert!(known_titles::start_over(&mut one, LibraryId(*id)).await?);
    }
    assert_eq!(clean(pool, Utc::now(), 0).await?, "Nothing to remove");
    let same: History = console.get(viewing::HISTORY).await;
    assert_eq!(titles(&same), titles(&all));
    let libraries = console.state.unit_of_work().libraries.clone();
    for id in ids {
        libraries.delete_library(LibraryId(id)).await?;
    }
    assert_eq!(clean(pool, Utc::now(), 0).await?, "Nothing to remove");
    sqlx::query(
        "UPDATE known_titles SET since = since - make_interval(days => $1)",
    )
    .bind(REMEMBERED_DAYS as i32 + 1)
    .execute(pool)
    .await?;
    let said = clean(pool, Utc::now(), 0).await?;
    assert!(said.ends_with(" old title ids, 3 viewings"), "{said}");

    for path in [viewing::HISTORY, viewing::STATISTICS] {
        let request = server.get(path);
        let viewer = format!("Bearer {viewer}");
        let answer = request.add_header("authorization", &viewer).await;
        assert_eq!(answer.status_code(), StatusCode::FORBIDDEN);
    }
    Ok(())
}
