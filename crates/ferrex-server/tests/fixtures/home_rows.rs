//! Owned Home fixtures: typed collisions, real file/season parents and snapshots.
use anyhow::Result;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

pub fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
pub fn movie_file(n: u128) -> Uuid {
    id(100_000 + n)
}
pub fn season(n: u128) -> Uuid {
    id(200_000 + n)
}
pub fn episode(s: u128, e: u128) -> Uuid {
    id(300_000 + s * 10 + e)
}
pub fn episode_file(s: u128, e: u128) -> Uuid {
    id(400_000 + s * 10 + e)
}

#[derive(Clone, Copy)]
pub struct Libraries {
    pub movies: Uuid,
    pub series: Uuid,
    pub hidden: Uuid,
    pub empty: Uuid,
}
impl Libraries {
    pub fn new() -> Self {
        Self {
            movies: Uuid::now_v7(),
            series: Uuid::now_v7(),
            hidden: Uuid::now_v7(),
            empty: Uuid::now_v7(),
        }
    }
}

pub async fn seed(
    pool: &PgPool,
    libraries: Libraries,
    movies: i32,
    series: i32,
    rich: bool,
) -> Result<()> {
    for (library, kind) in [
        (libraries.movies, "movies"),
        (libraries.series, "tvshows"),
        (libraries.hidden, "movies"),
        (libraries.empty, "movies"),
    ] {
        sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,$1::text,$2,ARRAY['owned-home-fixture'],false,false)").bind(library).bind(kind).execute(pool).await?;
    }
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata,discovered_at,created_at) SELECT lpad(to_hex(100000+n),32,'0')::uuid,$1,lpad(to_hex(n),32,'0')::uuid,'movie','/home-fixture/movie/'||n,n||'.mkv',10000+n,jsonb_build_object('height',CASE WHEN n%4=0 THEN NULL WHEN n%2=0 THEN 2160 ELSE 1080 END,'bitrate',CASE WHEN n%4=0 THEN NULL ELSE 1000+n END,'file_size',10000+n),'2020-01-01'::timestamptz+(n%5)*interval '1 day','2021-01-01'::timestamptz+(n%3)*interval '1 day' FROM generate_series(1,$2::integer) n").bind(libraries.movies).bind(movies).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title,batch_id) SELECT lpad(to_hex(n),32,'0')::uuid,$1,lpad(to_hex(100000+n),32,'0')::uuid,n,CASE n WHEN 1 THEN 'Alpha' WHEN 2 THEN 'alpha' ELSE 'Movie '||lpad(n::text,5,'0') END,1 FROM generate_series(1,$2::integer) n").bind(libraries.movies).bind(movies).execute(pool).await?;
    sqlx::query("INSERT INTO series(id,library_id,tmdb_id,title,discovered_at,created_at) SELECT lpad(to_hex(n),32,'0')::uuid,$1,1000000+n,CASE n WHEN 1 THEN 'Alpha' WHEN 2 THEN 'alpha' ELSE 'Series '||lpad(n::text,5,'0') END,'2020-01-01'::timestamptz+(n%5)*interval '1 day','2021-01-01'::timestamptz+(n%3)*interval '1 day' FROM generate_series(1,$2::integer) n").bind(libraries.series).bind(series).execute(pool).await?;
    sqlx::query("INSERT INTO season_references(id,series_id,library_id,season_number,tmdb_series_id) SELECT lpad(to_hex(200000+n),32,'0')::uuid,lpad(to_hex(n),32,'0')::uuid,$1,1,1000000+n FROM generate_series(1,$2::integer) n").bind(libraries.series).bind(series).execute(pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size,technical_metadata,discovered_at) SELECT lpad(to_hex(400000+n*10+ep),32,'0')::uuid,$1,lpad(to_hex(300000+n*10+ep),32,'0')::uuid,'episode','/home-fixture/series/'||n||'/'||ep,ep||'.mkv',1000+n,jsonb_build_object('height',2160,'file_size',1000+n),'2020-01-01'::timestamptz+ep*interval '1 day' FROM generate_series(1,$2::integer) n CROSS JOIN generate_series(1,3) ep").bind(libraries.series).bind(series).execute(pool).await?;
    sqlx::query("INSERT INTO episode_references(id,series_id,season_id,file_id,season_number,episode_number,tmdb_series_id,discovered_at) SELECT lpad(to_hex(300000+n*10+ep),32,'0')::uuid,lpad(to_hex(n),32,'0')::uuid,lpad(to_hex(200000+n),32,'0')::uuid,lpad(to_hex(400000+n*10+ep),32,'0')::uuid,1,ep,1000000+n,'2020-01-01'::timestamptz+ep*interval '1 day' FROM generate_series(1,$1::integer) n CROSS JOIN generate_series(1,3) ep").bind(series).execute(pool).await?;
    let cast = if rich {
        (0..128).map(|n|json!({"id":n+1,"name":format!("Actor {n} {}","a".repeat(120)),"character":format!("Role {n} {}","r".repeat(200)),"order":n})).collect::<Vec<_>>()
    } else {
        vec![]
    };
    let base = json!({"id":1,"title":"Fixture","name":"Fixture","images":{"posters":[],"backdrops":[],"logos":[],"stills":[]},"cast":cast,"crew":[],"external_ids":{},"unused_fixture_metadata":if rich {"x".repeat(52000)} else {String::new()}});
    for (kind, count) in [("movie", movies), ("series", series)] {
        sqlx::query("INSERT INTO media_metadata_snapshots(media_kind,media_id,tmdb_id,payload,fetched_at) SELECT $1,lpad(to_hex(n),32,'0')::uuid,CASE WHEN $1='movie' THEN n ELSE 1000000+n END,$3::jsonb||jsonb_build_object('overview',CASE WHEN n=3 THEN 'a 100%_literal space voyage' ELSE 'space voyage' END,'release_date',CASE WHEN n%4=0 THEN 'not-a-date' ELSE '2024-01-'||lpad((n%3+1)::text,2,'0') END,'first_air_date',CASE WHEN n%4=0 THEN 'not-a-date' ELSE '2024-01-'||lpad((n%3+1)::text,2,'0') END,'vote_average',CASE WHEN n%4=0 THEN NULL WHEN n=1 THEN 7.0000001 WHEN n=2 THEN 7.0000002 ELSE 5+n%5 END,'runtime',CASE WHEN n%4=0 THEN NULL ELSE 80+n END,'popularity',CASE WHEN n%4=0 THEN NULL ELSE n%3 END,'content_rating',CASE WHEN n%4=0 THEN E'\\t \\n' WHEN n%2=0 THEN E'\\tPG\\r' ELSE 'R' END,'genres',jsonb_build_array(jsonb_build_object('id',28,'name',CASE WHEN n%2=0 THEN 'Drama' ELSE 'Action' END))),now() FROM generate_series(1,$2::integer) n").bind(kind).bind(count).bind(&base).execute(pool).await?;
    }
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/home-fixture/hidden','hidden.mkv',1)").bind(movie_file(900_000)).bind(libraries.hidden).bind(id(900_000)).execute(pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$2,$3,900000,'PRIVATE HOME TITLE')").bind(id(900_000)).bind(libraries.hidden).bind(movie_file(900_000)).execute(pool).await?;
    Ok(())
}

