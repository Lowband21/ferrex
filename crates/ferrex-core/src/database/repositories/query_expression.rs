//! Authorized metadata projection and the shared library/Discover evaluator.
pub mod connection;
mod sort;
use super::query::PostgresQueryRepository;
use crate::{
    domain::content_access::AuthorizedCorpus,
    error::{MediaError, Result},
    query::{expression::*, types::*},
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID, SeriesID};
use serde_json::Value;
use sqlx::{PgConnection, types::Uuid};

fn invalid(message: impl Into<String>) -> MediaError {
    MediaError::InvalidMedia(message.into())
}
#[derive(Debug)]
struct AuthorizedQueryRow {
    id: Uuid,
    kind: String,
    title: String,
    discovered: i64,
    created: i64,
    payload: Option<Value>,
    resolution: Option<i32>,
    watch_status: Vec<String>,
}
impl AuthorizedQueryRow {
    fn media_id(&self) -> MediaID {
        match self.kind.as_str() {
            "movie" => MediaID::Movie(MovieID(self.id)),
            "series" => MediaID::Series(SeriesID(self.id)),
            _ => MediaID::Episode(EpisodeID(self.id)),
        }
    }
    fn metadata(&self) -> Result<QueryMetadata> {
        let mut metadata = metadata_from_snapshot(
            &self.kind,
            self.payload.as_ref().unwrap_or(&serde_json::json!({})),
        )
        .map_err(|e| invalid(e.to_string()))?;
        // Canonical title and user state are server-owned even before TMDB fetch.
        if !metadata.fields.contains_key(&QueryField::Title) {
            metadata.known(
                QueryField::Title,
                vec![QueryValue::Text(self.title.clone())],
            );
        }
        if let Some(height) = self.resolution {
            metadata.known(
                QueryField::Resolution,
                vec![QueryValue::Integer(height.into())],
            );
        }
        metadata.known(
            QueryField::WatchStatus,
            self.watch_status
                .iter()
                .cloned()
                .map(QueryValue::Text)
                .collect(),
        );
        Ok(metadata)
    }
}
async fn authorized_window(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    libraries: &[LibraryId],
    ids: Option<&[Uuid]>,
    after: Option<(&str, Uuid)>,
    use_watch_history: bool,
) -> Result<Vec<AuthorizedQueryRow>> {
    let libraries: Vec<_> = corpus
        .intersect_libraries(libraries)
        .iter()
        .map(|id| id.0)
        .collect();
    if libraries.is_empty() {
        return Ok(vec![]);
    }
    let after_kind = after.map(|v| v.0);
    let after_id = after.map(|v| v.1);
    // Discovery can scan the entire catalog. With history off, never
    // supply the viewer's identity to these status subqueries or fetch the
    // cross-library watch projection. The caller omits WatchStatus below.
    let viewer = use_watch_history.then(|| corpus.account_id());
    let mut rows=sqlx::query_as!(AuthorizedQueryRow,r#"
        WITH visible AS MATERIALIZED (
          (SELECT mr.id,'movie'::text kind,mr.title,EXTRACT(EPOCH FROM mr.discovered_at)::bigint discovered,EXTRACT(EPOCH FROM mr.created_at)::bigint created,(mf.technical_metadata->>'height')::int resolution,ARRAY[mr.id] watch_ids
          FROM movie_references mr JOIN ferrex.browse_video_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id
          WHERE mr.library_id=ANY($1) AND mf.is_available AND mf.tombstoned_at IS NULL AND ($3::uuid[] IS NULL OR mr.id=ANY($3))
          AND ($4::text IS NULL OR ('movie'::text,mr.id)>($4,$5::uuid)) ORDER BY mr.id LIMIT 256)
          UNION ALL
          (SELECT s.id,'series',s.title,EXTRACT(EPOCH FROM s.discovered_at)::bigint,EXTRACT(EPOCH FROM s.created_at)::bigint,
            (SELECT MAX((mf.technical_metadata->>'height')::int) FROM episode_references er JOIN ferrex.browse_video_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL),
            ARRAY(SELECT er.id FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL)
          FROM series s WHERE s.library_id=ANY($1) AND ($3::uuid[] IS NULL OR s.id=ANY($3))
          AND EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id WHERE er.series_id=s.id AND mf.is_available AND mf.tombstoned_at IS NULL)
          AND ($4::text IS NULL OR ('series'::text,s.id)>($4,$5::uuid)) ORDER BY s.id LIMIT 256)
          UNION ALL
          (SELECT er.id,'episode',COALESCE(em.name,'Episode ' || er.episode_number),EXTRACT(EPOCH FROM er.discovered_at)::bigint,EXTRACT(EPOCH FROM er.created_at)::bigint,(mf.technical_metadata->>'height')::int,ARRAY[er.id]
          FROM episode_references er JOIN series s ON s.id=er.series_id JOIN ferrex.browse_video_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id LEFT JOIN episode_metadata em ON em.episode_id=er.id
          WHERE s.library_id=ANY($1) AND mf.is_available AND mf.tombstoned_at IS NULL AND ($3::uuid[] IS NULL OR er.id=ANY($3))
          AND ($4::text IS NULL OR ('episode'::text,er.id)>($4,$5::uuid)) ORDER BY er.id LIMIT 256)
        )
        SELECT v.id AS "id!",v.kind AS "kind!",v.title AS "title!",COALESCE(v.discovered,0) AS "discovered!",COALESCE(v.created,0) AS "created!",v.resolution AS "resolution?",
          snap.payload AS "payload?",
          ARRAY[CASE WHEN EXISTS(SELECT 1 FROM ferrex.completed_watch_titles c WHERE c.user_id=$2 AND c.media_uuid=v.id)
            OR (cardinality(v.watch_ids)>0 AND NOT EXISTS(SELECT 1 FROM unnest(v.watch_ids) wid WHERE NOT EXISTS(SELECT 1 FROM ferrex.completed_watch_titles c WHERE c.user_id=$2 AND c.media_uuid=wid))) THEN 'completed'
          WHEN EXISTS(SELECT 1 FROM user_watch_progress p WHERE p.user_id=$2 AND p.media_uuid=ANY(v.watch_ids) AND p.position>0
               AND ferrex.watch_source_current(p.ending_file_id,p.ending_source_revision))
            OR EXISTS(SELECT 1 FROM ferrex.completed_watch_titles c WHERE c.user_id=$2 AND c.media_uuid=ANY(v.watch_ids)) THEN 'in_progress'
          ELSE 'unwatched' END] AS "watch_status!"
        FROM visible v LEFT JOIN media_metadata_snapshots snap ON snap.media_kind=v.kind AND snap.media_id=v.id
        WHERE ($4::text IS NULL OR (v.kind,v.id)>($4,$5::uuid)) ORDER BY v.kind,v.id LIMIT 256
    "#,&libraries,viewer,ids,after_kind,after_id).fetch_all(&mut *connection).await?;
    if use_watch_history
        && super::global_watch_projection::is_ready_on(
            connection,
            corpus.account_id(),
        )
        .await?
    {
        let ids = rows
            .iter()
            .map(AuthorizedQueryRow::media_id)
            .collect::<Vec<_>>();
        let global =
            super::global_watch_projection::read_on(connection, corpus, &ids)
                .await?;
        for row in &mut rows {
            let ordinary_partial = row
                .watch_status
                .iter()
                .any(|status| status == "in_progress");
            let facts = global.get(&row.media_id());
            row.watch_status.clear();
            if ordinary_partial {
                row.watch_status.push("in_progress".into());
            }
            if facts.is_some_and(|f| f.watched) {
                row.watch_status.push("completed".into());
            }
            if !ordinary_partial && !facts.is_some_and(|f| f.any_watched) {
                row.watch_status.push("unwatched".into());
            }
        }
    }
    Ok(rows)
}
/// Exact authorized IDs, projected on the caller's transaction connection. This
/// is also the Save revalidation seam: metadata/coverage changes alter the same
/// query projection that generated the reviewed result.
pub async fn query_metadata_for_ids_in_connection(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    ids: &[MediaID],
) -> Result<Vec<(MediaID, QueryMetadata)>> {
    project_metadata_for_ids(connection, corpus, ids, true, |_| {}).await
}

