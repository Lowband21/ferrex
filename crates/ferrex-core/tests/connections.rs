//! Scoped credit graph and suggestion tests on a migrated, disposable database.
use anyhow::Result;
use ferrex_core::{
    api::types::{collections::*, connections::*},
    database::{
        repositories::{
            collections::PostgresCollectionRepository,
            connections::ConnectionRepository,
            content_access::PostgresContentAccessRepository,
        },
        repository_ports::{
            collections::{CollectionReadMode, CollectionRepository},
            content_access::ContentAccessRepository,
        },
    },
    error::MediaError,
};
use ferrex_model::{MediaID, MovieID};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

async fn library(pool: &PgPool, kind: &str) -> Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,$3,ARRAY['/tmp'])")
        .bind(id).bind(id.to_string()).bind(kind).execute(pool).await?;
    Ok(id)
}

async fn account(pool: &PgPool, library: Uuid) -> Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Connections')")
        .bind(id).bind(format!("viewer-{id}")).execute(pool).await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false WHERE account_id=$1").bind(id).execute(pool).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(id).bind(library).execute(pool).await?;
    Ok(id)
}

async fn metadata(
    pool: &PgPool,
    kind: &str,
    id: Uuid,
    tmdb: i64,
    payload: Value,
) -> Result<()> {
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES($1,$2,$3,$4,now()) ON CONFLICT(media_kind,media_id) DO UPDATE SET payload=EXCLUDED.payload")
        .bind(kind).bind(id).bind(tmdb).bind(payload).execute(pool).await?;
    Ok(())
}

async fn film(
    pool: &PgPool,
    library: Uuid,
    tmdb: i64,
    cast: &[i64],
) -> Result<Uuid> {
    let id = Uuid::new_v4();
    let file = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) VALUES($1,$2,$3,'movie',$4,'file.mkv',100,'{\"duration\":5701}')")
        .bind(file).bind(library).bind(id).bind(format!("/tmp/{file}.mkv")).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) VALUES($1,$2,$3,$4,$5,1)")
        .bind(id).bind(library).bind(file).bind(tmdb).bind(format!("Film {tmdb}")).execute(pool).await?;
    let people = cast
        .iter()
        .map(|&n| json!({"id":n,"name":format!("Actor {n}"),"order":0}))
        .collect::<Vec<_>>();
    metadata(pool,"movie",id,tmdb,json!({"cast":people,"runtime":89,"keywords":[{"name":"sound recording"}]})).await?;
    Ok(id)
}

