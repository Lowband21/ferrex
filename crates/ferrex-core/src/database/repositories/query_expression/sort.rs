//! Supplemental ordinary-library sort facts, shared by Browse and saved queries.
use super::*;
use std::collections::HashMap;

pub(super) struct SortFacts {
    size: Option<i64>,
    watched: Option<i64>,
    popularity: Option<f64>,
}
impl SortFacts {
    pub(super) fn value(&self, sort: SortBy) -> Option<QueryValue> {
        match sort {
            SortBy::FileSize => self.size.map(QueryValue::Integer),
            SortBy::LastWatched => self.watched.map(QueryValue::Integer),
            SortBy::Popularity => self.popularity.map(QueryValue::Number),
            _ => None,
        }
    }
}
pub(super) async fn facts_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    ids: &[MediaID],
) -> Result<HashMap<MediaID, SortFacts>> {
    let libraries =
        corpus.library_ids().iter().map(|v| v.0).collect::<Vec<_>>();
    let mut out = HashMap::new();
    for chunk in ids.chunks(512) {
        let keys = chunk.iter().map(|id| *id.as_uuid()).collect::<Vec<_>>();
        let rows = sqlx::query!(r#"WITH visible AS (
            SELECT mr.id,'movie'::text kind,mf.file_size::bigint bytes,ARRAY[mr.id] watch_ids
            FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id
            WHERE mr.id=ANY($1) AND mr.library_id=ANY($2) AND mf.is_available AND mf.tombstoned_at IS NULL
            UNION ALL
            SELECT s.id,'series',sum(mf.file_size)::bigint,array_agg(er.id)
            FROM series s JOIN episode_references er ON er.series_id=s.id
            JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id
            WHERE s.id=ANY($1) AND s.library_id=ANY($2) AND mf.is_available AND mf.tombstoned_at IS NULL GROUP BY s.id
            UNION ALL
            SELECT er.id,'episode',mf.file_size::bigint,ARRAY[er.id]
            FROM episode_references er JOIN series s ON s.id=er.series_id
            JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id
            WHERE er.id=ANY($1) AND s.library_id=ANY($2) AND mf.is_available AND mf.tombstoned_at IS NULL
        ) SELECT v.id AS "id!",v.kind AS "kind!",v.bytes AS "bytes?",snap.payload AS "payload?",
          GREATEST((SELECT max(p.last_watched) FROM user_watch_progress p WHERE p.user_id=$3 AND p.media_uuid=ANY(v.watch_ids)
                      AND ferrex.watch_source_current(p.ending_file_id,p.ending_source_revision)),
                   (SELECT max(c.completed_at) FROM ferrex.completed_watch_titles c WHERE c.user_id=$3 AND (c.media_uuid=v.id OR c.media_uuid=ANY(v.watch_ids)))) AS "watched?"
          FROM visible v LEFT JOIN media_metadata_snapshots snap ON snap.media_kind=v.kind AND snap.media_id=v.id"#,
          &keys, &libraries, corpus.account_id()).fetch_all(&mut *connection).await?;
        for row in rows {
            let id = match row.kind.as_str() {
                "movie" => MediaID::Movie(MovieID(row.id)),
                "series" => MediaID::Series(SeriesID(row.id)),
                _ => MediaID::Episode(EpisodeID(row.id)),
            };
            if chunk.contains(&id) {
                let popularity = row
                    .payload
                    .as_ref()
                    .and_then(|v| v.get("popularity"))
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite());
                out.insert(
                    id,
                    SortFacts {
                        size: row.bytes,
                        watched: row.watched,
                        popularity,
                    },
                );
            }
        }
    }
    if super::super::global_watch_projection::is_ready_on(
        connection,
        corpus.account_id(),
    )
    .await?
    {
        let global = super::super::global_watch_projection::read_on(
            connection, corpus, ids,
        )
        .await?;
        for (id, facts) in &mut out {
            facts.watched = global.get(id).and_then(|f| f.last_completed_at);
        }
    }
    Ok(out)
}
