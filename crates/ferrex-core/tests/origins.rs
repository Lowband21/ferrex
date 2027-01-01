//! Origins, what they list, and files that only they have.

use anyhow::Result;
use chrono::{TimeDelta, Utc};
use ferrex_core::database::repositories::{
    media::PostgresMediaRepository,
    media_inspections::MediaInspections,
    origins::{
        self, Kind, Wanted,
        catalogue::{self, Asked, Only, Side, Stage, Standing},
        doubts,
        offers::{self, Kept, Which, Withdrawn},
        overview,
        rules::{self, Rule, Titles},
        taken, titles, viewers,
    },
    playbacks::Viewer,
    viewings::{Seen, Viewings},
};
use ferrex_core::domain::scan::{
    actors::provider::doubt::{Evidence, Why},
    orchestration::missing::MissingMediaRepository,
};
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
        cover: None,
        changed: None,
    }
}

/// An offer by its key.
async fn id(pool: &PgPool, key: &str) -> Result<Uuid> {
    let id = "SELECT id FROM ferrex.origin_offers WHERE key = $1";
    Ok(sqlx::query_scalar(id).bind(key).fetch_one(pool).await?)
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

/// A film of the library that plays from an offer.
async fn taken_in(pool: &PgPool, tmdb: i64, key: &str) -> Result<(Uuid, Uuid)> {
    let offer = id(pool, key).await?;
    let path = format!("ferrex-source:/{key}/Heat [{offer}].mkv");
    title(pool, tmdb, &path, None).await
}

async fn account(pool: &PgPool, name: &str) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO ferrex.users (id, username, display_name)
         VALUES ($1, lower($2), $2)",
    )
    .bind(id)
    .bind(name)
    .execute(pool)
    .await?;
    Ok(id)
}

/// What the rules of the tests below ask for.
fn crime() -> Rule {
    Rule {
        series: false,
        library: LibraryId(FILMS),
        sections: Some(vec!["crime".into()]),
        languages: Some(vec!["en".into()]),
        min_height: Some(1080),
        adult: false,
        unsure: false,
    }
}