fn work(id: Uuid) -> ConnectionNode {
    ConnectionNode::Work(MediaID::Movie(MovieID(id)))
}
fn trace() -> ConnectionRequest {
    let mut request = ConnectionRequest::new(ConnectionNode::Person(1));
    request.other = Some(ConnectionNode::Person(3));
    request.view = ConnectionView::Trace;
    request
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn related_uses_the_selected_copy_and_changes_destination_when_an_edition_disappears(
    pool: PgPool,
) -> Result<()> {
    let first = library(&pool, "movies").await?;
    let second = library(&pool, "movies").await?;
    let owner = account(&pool, first).await?;
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)")
        .bind(owner).bind(second).execute(&pool).await?;
    let seed = film(&pool, first, 949, &[]).await?;
    let other_seed = film(&pool, second, 949, &[]).await?;
    let original = film(&pool, first, 1100, &[]).await?;
    let preferred = film(&pool, second, 1100, &[]).await?;
    // These copies win the catalog's ordinary tie break by title.
    sqlx::query("UPDATE movie_references SET title='Alternate '||tmdb_id WHERE library_id=$1")
        .bind(second).execute(&pool).await?;
    let refs = json!({"recommendations":[{"tmdb_id":949},{"tmdb_id":1100}]});
    metadata(&pool, "movie", seed, 949, refs).await?;
    metadata(&pool, "movie", other_seed, 949, json!({})).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let grant = access.resolve_corpus(owner).await?;
    let read = |id| {
        repo.explore_with_metadata(
            &grant,
            ConnectionRequest::new(work(id)),
            None,
            true,
        )
    };
    assert!(read(other_seed).await?.related.is_empty());
    let before = read(seed).await?.related;
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].open.media_id, MediaID::Movie(MovieID(preferred)));
    assert_eq!(before[0].open.library_id, second);
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(preferred)
        .execute(&pool)
        .await?;
    let after = read(seed).await?.related;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].open.media_id, MediaID::Movie(MovieID(original)));
    assert_eq!(after[0].open.library_id, first);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn related_resolves_a_snapshot_or_legacy_lists_only_within_playable_libraries(
    pool: PgPool,
) -> Result<()> {
    let library_id = library(&pool, "movies").await?;
    let private = library(&pool, "movies").await?;
    let account_id = account(&pool, library_id).await?;
    let heat = film(&pool, library_id, 949, &[]).await?;
    let amelie = film(&pool, library_id, 194, &[]).await?;
    let hidden = film(&pool, private, 1200, &[]).await?;
    sqlx::query("UPDATE movie_references SET title = CASE WHEN id=$1 THEN 'Heat' ELSE 'Amélie' END WHERE library_id=$2")
        .bind(heat).bind(library_id).execute(&pool).await?;
    let refs = json!({
        "id":949,
        "recommendations":[{"tmdb_id":1100,"title":"Collateral"}, {"tmdb_id":0}, {"tmdb_id":-54}, {"title":"Amélie"}, {"tmdb_id":"194"}, {"tmdb_id":949}],
        "similar":[{"tmdb_id":1200,"title":"Thief"},{"tmdb_id":1100,"title":"Repeat"}]
    });
    metadata(&pool, "movie", heat, 949, refs).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(account_id).await?;
    let details = || {
        repo.explore_with_metadata(
            &corpus,
            ConnectionRequest::new(work(heat)),
            None,
            true,
        )
    };
    assert!(details().await?.related.is_empty());
    assert!(
        repo.explore_with_metadata(
            &corpus,
            ConnectionRequest::new(work(hidden)),
            None,
            true
        )
        .await
        .is_err()
    );
    // A same-name remake cannot stand in for the missing work.
    sqlx::query("UPDATE movie_references SET title='Collateral' WHERE id=$1")
        .bind(amelie)
        .execute(&pool)
        .await?;
    assert!(details().await?.related.is_empty());
    let collateral = film(&pool, library_id, 1100, &[]).await?;
    let art = Uuid::new_v4();
    metadata(
        &pool,
        "movie",
        collateral,
        1100,
        json!({"release_date":"2004-01-25", "primary_poster_iid":art}),
    )
    .await?;
    let row = details().await?.related;
    assert_eq!(row.len(), 1);
    assert_eq!(row[0].title, "Film 1100");
    assert!(row[0].subtitle.contains("2004"));
    assert_eq!(row[0].open.poster_iid, Some(art));
    assert_eq!(row[0].open.library_id, library_id);
    assert_eq!(row[0].open.media_id, MediaID::Movie(MovieID(collateral)));
    assert!(row[0].reason.is_none());

    // The normalized tables are a fallback, never a way to resurrect a correction.
    sqlx::query("INSERT INTO movie_recommendations(movie_id,library_id,batch_id,recommended_tmdb_id,title) VALUES($1,$2,1,1100,'Provider label')")
        .bind(heat).bind(library_id).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_similar(movie_id,library_id,batch_id,similar_tmdb_id,title) VALUES($1,$2,1,1100,'Other label')")
        .bind(heat).bind(library_id).execute(&pool).await?;
    metadata(
        &pool,
        "movie",
        heat,
        949,
        json!({"recommendations":[],"similar":null}),
    )
    .await?;
    assert!(details().await?.related.is_empty());
    sqlx::query("DELETE FROM media_metadata_snapshots WHERE media_id=$1")
        .bind(heat)
        .execute(&pool)
        .await?;
    assert_eq!(details().await?.related, row);
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(collateral)
        .execute(&pool)
        .await?;
    assert!(details().await?.related.is_empty());
    sqlx::query("DELETE FROM account_library_grants WHERE account_id=$1")
        .bind(account_id)
        .execute(&pool)
        .await?;
    assert!(matches!(details().await, Err(MediaError::Conflict(_))));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn hidden_shortcuts_corrected_credits_and_revocations_do_not_leak(
    pool: PgPool,
) -> Result<()> {
    let visible = library(&pool, "movies").await?;
    let hidden = library(&pool, "movies").await?;
    let owner = account(&pool, visible).await?;
    let other = account(&pool, hidden).await?;
    let a = film(&pool, visible, 101, &[1, 2]).await?;
    let b = film(&pool, visible, 102, &[2, 3]).await?;
    let secret = film(&pool, hidden, 103, &[1, 3, 4]).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let first = access.resolve_corpus(owner).await?;
    let second = access.resolve_corpus(other).await?;
    assert!(repo.prepare(&first).await?);
    let path = repo.explore(&first, trace()).await?;
    let mut stale = trace();
    stale.expected = Some(path.authority.clone());
    assert!(matches!(
        repo.explore(&second, stale).await,
        Err(MediaError::Conflict(_))
    ));
    assert_eq!(path.groups[0].items.len(), 5);
    assert_eq!(path.coverage.movies, 2);
    assert_eq!(
        repo.explore(&second, trace()).await?.groups[0].items.len(),
        3
    );
    assert!(
        repo.explore(&first, ConnectionRequest::new(work(secret)))
            .await
            .is_err()
    );
    let hidden_person = ConnectionRequest::new(ConnectionNode::Person(4));
    assert!(repo.explore(&first, hidden_person).await.is_err());
    // A second hidden work has no influence, even on counts or action data.
    film(&pool, hidden, 104, &[1, 3]).await?;
    assert_eq!(repo.explore(&first, trace()).await?, path);
    let mut person = ConnectionRequest::new(ConnectionNode::Person(1));
    person.other = Some(ConnectionNode::Person(3));
    assert!(
        repo.explore(&first, person.clone())
            .await?
            .groups
            .is_empty()
    );
    metadata(
        &pool,
        "movie",
        b,
        102,
        json!({"cast":[{"id":1,"name":"Actor 1"},{"id":3,"name":"Actor 3"}]}),
    )
    .await?;
    assert_eq!(
        repo.explore(&first, person.clone()).await?.groups[0].items[0].title,
        "Film 102"
    );
    // A populated normalized index wins over old snapshot-only evidence.
    sqlx::query("INSERT INTO persons(tmdb_id,name) VALUES(2,'Actor 2')")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO media_credit_entries(media_kind,media_id,credit_kind,entry_index,person_tmdb_id,person_id,job) SELECT 'movie',$1,'crew',0,tmdb_id,id,'Director' FROM persons WHERE tmdb_id=2")
        .bind(b).execute(&pool).await?;
    // Person 3 no longer occurs in the authorized catalog.
    assert!(matches!(
        repo.explore(&first, person).await,
        Err(MediaError::NotFound(_))
    ));
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(a)
        .execute(&pool)
        .await?;
    let req = ConnectionRequest::new(work(b));
    assert_eq!(repo.explore(&first, req.clone()).await?.coverage.movies, 1);
    sqlx::query("DELETE FROM account_library_grants WHERE account_id=$1")
        .bind(owner)
        .execute(&pool)
        .await?;
    assert!(matches!(
        repo.explore(&first, req.clone()).await,
        Err(MediaError::Conflict(_))
    ));
    let after = access.resolve_corpus(owner).await?;
    assert!(repo.explore(&after, req).await.is_err());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn resolving_people_keeps_each_titles_own_credit_source(
    pool: PgPool,
) -> Result<()> {
    let movies = library(&pool, "movies").await?;
    let owner = account(&pool, movies).await?;
    let indexed = film(&pool, movies, 101, &[]).await?;
    let legacy = film(&pool, movies, 102, &[]).await?;
    let snapshot = film(&pool, movies, 103, &[]).await?;
    let wrong = film(&pool, movies, 104, &[]).await?;
    let stale = film(&pool, movies, 105, &[]).await?;
    sqlx::query(
        "INSERT INTO persons(tmdb_id,name) VALUES (11,'Lee'),(12,'Lee')",
    )
    .execute(&pool)
    .await?;
    let pair = json!({"cast":[{"id":11,"name":"Lee"}],
                      "crew":[{"id":12,"name":"Lee","job":"Director"}]});
    metadata(&pool, "movie", snapshot, 103, pair.clone()).await?;
    metadata(&pool, "movie", wrong, 104, pair).await?;
    metadata(&pool, "movie", stale, 105, json!({"id":999})).await?;
    // Only the title with no snapshot may use the old cast and crew.
    sqlx::query("DELETE FROM media_metadata_snapshots WHERE media_kind='movie' AND media_id=$1")
        .bind(legacy).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_cast(movie_id,library_id,batch_id,person_id,person_tmdb_id,\"character\")
        SELECT m.id,m.library_id,m.batch_id,p.id,11,'Pat' FROM movie_references m CROSS JOIN persons p WHERE p.tmdb_id=11")
        .execute(&pool).await?;
    sqlx::query("INSERT INTO movie_crew(movie_id,library_id,batch_id,person_id,person_tmdb_id,department,job)
        SELECT m.id,m.library_id,m.batch_id,p.id,12,'Directing','Director' FROM movie_references m CROSS JOIN persons p WHERE p.tmdb_id=12")
        .execute(&pool).await?;
    // Both indexed titles have a director. One cast credit points to
    // the wrong local identity, even though both people share a name.
    for (title, local) in [(indexed, 11_i64), (wrong, 12)] {
        sqlx::query("INSERT INTO media_credit_entries(media_kind,media_id,credit_kind,entry_index,person_tmdb_id,person_id,job)
            SELECT 'movie',$1::uuid,'cast',0,11,id,NULL FROM persons WHERE tmdb_id=$2
            UNION ALL SELECT 'movie',$1::uuid,'crew',0,12,id,'Director' FROM persons WHERE tmdb_id=12")
            .bind(title).bind(local).execute(&pool).await?;
    }
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(owner)
        .await?;
    let repo = ConnectionRepository::new(pool.clone());
    let mut r = ConnectionRequest::new(ConnectionNode::Person(11));
    r.other = Some(ConnectionNode::Person(12));
    r.filters.first_role = Some("Cast".into());
    r.filters.second_role = Some("Director".into());
    let titles = |reply: ConnectionResponse| {
        let mut titles = reply.groups[0]
            .items
            .iter()
            .map(|item| item.title.clone())
            .collect::<Vec<_>>();
        titles.sort();
        titles
    };
    assert!(repo.prepare(&corpus).await?);
    assert_eq!(
        titles(repo.explore(&corpus, r.clone()).await?),
        ["Film 101", "Film 102", "Film 103"]
    );
    sqlx::query("UPDATE media_credit_entries SET person_id=(SELECT id FROM persons WHERE tmdb_id=11)
        WHERE media_kind='movie' AND media_id=$1 AND credit_kind='cast'")
        .bind(wrong).execute(&pool).await?;
    assert_eq!(
        titles(repo.explore(&corpus, r).await?),
        ["Film 101", "Film 102", "Film 103", "Film 104"]
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_shared_series_is_not_an_episode_and_multiepisode_guests_are_exact(
    pool: PgPool,
) -> Result<()> {
    let tv = library(&pool, "tvshows").await?;
    let viewer = account(&pool, tv).await?;
    let series = Uuid::new_v4();
    let season = Uuid::new_v4();
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,99,'Anthology')").bind(series).bind(tv).execute(&pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,99,$3)").bind(season).bind(series).bind(tv).execute(&pool).await?;
    metadata(
        &pool,
        "series",
        series,
        99,
        json!({"cast":[{"id":1,"name":"One"},{"id":3,"name":"Three"}]}),
    )
    .await?;
    let file = Uuid::new_v4();
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode','/tmp/pair.mkv','pair.mkv',100)").bind(file).bind(tv).bind(first).execute(&pool).await?;
    for (n, id) in [(1i16, first), (2, second)] {
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,$5,99)").bind(id).bind(series).bind(season).bind(file).bind(n).execute(&pool).await?;
    }
    metadata(
        &pool,
        "episode",
        first,
        101,
        json!({"cast":[{"id":1,"name":"One"}]}),
    )
    .await?;
    metadata(&pool,"episode",second,102,json!({"cast":[{"id":3,"name":"Three"}],"guest_stars":[{"id":1,"name":"One"}]})).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let corpus = access.resolve_corpus(viewer).await?;
    let missing = repo.explore(&corpus, trace()).await?;
    assert_eq!(missing.coverage.episodes, 1);
    assert!(missing.groups.is_empty());
    sqlx::query("INSERT INTO episode_file_memberships(file_id,episode_id,position) VALUES($1,$2,1)").bind(file).bind(second).execute(&pool).await?;
    let found = repo.explore(&corpus, trace()).await?;
    assert_eq!(found.coverage.episodes_with_guests, 1);
    let visit = &found.groups[0].items[1];
    assert!(visit.reasons[0].contains("Guest cast"));
    assert_eq!(visit.open.as_ref().unwrap().series_id, Some(series));
    assert_eq!(*visit.open.as_ref().unwrap().media_id.as_uuid(), second);
    // An alternate cut can supply the same canonical episode even if the
    // preferred asset disappears. The warm index must follow both changes.
    let alt = Uuid::new_v4();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'episode','/tmp/alt.mkv','alt.mkv',110)").bind(alt).bind(tv).bind(second).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_file_memberships(file_id,episode_id,position) VALUES($1,$2,0)").bind(alt).bind(second).execute(&pool).await?;
    sqlx::query("UPDATE media_files SET is_available=false WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await?;
    let alternate = repo.explore(&corpus, trace()).await?;
    assert_eq!(alternate.coverage.episodes, 1);
    assert_eq!(
        alternate.groups[0].items[1].open.as_ref().unwrap().media_id,
        visit.open.as_ref().unwrap().media_id
    );
    sqlx::query("UPDATE media_files SET is_available=true WHERE id=$1")
        .bind(file)
        .execute(&pool)
        .await?;
    metadata(&pool,"episode",second,102,json!({"episode_number":4,"cast":[{"id":3,"name":"Three"}],"guest_stars":[{"id":1,"name":"One"}]})).await?;
    assert!(repo.explore(&corpus, trace()).await?.groups.is_empty());
    metadata(&pool,"episode",second,102,json!({"episode_number":2,"cast":[{"id":3,"name":"Three"}],"guest_stars":[{"id":1,"name":"One"}]})).await?;
    assert_eq!(repo.explore(&corpus, trace()).await?.coverage.episodes, 2);
    sqlx::query("DELETE FROM episode_file_memberships WHERE episode_id=$1")
        .bind(second)
        .execute(&pool)
        .await?;
    assert!(repo.explore(&corpus, trace()).await?.groups.is_empty());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn time_watch_filters_and_interests_are_scoped_and_refreshed(
    pool: PgPool,
) -> Result<()> {
    let visible = library(&pool, "movies").await?;
    let owner = account(&pool, visible).await?;
    let other = account(&pool, visible).await?;
    let a = film(&pool, visible, 101, &[1]).await?;
    let b = film(&pool, visible, 102, &[2]).await?;
    let mid = film(&pool, visible, 103, &[1, 2]).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let first = access.resolve_corpus(owner).await?;
    let second = access.resolve_corpus(other).await?;
    let mut r = ConnectionRequest::new(work(a));
    r.other = Some(work(b));
    r.filters.max_minutes = Some(95);
    assert!(repo.explore(&first, r.clone()).await?.groups.is_empty());
    r.filters.max_minutes = Some(96);
    let response = repo.explore(&first, r.clone()).await?;
    assert_eq!(response.groups[0].kind, ConnectionKind::Credits);
    assert_eq!(response.groups[0].items[0].title, "Film 103");
    // Before account migration, keep legacy completions typed even when
    // two references happen to have the same UUID.
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=false WHERE account_id=$1").bind(owner).execute(&pool).await?;
    sqlx::query("INSERT INTO user_completed_media(user_id,media_uuid,media_type,completed_at) VALUES($1,$2,1,1234)").bind(owner).bind(mid).execute(&pool).await?;
    r.filters.hide_watched = true;
    assert!(!repo.explore(&first, r.clone()).await?.groups.is_empty());
    r.filters.hide_watched = false;
    sqlx::query("UPDATE user_completed_media SET media_type=0 WHERE user_id=$1 AND media_uuid=$2").bind(owner).bind(mid).execute(&pool).await?;
    assert_eq!(repo.explore(&first, r.clone()).await?, response);
    r.filters.hide_watched = true;
    assert!(repo.explore(&first, r.clone()).await?.groups.is_empty());
    assert!(!repo.explore(&second, r.clone()).await?.groups.is_empty());
    // After the switch, a legacy completion must never substitute for a
    // missing global badge. Updating the badge affects only that viewer.
    sqlx::query("UPDATE catalog_index_watch_sequence SET global_watch_ready=true WHERE account_id=$1").bind(owner).execute(&pool).await?;
    assert!(!repo.explore(&first, r.clone()).await?.groups.is_empty());
    sqlx::query("INSERT INTO user_global_watch_state(owner_id,canonical_media_key,is_watched,completion_count) VALUES($1,'v1:tmdb:movie:103',true,1)").bind(owner).execute(&pool).await?;
    assert!(repo.explore(&first, r.clone()).await?.groups.is_empty());
    assert!(!repo.explore(&second, r.clone()).await?.groups.is_empty());
    let mut follow = InterestUpdate {
        expected: response.authority.clone(),
        topic: "motif:listening for clues".into(),
        follow: true,
    };
    repo.set_interest(&first, &follow).await?;
    repo.set_interest(&first, &follow).await?;
    r = ConnectionRequest::new(work(a));
    r.view = ConnectionView::Following;
    assert!(repo.explore(&second, r.clone()).await?.groups.is_empty());
    let response = repo.explore(&first, r.clone()).await?;
    assert_eq!(response.groups.len(), 1);
    let more = response.groups[0].actions[0].request.clone();
    film(&pool, visible, 104, &[7]).await?;
    let updated = repo.explore(&first, more).await?;
    assert!(
        updated.groups[0]
            .items
            .iter()
            .any(|c| c.title == "Film 104")
    );
    follow.follow = false;
    repo.set_interest(&first, &follow).await?;
    assert!(repo.explore(&first, r.clone()).await?.groups.is_empty());
    let actor = InterestUpdate {
        expected: response.authority.clone(),
        topic: "person:7:Cast".into(),
        follow: true,
    };
    repo.set_interest(&first, &actor).await?;
    sqlx::query("UPDATE media_files SET tombstoned_at=now(),is_available=false,tombstone_reason='removed' WHERE media_id=(SELECT id FROM movie_references WHERE tmdb_id=104)").execute(&pool).await?;
    let stale = repo.explore(&first, r.clone()).await?;
    assert!(!serde_json::to_string(&stale)?.contains("person:7"));
    let clear = stale.groups[0].interest.as_ref().unwrap();
    assert!(!clear.follow);
    assert!(matches!(
        repo.set_interest(&second, clear).await,
        Err(MediaError::Conflict(_))
    ));
    let replay = InterestUpdate {
        expected: repo.explore(&second, r.clone()).await?.authority,
        ..clear.clone()
    };
    repo.set_interest(&second, &replay).await?;
    assert_eq!(repo.explore(&first, r.clone()).await?, stale);
    repo.set_interest(&first, clear).await?;
    assert!(repo.explore(&first, r).await?.groups.is_empty());
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_rescan_cannot_reorder_a_large_keyword_set_out_of_a_match(
    pool: PgPool,
) -> Result<()> {
    let visible = library(&pool, "movies").await?;
    let owner = account(&pool, visible).await?;
    let a = film(&pool, visible, 101, &[]).await?;
    let b = film(&pool, visible, 102, &[]).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(owner)
        .await?;
    let tag = json!({"name":"coral reef"});
    metadata(&pool, "movie", b, 102, json!({"keywords":[tag]})).await?;
    let mut many = (0..100)
        .map(|i| json!({"name":format!("unrelated {i}")}))
        .collect::<Vec<_>>();
    many.push(tag);
    metadata(&pool, "movie", a, 101, json!({"keywords":many})).await?;
    let query = ConnectionRequest::new(work(a));
    let first = repo.explore(&corpus, query.clone()).await?;
    let link = first.groups[0].items[0].open.as_ref().unwrap();
    assert_eq!(*link.media_id.as_uuid(), b);
    many.reverse();
    metadata(&pool, "movie", a, 101, json!({"keywords":many})).await?;
    assert_eq!(repo.explore(&corpus, query).await?, first);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn private_shelf_contrasts_the_rest_without_editing_membership(
    pool: PgPool,
) -> Result<()> {
    let visible = library(&pool, "movies").await?;
    let owner = account(&pool, visible).await?;
    let other = account(&pool, visible).await?;
    let a = film(&pool, visible, 101, &[1]).await?;
    let b = film(&pool, visible, 102, &[1]).await?;
    film(&pool, visible, 103, &[1]).await?;
    film(&pool, visible, 104, &[2]).await?;
    film(&pool, visible, 105, &[3]).await?;
    let collections = PostgresCollectionRepository::new(pool.clone());
    let shelf = collections
        .create_manual_collection_once(
            owner,
            CreateManualCollectionOnceRequest {
                request_id: Uuid::new_v4(),
                collection: CreateCollectionRequest {
                    title: "Pair".into(),
                    description: None,
                    kind: Default::default(),
                    source: Default::default(),
                    owner: Default::default(),
                    scope: Default::default(),
                    visibility: Default::default(),
                    presentation: Default::default(),
                    media_scope: CollectionMediaScope::All,
                    duplicate_policy: Default::default(),
                    artwork: Default::default(),
                    theme: Default::default(),
                    provenance: None,
                    rule: None,
                },
            },
        )
        .await?
        .collection
        .summary
        .identity
        .id;
    collections
        .manual_add_collection_items(
            shelf,
            ManualAddCollectionItemsRequest {
                items: [a, b]
                    .into_iter()
                    .map(|id| CollectionManualAddItem {
                        media_id: MediaID::Movie(MovieID(id)),
                        title_override: None,
                        position: None,
                    })
                    .collect(),
                ..Default::default()
            },
            Some(owner),
        )
        .await?;
    let repo = ConnectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let first = access.resolve_corpus(owner).await?;
    let second = access.resolve_corpus(other).await?;
    let r = ConnectionRequest::new(ConnectionNode::Collection(shelf.0));
    let response = repo.explore(&first, r.clone()).await?;
    assert_eq!(response.groups[0].items[0].title, "Film 103");
    assert!(repo.explore(&second, r).await.is_err());
    let after = collections
        .authorized(&first)?
        .list_collection_items(
            shelf,
            ListCollectionItemsRequest {
                page: CollectionPagination::default(),
                availability: None,
            },
            CollectionReadMode::Normal,
        )
        .await?;
    assert_eq!(after.items.len(), 2);
    assert!(
        after
            .items
            .iter()
            .all(|i| [a, b].contains(i.media_id.as_uuid()))
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn speculative_loads_do_not_displace_active_libraries(
    pool: PgPool,
) -> Result<()> {
    let repo = ConnectionRepository::new(pool.clone());
    let access = PostgresContentAccessRepository::new(pool.clone());
    let mut accounts = vec![];
    for id in 1..=4 {
        let scope = library(&pool, "movies").await?;
        let viewer = account(&pool, scope).await?;
        let film = film(&pool, scope, 200 + id, &[id]).await?;
        accounts.push((viewer, ConnectionRequest::new(work(film))));
    }
    // Creating another library advances the server-wide corpus revision.
    // Take all four access snapshots after the catalog is complete.
    let mut viewers = vec![];
    for (account, query) in accounts {
        viewers.push((access.resolve_corpus(account).await?, query));
    }
    for (viewer, query) in &viewers[..3] {
        repo.explore(viewer, query.clone()).await?;
    }
    let (last, next) = &viewers[3];
    assert!(!repo.prepare(last).await?);
    let mut block = pool.begin().await?;
    sqlx::query("LOCK TABLE media_credit_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *block)
        .await?;
    for (viewer, query) in &viewers[..3] {
        let hit = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            repo.explore(viewer, query.clone()),
        )
        .await??;
        assert_eq!(hit.coverage.movies, 1);
    }
    block.commit().await?;
    let answer = repo.explore(last, next.clone()).await?;
    assert_eq!(answer.title, "Film 204");
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn preparing_another_scope_never_stalls_a_ready_library(
    pool: PgPool,
) -> Result<()> {
    let a = library(&pool, "movies").await?;
    let b = library(&pool, "movies").await?;
    let first = account(&pool, a).await?;
    let second = account(&pool, b).await?;
    let visible = film(&pool, a, 101, &[8, 9]).await?;
    film(&pool, a, 102, &[8, 10]).await?;
    let hidden = film(&pool, b, 201, &[8, 11]).await?;
    let access = PostgresContentAccessRepository::new(pool.clone());
    let one = access.resolve_corpus(first).await?;
    let two = access.resolve_corpus(second).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let query = ConnectionRequest::new(work(visible));
    let before = repo.explore(&one, query.clone()).await?;
    assert_eq!(before.coverage.movies, 2);

    // Hold only the cold source read. An unrelated hot request must complete
    // while that read is demonstrably blocked in the disposable database.
    let mut block = pool.begin().await?;
    sqlx::query("LOCK TABLE media_credit_entries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *block)
        .await?;
    let other = tokio::spawn({
        let repo = repo.clone();
        let two = two.clone();
        async move { repo.prepare(&two).await }
    });
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            if sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM pg_locks WHERE relation='media_credit_entries'::regclass
                    AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
                    AND mode='AccessShareLock' AND NOT granted)"
            ).fetch_one(&mut *block).await? {
                return Ok::<_, sqlx::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }).await??;
    assert!(!repo.prepare(&two).await?);
    let hot = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        repo.explore(&one, query),
    )
    .await??;
    assert_eq!(hot, before);
    block.commit().await?;
    assert!(other.await??);
    assert!(!repo.prepare(&two).await?);
    let separate = repo
        .explore(&two, ConnectionRequest::new(work(hidden)))
        .await?;
    assert_eq!(separate.coverage.movies, 1);
    assert!(matches!(
        repo.explore(&one, ConnectionRequest::new(work(hidden)))
            .await,
        Err(MediaError::NotFound(_))
    ));
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "bulk PostgreSQL fixture with 5,000 films and 40,000 credits"]
async fn bulk_catalog_reuses_evidence_but_never_the_viewers_answer(
    pool: PgPool,
) -> Result<()> {
    use std::time::Instant;
    let library = library(&pool, "movies").await?;
    let viewer = account(&pool, library).await?;
    sqlx::query("INSERT INTO media_files(library_id,media_id,media_type,file_path,filename,file_size)
        SELECT $1,uuidv7(),'movie','/tmp/'||n||'.mkv',n::text,200 FROM generate_series(1,5000) n")
        .bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id)
        SELECT media_id,library_id,id,filename::bigint,'Film '||filename,1 FROM media_files WHERE library_id=$1")
        .bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at)
        SELECT 'movie',id,tmdb_id,jsonb_build_object('id',tmdb_id,'runtime',80+tmdb_id%60,
          'keywords',jsonb_build_array(jsonb_build_object('name','Topic '||(tmdb_id%79))),
          'genres',jsonb_build_array(jsonb_build_object('name','Genre '||(tmdb_id%9)))),now()
        FROM movie_references WHERE library_id=$1")
        .bind(library).execute(&pool).await?;
    sqlx::query("INSERT INTO persons(tmdb_id,name) SELECT p,'Person '||p FROM generate_series(1,1200) p")
        .execute(&pool).await?;
    sqlx::query("INSERT INTO media_credit_entries(media_kind,media_id,credit_kind,entry_index,person_tmdb_id,person_id,order_index)
        SELECT 'movie',m.id,'cast',i,p.tmdb_id,p.id,i FROM movie_references m
        CROSS JOIN generate_series(0,7) i JOIN persons p ON true
        WHERE m.library_id=$1 AND p.tmdb_id=1+(m.tmdb_id+i*157)%1200")
        .bind(library).execute(&pool).await?;
    sqlx::query("ANALYZE").execute(&pool).await?;
    let ids=sqlx::query_scalar::<_,Uuid>("SELECT id FROM movie_references WHERE library_id=$1 ORDER BY tmdb_id LIMIT 50")
        .bind(library).fetch_all(&pool).await?;
    let repo = ConnectionRepository::new(pool.clone());
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(viewer)
        .await?;
    let query = |i: usize| ConnectionRequest::new(work(ids[i]));
    let start = Instant::now();
    let result = repo.explore(&corpus, query(0)).await?;
    let cold = start.elapsed();
    assert_eq!(result.coverage.movies_with_credits, 5000);
    drop(repo);
    // A new server starts empty. Compare the same first query with preparation
    // after a launch lease and confirm that the entire response is identical.
    let repo = ConnectionRepository::new(pool);
    let start = Instant::now();
    assert!(repo.prepare(&corpus).await?);
    let preparation = start.elapsed();
    let start = Instant::now();
    let first = repo.explore(&corpus, query(0)).await?;
    let elapsed = start.elapsed();
    assert_eq!(result, first);
    eprintln!(
        "5000 films / 40000 credits. Launch preparation {preparation:?}, first selection {elapsed:?}"
    );
    let mut warm = vec![];
    for i in 1..ids.len() {
        let mut q = query(i);
        if i % 2 == 1 {
            q.filters.max_minutes = Some(100);
        }
        let start = Instant::now();
        let page = repo.explore(&corpus, q).await?;
        warm.push(start.elapsed());
        assert_eq!(page.title, format!("Film {}", i + 1));
        assert!(!page.groups.is_empty());
        // Recompute each claim from the fixture itself, independently of
        // the index, including matches promoted after filtering.
        let includes = |title: &str, label: &str, value: &str| {
            let id = title
                .strip_prefix("Film ")
                .unwrap()
                .parse::<usize>()
                .unwrap();
            match label {
                "Cast" => (0..8).any(|slot| {
                    value == format!("Person {}", 1 + (id + 157 * slot) % 1200)
                }),
                "Genre" => value == format!("Genre {}", id % 9),
                "Subject" => value == format!("Topic {}", id % 79),
                _ => false,
            }
        };
        for group in &page.groups {
            assert!(!group.shared.is_empty());
            for fact in group.shared.iter().flat_map(|b| &b.facts) {
                assert!(
                    includes(&page.title, &fact.label, &fact.value),
                    "{fact:?}"
                );
                assert!(
                    group.items.iter().all(|card| includes(
                        &card.title,
                        &fact.label,
                        &fact.value
                    )),
                    "{fact:?}"
                );
            }
            for card in &group.items {
                for fact in card.evidence.iter().flat_map(|b| &b.facts) {
                    assert!(
                        includes(&page.title, &fact.label, &fact.value),
                        "{fact:?}"
                    );
                    assert!(
                        includes(&card.title, &fact.label, &fact.value),
                        "{fact:?}"
                    );
                    if group.items.len() > 1 {
                        assert!(
                            group.items.iter().any(|other| !includes(
                                &other.title,
                                &fact.label,
                                &fact.value
                            )),
                            "{fact:?}"
                        );
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        for title in page.groups.iter().flat_map(|g| g.items.iter()) {
            assert!(seen.insert(title.title.clone()));
            assert_ne!(title.title, page.title);
            if i % 2 == 1 {
                let tmdb = title
                    .title
                    .strip_prefix("Film ")
                    .unwrap()
                    .parse::<usize>()?;
                assert!(80 + tmdb % 60 <= 100);
            }
        }
    }
    warm.sort_unstable();
    eprintln!(
        "5000 films / 40000 credits. Cold {cold:?}, warm median {:?}, p95 {:?}",
        warm[warm.len() / 2],
        warm[(warm.len() * 95).div_ceil(100) - 1]
    );
    Ok(())
}
