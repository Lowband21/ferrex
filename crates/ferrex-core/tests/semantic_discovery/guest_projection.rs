//! Controlled public guest witness; no HTTP requests or model construction.
//! Friends S3E24 / IMDb tt0583657 features Robin Williams as Tomas:
//! https://www.imdb.com/title/tt0583657/characters/nm0000245/
//! https://www.themoviedb.org/tv/1668-friends/season/3/episode/24
//! https://www.themoviedb.org/person/2157-robin-williams
//! These are selected public facts, not complete live TMDB endpoint captures.
//! The positive episode cache ID and credit ID below are explicitly fixture-only;
//! episode identity is the public series/season/episode/IMDb tuple. Empty aggregate
//! casts and synthetic same-name credits are controlled negative test conditions.
use super::*;
use ferrex_core::{
    database::repository_ports::query::QueryRepository,
    query::{
        expression::*,
        types::{MediaQuery, MediaTypeFilter, Pagination},
    },
};
use ferrex_model::SeriesID;

const FRIENDS: i64 = 1668;
const ROBIN_WILLIAMS: i64 = 2157;
const CONTROLLED_EPISODE_CACHE_ID: i64 = 9_000_324;
const SYNTHETIC_SAME_NAME_PERSON: i64 = 9_002_157;

struct FriendsLibrary {
    library: LibraryId,
    series: SeriesID,
    season: Uuid,
}
async fn friends_library(pool: &PgPool, owner: Uuid) -> FriendsLibrary {
    let library = LibraryId(Uuid::new_v4());
    let series = SeriesID(Uuid::new_v4());
    let season = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'tvshows',ARRAY['/controlled'])")
        .bind(library.0).bind(format!("Controlled Friends guest witness {}", library.0)).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(owner).bind(library.0).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,'Friends')")
        .bind(series.0).bind(library.0).bind(FRIENDS).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,3,$3,$4)")
        .bind(season).bind(series.0).bind(FRIENDS).bind(library.0).execute(pool).await.unwrap();
    let now = chrono::Utc::now().timestamp();
    // Complete only for this controlled aggregate fixture. This cannot exhaust
    // either broadcast guest appearances or all locally stored episode credits.
    snapshot(pool, "series", series.0, FRIENDS, json!({
        "id":FRIENDS,"name":"Friends","cast":[],"crew":[],
        "metadata_coverage":[{"field":"cast","scope":"series_aggregate","fetched_at":now}]
    })).await;
    FriendsLibrary {
        library,
        series,
        season,
    }
}
async fn episode(
    pool: &PgPool,
    tv: &FriendsLibrary,
    file_library: LibraryId,
    number: i16,
) -> (Uuid, Uuid) {
    let id = Uuid::new_v4();
    let file = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'episode',$4,'controlled.mkv',100,true)")
        .bind(file).bind(file_library.0).bind(id).bind(format!("/controlled/{file}.mkv")).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,3,$5,$6)")
        .bind(id).bind(tv.series.0).bind(tv.season).bind(file).bind(number).bind(FRIENDS).execute(pool).await.unwrap();
    (id, file)
}
async fn snapshot(
    pool: &PgPool,
    kind: &str,
    id: Uuid,
    tmdb: i64,
    payload: Value,
) {
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES($1,$2,$3,$4,now()) ON CONFLICT(media_kind,media_id) DO UPDATE SET payload=EXCLUDED.payload,fetched_at=EXCLUDED.fetched_at")
        .bind(kind).bind(id).bind(tmdb).bind(payload).execute(pool).await.unwrap();
}
fn guest_payload(person: Option<i64>) -> Value {
    let guests = person.map(|id| json!([{
        "id":id,"name":"Robin Williams","character":"Tomas (uncredited)",
        "credit_id":"controlled-friends-s3e24-guest","order":26
    }])).unwrap_or_else(|| json!([]));
    let mut coverage = vec![
        json!({"field":"title","scope":"episode","fetched_at":chrono::Utc::now().timestamp()}),
    ];
    if person.is_some() {
        coverage.push(json!({"field":"guest_stars","scope":"episode_guest","fetched_at":chrono::Utc::now().timestamp()}));
    }
    json!({
        "id":CONTROLLED_EPISODE_CACHE_ID,"season_number":3,"episode_number":24,
        "name":"The One with the Ultimate Fighting Champion",
        "external_ids":{"imdb_id":"tt0583657"},"cast":[],"crew":[],
        "guest_stars":guests,"metadata_coverage":coverage
    })
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn public_episode_guest_witness_survives_authorized_series_projection_and_fencing(
    pool: PgPool,
) {
    let owner = fixture(&pool, 2).await;
    let other = fixture(&pool, 2).await;
    let tv = friends_library(&pool, owner.owner).await;
    let foreign = friends_library(&pool, other.owner).await;
    // One ordinary available episode makes the series available independently
    // of whether the guest episode is correctly linked to its library.
    episode(&pool, &tv, tv.library, 1).await;
    let (guest_episode, guest_file) =
        episode(&pool, &tv, foreign.library, 24).await;
    let (foreign_episode, _) =
        episode(&pool, &foreign, foreign.library, 24).await;
    for id in [guest_episode, foreign_episode] {
        snapshot(
            &pool,
            "episode",
            id,
            CONTROLLED_EPISODE_CACHE_ID,
            guest_payload(Some(ROBIN_WILLIAMS)),
        )
        .await;
    }
    let corpus = owner.access.resolve_corpus(owner.owner).await.unwrap();
    let other_corpus = other.access.resolve_corpus(other.owner).await.unwrap();
    let repo = PostgresQueryRepository::new(pool.clone());
    let id = MediaID::Series(tv.series);
    let foreign_id = MediaID::Series(foreign.series);
    let actor = compile_builder("credit(person=2157,kind='cast')").unwrap();
    let aggregate = compile_builder(
        "credit(person=2157,kind='cast',scope='series_aggregate')",
    )
    .unwrap();
    let query = MediaQuery {
        expression: Some(actor.clone()),
        filters: ferrex_core::query::types::MediaFilters {
            media_type: Some(MediaTypeFilter::Series),
            ..Default::default()
        },
        pagination: Pagination {
            offset: 0,
            limit: 100,
        },
        ..Default::default()
    };
    let metadata = repo
        .query_metadata_for_ids(&corpus, &[id, foreign_id])
        .await
        .unwrap();
    assert_eq!(
        metadata.len(),
        1,
        "foreign series stays outside owner corpus"
    );
    let m = &metadata[0].1;
    assert_eq!(
        actor.evaluate(m).truth,
        TruthValue::Unknown,
        "aggregate-only absence and wrong-library episode cannot prove absence or an appearance"
    );
    assert_eq!(aggregate.evaluate(m).truth, TruthValue::False);
    assert!(
        m.credits.is_empty(),
        "episode with a foreign-library file must not contaminate local series"
    );
    assert!(
        repo.query_media_authorized(&query, &corpus)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.query_metadata_for_ids(&other_corpus, &[id])
            .await
            .unwrap()
            .is_empty()
    );
    let theirs = repo
        .query_metadata_for_ids(&other_corpus, &[foreign_id])
        .await
        .unwrap();
    assert_eq!(
        actor.evaluate(&theirs[0].1).truth,
        TruthValue::True,
        "same public series in another library has its own authorized guest witness"
    );

    // Correct the controlled library relationship, but remove guest coverage.
    sqlx::query("UPDATE media_files SET library_id=$1 WHERE id=$2")
        .bind(tv.library.0)
        .bind(guest_file)
        .execute(&pool)
        .await
        .unwrap();
    snapshot(
        &pool,
        "episode",
        guest_episode,
        CONTROLLED_EPISODE_CACHE_ID,
        guest_payload(None),
    )
    .await;
    let missing = repo.query_metadata_for_ids(&corpus, &[id]).await.unwrap();
    assert_eq!(actor.evaluate(&missing[0].1).truth, TruthValue::Unknown);
    assert_eq!(
        compile_builder("not credit(person=2157,kind='cast')")
            .unwrap()
            .evaluate(&missing[0].1)
            .truth,
        TruthValue::Unknown,
        "missing episode guests never become a confirmed negative"
    );

    snapshot(
        &pool,
        "episode",
        guest_episode,
        CONTROLLED_EPISODE_CACHE_ID,
        guest_payload(Some(SYNTHETIC_SAME_NAME_PERSON)),
    )
    .await;
    let same_name = repo.query_metadata_for_ids(&corpus, &[id]).await.unwrap();
    assert!(
        same_name[0]
            .1
            .credits
            .iter()
            .any(|c| c.name == "Robin Williams")
    );
    assert_eq!(
        actor.evaluate(&same_name[0].1).truth,
        TruthValue::Unknown,
        "names are not substitutes for the exact person ID"
    );
    assert!(
        repo.query_media_authorized(&query, &corpus)
            .await
            .unwrap()
            .is_empty()
    );

    snapshot(
        &pool,
        "episode",
        guest_episode,
        CONTROLLED_EPISODE_CACHE_ID,
        guest_payload(Some(ROBIN_WILLIAMS)),
    )
    .await;
    let projected = repo.query_metadata_for_ids(&corpus, &[id]).await.unwrap();
    let result = actor.evaluate(&projected[0].1);
    assert_eq!(result.truth, TruthValue::True);
    assert!(
        result
            .matched_facts
            .iter()
            .any(|fact| fact.contains("guest_star")
                && fact.contains(&guest_episode.to_string()))
    );
    let witness = projected[0]
        .1
        .credits
        .iter()
        .find(|c| c.person_id == ROBIN_WILLIAMS)
        .unwrap();
    assert_eq!(witness.scope, CreditScope::GuestStar);
    assert_eq!(witness.episode_id, Some(guest_episode));
    assert_eq!(witness.character.as_deref(), Some("Tomas (uncredited)"));
    assert_eq!(witness.order, Some(26));
    assert_eq!(
        aggregate.evaluate(&projected[0].1).truth,
        TruthValue::False,
        "episode witness never becomes an aggregate credit"
    );
    assert!(
        !projected[0]
            .1
            .complete_credit_scopes
            .contains(&CreditCoverage {
                kind: CreditKind::Cast,
                scope: CreditScope::GuestStar
            }),
        "one covered episode cannot claim the whole series guest corpus is complete"
    );
    let actual = repo.query_media_authorized(&query, &corpus).await.unwrap();
    assert_eq!(
        actual.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![id]
    );
    let entities = repo
        .lookup_query_entities(
            &corpus,
            QueryEntityKind::Person,
            "Robin Williams",
        )
        .await
        .unwrap();
    assert!(
        entities
            .entities
            .iter()
            .any(|person| person.id == ROBIN_WILLIAMS)
    );
    assert!(
        !entities
            .entities
            .iter()
            .any(|person| person.id == SYNTHETIC_SAME_NAME_PERSON)
    );
}
