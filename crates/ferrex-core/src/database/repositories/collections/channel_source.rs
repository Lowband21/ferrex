//! Complete channel inputs resolved on the caller's coherent connection.
use super::PostgresCollectionRepository;
use crate::{
    api::types::{channels::MAX_SOURCE_MEMBERS, collections::*},
    database::{
        repositories::collection_rule_evaluator::DynamicCollectionEvaluator,
        repository_ports::collections::{
            CollectionProgrammingMember, CollectionProgrammingSnapshot,
        },
    },
    domain::content_access::AuthorizedCorpus,
    error::{MediaError, Result},
    types::{EpisodeID, LibraryId, MediaID, MovieID, SeasonID, SeriesID},
};
use sqlx::PgConnection;
use uuid::Uuid;

/// Lock authority rows in the caller's transaction, after its owner/mode lock.
pub(crate) async fn corpus_on(
    connection: &mut PgConnection,
    owner: Uuid,
) -> Result<AuthorizedCorpus> {
    let row = sqlx::query!(r#"SELECT s.server_id, p.revision, s.corpus_revision,
        ferrex.content_library_ids(p.account_id) AS "library_ids!"
        FROM account_content_policies p JOIN users u ON u.id=p.account_id CROSS JOIN content_access_server s
        WHERE p.account_id=$1 AND u.is_active FOR SHARE OF p,u,s"#, owner)
        .fetch_optional(&mut *connection).await?
        .ok_or_else(|| MediaError::NotFound("account unavailable".into()))?;
    Ok(AuthorizedCorpus::from_policy(
        owner,
        row.server_id,
        row.revision,
        row.corpus_revision,
        row.library_ids.into_iter().map(LibraryId).collect(),
    ))
}

impl PostgresCollectionRepository {
    pub(crate) async fn channel_source_on(
        &self,
        connection: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        id: CollectionId,
    ) -> Result<CollectionProgrammingSnapshot> {
        let libraries: Vec<_> =
            corpus.library_ids().iter().map(|id| id.0).collect();
        let definition = sqlx::query!(r#"SELECT cd.revision, cd.library_id, cd.kind AS "kind!", r.rule_json AS "rule_json?"
            FROM collection_definitions cd LEFT JOIN collection_dynamic_rules r ON r.collection_id=cd.id AND r.enabled
            WHERE cd.id=$1 AND cd.owner_type='user' AND collection_visible_to(cd,$2)
            AND cd.kind<>'system' AND cd.archived_at IS NULL AND cd.deleted_at IS NULL
            AND (cd.library_id IS NULL OR cd.library_id=ANY($3)) FOR SHARE OF cd"#,
            id.0,
            corpus.account_id(),
            &libraries
        )
            .fetch_optional(&mut *connection).await?
            .ok_or_else(||MediaError::NotFound("channel_source_unavailable".into()))?;
        let kind: CollectionKind =
            serde_json::from_value(serde_json::Value::String(definition.kind))?;
        let revision = u64::try_from(definition.revision).map_err(|_| {
            MediaError::Conflict("invalid source revision".into())
        })?;
        let browse = super::browse_query::stored_on(connection, id).await?;
        let (rule_hash, members) = if let Some(query) = browse {
            let resolved =
                super::browse_query::members_on(connection, corpus, &query)
                    .await?;
            if resolved.len() > MAX_SOURCE_MEMBERS {
                return Err(MediaError::Conflict(
                    "channel_source_too_large".into(),
                ));
            }
            let members = resolved
                .into_iter()
                .map(|item| CollectionProgrammingMember {
                    item_key: item.item_key.as_str().into(),
                    media_id: item.media_id,
                    position: item.position,
                    title: item.title,
                    available: true,
                })
                .collect();
            (
                Some(crate::application::lab_selection::canonical_hash(
                    &query,
                )?),
                members,
            )
        } else if kind == CollectionKind::DynamicRule {
            let rule: DynamicCollectionRule = serde_json::from_value(
                definition.rule_json.ok_or_else(|| {
                    MediaError::NotFound("channel_source_unavailable".into())
                })?,
            )?;
            let rule =
                super::current_rules::reader_rule(rule, corpus.account_id());
            let evaluation =
                DynamicCollectionEvaluator::authorized(&self.pool, corpus)
                    .evaluate_on(connection, &rule, MAX_SOURCE_MEMBERS)
                    .await?;
            let members = evaluation
                .items
                .into_iter()
                .map(|item| CollectionProgrammingMember {
                    item_key: item.member.item_key.as_str().into(),
                    media_id: item.member.media_id,
                    position: item.member.position,
                    title: item.member.title,
                    available: item.visible,
                })
                .collect();
            (Some(evaluation.rule_hash), members)
        } else {
            // Permission is applied before the sentinel limit. Missing identities
            // cannot establish authority and are not exposed as source metadata.
            let sentinel = MAX_SOURCE_MEMBERS as i64 + 1;
            let rows = sqlx::query!(r#"SELECT m.item_key,m.media_id,m.media_type::text AS "media_type!"
                FROM collection_manual_memberships m WHERE m.collection_id=$1 AND (
                 EXISTS (SELECT FROM ferrex.catalog_collection_media v WHERE v.id=m.media_id AND v.kind=m.media_type::text
                           AND v.library_id=ANY($2) AND v.enabled) OR CASE m.media_type
                WHEN 'movie' THEN EXISTS(SELECT 1 FROM movie_references x WHERE x.id=m.media_id AND x.library_id=ANY($2))
                WHEN 'series' THEN EXISTS(SELECT 1 FROM series x WHERE x.id=m.media_id AND x.library_id=ANY($2))
                WHEN 'season' THEN EXISTS(SELECT 1 FROM season_references x JOIN series s ON s.id=x.series_id WHERE x.id=m.media_id AND x.library_id=s.library_id AND s.library_id=ANY($2))
                WHEN 'episode' THEN EXISTS(SELECT 1 FROM episode_references x JOIN series s ON s.id=x.series_id JOIN media_files f ON f.id=x.file_id WHERE x.id=m.media_id AND f.library_id=s.library_id AND s.library_id=ANY($2))
                ELSE false END) ORDER BY m.position_key,m.id LIMIT $3"#,
                id.0,
                &libraries,
                sentinel
            )
                .fetch_all(&mut *connection).await?;
            if rows.len() > MAX_SOURCE_MEMBERS {
                return Err(MediaError::Conflict(
                    "channel_source_too_large".into(),
                ));
            }
            let ids = rows.iter().map(|r| r.media_id).collect::<Vec<_>>();
            let metadata = media_on(connection, corpus, &ids)
                .await?
                .into_iter()
                .map(|item| (item.media_id, item))
                .collect::<std::collections::HashMap<_, _>>();
            let mut members = Vec::with_capacity(rows.len());
            for row in rows {
                let id = media_id(&row.media_type, row.media_id)?;
                let Some(item) = metadata.get(&id) else {
                    continue;
                };
                members.push(CollectionProgrammingMember {
                    item_key: row.item_key,
                    media_id: id,
                    position: members.len() as u32,
                    title: item.title.clone(),
                    available: item.available,
                });
            }
            (None, members)
        };
        Ok(CollectionProgrammingSnapshot {
            collection_id: id,
            library_id: definition.library_id.map(LibraryId),
            definition_revision: revision,
            kind,
            rule_hash,
            published_revision: (kind != CollectionKind::DynamicRule)
                .then_some(revision),
            members,
        })
    }
}

pub(crate) fn media_id(kind: &str, id: Uuid) -> Result<MediaID> {
    match kind {
        "movie" => Ok(MediaID::Movie(MovieID(id))),
        "series" => Ok(MediaID::Series(SeriesID(id))),
        "season" => Ok(MediaID::Season(SeasonID(id))),
        "episode" => Ok(MediaID::Episode(EpisodeID(id))),
        _ => Err(MediaError::InvalidMedia(
            "unsupported source member kind".into(),
        )),
    }
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub(crate) struct ProgrammingMedia {
    pub media_id: MediaID,
    pub library_id: LibraryId,
    pub title: String,
    pub available: bool,
    pub duration_ms: Option<u64>,
    pub resume_position_ms: u64,
}

pub(crate) async fn media_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    ids: &[Uuid],
) -> Result<Vec<ProgrammingMedia>> {
    let libraries = corpus
        .library_ids()
        .iter()
        .map(|id| id.0)
        .collect::<Vec<_>>();
    let rows = sqlx::query!(
        r#"WITH candidates AS (
        SELECT mr.id,mr.library_id,'movie'::text AS kind,COALESCE(mm.title,mr.title)::text AS title,
          (mf.is_available AND mf.tombstoned_at IS NULL) AS available,mm.runtime,0::smallint AS media_code
          FROM movie_references mr JOIN media_files mf ON mf.id=mr.file_id AND mf.library_id=mr.library_id
          LEFT JOIN movie_metadata mm ON mm.movie_id=mr.id WHERE mr.id=ANY($1) AND mr.library_id=ANY($2)
        UNION ALL SELECT s.id,s.library_id,'series',s.title::text,
          EXISTS(SELECT 1 FROM episode_references er JOIN media_files mf ON mf.id=er.file_id WHERE er.series_id=s.id AND mf.library_id=s.library_id AND mf.is_available AND mf.tombstoned_at IS NULL),NULL::integer,1::smallint
          FROM series s WHERE s.id=ANY($1) AND s.library_id=ANY($2)
        UNION ALL SELECT sr.id,s.library_id,'season',COALESCE(sm.name,'Season '||sr.season_number::text),false,NULL::integer,2::smallint
          FROM season_references sr JOIN series s ON s.id=sr.series_id AND sr.library_id=s.library_id LEFT JOIN season_metadata sm ON sm.season_id=sr.id WHERE sr.id=ANY($1) AND s.library_id=ANY($2)
        UNION ALL SELECT er.id,s.library_id,'episode',COALESCE(em.name,'Episode '||er.episode_number::text),
          (mf.is_available AND mf.tombstoned_at IS NULL),em.runtime,3::smallint
          FROM episode_references er JOIN series s ON s.id=er.series_id JOIN media_files mf ON mf.id=er.file_id AND mf.library_id=s.library_id
          LEFT JOIN episode_metadata em ON em.episode_id=er.id WHERE er.id=ANY($1) AND s.library_id=ANY($2)
        ) SELECT c.id AS "id!",c.library_id AS "library_id!",c.kind AS "kind!",c.title AS "title!",
          c.available AS "available!",c.runtime,wp.position AS "position?",wp.duration AS "duration?"
          FROM candidates c LEFT JOIN user_watch_progress wp ON wp.user_id=$3 AND wp.media_uuid=c.id AND wp.media_type=c.media_code
          ORDER BY c.kind,c.id"#,ids,&libraries,corpus.account_id()).fetch_all(&mut *connection).await?;
    let mut media = rows
        .into_iter()
        .map(|r| {
            Ok(ProgrammingMedia {
                media_id: media_id(&r.kind, r.id)?,
                library_id: LibraryId(r.library_id),
                title: r.title,
                available: r.available,
                duration_ms: r
                    .duration
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .map(milliseconds)
                    .or_else(|| {
                        r.runtime.filter(|d| *d > 0).map(|d| d as u64 * 60_000)
                    }),
                resume_position_ms: r
                    .position
                    .filter(|p| p.is_finite())
                    .map(milliseconds)
                    .unwrap_or(0),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if media.len() < ids.len() {
        let known = media
            .iter()
            .map(|v| *v.media_id.as_uuid())
            .collect::<std::collections::HashSet<_>>();
        let remaining = ids
            .iter()
            .copied()
            .filter(|id| !known.contains(id))
            .collect::<Vec<_>>();
        media.extend(super::super::catalog::PostgresCatalogRepository::collection_videos_on(connection,corpus,&remaining)
            .await?.into_iter().map(|(v,_)|v));
    }
    Ok(media)
}
fn milliseconds(value: f32) -> u64 {
    (value.max(0.0) as f64 * 1000.0) as u64
}