/// A film for everything that can keep one out of the library, two that come
/// in, and one that nobody can be sure about.
async fn some_of_each(pool: &PgPool, origin: Uuid) -> Result<()> {
    let mut adult = film("late", "EN - Late (1995) [4K]", &["crime"]);
    adult.adult = true;
    let mut heat = film("heat", "EN - Heat (1995) [4K]", &["crime", "new"]);
    heat.cover = Some("https://image.tmdb.org/t/p/w600/heat.jpg".into());
    let all = [
        heat,
        film("ronin", "EN - Ronin (1998) [4K]", &["crime"]),
        film("fall", "EN - The Fall [4K]", &["crime"]),
        film("thief", "EN - Thief (1981) [4K]", &["crime"]),
        film("french", "FR - Heat (1995) [4K]", &["crime"]),
        film("small", "EN - Drive (2011) [HD]", &["crime"]),
        film("silent", "Collateral (2004) [4K]", &["crime"]),
        film("blind", "EN - Sicario (2015)", &["crime"]),
        film("cars", "EN - Rush (2013) [4K]", &["cars"]),
        adult,
    ];
    offers::keep(pool, origin, Which::Films, &all).await?;
    let sections = [("crime", "Crime"), ("cars", "Cars"), ("new", "New")];
    let sections = sections.map(|(key, name)| Section {
        key: key.into(),
        of: SectionOf::Films,
        name: name.into(),
    });
    offers::keep_sections(pool, origin, &sections).await?;
    sqlx::query(
        "UPDATE ferrex.origin_offers SET matched = 'doubtful'
         WHERE key = 'fall'",
    )
    .execute(pool)
    .await?;
    let thief = id(pool, "thief").await?;
    let mut connection = pool.acquire().await?;
    rules::decide(&mut connection, origin, &[thief], Some(false)).await?;
    Ok(())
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
            rules::taken(&pool, origin, Which::Films, Titles::All, None, 100)
                .await?;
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

    // The first one that takes a title decides, so they keep their order.
    let many = (1..=40).map(|size| Rule {
        min_height: Some(2160 - size),
        ..rule.clone()
    });
    let many: Vec<Rule> = many.collect();
    put(&mut connection, &many).await?;
    assert_eq!(rules::all(&pool, origin).await?, many);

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
    let everything = rules::all(&pool, origin).await?;
    let effect = catalogue::effect(&pool, origin, &everything).await?;
    assert_eq!((effect.films.wanted(), effect.own), (5, 1));

    // The word of an administrator counts more, in both directions.
    put(&mut connection, std::slice::from_ref(&rule)).await?;
    let [heat, french] = [id(&pool, "1").await?, id(&pool, "2").await?];
    let mut decide = async |offers: &[Uuid], take| {
        rules::decide(&mut connection, origin, offers, take).await
    };
    assert_eq!(decide(&[heat], Some(false)).await?, 1);
    assert_eq!(decide(&[french, Uuid::nil()], Some(true)).await?, 1);
    assert_eq!(taken().await?, ["2"]);
    assert_eq!(decide(&[heat, french], None).await?, 2);
    assert_eq!(taken().await?, ["1"]);

    // Films do not go into a library of series.
    let wrong = Rule {
        library: LibraryId(SERIES),
        ..rule
    };
    assert!(
        rules::check(&pool, std::slice::from_ref(&wrong))
            .await
            .is_err()
    );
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

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn every_title_says_where_it_stands(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    some_of_each(&pool, origin).await?;
    taken_in(&pool, 949, "heat").await?;
    let rules = [crime()];
    let find = async |key: &str, rules: &[Rule]| -> Result<_> {
        let offer = id(&pool, key).await?;
        let one = catalogue::find(&pool, origin, rules, offer).await?;
        Ok(one.expect("it is listed"))
    };
    let heat = find("heat", &rules).await?;
    assert_eq!(heat.standing, Standing::In(LibraryId(FILMS)));
    assert_eq!(
        (heat.rule, heat.take, heat.year),
        (Some(0), None, Some(1995))
    );
    let cover = heat.cover.as_deref();
    assert_eq!(cover, Some("https://image.tmdb.org/t/p/w600/heat.jpg"));
    for (key, standing) in [
        ("ronin", Standing::Soon),
        ("fall", Standing::Unclear),
        ("thief", Standing::LeftOut),
        ("french", Standing::Out(Stage::Language)),
        ("small", Standing::Out(Stage::Small)),
        ("silent", Standing::Out(Stage::NoLanguage)),
        ("blind", Standing::Out(Stage::NoPicture)),
        ("cars", Standing::Out(Stage::Section)),
        ("late", Standing::Out(Stage::Adult)),
    ] {
        assert_eq!(find(key, &rules).await?.standing, standing, "{key}");
    }
    // What gets a title furthest is what somebody would have to change.
    let cars = Rule {
        sections: Some(vec!["cars".into()]),
        min_height: Some(2160),
        ..crime()
    };
    let both = [cars, crime()];
    let small = find("small", &both).await?.standing;
    assert_eq!(small, Standing::Out(Stage::Small));
    assert_eq!(find("ronin", &both).await?.rule, Some(1));
    let nothing = find("ronin", &[]).await?.standing;
    assert_eq!(nothing, Standing::Out(Stage::NoRule));

    // A page is the same for all of them, by title or by age.
    let asked = Asked::default();
    let all = catalogue::page(&pool, origin, &rules, &asked).await?;
    let names: Vec<_> = all.iter().map(|one| one.title.as_str()).collect();
    assert_eq!(
        names,
        [
            "Collateral",
            "Drive",
            "Heat",
            "Heat",
            "Late",
            "Ronin",
            "Rush",
            "Sicario",
            "The Fall",
            "Thief"
        ]
    );
    assert_eq!(all.iter().find(|one| one.id == heat.id), Some(&heat));
    for newest in [false, true] {
        let page = async |after| {
            let asked = Asked {
                newest,
                after,
                ..Asked::default()
            };
            catalogue::page(&pool, origin, &rules, &asked).await
        };
        let whole = page(None).await?;
        let at = whole.iter().position(|one| one.id == heat.id).unwrap();
        let rest = page(Some(heat.id)).await?;
        assert_eq!(rest, whole[at + 1..], "newest: {newest}");
    }
    // A search takes every letter as it is.
    for (words, many) in [("hea", 2), (" THE fall ", 1), ("%", 0), ("_", 0)] {
        let asked = Asked {
            words: Some(words),
            ..Asked::default()
        };
        let found = catalogue::page(&pool, origin, &rules, &asked).await?;
        assert_eq!(found.len(), many, "{words}");
        let numbers = catalogue::numbers(&pool, origin, &rules, &asked);
        assert_eq!(numbers.await?.all, many as i64, "{words}");
        let ids = catalogue::ids(&pool, origin, &rules, &asked).await?;
        assert_eq!(ids.len(), many, "{words}");
    }

    // Those that one thing keeps out are a question of their own.
    for (why, name) in [
        (Stage::Section, Some("Rush")),
        (Stage::Language, Some("Heat")),
        (Stage::Small, Some("Drive")),
        (Stage::NoLanguage, Some("Collateral")),
        (Stage::NoRule, None),
    ] {
        let asked = Asked {
            why: Some(why),
            ..Asked::default()
        };
        let page = catalogue::page(&pool, origin, &rules, &asked).await?;
        let names: Vec<_> = page.iter().map(|one| &*one.title).collect();
        assert_eq!(names, Vec::from_iter(name), "{why:?}");
        let ids = catalogue::ids(&pool, origin, &rules, &asked).await?;
        assert_eq!(ids, Vec::from_iter(page.iter().map(|one| one.id)));
    }
    let asked = Asked {
        why: Some(Stage::NoRule),
        ..Asked::default()
    };
    let none = catalogue::page(&pool, origin, &[], &asked).await?;
    assert_eq!(none.len(), 9, "all but the one that somebody has left out");

    let asked = Asked::default();
    let numbers = catalogue::numbers(&pool, origin, &rules, &asked).await?;
    assert_eq!((numbers.all, numbers.taken, numbers.soon), (10, 1, 1));
    assert_eq!((numbers.unclear, numbers.decided), (1, 1));
    let both = catalogue::numbers_of_all(&pool, origin, &rules).await?;
    assert_eq!(both, [numbers, catalogue::Numbers::default()]);
    let sections = catalogue::sections(&pool, origin, &rules).await?;
    let sections: Vec<_> = sections
        .iter()
        .map(|one| {
            (
                one.section.name.as_str(),
                one.titles,
                one.taken,
                one.soon,
                one.unclear,
            )
        })
        .collect();
    assert_eq!(
        sections,
        [
            ("Crime", 9, 1, 1, 1),
            ("Cars", 1, 0, 0, 0),
            ("New", 1, 1, 0, 0)
        ]
    );
    let totals = catalogue::totals(&pool, origin, &rules).await?;
    assert_eq!((totals.films, totals.films_taken), (10, 1));
    assert_eq!((totals.films_unclear, totals.series_unclear), (1, 0));
    let languages = catalogue::languages(&pool, origin).await?;
    let languages: Vec<_> = languages
        .iter()
        .map(|one| (one.code.as_str(), one.titles))
        .collect();
    assert_eq!(languages, [("en", 8), ("fr", 1)]);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn rules_show_what_they_would_do(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    some_of_each(&pool, origin).await?;
    taken_in(&pool, 949, "heat").await?;
    // The server has this one itself.
    title(&pool, 8195, "/fixture/library/a/ronin.mkv", None).await?;
    sqlx::query(
        "UPDATE ferrex.origin_offers SET tmdb_claim = 8195 WHERE key = 'ronin'",
    )
    .execute(&pool)
    .await?;
    let draft = [
        Rule {
            languages: Some(vec!["en".into(), "fr".into()]),
            ..crime()
        },
        Rule {
            sections: Some(vec!["cars".into(), "crime".into()]),
            ..crime()
        },
    ];
    let effect = catalogue::effect(&pool, origin, &draft).await?;
    assert_eq!(
        effect.films,
        Side {
            comes: 3,
            leaves: 0,
            stays: 1,
            unclear: 1,
            picked: 0,
            left_out: 1,
            out: vec![
                (Stage::Adult, 1),
                (Stage::Small, 1),
                (Stage::NoLanguage, 1),
                (Stage::NoPicture, 1),
            ],
        }
    );
    assert_eq!(effect.series, Side::default());
    assert_eq!(
        (effect.rules.as_slice(), effect.own),
        ([3, 1].as_slice(), 1)
    );
    assert!(
        rules::all(&pool, origin).await?.is_empty(),
        "nobody saved them"
    );

    let french = [Rule {
        languages: Some(vec!["fr".into()]),
        ..crime()
    }];
    let effect = catalogue::effect(&pool, origin, &french).await?;
    let films = &effect.films;
    assert_eq!((films.comes, films.leaves, films.stays), (1, 1, 0));
    for (only, name) in [(Only::Comes, "FR"), (Only::Leaves, "EN")] {
        let asked = Asked {
            only: Some(only),
            ..Asked::default()
        };
        let page = catalogue::page(&pool, origin, &french, &asked).await?;
        let [one] = page.as_slice() else {
            panic!("{only:?}: {page:?}")
        };
        assert!(one.name.starts_with(name), "{only:?}: {one:?}");
    }

    // What somebody has picked stays, whatever the rules say.
    let heat = id(&pool, "heat").await?;
    let mut connection = pool.acquire().await?;
    rules::decide(&mut connection, origin, &[heat], Some(true)).await?;
    let effect = catalogue::effect(&pool, origin, &french).await?;
    let films = &effect.films;
    assert_eq!((films.leaves, films.stays, films.picked), (0, 1, 1));
    assert_eq!(effect.rules, [1], "a picked one counts for no rule");
    // Without a rule nobody knows where it would go.
    let effect = catalogue::effect(&pool, origin, &[]).await?;
    assert_eq!((effect.films.leaves, effect.films.wanted()), (1, 0));

    // How far a title gets is what decides whether a rule takes it.
    let ways = |rule: Rule| {
        let bare = Rule {
            sections: None,
            languages: None,
            min_height: None,
            ..rule.clone()
        };
        let unsure = Rule {
            unsure: true,
            ..rule.clone()
        };
        let adult = Rule {
            adult: true,
            ..rule.clone()
        };
        [rule, bare, unsure, adult]
    };
    rules::replace(&mut connection, origin, &ways(crime())).await?;
    let differ: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ferrex.origin_offers offer
         JOIN ferrex.origin_rules rule ON rule.origin_id = offer.origin_id
         WHERE (ferrex.origin_rule_stage(rule, offer) = 6)
               IS DISTINCT FROM ferrex.origin_rule_takes(rule, offer)",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(differ, 0);
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn an_overview_says_what_an_origin_brings(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    some_of_each(&pool, origin).await?;
    let (heat, remote) = taken_in(&pool, 949, "heat").await?;
    let (ronin, from_there) = taken_in(&pool, 8195, "ronin").await?;
    let own = add_file(&pool, ronin, "/fixture/library/a/ronin.mkv", None);
    let own = own.await?;
    let [ann, ben] =
        [account(&pool, "Ann").await?, account(&pool, "Ben").await?];

    let newest = overview::newest(&pool, origin, ann, 60).await?;
    let ids: Vec<_> = newest.iter().map(|one| one.id).collect();
    assert_eq!(ids, [Some(ronin), Some(heat)]);
    assert_eq!(newest[1].name, "Heat");
    // What plays from this server alone has no other name.
    let (lonely, _) =
        title(&pool, 1, "/fixture/library/a/lonely.mkv", None).await?;
    let all = [heat, ronin, lonely];
    let names = overview::listed(&pool, origin, &all).await?;
    let name = |id| names.get(&id).map(String::as_str);
    assert_eq!(
        [name(heat), name(ronin), name(lonely)],
        [Some("Heat"), Some("Ronin"), None]
    );
    let hour = TimeDelta::hours(1);
    let came = async |since| overview::came_since(&pool, origin, since).await;
    assert_eq!(came(Utc::now() - hour).await?, 2);
    assert_eq!(came(Utc::now() + hour).await?, 0);

    // Ben watches one of them, and one that plays in the place of the file
    // that his app asks for. What plays from this server does not count.
    let viewings = Viewings::new(pool.clone());
    for (asked, file) in [(remote, remote), (own, from_there), (own, own)] {
        let seen = Seen {
            viewer: Viewer {
                user_id: ben,
                device_session_id: None,
                media_file_id: asked,
            },
            file,
            position: Some(60.0),
            duration: Some(5_400.0),
            plays: "Original".into(),
            converted: false,
            why: None,
            bit_rate: None,
        };
        viewings.record(&seen, 20.0).await?;
        if file == from_there {
            // The next one is another viewing.
            sqlx::query(
                "UPDATE ferrex.playback_history
                 SET ended_at = ended_at - interval '1 hour'",
            )
            .execute(&pool)
            .await?;
        }
    }
    // The last of these days began an hour ago.
    let since = Utc::now() - TimeDelta::days(29) - hour;
    let watched = overview::watched(&pool, origin, ann, since, 30).await?;
    assert_eq!((watched.days.len(), watched.days[29]), (30, 2));
    assert_eq!((watched.people, watched.titles.len()), (1, 2));
    assert!(watched.titles.iter().all(|one| one.times == 1));

    let people = overview::people(&pool, origin, ann).await?;
    let known: Vec<_> = people
        .iter()
        .map(|one| (one.name.as_str(), one.may, one.last_at.is_some()))
        .collect();
    assert_eq!(known, [("Ann", true, false), ("Ben", true, true)]);
    let mut connection = pool.acquire().await?;
    viewers::keep_to(&mut connection, origin, Some(&[ben])).await?;
    let people = overview::people(&pool, origin, ann).await?;
    assert_eq!((people[0].may, people[1].may), (false, true));

    let now = [(ben, remote), (Uuid::nil(), remote)];
    let now = overview::watching(&pool, ann, &now).await?;
    let [one] = now.as_slice() else {
        panic!("{now:?}")
    };
    assert_eq!((one.name.as_str(), one.title.as_str()), ("Ben", "Heat"));

    // Only one of them has to wait for it.
    let waits = overview::waits(&pool, origin, ann, 10).await?;
    assert_eq!((waits.films, waits.series, waits.titles.len()), (1, 0, 1));
    assert_eq!(waits.titles[0].id, Some(heat));

    // Somebody who may not see the library hears about none of it.
    sqlx::query(
        "UPDATE ferrex.account_content_policies SET all_libraries = false
         WHERE account_id = $1",
    )
    .bind(ann)
    .execute(&pool)
    .await?;
    assert!(overview::newest(&pool, origin, ann, 60).await?.is_empty());
    let watched = overview::watched(&pool, origin, ann, since, 30).await?;
    assert_eq!((watched.people, watched.titles.len()), (0, 0));
    let people = overview::people(&pool, origin, ann).await?;
    assert!(people.iter().all(|one| one.last_at.is_none()));
    let now = overview::watching(&pool, ann, &[(ben, remote)]).await?;
    assert!(now.is_empty());
    assert_eq!(overview::waits(&pool, origin, ann, 10).await?.films, 0);
    assert!(titles::read(&pool, ann, false, heat).await?.is_none());
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_title_says_what_plays_it(pool: PgPool) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    some_of_each(&pool, origin).await?;
    let ann = account(&pool, "Ann").await?;
    assert_eq!(titles::numbered(&pool, false, 949).await?, None);
    let (heat, _) = taken_in(&pool, 949, "heat").await?;
    assert_eq!(titles::numbered(&pool, false, 949).await?, Some(heat));
    let here = titles::read(&pool, ann, false, heat).await?.unwrap();
    assert_eq!(
        (here.library, here.name.as_str()),
        (LibraryId(FILMS), "Heat")
    );
    let [one] = here.plays.as_slice() else {
        panic!("{here:?}")
    };
    assert_eq!(one.from, Some((origin, "Provider".to_owned())));
    assert_eq!(
        (one.height, one.languages.as_slice()),
        (Some(2160), ["en".to_owned()].as_slice())
    );

    // The file of this server comes first once the title goes by it.
    let own = add_file(&pool, heat, "/fixture/library/a/heat.mkv", None);
    let own = own.await?;
    sqlx::query("UPDATE ferrex.movie_references SET file_id = $1")
        .bind(own)
        .execute(&pool)
        .await?;
    let here = titles::read(&pool, ann, false, heat).await?.unwrap();
    let from: Vec<_> =
        here.plays.iter().map(|one| one.from.is_some()).collect();
    assert_eq!(from, [false, true]);
    let known = catalogue::known(&pool, &[id(&pool, "heat").await?]).await?;
    assert_eq!((known[0].title, known[0].is_own), (heat, true));
    Ok(())
}

#[sqlx::test(
    migrator = "ferrex_core::MIGRATOR",
    fixtures(path = "../fixtures", scripts("test_libraries"))
)]
async fn a_closer_look_is_kept_until_it_is_another_title(
    pool: PgPool,
) -> Result<()> {
    let origin = origin(&pool, "Provider").await?;
    some_of_each(&pool, origin).await?;
    let rules = [crime()];
    let fall = id(&pool, "fall").await?;
    assert_eq!(doubts::open(&pool, origin, &rules, 60).await?, [fall]);
    let nothing = doubts::open(&pool, origin, &[], 60).await?;
    assert!(nothing.is_empty(), "nobody wants it");

    let offer = taken::offered(&pool, &[fall]).await?.remove(0);
    let evidence = Evidence {
        why: Why::Several,
        namesakes: 2,
        minutes: Some(117),
        ..Evidence::default()
    };
    assert!(doubts::keep(&pool, &offer, &evidence).await?);
    assert!(doubts::open(&pool, origin, &rules, 60).await?.is_empty());
    let find = async || catalogue::find(&pool, origin, &rules, fall).await;
    assert_eq!(find().await?.unwrap().evidence, Some(evidence.clone()));

    // The same list again changes nothing, and another name everything.
    let same = [film("fall", "EN - The Fall [4K]", &["crime"])];
    offers::keep(&pool, origin, Which::Films, &same).await?;
    assert_eq!(find().await?.unwrap().evidence, Some(evidence.clone()));
    let other = [film("fall", "EN - The Falling [4K]", &["crime"])];
    offers::keep(&pool, origin, Which::Films, &other).await?;
    assert_eq!(find().await?.unwrap().evidence, None);
    assert!(!doubts::keep(&pool, &offer, &evidence).await?, "too late");

    offers::keep(&pool, origin, Which::Films, &same).await?;
    sqlx::query(
        "UPDATE ferrex.origin_offers SET matched = 'doubtful'
         WHERE key = 'fall'",
    )
    .execute(&pool)
    .await?;
    assert!(doubts::settle(&pool, &offer, 14784).await?);
    let settled = find().await?.unwrap();
    assert_eq!(settled.tmdb_id, Some(14784));
    assert_eq!(settled.standing, Standing::Soon);
    assert!(
        !doubts::settle(&pool, &offer, 1).await?,
        "somebody knows it"
    );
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
    say("a rule");
    let effect = catalogue::effect(&pool, origin, &rules).await?;
    say("what a rule would do");
    eprintln!("{effect:?}");
    catalogue::totals(&pool, origin, &rules).await?;
    say("counting");
    catalogue::sections(&pool, origin, &rules).await?;
    say("the sections");
    catalogue::languages(&pool, origin).await?;
    say("the languages");
    let some =
        rules::taken(&pool, origin, Which::Films, Titles::All, None, 100);
    assert_eq!(some.await?.len(), 100);
    say("the next 100 titles to take in");
    let mut asked = Asked::default();
    catalogue::page(&pool, origin, &rules, &asked).await?;
    say("the first page");
    catalogue::numbers(&pool, origin, &rules, &asked).await?;
    say("its numbers");
    asked.newest = true;
    let page = catalogue::page(&pool, origin, &rules, &asked).await?;
    say("the first page by age");
    asked.after = page.last().map(|one| one.id);
    catalogue::page(&pool, origin, &rules, &asked).await?;
    say("the second one");
    asked = Asked {
        words: Some("number 777"),
        ..Asked::default()
    };
    catalogue::page(&pool, origin, &rules, &asked).await?;
    say("a page of a search");
    catalogue::find(&pool, origin, &rules, page[0].id).await?;
    say("one title");
    sqlx::query(
        "UPDATE ferrex.origin_offers SET matched = 'doubtful'
         WHERE key::integer % 50 = 0",
    )
    .execute(&pool)
    .await?;
    sqlx::query("ANALYZE ferrex.origin_offers")
        .execute(&pool)
        .await?;
    say("some that nobody is sure about");
    doubts::open(&pool, origin, &rules, 60).await?;
    say("what is unclear");
    catalogue::totals(&pool, origin, &rules).await?;
    say("counting with those");
    for only in [Only::Unclear, Only::Comes, Only::Stays] {
        let asked = Asked {
            only: Some(only),
            ..Asked::default()
        };
        catalogue::page(&pool, origin, &rules, &asked).await?;
        say(&format!("a page of {only:?}"));
    }
    let why = Some(Stage::Language);
    let asked = Asked {
        why,
        ..Asked::default()
    };
    catalogue::page(&pool, origin, &rules, &asked).await?;
    say("a page of another language");
    let all = catalogue::ids(&pool, origin, &rules, &asked).await?;
    eprintln!("{} of them", all.len());
    say("all of them");
    rules::decide(&mut connection, origin, &all, Some(false)).await?;
    say("leaving all of them out");
    Ok(())
}
