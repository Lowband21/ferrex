//! Origins, what they list, and files that only they have.

use anyhow::Result;
use ferrex_core::database::repositories::{
    media::PostgresMediaRepository,
    media_inspections::MediaInspections,
    origins::{
        self, Kind, Wanted,
        offers::{self, Kept, Which, Withdrawn},
        rules::{self, Rule},
    },
};
use ferrex_core::domain::scan::orchestration::missing::MissingMediaRepository;
use ferrex_model::LibraryId;
use ferrex_sources::{
    SourceError,
    offer::{Account, Claims, Offer, OfferKind, Release, Section, SectionOf},
};
use sqlx::PgPool;
use std::collections::HashSet;
use uuid::Uuid;

const FILMS: Uuid = Uuid::from_u128(0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa);
const SERIES: Uuid = Uuid::from_u128(0xcccccccccccccccccccccccccccccccc);
const ROOT: &str = "/fixture/library/a";

async fn origin(pool: &PgPool, name: &str) -> Result<Uuid> {
    let id = Uuid::now_v7();
    let wanted = Wanted {
        name,
        address: "http://tv.example.org/",
        home: false,
        login: Some(b"sealed"),
        stream_limit: None,
    };
    let mut connection = pool.acquire().await?;
    origins::add(&mut connection, id, Kind::Xtream, &wanted).await?;
    Ok(id)
}

fn film(key: &str, name: &str, sections: &[&str]) -> Offer {
    Offer {
        key: key.into(),
        kind: OfferKind::Film,
        name: name.into(),
        year: None,
        released: None,
        claims: Claims::default(),
        sections: sections.iter().map(|one| (*one).into()).collect(),
        release: Release::default(),
        adult: false,
        changed: None,
    }
}

fn keys(all: &[&str]) -> HashSet<String> {
    all.iter().map(|one| (*one).to_owned()).collect()
}

async fn listed(pool: &PgPool, origin: Uuid) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT key FROM ferrex.origin_offers
         WHERE origin_id = $1 AND withdrawn_at IS NULL ORDER BY key",
    )
    .bind(origin)
    .fetch_all(pool)
    .await?)
}

/// A film in the library. `origin` has its file, or this server does.
async fn title(
    pool: &PgPool,
    tmdb: i64,
    path: &str,
    origin: Option<Uuid>,
) -> Result<(Uuid, Uuid)> {
    let film = Uuid::now_v7();
    let file = add_file(pool, film, path, origin).await?;
    sqlx::query(
        "INSERT INTO ferrex.movie_references
             (id, library_id, file_id, tmdb_id, title, batch_id)
         VALUES ($1, $2, $3, $4, 'Heat', 1)",
    )
    .bind(film)
    .bind(FILMS)
    .bind(file)
    .bind(tmdb)
    .execute(pool)
    .await?;
    Ok((film, file))
}

async fn add_file(
    pool: &PgPool,
    film: Uuid,
    path: &str,
    origin: Option<Uuid>,
) -> Result<Uuid> {
    let file = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO ferrex.media_files
             (id, library_id, media_id, media_type, file_path, filename,
              file_size, origin_id)
         VALUES ($1, $2, $3, 'movie', $4, 'Heat.mkv', 100, $5)",
    )
    .bind(file)
    .bind(FILMS)
    .bind(film)
    .bind(path)
    .bind(origin)
    .execute(pool)
    .await?;
    Ok(file)
}

