//! Shared rich, permission-separated catalog fixture; no production data.
use anyhow::Result;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;
fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
pub async fn seed(
    pool: &PgPool,
    movies: Uuid,
    series: Uuid,
    hidden: Uuid,
) -> Result<()> {
    for (library, kind) in
        [(movies, "movies"), (series, "tvshows"), (hidden, "movies")]
    {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,$2,ARRAY[$2],false,false)").bind(library).bind(kind).execute(pool).await?;
    }
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata,discovered_at,created_at) SELECT lpad(to_hex(10000+n),32,'0')::uuid,$1,lpad(to_hex(n),32,'0')::uuid,'movie','/fixture/'||n,n||'.mkv',10000+n,jsonb_build_object('height',CASE WHEN n%2=1 THEN 1080 ELSE 2160 END,'bitrate',1000+n),'2020-01-01'::timestamptz+n*interval '1 day','2021-01-01'::timestamptz+n*interval '1 day' FROM generate_series(1,2796) n").bind(movies).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) SELECT lpad(to_hex(n),32,'0')::uuid,$1,lpad(to_hex(10000+n),32,'0')::uuid,n,'Catalogue '||lpad(n::text,4,'0'),CASE WHEN n<=2 THEN NULL ELSE (n-1)/100+1 END FROM generate_series(1,2796) n").bind(movies).execute(pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title,discovered_at,created_at) SELECT lpad(to_hex(CASE WHEN n=2797 THEN 1 ELSE n END),32,'0')::uuid,$1,n,'Catalogue '||lpad(n::text,4,'0'),'2020-01-01'::timestamptz+n*interval '1 day','2021-01-01'::timestamptz+n*interval '1 day' FROM generate_series(2797,3210) n").bind(series).execute(pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id) SELECT lpad(to_hex(20000+n),32,'0')::uuid,lpad(to_hex(CASE WHEN n=2797 THEN 1 ELSE n END),32,'0')::uuid,$1,1,n FROM generate_series(2797,3210) n").bind(series).execute(pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata) SELECT lpad(to_hex(10000+n),32,'0')::uuid,$1,lpad(to_hex(30000+n),32,'0')::uuid,'episode','/fixture/'||n,n||'.mkv',10000+n,jsonb_build_object('height',CASE WHEN n%2=1 THEN 1080 ELSE 2160 END) FROM generate_series(2797,3210) n").bind(series).execute(pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id) SELECT lpad(to_hex(30000+n),32,'0')::uuid,lpad(to_hex(CASE WHEN n=2797 THEN 1 ELSE n END),32,'0')::uuid,lpad(to_hex(20000+n),32,'0')::uuid,lpad(to_hex(10000+n),32,'0')::uuid,1,1,n FROM generate_series(2797,3210) n").execute(pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) SELECT lpad(to_hex(60000+n),32,'0')::uuid,'poster','/fixture/season-'||n||'.jpg',lpad(to_hex(20000+n),32,'0')::uuid,'season',100,150,0,0 FROM generate_series(2797,3210) n").execute(pool).await?;
    sqlx::query("INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id) SELECT lpad(to_hex(20000+n),32,'0')::uuid,n,'Season 1',lpad(to_hex(60000+n),32,'0')::uuid FROM generate_series(2797,3210) n").execute(pool).await?;
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number) SELECT lpad(to_hex(30000+n),32,'0')::uuid,n,'Episode 1',1,1 FROM generate_series(2797,3210) n").execute(pool).await?;
    let cast=(0..128).map(|n|json!({"id":n+1,"name":format!("Fixture actor {n} {}","a".repeat(120)),"character":format!("Fixture role {n} {}","r".repeat(200)),"order":n})).collect::<Vec<_>>();
    let movie_details = json!({"id":1,"title":"Fixture","images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"cast":cast,"crew":[],"external_ids":{}});
    let series_details = json!({"id":1,"name":"Fixture","images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"cast":cast,"crew":[],"external_ids":{}});
    let padding = 102500usize
        .saturating_sub(serde_json::to_vec(&movie_details)?.len())
        as i32;
    // 329 MB logical metadata payload. The padding models unused hydrated details;
    // warm index queries never decode it. This is a fixture, not production data.
    sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) SELECT CASE WHEN n<=2796 THEN 'movie' ELSE 'series' END,lpad(to_hex(CASE WHEN n=2797 THEN 1 ELSE n END),32,'0')::uuid,n,(CASE WHEN n<=2796 THEN $1::jsonb ELSE $2::jsonb END)||jsonb_build_object('overview','space voyage','release_date',(2000+n%20)||'-01-01','first_air_date',(2000+n%20)||'-01-01','vote_average',(n%10)::float,'runtime',n,'popularity',n,'content_rating',CASE WHEN n%2=1 THEN 'PG' ELSE 'R' END,'genres',jsonb_build_array(jsonb_build_object('id',28,'name',CASE WHEN n%2=1 THEN 'Action' ELSE 'Drama' END)),'unused_fixture_metadata',repeat('x',$3)),now() FROM generate_series(1,3210) n").bind(movie_details).bind(series_details).bind(padding).execute(pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/hidden','hidden',1)").bind(id(99999)).bind(hidden).bind(id(99998)).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$2,$3,99998,'PRIVATE')").bind(id(99998)).bind(hidden).bind(id(99999)).execute(pool).await?;
    Ok(())
}

/// Explicit maintenance outside the HTTP request under test. Background worker
/// concurrency and restart are exercised separately in catalog_background_routes.
pub async fn refresh(pool: &PgPool) -> Result<()> {
    use ferrex_core::database::catalog_projection::{publish, stage_next};
    let mut connection = pool.acquire().await?;
    while let Some(staged) = stage_next(&mut connection).await? {
        publish(pool, staged).await?;
    }
    Ok(())
}