pub async fn refresh(pool: &PgPool) -> Result<()> {
    use ferrex_core::database::catalog_projection::{publish, stage_next};
    let mut connection = pool.acquire().await?;
    while let Some(staged) = stage_next(&mut connection).await? {
        publish(pool, staged).await?;
    }
    Ok(())
}

pub async fn movie_progress(
    pool: &PgPool,
    owner: Uuid,
    key: Uuid,
    position: f32,
    duration: f32,
    last: i64,
    kind: i16,
) -> Result<()> {
    sqlx::query("INSERT INTO user_watch_progress(user_id,media_uuid,media_type,position,duration,last_watched,updated_at) VALUES($1,$2,$3,$4,$5,$6,$6) ON CONFLICT(user_id,media_uuid) DO UPDATE SET media_type=EXCLUDED.media_type,position=EXCLUDED.position,duration=EXCLUDED.duration,last_watched=EXCLUDED.last_watched,updated_at=EXCLUDED.updated_at").bind(owner).bind(key).bind(kind).bind(position).bind(duration).bind(last*1000).execute(pool).await?;
    Ok(())
}
pub async fn episode_progress(
    pool: &PgPool,
    owner: Uuid,
    s: i64,
    ep: i16,
    position: f32,
    duration: f32,
    last: i64,
    completed: bool,
    stale: Uuid,
) -> Result<()> {
    sqlx::query("INSERT INTO user_episode_state(user_id,tmdb_series_id,season_number,episode_number,position,duration,last_watched,is_completed,last_media_uuid) VALUES($1,$2,1,$3,$4,$5,$6,$7,$8) ON CONFLICT(user_id,tmdb_series_id,season_number,episode_number) DO UPDATE SET position=EXCLUDED.position,duration=EXCLUDED.duration,last_watched=EXCLUDED.last_watched,is_completed=EXCLUDED.is_completed,last_media_uuid=EXCLUDED.last_media_uuid").bind(owner).bind(1_000_000+s).bind(ep).bind(position).bind(duration).bind(last*1000).bind(completed).bind(stale).execute(pool).await?;
    Ok(())
}
