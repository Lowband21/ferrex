use super::*;
use ferrex_core::{
    database::repository_ports::query::QueryRepository,
    query::{
        expression::*,
        types::{MediaQuery, Pagination},
    },
};
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn shared_expression_authorization_pagination_and_unknown_negation(
    pool: PgPool,
) {
    let f = fixture(&pool, 35).await;
    let hidden = fixture(&pool, 3).await;
    let rows: Vec<(Uuid, i64, String)> = sqlx::query_as(
        "SELECT id,tmdb_id,title FROM movie_references ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for (id, tmdb_id, title) in &rows {
        let data = json!({"id":tmdb_id,"title":title,"release_date":"1985-01-01","keywords":[{"id":tmdb_id,"name":format!("Keyword {tmdb_id}")}],"crew":[{"id":7,"name":"A Director","job":"Director","department":"Directing"},{"id":8,"name":"A Producer","job":"Producer","department":"Production"}],"metadata_coverage":[{"field":"title","scope":"movie","fetched_at":chrono::Utc::now().timestamp()},{"field":"release_date","scope":"movie","fetched_at":chrono::Utc::now().timestamp()},{"field":"crew","scope":"movie","fetched_at":chrono::Utc::now().timestamp()}]});
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())").bind(id).bind(tmdb_id).bind(data).execute(&pool).await.unwrap();
    }
    let repo = PostgresQueryRepository::new(pool.clone());
    let people = repo
        .lookup_query_entities(&f.corpus, QueryEntityKind::Person, "A Director")
        .await
        .unwrap();
    assert_eq!(people.entities.len(), 1);
    assert_eq!(people.entities[0].id, 7);
    assert!(people.missing_metadata);
    let keywords = repo
        .lookup_query_entities(&f.corpus, QueryEntityKind::Keyword, "Keyword")
        .await
        .unwrap();
    assert_eq!(keywords.entities.len(), 24);
    assert!(keywords.truncated);
    assert!(!keywords.complete);

    let expression=compile_builder("era(1980,1989) and credit(person=7,kind='crew',job='Director') and not credit(person=7,kind='crew',job='Producer')").unwrap();
    let query = MediaQuery {
        expression: Some(expression.clone()),
        pagination: Pagination {
            offset: 0,
            limit: 100,
        },
        ..Default::default()
    };
    assert!(
        repo.query_media(&query).await.is_err(),
        "uncapability-gated legacy query must reject AST"
    );
    let all = repo
        .query_media_authorized(&query, &f.corpus)
        .await
        .unwrap();
    assert_eq!(
        all.len(),
        35,
        "all qualifying matches survive the legacy default count"
    );
    let page = repo
        .query_media_authorized(
            &MediaQuery {
                pagination: Pagination {
                    offset: 12,
                    limit: 9,
                },
                ..query.clone()
            },
            &f.corpus,
        )
        .await
        .unwrap();
    assert_eq!(
        page.iter().map(|v| v.id).collect::<Vec<_>>(),
        all[12..21].iter().map(|v| v.id).collect::<Vec<_>>()
    );
    let ids: Vec<_> = all.iter().map(|v| v.id).collect();
    let projected = repo.query_metadata_for_ids(&f.corpus, &ids).await.unwrap();
    assert_eq!(projected.len(), 35);
    assert!(
        projected
            .iter()
            .all(|(_, m)| expression.evaluate(m).truth == TruthValue::True),
        "Discover and library evaluate identical metadata and expression"
    );
    let hidden_id = hidden.request.pinned_media_ids[0];
    assert!(
        repo.query_metadata_for_ids(&f.corpus, &[hidden_id])
            .await
            .unwrap()
            .is_empty()
    );
    let unknown = repo
        .query_media_authorized(
            &MediaQuery {
                expression: Some(
                    compile_builder("not eq('keyword','war')").unwrap(),
                ),
                ..query.clone()
            },
            &f.corpus,
        )
        .await
        .unwrap();
    assert!(
        unknown.is_empty(),
        "unfetched keyword absence cannot satisfy NOT"
    );
    let mut tx = pool.begin().await.unwrap();
    let exact=ferrex_core::database::repositories::query_expression::query_metadata_for_ids_in_connection(&mut tx,&f.corpus,&ids[..2]).await.unwrap();
    assert_eq!(exact.len(), 2);
    tx.rollback().await.unwrap();
    sqlx::query("UPDATE media_files SET is_available=false WHERE media_id=$1")
        .bind(ids[0].as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        repo.query_metadata_for_ids(&f.corpus, &ids[..1])
            .await
            .unwrap()
            .is_empty(),
        "availability fencing applies during revalidation"
    );
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn existing_apply_clear_path_matches_discovery_for_movies_and_series(
    pool: PgPool,
) {
    use ferrex_core::{
        api::types::{FilterIndicesRequest, ScalarRange},
        database::{
            repositories::indices::PostgresIndicesRepository,
            repository_ports::indices::IndicesRepository,
        },
        query::types::MediaTypeFilter,
    };
    let f = fixture(&pool, 12).await;
    let now = chrono::Utc::now().timestamp();
    let movie_library = f.request.library_ids[0];
    let movie_rows:Vec<(Uuid,i64,String)>=sqlx::query_as("SELECT id,tmdb_id,title FROM movie_references WHERE library_id=$1 ORDER BY lower(title),id").bind(movie_library.0).fetch_all(&pool).await.unwrap();
    for (id, tmdb, title) in &movie_rows {
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('movie',$1,$2,$3,now())").bind(id).bind(tmdb).bind(json!({"title":title,"release_date":"1984-01-01","metadata_coverage":[{"field":"release_date","scope":"movie","fetched_at":now}]})).execute(&pool).await.unwrap();
    }
    let repo = PostgresIndicesRepository::new(pool.clone());
    repo.rebuild_movie_sort_positions(movie_library)
        .await
        .unwrap();
    let spec = FilterIndicesRequest {
        media_type: Some(MediaTypeFilter::Movie),
        genres: vec![],
        year_range: Some(ScalarRange::new(1980, 1989)),
        rating_range: None,
        resolution_range: None,
        watch_status: None,
        search: None,
        sort: None,
        order: None,
    };
    let selected = repo
        .fetch_filtered_indices_authorized(
            &f.corpus,
            movie_library,
            MediaTypeFilter::Movie,
            &spec,
        )
        .await
        .unwrap();
    assert_eq!(selected, (0..12).collect::<Vec<_>>());
    let tv = LibraryId(Uuid::new_v4());
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,'series query fixture','tvshows',ARRAY['/tmp'])").bind(tv.0).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO account_library_grants(account_id,library_id) VALUES($1,$2)").bind(f.owner).bind(tv.0).execute(&pool).await.unwrap();
    let mut series_ids = vec![];
    for (n, start, end) in [
        (0, "1978-01-01", Some("1983-01-01")),
        (1, "1991-01-01", Some("1995-01-01")),
        (2, "1985-01-01", None),
    ] {
        let id = Uuid::new_v4();
        let season = Uuid::new_v4();
        let episode = Uuid::new_v4();
        let file = Uuid::new_v4();
        let tmdb = 9000i64 + n;
        series_ids.push(MediaID::Series(ferrex_model::SeriesID(id)));
        sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title) VALUES($1,$2,$3,$4)").bind(id).bind(tv.0).bind(tmdb).bind(format!("Series {n}")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO season_references(id,series_id,season_number,tmdb_series_id,library_id) VALUES($1,$2,1,$3,$4)").bind(season).bind(id).bind(tmdb).bind(tv.0).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available) VALUES($1,$2,$3,'episode',$4,'episode.mkv',100,true)").bind(file).bind(tv.0).bind(episode).bind(format!("/tmp/{file}.mkv")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) VALUES($1,$2,$3,$4,1,1,$5)").bind(episode).bind(id).bind(season).bind(file).bind(tmdb).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) VALUES('series',$1,$2,$3,now())").bind(id).bind(tmdb).bind(json!({"name":format!("Series {n}"),"first_air_date":start,"last_air_date":end,"metadata_coverage":[{"field":"series_dates","scope":"series","fetched_at":now}]})).execute(&pool).await.unwrap();
    }
    let corpus = f.access.resolve_corpus(f.owner).await.unwrap();
    let spec = FilterIndicesRequest {
        media_type: Some(MediaTypeFilter::Series),
        ..spec
    };
    let selected = repo
        .fetch_filtered_indices_authorized(
            &corpus,
            tv,
            MediaTypeFilter::Series,
            &spec,
        )
        .await
        .unwrap();
    assert_eq!(
        selected,
        vec![0, 2],
        "series overlap includes original run and a verified premiere inside era"
    );
    let query = PostgresQueryRepository::new(pool.clone());
    let metadata = query
        .query_metadata_for_ids(&corpus, &series_ids)
        .await
        .unwrap();
    let expected: Vec<_> = series_ids
        .iter()
        .enumerate()
        .filter(|(_, id)| {
            metadata.iter().any(|(actual, m)| {
                actual == *id
                    && era_expression(1980, 1989).evaluate(m).truth
                        == TruthValue::True
            })
        })
        .map(|(i, _)| i as u32)
        .collect();
    assert_eq!(selected, expected);
    let clear = FilterIndicesRequest {
        year_range: None,
        ..spec
    };
    assert_eq!(
        repo.fetch_filtered_indices_authorized(
            &corpus,
            tv,
            MediaTypeFilter::Series,
            &clear
        )
        .await
        .unwrap(),
        vec![0, 1, 2]
    );
    assert!(
        repo.fetch_filtered_indices_authorized(
            &f.corpus,
            tv,
            MediaTypeFilter::Series,
            &clear
        )
        .await
        .unwrap()
        .is_empty(),
        "captured authority cannot widen to later grants"
    );
}