/// Discovery also needs to distinguish omitted provider snapshots from
/// snapshots with incomplete fields. Report that during the same scoped read.
pub(super) async fn project_metadata_for_ids(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    ids: &[MediaID],
    use_watch_history: bool,
    mut missing_snapshot: impl FnMut(MediaID),
) -> Result<Vec<(MediaID, QueryMetadata)>> {
    if ids.len() > 100_000 {
        return Err(invalid("Metadata request exceeds 100000 identities"));
    }
    let mut results = vec![];
    for chunk in ids.chunks(128) {
        let uuids: Vec<_> = chunk.iter().map(|id| *id.as_uuid()).collect();
        let mut after: Option<(String, Uuid)> = None;
        loop {
            let rows = authorized_window(
                connection,
                corpus,
                &[],
                Some(&uuids),
                after.as_ref().map(|v| (v.0.as_str(), v.1)),
                use_watch_history,
            )
            .await?;
            if rows.is_empty() {
                break;
            }
            for row in &rows {
                let id = row.media_id();
                if chunk.contains(&id) {
                    if row.payload.is_none() {
                        missing_snapshot(id);
                    }
                    let mut metadata = row.metadata()?;
                    if !use_watch_history {
                        metadata.fields.remove(&QueryField::WatchStatus);
                    }
                    results.push((id, metadata));
                }
            }
            let last = rows.last().unwrap();
            after = Some((last.kind.clone(), last.id));
            if rows.len() < 256 {
                break;
            }
        }
    }
    let series_ids: Vec<_> = results
        .iter()
        .filter_map(|(id, _)| match id {
            MediaID::Series(id) => Some(id.0),
            _ => None,
        })
        .collect();
    if !series_ids.is_empty() {
        // Only witnesses from already-authorized series and locally verified
        // episode identities may enlarge an actor-series match.
        let episodes=sqlx::query!(r#"SELECT er.series_id,er.id,snap.payload FROM episode_references er JOIN series s ON s.id=er.series_id JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id JOIN media_metadata_snapshots snap ON snap.media_kind='episode' AND snap.media_id=er.id WHERE er.series_id=ANY($1) ORDER BY er.series_id,er.id"#,&series_ids).fetch_all(&mut *connection).await?;
        for episode in episodes {
            if let Some((_, series)) = results.iter_mut().find(|(id, _)| {
                *id == MediaID::Series(SeriesID(episode.series_id))
            }) {
                let details =
                    metadata_from_snapshot("episode", &episode.payload)
                        .map_err(|e| invalid(e.to_string()))?;
                append_episode_credits(series, episode.id, &details);
            }
        }
    }
    Ok(results)
}
impl PostgresQueryRepository {
    pub async fn query_metadata_for_ids(
        &self,
        corpus: &AuthorizedCorpus,
        ids: &[MediaID],
    ) -> Result<Vec<(MediaID, QueryMetadata)>> {
        let mut connection = self.pool.acquire().await?;
        query_metadata_for_ids_in_connection(&mut connection, corpus, ids).await
    }
    pub async fn query_expression_authorized(
        &self,
        query: &MediaQuery,
        corpus: &AuthorizedCorpus,
    ) -> Result<Vec<MediaWithStatus>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
        )
        .execute(&mut *tx)
        .await?;
        let results = connection::evaluate_on(&mut tx, query, corpus).await?;
        tx.commit().await?;
        Ok(results)
    }
}

