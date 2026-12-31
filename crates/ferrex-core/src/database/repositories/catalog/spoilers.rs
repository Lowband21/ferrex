//! The same episode may appear in a season, franchise, queue or Home.
//! Apply presentation preferences after ranking, inside the authorized
//! transaction. Never change the underlying identity, sort or resume point.
use super::*;
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub(super) async fn hide_titles_on<'a>(
        tx: &mut PgConnection,
        account: Uuid,
        rows: impl IntoIterator<Item = &'a mut Summary> + Send,
    ) -> Result<bool> {
        Ok(!Self::redact_titles_on(tx, account, rows).await?.is_empty())
    }

    pub(super) async fn redact_titles_on<'a>(
        tx: &mut PgConnection,
        account: Uuid,
        rows: impl IntoIterator<Item = &'a mut Summary> + Send,
    ) -> Result<std::collections::HashSet<(Uuid, Uuid)>> {
        let episodes: Vec<_> = rows
            .into_iter()
            .filter(|s| s.kind == "tv.episode")
            .collect();
        if episodes.is_empty() {
            return Ok(Default::default());
        }
        let libraries: Vec<_> =
            episodes.iter().map(|s| s.target.library.0).collect();
        let items: Vec<_> = episodes.iter().map(|s| s.target.item.0).collect();
        let labels =
            Self::episode_masks_on(tx, account, &libraries, &items).await?;
        for ep in episodes {
            if let Some(title) =
                labels.get(&(ep.target.library.0, ep.target.item.0))
            {
                ep.title.clone_from(title);
                ep.cover_revision = None;
            }
        }
        Ok(labels.into_keys().collect())
    }

    /// All places that can expose the next episode, including series
    /// headings, respect the same alternate-cut and shared completion rules.
    pub(super) async fn episode_masks_on(
        tx: &mut PgConnection,
        account: Uuid,
        libraries: &[Uuid],
        items: &[Uuid],
    ) -> Result<std::collections::HashMap<(Uuid, Uuid), String>> {
        let hidden=sqlx::query!(
            r#"WITH requested AS (
                 SELECT DISTINCT * FROM unnest($2::uuid[], $3::uuid[]) AS k(lib,item)
               )
               SELECT r.lib AS "lib!", r.item AS "item!", p.title AS "series!",
                      n.notes#>>'{anime,season}' AS "season?",
                      n.notes#>>'{anime,episode}' AS "episode?",
                      n.notes#>>'{anime,absolute}' AS "absolute?"
                 FROM requested r
                 JOIN LATERAL (
                   SELECT s.title
                     FROM ferrex.catalog_viewers pref
                     JOIN ferrex.catalog_items s ON s.library_id=pref.library_id AND s.id=pref.item_id
                      AND s.kind='tv.series' AND s.family='mixed_video'
                    WHERE pref.account_id=$1 AND pref.library_id=r.lib AND pref.hide_episode_titles
                      AND EXISTS (
                        SELECT FROM ferrex.catalog_placements direct
                         WHERE direct.library_id=r.lib AND direct.child_id=r.item
                          AND (direct.parent_id=pref.item_id OR EXISTS (
                             SELECT FROM ferrex.catalog_placements season
                              WHERE season.library_id=r.lib AND season.child_id=direct.parent_id
                                AND season.scheme='season' AND season.parent_id=pref.item_id)))
                    ORDER BY s.id LIMIT 1
                 ) p ON true
                 LEFT JOIN ferrex.catalog_media_notes n ON n.library_id=r.lib AND n.item_id=r.item
                WHERE NOT coalesce((SELECT x.is_watched FROM ferrex.shared_catalog_completions x
                          WHERE x.account_id=$1 AND x.library_id=r.lib AND x.item_id=r.item),
                   EXISTS (
                   SELECT FROM ferrex.catalog_viewers v
                    WHERE v.account_id=$1 AND v.library_id=r.lib AND (v.finished OR v.plays>0)
                    AND (v.item_id=r.item OR v.item_id IN (
                       SELECT peer.item_id FROM ferrex.catalog_media_notes peer
                        WHERE peer.library_id=r.lib
                          AND peer.notes#>>'{anime,episode_key}'=n.notes#>>'{anime,episode_key}'))
                ))"#,account,libraries,items
        ).fetch_all(tx).await?;
        if hidden.is_empty() {
            return Ok(Default::default());
        }
        let labels = hidden
            .into_iter()
            .map(|r| {
                // Some release labels are whole titles. Only reveal numbering.
                let number = r
                    .episode
                    .as_deref()
                    .filter(|v| CatalogCard::episode_number(v))
                    .or_else(|| {
                        r.absolute
                            .as_deref()
                            .filter(|v| CatalogCard::episode_number(v))
                    });
                let label = match (
                    number,
                    r.season.as_deref().and_then(|v| v.parse::<u16>().ok()),
                ) {
                    (Some(n), Some(season)) => format!("S{season:02} E{n}"),
                    (Some(n), None) => format!("Episode {n}"),
                    _ => "Unwatched episode".to_owned(),
                };
                let series = r.series.chars().take(100).collect::<String>();
                ((r.lib, r.item), format!("{series} · {label}"))
            })
            .collect();
        Ok(labels)
    }
}
