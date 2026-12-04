//! Opt-in release acceptance against 30,000 works and 90,000 episodes.
//! Uses the real account corpus, matching, grouping, and card hydration paths.
//! Run through `ferrex-dev check` with `--profile release-server` to measure
//! shipping latency rather than unoptimized test-code overhead.
use ferrex_core::{
    api::types::search::GlobalSearchRequest,
    database::{
        repositories::{
            content_access::PostgresContentAccessRepository,
            query::PostgresQueryRepository,
        },
        repository_ports::{
            content_access::ContentAccessRepository, query::QueryRepository,
        },
    },
};
use ferrex_model::{MediaID, MovieID};
use sqlx::PgPool;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
#[ignore = "optimized release scale acceptance: 30k works, 90k episodes, warm p95 below 750ms"]
async fn global_search_30k_works_90k_episodes_warm_p95(pool: PgPool) {
    assert!(
        !cfg!(debug_assertions),
        "Run this latency acceptance with --profile release-server"
    );
    let account = Uuid::new_v4();
    let library = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Scale fixture')")
        .bind(account).bind(format!("scale-{account}")).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths) VALUES($1,$2,'movies',ARRAY['/tmp'])")
        .bind(library).bind(format!("Scale {library}")).execute(&pool).await.unwrap();
    // One bulk fixture per entity avoids making setup time a search measurement.
    sqlx::query("CREATE TABLE scale_search_works AS SELECT n, 'movie'::text kind, md5('scale-movie-'||n)::uuid id, md5('scale-movie-file-'||n)::uuid file_id, md5('scale-movie-poster-'||n)::uuid image_id, 'Archive Film '||lpad(n::text,6,'0') title FROM generate_series(1,20000) n UNION ALL SELECT n, 'series', md5('scale-series-'||n)::uuid, NULL::uuid, md5('scale-series-poster-'||n)::uuid, 'Archive Series '||lpad(n::text,6,'0') FROM generate_series(1,10000) n")
        .execute(&pool).await.unwrap();
    sqlx::query("CREATE TABLE scale_search_episodes AS SELECT n, md5('scale-episode-'||n)::uuid id, md5('scale-episode-file-'||n)::uuid file_id, md5('scale-series-'||(((n-1)/9)+1))::uuid series_id, md5('scale-season-'||(((n-1)/9)+1))::uuid season_id, ((n-1)%9)+1 number, 100000+(((n-1)/9)+1) tmdb_series_id FROM generate_series(1,90000) n")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,is_available,technical_metadata) SELECT file_id,$1,id,'movie'::media_type,'/tmp/'||id||'.mkv',id||'.mkv',100,true,'{\"height\":1080}'::jsonb FROM scale_search_works WHERE kind='movie' UNION ALL SELECT file_id,$1,id,'episode'::media_type,'/tmp/'||id||'.mkv',id||'.mkv',100,true,'{\"height\":1080}'::jsonb FROM scale_search_episodes")
        .bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) SELECT id,$1,file_id,n,title,1 FROM scale_search_works WHERE kind='movie'")
        .bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO series(id,library_id,title,tmdb_id,created_at) SELECT id,$1,title,100000+n,now() FROM scale_search_works WHERE kind='series'")
        .bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id) SELECT md5('scale-season-'||n)::uuid,id,$1,1,100000+n FROM scale_search_works WHERE kind='series'")
        .bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) SELECT id,series_id,season_id,file_id,1,number::smallint,tmdb_series_id FROM scale_search_episodes")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) SELECT image_id,'poster','/'||image_id||'.jpg',id,kind::media_type,600,900,0,0 FROM scale_search_works")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id,release_date,vote_average) SELECT id,$1,1,n,title,image_id,'2024-01-01',8 FROM scale_search_works WHERE kind='movie'")
        .bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id,first_air_date,vote_average) SELECT id,100000+n,title,image_id,'2024-01-01',8 FROM scale_search_works WHERE kind='series'")
        .execute(&pool).await.unwrap();
    sqlx::query("UPDATE movie_metadata SET original_title=CASE WHEN tmdb_id%4=0 THEN 'Cinéma '||title ELSE title END")
        .execute(&pool).await.unwrap();
    sqlx::query("UPDATE series_metadata SET original_name=CASE WHEN tmdb_id%4=0 THEN 'Télévision '||name ELSE name END")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_alternative_titles(movie_id,library_id,batch_id,iso_3166_1,title) SELECT id,$1,1,'US','Catalog Film '||lpad(n::text,6,'0') FROM scale_search_works WHERE kind='movie'")
        .bind(library).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number,air_date,vote_average) SELECT id,200000+n,'Landing',1,number,'2024-01-01',8 FROM scale_search_episodes")
        .execute(&pool).await.unwrap();
    let person = Uuid::new_v4();
    sqlx::query("INSERT INTO persons(id,tmdb_id,name) VALUES($1,900001,'Sigourney Weaver')")
        .bind(person).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO movie_cast(movie_id,library_id,batch_id,person_tmdb_id,person_id,character) SELECT id,$1,1,900001,$2,'Lead' FROM scale_search_works WHERE kind='movie' AND n<=100")
        .bind(library).bind(person).execute(&pool).await.unwrap();
    for table in [
        "media_files",
        "movie_references",
        "series",
        "episode_references",
        "movie_metadata",
        "movie_alternative_titles",
        "series_metadata",
        "episode_metadata",
        "movie_cast",
    ] {
        sqlx::query(&format!("ANALYZE {table}"))
            .execute(&pool)
            .await
            .unwrap();
    }
    let corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(account)
        .await
        .unwrap();
    let repository = PostgresQueryRepository::new(pool.clone());
    let expected_movie: Uuid = sqlx::query_scalar(
        "SELECT id FROM scale_search_works WHERE kind='movie' AND n=10000",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let cases = [
        ("Archive Film 010000", 1),
        ("Landing", 10000),
        ("Sigourney Weaver", 100),
        ("Archive", 30000),
        ("Árchive", 30000),
        ("Catalog Film 010000", 1),
    ];
    let mut exceeded = Vec::new();
    for (text, count) in cases {
        let mut request = GlobalSearchRequest::new(text);
        request.page_size = 20;
        let first = repository.global_search(&request, &corpus).await.unwrap();
        assert_eq!(first.total_groups, count, "{text}");
        if text == "Archive Film 010000" || text == "Catalog Film 010000" {
            assert_eq!(
                first.groups[0].card.media_id,
                MediaID::Movie(MovieID(expected_movie))
            );
        }
        if text == "Landing" {
            assert!(first.groups.iter().all(|group| {
                group.total_matching_episodes == 9
                    && group.episodes.len() == 8
                    && group.primary_match.is_none()
            }));
        }
        if let Some(cursor) = first.next_cursor {
            request.cursor = Some(cursor);
            let next =
                repository.global_search(&request, &corpus).await.unwrap();
            assert!(next.groups.iter().all(|group| {
                first.groups.iter().all(|old| old.id != group.id)
            }));
            request.cursor = None;
        }
        for _ in 0..3 {
            repository.global_search(&request, &corpus).await.unwrap();
        }
        let mut samples = Vec::new();
        for _ in 0..20 {
            let started = Instant::now();
            repository.global_search(&request, &corpus).await.unwrap();
            samples.push(started.elapsed());
        }
        samples.sort();
        let p95 = samples[18];
        eprintln!(
            "30k works / 90k episodes; query={text:?}; page_size=20; warm n=20; p95={p95:?}"
        );
        if p95 >= Duration::from_millis(750) {
            exceeded.push((text, p95));
        }
    }
    assert!(
        exceeded.is_empty(),
        "warm global search p95 exceeded 750ms: {exceeded:?}"
    );
}