impl PostgresQueryRepository {
    /// Bind exact labels to unique identities in the requested libraries.
    /// Missing and ambiguous labels both remain unresolved. A bounded list of
    /// suggestions is insufficient for this because it can hide a namesake.
    pub(crate) async fn resolve_query_names(
        &self,
        corpus: &AuthorizedCorpus,
        libraries: &[LibraryId],
        names: &std::collections::BTreeSet<(QueryEntityKind, String)>,
    ) -> Result<std::collections::BTreeMap<(QueryEntityKind, String), i64>>
    {
        use std::collections::BTreeMap;
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let libraries = corpus
            .intersect_libraries(libraries)
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let (fields, labels): (Vec<String>, Vec<_>) = names
            .iter()
            .map(|(kind, label)| {
                let field = match kind {
                    QueryEntityKind::Person => "person",
                    QueryEntityKind::ProductionCompany => {
                        "production_companies"
                    }
                    QueryEntityKind::Collection => "collection",
                    QueryEntityKind::Keyword => "keywords",
                    QueryEntityKind::Network => "networks",
                };
                (field.to_owned(), label.clone())
            })
            .unzip();
        let rows = sqlx::query_file!(
            "src/database/repositories/query_expression/resolve_names.sql",
            &libraries,
            &fields,
            &labels,
        )
        .fetch_all(&self.pool)
        .await?;
        let mut hits = BTreeMap::new();
        for row in rows {
            if let Some(id) = row.entity.as_i64().filter(|id| *id > 0) {
                hits.entry(row.ordinal)
                    .and_modify(|hit: &mut Option<i64>| {
                        if *hit != Some(id) {
                            *hit = None;
                        }
                    })
                    .or_insert(Some(id));
            }
        }
        Ok(names
            .iter()
            .zip(1_i64..)
            .filter_map(|(name, ordinal)| {
                Some((name.clone(), (*hits.get(&ordinal)?)?))
            })
            .collect())
    }