async fn plays(pool: &PgPool, film: Uuid) -> Result<(Uuid, bool)> {
    Ok(sqlx::query_as(
        "SELECT file.id, file.is_available
         FROM ferrex.movie_references film
         JOIN ferrex.media_files file ON file.id = film.file_id
         WHERE film.id = $1",
    )
    .bind(film)
    .fetch_one(pool)
    .await?)
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_catalogue_is_kept_as_the_origin_has_it(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    let first = [
        film("1", "EN - Heat (1995) [4K]", &["crime"]),
        film("2", "Ronin (1998)", &["crime"]),
        // Once for every section it is in.
        film("2", "Ronin (1998)", &["cars"]),
        film("3", "", &["crime"]),
    ];
    let kept = offers::keep(&pool, origin, Which::Films, &first).await?;
    assert_eq!(
        kept,
        Kept {
            added: 2,
            changed: 0
        }
    );
    let again = offers::keep(&pool, origin, Which::Films, &first).await?;
    assert_eq!(again, Kept::default(), "nothing is written for nothing");
    let read: (String, i16, String, i32, Vec<String>) = sqlx::query_as(
        "SELECT title, year, language, height, sections
         FROM ferrex.origin_offers WHERE key = '1'",
    )
    .fetch_one(&pool)
    .await?;
    let expected = ("Heat", 1995, "en", 2160, vec!["crime".to_owned()]);
    assert_eq!(
        read,
        (
            expected.0.into(),
            expected.1,
            expected.2.into(),
            expected.3,
            expected.4
        )
    );
    let sections: Vec<String> = sqlx::query_scalar(
        "SELECT unnest(sections) FROM ferrex.origin_offers WHERE key = '2'",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(sections, ["crime", "cars"]);

    // Somebody has found out who it is. Other tags leave that alone.
    sqlx::query(
        "UPDATE ferrex.origin_offers SET matched = 'found', tmdb_id = 949,
             release = '{\"duration_ms\": 10200000}' WHERE key = '1'",
    )
    .execute(&pool)
    .await?;
    let who = async || -> Result<(String, Option<i64>, bool)> {
        Ok(sqlx::query_as(
            "SELECT matched, tmdb_id, release ? 'duration_ms'
             FROM ferrex.origin_offers WHERE key = '1'",
        )
        .fetch_one(&pool)
        .await?)
    };
    let tags = [film("1", "EN - Heat (1995) [HDR]", &["crime"])];
    let kept = offers::keep(&pool, origin, Which::Films, &tags).await?;
    assert_eq!(
        kept,
        Kept {
            added: 0,
            changed: 1
        }
    );
    assert_eq!(who().await?, ("found".into(), Some(949), true));
    // Another title under the same key can be another film.
    let other = [film("1", "Collateral (2004)", &["crime"])];
    offers::keep(&pool, origin, Which::Films, &other).await?;
    let (matched, tmdb, _) = who().await?;
    assert_eq!((matched.as_str(), tmdb), ("renamed", None));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_short_list_does_not_empty_a_catalogue(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    let all: Vec<Offer> = (0..60)
        .map(|n| film(&format!("{n:02}"), &format!("Film {n} (1995)"), &[]))
        .collect();
    offers::keep(&pool, origin, Which::Films, &all).await?;

    let few = keys(&["00", "01"]);
    let done = offers::withdraw(&pool, origin, Which::Films, &few, false);
    assert_eq!(done.await?, Withdrawn::HeldBack(58));
    assert_eq!(listed(&pool, origin).await?.len(), 60);

    // Ten titles less are an ordinary day.
    let most: Vec<String> = (10..60).map(|n| format!("{n:02}")).collect();
    let most = most.into_iter().collect();
    let done = offers::withdraw(&pool, origin, Which::Films, &most, false);
    assert_eq!(done.await?, Withdrawn::Gone(10));
    let done = offers::withdraw(&pool, origin, Which::Films, &few, true);
    assert_eq!(done.await?, Withdrawn::Gone(50));
    assert!(listed(&pool, origin).await?.is_empty());

    let kept = offers::keep(&pool, origin, Which::Films, &all[..1]).await?;
    assert_eq!(
        kept,
        Kept {
            added: 0,
            changed: 1
        },
        "it has come back"
    );
    assert_eq!(listed(&pool, origin).await?, ["00"]);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn rules_take_what_they_say_and_no_more(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    let mut adult = film("5", "EN - Late (1995) [4K]", &["crime"]);
    adult.adult = true;
    let mut known = film("6", "EN - Ronin (1998) [4K]", &["cars"]);
    known.claims.tmdb = Some(8195);
    let all = [
        film("1", "EN - Heat (1995) [4K]", &["crime"]),
        film("2", "FR - Heat (1995) [4K]", &["crime"]),
        film("3", "EN - Thief (1981) [HD]", &["crime"]),
        film("4", "Collateral (2004)", &["crime"]),
        adult,
        known,
    ];
    offers::keep(&pool, origin, Which::Films, &all).await?;
    title(&pool, 8195, "/fixture/library/a/ronin.mkv", None).await?;

    let taken = async || -> Result<Vec<String>> {
        let all =
            rules::taken(&pool, origin, Which::Films, false, None, 100).await?;
        let ids: Vec<Uuid> = all.iter().map(|one| one.offer).collect();
        assert!(all.iter().all(|one| one.library == LibraryId(FILMS)));
        Ok(sqlx::query_scalar(
            "SELECT key FROM ferrex.origin_offers WHERE id = ANY($1)
             ORDER BY key",
        )
        .bind(ids)
        .fetch_all(&pool)
        .await?)
    };
    assert!(taken().await?.is_empty(), "nothing without a rule");

    let rule = Rule {
        series: false,
        library: LibraryId(FILMS),
        sections: Some(vec!["crime".into()]),
        languages: Some(vec!["en".into()]),
        min_height: Some(1080),
        adult: false,
        unsure: false,
    };
    let mut connection = pool.acquire().await?;
    let put = async |connection: &mut _, rules: &[Rule]| {
        rules::replace(connection, origin, rules).await
    };
    put(&mut connection, std::slice::from_ref(&rule)).await?;
    assert_eq!(
        rules::all(&pool, origin).await?,
        std::slice::from_ref(&rule)
    );
    assert_eq!(taken().await?, ["1"]);
    let preview = rules::preview(&mut connection, origin).await?;
    assert_eq!((preview.taken, preview.untold), (1, 1));

    let unsure = Rule {
        unsure: true,
        ..rule.clone()
    };
    put(&mut connection, &[unsure]).await?;
    assert_eq!(taken().await?, ["1", "4"]);

    let everything = Rule {
        sections: None,
        languages: None,
        min_height: None,
        ..rule.clone()
    };
    put(&mut connection, &[everything]).await?;
    assert_eq!(taken().await?, ["1", "2", "3", "4", "6"]);
    let preview = rules::preview(&mut connection, origin).await?;
    assert_eq!((preview.taken, preview.here), (5, 1));

    // The word of an administrator counts more, in both directions.
    let id = async |key: &str| -> Result<Uuid> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM ferrex.origin_offers WHERE key = $1",
        )
        .bind(key)
        .fetch_one(&pool)
        .await?)
    };
    put(&mut connection, std::slice::from_ref(&rule)).await?;
    let heat = id("1").await?;
    let french = id("2").await?;
    assert!(rules::decide(&mut connection, origin, heat, Some(false)).await?);
    assert!(rules::decide(&mut connection, origin, french, Some(true)).await?);
    assert_eq!(taken().await?, ["2"]);
    rules::decide(&mut connection, origin, heat, None).await?;
    assert_eq!(taken().await?, ["1", "2"]);

    // Films do not go into a library of series.
    let wrong = Rule {
        library: LibraryId(SERIES),
        ..rule
    };
    assert!(put(&mut connection, &[wrong]).await.is_err());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn local_sweeps_leave_what_an_origin_has(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    let (film, own) =
        title(&pool, 949, "/fixture/library/old/heat.mkv", None).await?;
    let remote = add_file(&pool, film, "ferrex-source:/one.mkv", Some(origin));
    let remote = remote.await?;
    let (elsewhere, only) =
        title(&pool, 8195, "ferrex-source:/two.mkv", Some(origin)).await?;

    let waiting = MediaInspections::new(pool.clone()).waiting(100).await?;
    let waiting: Vec<Uuid> =
        waiting.iter().map(|one| one.media_file_id).collect();
    assert_eq!(waiting, [own], "nobody looks into a remote file by itself");
    // Nor for its opening and its credits, however often it changes.
    sqlx::query("UPDATE ferrex.media_files SET file_size = file_size + 1")
        .execute(&pool)
        .await?;
    let looked_for: Vec<Uuid> =
        sqlx::query_scalar("SELECT file_id FROM ferrex.playback_marker_jobs")
            .fetch_all(&pool)
            .await?;
    assert_eq!(looked_for, [own]);
    let counted: Vec<Uuid> = sqlx::query_scalar(
        "SELECT file_id FROM ferrex.playback_marker_sources",
    )
    .fetch_all(&pool)
    .await?;
    assert!(!counted.contains(&remote) && !counted.contains(&only));

    // Its folder is no longer one of the library.
    let media = PostgresMediaRepository::new(pool.clone());
    let roots = [ROOT.to_owned()];
    let missed = media.miss_outside(LibraryId(FILMS), &roots, &roots).await?;
    assert_eq!(missed, 1);
    let missing: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM ferrex.media_files WHERE missing_since IS NOT NULL",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(missing, [own]);
    assert_eq!(plays(&pool, elsewhere).await?, (only, true));
    assert_eq!(plays(&pool, film).await?, (own, true));
    assert_ne!(own, remote);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn disconnecting_keeps_titles_and_history(pool: PgPool) -> Result<()> {
    let id = origin(&pool, "Provider").await?;
    offers::keep(&pool, id, Which::Films, &[film("1", "Heat (1995)", &[])])
        .await?;
    let sections = [Section {
        key: "crime".into(),
        of: SectionOf::Films,
        name: "Crime".into(),
    }];
    offers::keep_sections(&pool, id, &sections).await?;
    let (only, _) =
        title(&pool, 949, "ferrex-source:/one.mkv", Some(id)).await?;
    // This one is on this server as well, and went by the remote file.
    let (both, _) =
        title(&pool, 8195, "ferrex-source:/two.mkv", Some(id)).await?;
    let own = add_file(&pool, both, "/fixture/library/a/ronin.mkv", None);
    let own = own.await?;
    let viewer = Uuid::now_v7();
    sqlx::query("INSERT INTO ferrex.users (id, username, display_name) VALUES ($1, 'ann', 'Ann')")
        .bind(viewer)
        .execute(&pool)
        .await?;
    sqlx::query(
        "INSERT INTO ferrex.user_watch_progress
             (user_id, media_uuid, media_type, position, duration,
              last_watched, updated_at)
         VALUES ($1, $2, 0, 600, 10200, 1, 1)",
    )
    .bind(viewer)
    .bind(only)
    .execute(&pool)
    .await?;

    let mut connection = pool.acquire().await?;
    let name = origins::remove(&mut connection, id).await?;
    assert_eq!(name.as_deref(), Some("Provider"));
    assert!(origins::find(&pool, id).await?.is_none());
    assert!(origins::login(&pool, id).await?.is_none());
    assert_eq!(origins::left_behind(&pool).await?, [id]);
    assert_eq!(origins::clear(&pool, id).await?, 2);
    assert!(origins::left_behind(&pool).await?.is_empty());

    let (_, available) = plays(&pool, only).await?;
    assert!(!available, "nobody has it any more");
    assert_eq!(plays(&pool, both).await?, (own, true));
    let position: f32 = sqlx::query_scalar(
        "SELECT position FROM ferrex.user_watch_progress
         WHERE user_id = $1 AND media_uuid = $2",
    )
    .bind(viewer)
    .bind(only)
    .fetch_one(&pool)
    .await?;
    assert_eq!(position, 600.0);
    // The name is free again.
    origin(&pool, "provider").await?;
    assert_eq!(origins::all(&pool).await?.len(), 1);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_origin_is_as_well_as_its_last_answer(pool: PgPool) -> Result<()> {
    let id = origin(&pool, "Provider").await?;
    origins::failed(&pool, id, &SourceError::Unreachable).await?;
    let one = origins::find(&pool, id).await?.unwrap();
    let (code, since) = one.trouble.unwrap();
    assert_eq!(code, "source-offline");
    origins::failed(&pool, id, &SourceError::Unreachable).await?;
    let one = origins::find(&pool, id).await?.unwrap();
    assert_eq!(one.trouble, Some((code, since)), "since the first time");

    let account = Account {
        streams: Some(4),
        ..Account::default()
    };
    origins::answered(&pool, id, &account).await?;
    let one = origins::find(&pool, id).await?.unwrap();
    assert_eq!((one.trouble, one.allowed_streams), (None, Some(4)));

    let wanted = Wanted {
        name: "Provider",
        address: "http://tv.example.org/",
        home: false,
        login: None,
        stream_limit: Some(2),
    };
    let mut connection = pool.acquire().await?;
    assert!(origins::change(&mut connection, id, &wanted).await?);
    let now = origins::find(&pool, id).await?.unwrap();
    assert_eq!(now.streams(), Some(2), "the smaller of both");
    assert_eq!(now.revision, one.revision, "what runs goes on");
    assert!(now.has_login, "the login stays without a new one");
    let moved = Wanted {
        address: "http://other.example.org/",
        ..wanted
    };
    origins::change(&mut connection, id, &moved).await?;
    let now = origins::find(&pool, id).await?.unwrap();
    assert!(now.revision > one.revision);

    // Two with one name would leave everybody guessing.
    let second = origin(&pool, " PROVIDER").await;
    assert!(second.unwrap_err().to_string().contains("this name"));
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn no_address_gets_into_a_path(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    let film = Uuid::now_v7();
    for (path, origin) in [
        ("http://tv.example.org/movie/ann/secret/1.mkv", Some(origin)),
        ("/fixture/library/a/heat.mkv", Some(origin)),
        ("ferrex-source:/one.mkv", None),
    ] {
        assert!(add_file(&pool, film, path, origin).await.is_err(), "{path}");
    }
    Ok(())
}

/// A provider with as many titles as the largest ones claim to have.
#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
#[ignore = "measures"]
async fn a_catalogue_of_100000_films(pool: PgPool) -> Result<()> {
    const ALL: usize = 100_000;
    let origin = origin(&pool, "Provider").await?;
    let languages = ["EN", "FR", "DE", "ES"];
    let pictures = ["4K", "FHD", "HD", "SD"];
    let all: Vec<Offer> = (0..ALL)
        .map(|n| {
            let (language, picture) = (languages[n % 4], pictures[n / 4 % 4]);
            let year = 1950 + n % 75;
            let name =
                format!("{language} - Film number {n} ({year}) [{picture}]");
            film(&n.to_string(), &name, &[&(n % 40).to_string()])
        })
        .collect();
    let mut began = std::time::Instant::now();
    let mut say = |what: &str| {
        eprintln!("{what}: {} ms", began.elapsed().as_millis());
        began = std::time::Instant::now();
    };
    for some in all.chunks(1_000) {
        offers::keep(&pool, origin, Which::Films, some).await?;
    }
    say("the first look");
    for some in all.chunks(1_000) {
        offers::keep(&pool, origin, Which::Films, some).await?;
    }
    say("another look, with nothing new");
    let still: HashSet<String> =
        all.iter().skip(500).map(|one| one.key.clone()).collect();
    let gone = offers::withdraw(&pool, origin, Which::Films, &still, false);
    assert_eq!(gone.await?, Withdrawn::Gone(500));
    say("500 titles less");
    offers::totals(&pool, origin).await?;
    say("counting");
    let rule = Rule {
        series: false,
        library: LibraryId(FILMS),
        sections: Some((0..20).map(|n| n.to_string()).collect()),
        languages: Some(vec!["en".into(), "fr".into()]),
        min_height: Some(1080),
        adult: false,
        unsure: false,
    };
    let rules = [rule];
    let mut connection = pool.acquire().await?;
    rules::replace(&mut connection, origin, &rules).await?;
    let preview = rules::preview(&mut connection, origin).await?;
    say("what a rule would take");
    eprintln!("{preview:?}");
    let some = rules::taken(&pool, origin, Which::Films, false, None, 100);
    assert_eq!(some.await?.len(), 100);
    say("the next 100 titles to take in");
    let mut asked = offers::Asked::default();
    offers::page(&pool, origin, &asked).await?;
    say("the first page");
    asked.words = Some("number 777");
    offers::page(&pool, origin, &asked).await?;
    say("a page of a search");
    Ok(())
}
