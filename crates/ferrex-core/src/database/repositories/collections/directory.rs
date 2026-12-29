//! A directory needs an exact visible count and a short ordered prefix for
//! automatic artwork. Details and editor reads still own their full members.
use super::super::{
    artwork::{AUTOMATIC_CANDIDATES, PostgresArtworkRepository},
    content_access::PostgresContentAccessRepository,
};
use super::*;
use crate::database::repository_ports::content_access::ContentAccessRepository;

pub(super) fn cover_page() -> ListCollectionItemsRequest {
    ListCollectionItemsRequest {
        page: CollectionPagination {
            cursor: None,
            limit: AUTOMATIC_CANDIDATES,
        },
        availability: None,
    }
}

pub(super) struct Members {
    ids: Vec<Uuid>,
    count: u32,
    materialization: CollectionMaterializationStatus,
}

impl From<ListCollectionItemsResponse> for Members {
    fn from(list: ListCollectionItemsResponse) -> Self {
        Self {
            ids: list
                .items
                .iter()
                .take(usize::from(AUTOMATIC_CANDIDATES))
                .map(|item| *item.media_id.as_uuid())
                .collect(),
            count: list.page.total as u32,
            materialization: list.materialization,
        }
    }
}

impl PostgresCollectionRepository {
    /// Same visibility as a normal manual list: a readable typed identity
    /// and an available file (any available episode for series and seasons).
    /// Apply the window after both filters. Imported, rule, and Browse
    /// collections keep their existing readers.
    pub(super) async fn manual_summaries(
        &self,
        summaries: &[CollectionSummary],
    ) -> Result<HashMap<CollectionId, Members>> {
        let Some(corpus) = self.corpus.as_ref() else {
            return Ok(HashMap::new());
        };
        let ids = summaries
            .iter()
            .filter(|s| s.kind == CollectionKind::Manual)
            .map(|s| s.identity.id.0)
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(HashMap::new());
        }
        let libraries = self.authorized_libraries().unwrap_or_default();
        let rows=sqlx::query!(
            r#"
            WITH defs AS MATERIALIZED (
                SELECT cd.id,cd.revision FROM collection_definitions cd
                WHERE cd.id=ANY($1) AND cd.deleted_at IS NULL AND cd.kind='manual'
                  AND collection_visible_to(cd,$2)
                  AND (cd.library_id IS NULL OR cd.library_id=ANY($3))
                  AND NOT EXISTS (SELECT 1 FROM collection_browse_queries b WHERE b.collection_id=cd.id)
            ), visible AS (
                SELECT m.collection_id,m.media_id,
                    row_number() OVER(PARTITION BY m.collection_id ORDER BY m.position_key,m.id) AS position
                FROM collection_manual_memberships m JOIN defs d ON d.id=m.collection_id
                WHERE m.item_key=m.media_type::text||':'||m.media_id::text
                  AND EXISTS (SELECT 1 FROM content_media_libraries a
                      WHERE a.kind=m.media_type::text AND a.id=m.media_id AND a.library_id=ANY($3))
                  AND (EXISTS (
                      SELECT FROM ferrex.catalog_collection_media v
                      JOIN ferrex.catalog_entries e ON e.library_id=v.library_id AND e.id=v.item_id
                       WHERE v.id=m.media_id AND v.kind=m.media_type::text AND v.enabled AND e.available
                         AND v.library_id=ANY($3)
                  ) OR CASE m.media_type::text
                    WHEN 'movie' THEN EXISTS (SELECT 1 FROM movie_references r
                        JOIN media_files f ON f.id=r.file_id WHERE r.id=m.media_id AND f.is_available)
                    WHEN 'episode' THEN EXISTS (SELECT 1 FROM episode_references e
                        JOIN media_files f ON f.id=e.file_id WHERE e.id=m.media_id AND f.is_available)
                    WHEN 'series' THEN EXISTS (SELECT 1 FROM episode_references e
                        JOIN media_files f ON f.id=e.file_id WHERE e.series_id=m.media_id AND f.is_available)
                    WHEN 'season' THEN EXISTS (SELECT 1 FROM episode_references e
                        JOIN media_files f ON f.id=e.file_id WHERE e.season_id=m.media_id AND f.is_available)
                    ELSE FALSE END)
            )
            SELECT d.id AS "id!",d.revision AS "revision!",COUNT(v.media_id) AS "total!",
                COALESCE(array_agg(v.media_id ORDER BY v.position)
                    FILTER(WHERE v.position <= $4),ARRAY[]::uuid[]) AS "ids!"
            FROM defs d LEFT JOIN visible v ON v.collection_id=d.id
            GROUP BY d.id,d.revision
            "#,
            &ids,corpus.account_id(),&libraries,i64::from(AUTOMATIC_CANDIDATES)
        ).fetch_all(&self.pool).await?;
        let mut members = HashMap::with_capacity(rows.len());
        for row in rows {
            let id = CollectionId(row.id);
            if !summaries.iter().any(|s| {
                s.identity.id == id && s.version.revision == row.revision as u64
            }) {
                return Err(MediaError::Conflict(
                    "collection_definition_changed".into(),
                ));
            }
            members.insert(
                id,
                Members {
                    ids: row.ids,
                    count: row.total as u32,
                    materialization: Default::default(),
                },
            );
        }
        Ok(members)
    }

    pub(super) async fn protect_summaries(
        &self,
        summaries: &mut [CollectionSummary],
        mut members: HashMap<CollectionId, Members>,
    ) -> Result<()> {
        let Some(corpus) = self.corpus.as_ref() else {
            return Ok(());
        };
        let mut page = Vec::with_capacity(summaries.len());
        let mut explicit = HashSet::new();
        for summary in summaries.iter_mut() {
            let id = summary.identity.id;
            let projection = match members.remove(&id) {
                Some(projection) => projection,
                None => self
                    .list_collection_items(
                        id,
                        cover_page(),
                        CollectionReadMode::Normal,
                    )
                    .await?
                    .into(),
            };
            page.push((
                PostgresArtworkRepository::collection_presentation(
                    &summary.artwork,
                ),
                projection.ids,
            ));
            summary.item_count = projection.count;
            summary.materialization = projection.materialization;
            summary.materialization.item_count = projection.count;
            summary.materialization.total_count = projection.count;
            summary.materialization.visible_count = projection.count;
            if let CollectionMediaScope::ExplicitItems { item_keys } =
                &summary.media_scope
            {
                explicit.extend(item_keys.iter().filter_map(|key| {
                    key.as_str()
                        .split_once(':')
                        .and_then(|(_, id)| Uuid::parse_str(id).ok())
                }));
            }
        }
        PostgresArtworkRepository::new(self.pool.clone())
            .project_many_from_media(corpus, &mut page)
            .await?;
        let iids = page
            .iter()
            .flat_map(|(art, _)| [&art.poster, &art.backdrop, &art.thumbnail])
            .flatten()
            .map(|v| v.iid)
            .collect::<Vec<_>>();
        let allowed = PostgresContentAccessRepository::new(self.pool.clone())
            .ensure_images_access(corpus, &iids)
            .await?;
        let mut keys = HashSet::new();
        if !explicit.is_empty() {
            let ids = explicit.into_iter().collect::<Vec<_>>();
            let libraries = self.authorized_libraries().unwrap_or_default();
            let rows=sqlx::query!("SELECT kind,id FROM content_media_libraries WHERE id=ANY($1) AND library_id=ANY($2)",&ids,&libraries).fetch_all(&self.pool).await?;
            keys.extend(rows.into_iter().map(|row| {
                format!(
                    "{}:{}",
                    row.kind.unwrap_or_default(),
                    row.id.unwrap_or_default()
                )
            }));
        }
        for (summary, (mut art, _)) in summaries.iter_mut().zip(page) {
            for slot in [&mut art.poster, &mut art.backdrop, &mut art.thumbnail]
            {
                if slot.as_ref().is_some_and(|v| !allowed.contains(&v.iid)) {
                    *slot = None;
                }
            }
            summary.artwork.poster_iid = art.poster.as_ref().map(|v| v.iid);
            summary.artwork.backdrop_iid = art.backdrop.as_ref().map(|v| v.iid);
            summary.artwork.thumbnail_iid =
                art.thumbnail.as_ref().map(|v| v.iid);
            summary.artwork.presentation = Some(art);
            summary.artwork.provider_image_path = None;
            if let CollectionMediaScope::ExplicitItems { item_keys } =
                &mut summary.media_scope
            {
                item_keys.retain(|key| keys.contains(key.as_str()));
            }
        }
        Ok(())
    }
}