    /// Resolve names only among server-authorized catalog metadata. Incomplete
    /// lookup is explicit; a caller may request provider resolution separately.
    pub async fn lookup_query_entities(
        &self,
        corpus: &AuthorizedCorpus,
        kind: QueryEntityKind,
        name: &str,
    ) -> Result<QueryEntityLookup> {
        let name = name.trim().to_lowercase();
        if name.len() < 2 || name.len() > 120 {
            return Err(invalid("Entity lookup name must be 2 to 120 bytes"));
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query!(
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
        )
        .execute(&mut *tx)
        .await?;
        let mut after: Option<(String, Uuid)> = None;
        let mut found = std::collections::BTreeMap::new();
        let mut missing_metadata = false;
        let mut scanned = 0;
        loop {
            let rows = authorized_window(
                &mut tx,
                corpus,
                &[],
                None,
                after.as_ref().map(|v| (v.0.as_str(), v.1)),
                true,
            )
            .await?;
            if rows.is_empty() {
                break;
            }
            scanned += rows.len();
            if scanned > 100_000 {
                return Err(invalid(
                    "Entity lookup exceeds 100000 authorized works; narrow the corpus",
                ));
            }
            let last = rows.last().unwrap();
            after = Some((last.kind.clone(), last.id));
            for row in rows {
                if kind != QueryEntityKind::Person && row.kind == "episode" {
                    continue;
                }
                if kind == QueryEntityKind::Network && row.kind != "series" {
                    continue;
                }
                if kind == QueryEntityKind::Collection && row.kind != "movie" {
                    continue;
                }
                let Some(payload) = row.payload else {
                    missing_metadata = true;
                    continue;
                };
                let m = metadata_from_snapshot(&row.kind, &payload)
                    .map_err(|e| invalid(e.to_string()))?;
                let mut consider = |id: i64, label: &str| {
                    if id > 0 && label.to_lowercase().contains(&name) {
                        found.entry(id).or_insert_with(|| QueryEntityMatch {
                            kind,
                            id,
                            name: label.into(),
                        });
                    }
                };
                if kind == QueryEntityKind::Person {
                    let scope = if row.kind == "movie" {
                        CreditScope::Movie
                    } else if row.kind == "series" {
                        CreditScope::SeriesAggregate
                    } else {
                        CreditScope::Episode
                    };
                    // Aggregate casts do not exhaust guest appearances across
                    // every broadcast episode; absence remains incomplete.
                    if row.kind == "series" {
                        missing_metadata = true;
                    }
                    missing_metadata |= [CreditKind::Cast, CreditKind::Crew]
                        .iter()
                        .any(|kind| {
                            !m.complete_credit_scopes.contains(
                                &CreditCoverage { kind: *kind, scope },
                            )
                        });
                    for credit in m.credits {
                        consider(credit.person_id, &credit.name);
                    }
                } else {
                    let (key, field) = match kind {
                        QueryEntityKind::ProductionCompany => (
                            "production_companies",
                            QueryField::ProductionCompanyId,
                        ),
                        QueryEntityKind::Collection => {
                            ("collection", QueryField::CollectionId)
                        }
                        QueryEntityKind::Keyword => {
                            ("keywords", QueryField::KeywordId)
                        }
                        QueryEntityKind::Network => {
                            ("networks", QueryField::NetworkId)
                        }
                        _ => unreachable!(),
                    };
                    missing_metadata |= m
                        .fields
                        .get(&field)
                        .is_none_or(|values| !values.complete);
                    if kind == QueryEntityKind::Collection {
                        if let (Some(id), Some(label)) = (
                            payload[key]["id"].as_i64(),
                            payload[key]["name"].as_str(),
                        ) {
                            consider(id, label);
                        }
                    } else if let Some(values) = payload[key].as_array() {
                        for value in values {
                            if let (Some(id), Some(label)) =
                                (value["id"].as_i64(), value["name"].as_str())
                            {
                                consider(id, label);
                            }
                        }
                    }
                }
            }
        }
        let mut entities: Vec<_> = found.into_values().collect();
        entities.sort_by(|a, b| {
            (a.name.to_lowercase() != name, a.name.to_lowercase(), a.id).cmp(&(
                b.name.to_lowercase() != name,
                b.name.to_lowercase(),
                b.id,
            ))
        });
        let truncated = entities.len() > 24;
        entities.truncate(24);
        tx.commit().await?;
        Ok(QueryEntityLookup {
            entities,
            complete: !missing_metadata && !truncated,
            truncated,
            missing_metadata,
            source: "authorized_catalog".into(),
        })
    }
}
