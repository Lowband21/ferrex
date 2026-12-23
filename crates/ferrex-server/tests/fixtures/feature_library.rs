//! Same colliding film and TV IDs, metadata and watch rows in server and app trials.
use super::fixture::{self, Libraries, id};
use anyhow::Result;
use sqlx::PgPool;
use uuid::Uuid;

pub(super) async fn seed_feature_library(pool: &PgPool) -> Result<Libraries> {
    let libraries = Libraries::new();
    fixture::seed(pool, libraries, 3, 1, false).await?;
    // Home needs only the snapshot. Search and the episode reference loader
    // also use normalized series, season and episode details.
    for (kind, key) in [("series", id(1)), ("season", fixture::season(1))] {
        let poster = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt)
             VALUES($1,'poster',$2,$3,$4::media_type,100,150,0,0)"
        ).bind(poster).bind(format!("/fixture/{kind}.jpg")).bind(key).bind(kind).execute(pool).await?;
        let statement = if kind == "series" {
            "INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) VALUES($1,1000001,'Alpha',$2)"
        } else {
            "INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id) VALUES($1,2000001,'Season 1',$2)"
        };
        sqlx::query(statement)
            .bind(key)
            .bind(poster)
            .execute(pool)
            .await?;
    }
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,name,season_number,episode_number) VALUES($1,3000001,'Opening',1,1)")
        .bind(fixture::episode(1,1)).execute(pool).await?;
    fixture::refresh(pool).await?;
    Ok(libraries)
}

pub(super) async fn history(
    pool: &PgPool,
    owner: Uuid,
) -> Result<(serde_json::Value, serde_json::Value)> {
    Ok(sqlx::query_as("SELECT (SELECT to_jsonb(m) FROM user_watch_progress m WHERE m.user_id=$1),
                            (SELECT to_jsonb(e) FROM user_episode_state e WHERE e.user_id=$1)")
        .bind(owner).fetch_one(pool).await?)
}
