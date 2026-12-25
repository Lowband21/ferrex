#![cfg(all(feature = "database", feature = "scan-runtime"))]
//! Decisions about films and series, as PostgreSQL keeps them.
use chrono::{DateTime, Utc};
use ferrex_core::{
    database::repositories::{
        match_decisions::MatchDecisions,
        match_hints::{MatchHints, TitleIds},
        match_verdicts::{ChosenTitle, MatchVerdicts, Verdict},
        media_problems::MediaProblems,
    },
    domain::scan::{
        actors::provider::{
            choice::How,
            decision::{Candidate, Decision, Grade, MatchLog, Reason},
            evidence::{Said, Source, Subject, Told},
        },
        orchestration::problem::MediaProblemLog,
    },
    types::LibraryId,
};
use sqlx::PgPool;
use std::path::Path;
use uuid::Uuid;

const FILE: &str = "/synthetic/films/The Fall/film.mkv";

async fn library(pool: &PgPool) -> LibraryId {
    let id = LibraryId::new();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/synthetic/films'])")
        .bind(id.to_uuid())
        .bind(format!("decisions-{id}"))
        .execute(pool)
        .await
        .unwrap();
    id
}

/// A film in the library with this file.
async fn film(pool: &PgPool, library: LibraryId, path: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,uuidv7(),'movie',$2,'film.mkv',1) RETURNING id",
    )
    .bind(library.to_uuid())
    .bind(path)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn tie(library: LibraryId) -> Decision {
    let from = Source::Folder;
    let candidate = |tmdb_id, year| Candidate {
        tmdb_id,
        title: "The Fall".into(),
        year: Some(year),
        ..Candidate::default()
    };
    Decision {
        library_id: library,
        subject: Subject::Film,
        path: FILE.into(),
        media_id: None,
        said: Said {
            title: Some(Told {
                value: "The Fall".into(),
                from,
            }),
            ..Said::default()
        },
        candidates: vec![candidate(14784, 2006), candidate(621191, 2019)],
        chosen: None,
        how: How::Tie,
        grade: Grade::Unmatched,
        reasons: vec![Reason::SeveralFit],
        measured: false,
        compared: false,
    }
}

fn settled(library: LibraryId) -> Decision {
    Decision {
        media_id: Some(Uuid::now_v7()),
        chosen: Some(14784),
        how: How::Id,
        grade: Grade::Sure,
        reasons: Vec::new(),
        ..tie(library)
    }
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_new_decision_takes_the_place_of_the_last_one(pool: PgPool) {
    let library = library(&pool).await;
    let matches = MatchDecisions::new(pool.clone());
    let first = tie(library);
    matches.keep(&first).await.unwrap();
    let kept = matches.about(library, FILE).await.unwrap().unwrap();
    assert_eq!(kept.decision, first);
    let since = waits_since(&pool).await.unwrap();

    // Another scan finds the same, and that is nothing new.
    matches.keep(&first).await.unwrap();
    let again = matches.about(library, FILE).await.unwrap().unwrap();
    assert!(again.decided_at > kept.decided_at);
    assert_eq!(waits_since(&pool).await, Some(since));

    let second = settled(library);
    matches.keep(&second).await.unwrap();
    let again = matches.about(library, FILE).await.unwrap().unwrap();
    assert_eq!((again.id, again.decision), (kept.id, second));
    assert!(again.decided_at > kept.decided_at);
    assert_eq!(waits_since(&pool).await, None);
}

/// Since when somebody should look at the only decision there is.
async fn waits_since(pool: &PgPool) -> Option<DateTime<Utc>> {
    sqlx::query_scalar("SELECT waits_since FROM match_decisions")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_decision_follows_its_file_and_goes_with_it(pool: PgPool) {
    let library = library(&pool).await;
    let matches = MatchDecisions::new(pool.clone());
    let file = film(&pool, library, FILE).await;
    matches.keep(&settled(library)).await.unwrap();

    let moved = "/synthetic/films/The Fall (2006)/film.mkv";
    sqlx::query("UPDATE media_files SET file_path=$1")
        .bind(moved)
        .execute(&pool)
        .await
        .unwrap();
    let there = Decision {
        path: moved.into(),
        ..settled(library)
    };
    matches.keep(&there).await.unwrap();
    let unknown = Decision {
        path: "/synthetic/films/Extras/disc 3.mkv".into(),
        ..tie(library)
    };
    matches.keep(&unknown).await.unwrap();
    let rows: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT path, file_id FROM match_decisions ORDER BY decided_at",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [(moved.to_owned(), Some(file)), (unknown.path.clone(), None),]
    );

    // A scan finds the folders gone. The library remembers the film for a
    // while, in case that its disk comes back.
    let folders = [
        "/synthetic/films/The Fall (2006)",
        "/synthetic/films/Extras",
    ];
    MediaProblems::new(pool.clone())
        .forget_paths(library, folders.map(String::from).to_vec())
        .await
        .unwrap();
    let gone = matches.about(library, &unknown.path).await.unwrap();
    assert_eq!(gone, None);
    assert!(matches.about(library, moved).await.unwrap().is_some());
    sqlx::query("DELETE FROM media_files")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(matches.about(library, moved).await.unwrap(), None);
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_choice_is_recalled_in_the_folder_of_a_single_film(pool: PgPool) {
    let library = library(&pool).await;
    let films = Path::new("/synthetic/films");
    let verdicts = MatchVerdicts::new(pool.clone());
    for (file, tmdb_id) in [
        ("The Fall/first.mkv", 621191),
        ("The Fall/last.mkv", 14784),
        ("Dune.mkv", 841),
    ] {
        let title = ChosenTitle {
            tmdb_id,
            name: String::new(),
            year: None,
        };
        let path = films.join(file).display().to_string();
        let (subject, choose) = (Subject::Film, Verdict::Choose);
        verdicts
            .choose(library, subject, &path, choose, &title, None::<Uuid>)
            .await
            .unwrap();
    }
    let program = MatchHints::new(pool.clone(), "film-finder");
    for place in ["The Fall", "Rocky.mkv"] {
        let ids = TitleIds {
            tmdb: Some(1366),
            ..TitleIds::default()
        };
        program.hint(&films.join(place), &ids).await.unwrap();
    }
    let matches = MatchDecisions::new(pool);
    for (file, earlier) in [
        ("The Fall/new.mkv", Some(14784)),
        // It only lies beside another film.
        ("Rocky.mkv", None),
        ("Dune/new.mkv", None),
    ] {
        let path = films.join(file).display().to_string();
        let found = matches.chosen_beside(library, &path).await.unwrap();
        assert_eq!(found, earlier, "{file}");
    }
}
