//! Global badge/filter facts, separate from ordinary playback progress.
use crate::{domain::content_access::AuthorizedCorpus, error::Result};
use ferrex_model::{EpisodeID, MediaID, MovieID, SeriesID};
use sqlx::PgConnection;
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Default)]
pub(super) struct GlobalWatchFacts {
    pub watched: bool,
    pub any_watched: bool,
    pub last_completed_at: Option<i64>,
}

/// The setup owner switches this account once, in the bounded seed transaction.
/// It is an authority boundary, not a per-item fallback or backfill worker.
pub(super) async fn is_ready_on(
    connection: &mut PgConnection,
    owner: Uuid,
) -> Result<bool> {
    Ok(sqlx::query_scalar!(
        "SELECT global_watch_ready FROM catalog_index_watch_sequence WHERE account_id=$1", owner
    ).fetch_one(connection).await?)
}

struct Row {
    id: Uuid,
    kind: String,
    watched: bool,
    any_watched: bool,
    last_completed_at: Option<i64>,
}

/// Only authorized, available concrete references can supply canonical keys.
/// Series status summarizes distinct available episode identities, never a
/// series completion count. Invalid identities cannot borrow another title's
/// state, and an unknown episode prevents an all-watched summary.
pub(super) async fn read_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    ids: &[MediaID],
) -> Result<HashMap<MediaID, GlobalWatchFacts>> {
    let libraries = corpus
        .library_ids()
        .iter()
        .map(|id| id.0)
        .collect::<Vec<_>>();
    let mut out = HashMap::new();
    for chunk in ids.chunks(512) {
        let movies = chunk
            .iter()
            .filter_map(|id| match id {
                MediaID::Movie(id) => Some(id.0),
                _ => None,
            })
            .collect::<Vec<_>>();
        let series = chunk
            .iter()
            .filter_map(|id| match id {
                MediaID::Series(id) => Some(id.0),
                _ => None,
            })
            .collect::<Vec<_>>();
        let episodes = chunk
            .iter()
            .filter_map(|id| match id {
                MediaID::Episode(id) => Some(id.0),
                _ => None,
            })
            .collect::<Vec<_>>();
        let rows = sqlx::query_as!(Row, r#"
            WITH targets AS (
                SELECT mr.id,'movie'::text kind,
                  CASE WHEN mr.tmdb_id>0 THEN 'v1:tmdb:movie:'||mr.tmdb_id END canonical_key
                FROM movie_references mr JOIN media_files f ON f.id=mr.file_id AND f.library_id=mr.library_id
                WHERE mr.id=ANY($1) AND mr.library_id=ANY($4) AND f.is_available AND f.tombstoned_at IS NULL
                UNION ALL
                SELECT s.id,'series',CASE WHEN er.tmdb_series_id>0 AND er.season_number>=0 AND er.episode_number>=0
                  THEN 'v1:tmdb:episode:'||er.tmdb_series_id||':'||er.season_number||':'||er.episode_number END
                FROM series s JOIN episode_references er ON er.series_id=s.id
                JOIN media_files f ON f.id=er.file_id AND f.library_id=s.library_id
                WHERE s.id=ANY($2) AND s.library_id=ANY($4) AND f.is_available AND f.tombstoned_at IS NULL
                UNION ALL
                SELECT er.id,'episode',CASE WHEN er.tmdb_series_id>0 AND er.season_number>=0 AND er.episode_number>=0
                  THEN 'v1:tmdb:episode:'||er.tmdb_series_id||':'||er.season_number||':'||er.episode_number END
                FROM episode_references er JOIN series s ON s.id=er.series_id
                JOIN media_files f ON f.id=er.file_id AND f.library_id=s.library_id
                WHERE er.id=ANY($3) AND s.library_id=ANY($4) AND f.is_available AND f.tombstoned_at IS NULL
            ), identities AS (SELECT DISTINCT id,kind,canonical_key FROM targets)
            SELECT t.id AS "id!",t.kind AS "kind!",bool_and(coalesce(g.is_watched,false)) AS "watched!",
              bool_or(coalesce(g.is_watched,false)) AS "any_watched!",max(g.last_completed_at) AS "last_completed_at?"
            FROM identities t LEFT JOIN user_global_watch_state g
              ON g.owner_id=$5 AND g.canonical_media_key=t.canonical_key
            GROUP BY t.id,t.kind
        "#, &movies, &series, &episodes, &libraries, corpus.account_id())
          .fetch_all(&mut *connection).await?;
        for row in rows {
            let id = match row.kind.as_str() {
                "movie" => MediaID::Movie(MovieID(row.id)),
                "series" => MediaID::Series(SeriesID(row.id)),
                _ => MediaID::Episode(EpisodeID(row.id)),
            };
            out.insert(
                id,
                GlobalWatchFacts {
                    watched: row.watched,
                    any_watched: row.any_watched,
                    last_completed_at: row.last_completed_at,
                },
            );
        }
    }
    Ok(out)
}
