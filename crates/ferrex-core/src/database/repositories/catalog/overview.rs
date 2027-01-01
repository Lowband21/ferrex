//! Group-level detail without downloading a season or a discography.
//! All reads share the checked transaction used by the parent detail.
use super::*;
use uuid::Uuid;

const EPISODE_ORDERS: [&str; 7] = [
    "story",
    "episode",
    "absolute",
    "broadcast",
    "disc",
    "release",
    "chronological",
];

impl PostgresCatalogRepository {
    pub(super) async fn overview_on(
        tx: &mut PgConnection,
        account: Uuid,
        title: &Summary,
        schemes: &[String],
        preference: Option<&str>,
    ) -> Result<Option<CatalogOverview>> {
        let library = title.target.library.0;
        let id = title.target.item.0;
        let mut info = CatalogOverview::default();
        match title.kind.as_str() {
            "tv.series" | "tv.season" | "tv.franchise" => {
                let mut choices = EPISODE_ORDERS
                    .into_iter()
                    .filter(|s| schemes.iter().any(|name| name == s));
                let Some(scheme) = choices
                    .clone()
                    .find(|s| Some(*s) == preference)
                    .or_else(|| choices.next())
                else {
                    return Ok(None);
                };
                let row = sqlx::query_file!(
                    "src/database/repositories/catalog/overview.sql",
                    library,
                    id,
                    scheme,
                    account
                )
                .fetch_one(&mut *tx)
                .await?;
                info.episodes = row.episodes as u32;
                info.films = row.films as u32;
                info.seasons = row.seasons as u32;
                info.watched = row.watched as u32;
                if let (Some(item), Some(position)) = (row.item, row.ordinal) {
                    let (revision, _) =
                        Self::snapshot_on(tx, title.target.library).await?;
                    let mut next_title = row
                        .next_title
                        .as_deref()
                        .and_then(|s| grid::compact(s, 192));
                    if !row.film && next_title.is_some() {
                        let targets = [item, row.resume_cut.unwrap_or(item)];
                        let masks = Self::episode_masks_on(
                            tx,
                            account,
                            &[library; 2],
                            &targets,
                        )
                        .await?;
                        if !masks.is_empty() {
                            next_title = None;
                        }
                    }
                    info.following = Some(CatalogEpisode {
                        revision,
                        title: next_title,
                        scheme: scheme.to_owned(),
                        position: position as u32,
                        item: ItemId(item),
                        resume_cut: row.resume_cut.map(ItemId),
                        season_item: row.season_item.map(ItemId),
                        season: row.season.and_then(|s| s.parse().ok()),
                        episode: row
                            .number
                            .filter(|s| CatalogCard::episode_number(s))
                            .or_else(|| {
                                row.absolute
                                    .filter(|s| CatalogCard::episode_number(s))
                            }),
                        position_ms: row.ms.and_then(|n| u64::try_from(n).ok()),
                        gap: row.gap,
                        film: row.film,
                    });
                }
            }
            "music.artist" => {
                let row=sqlx::query!(r#"SELECT count(*) FILTER (WHERE scheme='albums') AS "albums!",
                     count(*) FILTER (WHERE scheme='songs') AS "tracks!"
                    FROM ferrex.catalog_placements WHERE library_id=$1 AND parent_id=$2"#,library,id)
                    .fetch_one(&mut *tx).await?;
                info.tracks = row.tracks as u32;
                info.albums = row.albums as u32;
            }
            "music.release" => {
                #[cfg(feature = "scan-runtime")]
                {
                    info.match_status =
                        Self::album_status(tx, library, id).await?;
                }
                let row = sqlx::query_file!(
                    "src/database/repositories/catalog/album_overview.sql",
                    library,
                    id,
                    account
                )
                .fetch_one(&mut *tx)
                .await?;
                info.tracks = row.tracks as u32;
                info.discs = row.discs as u32;
                info.duration_ms =
                    row.length.filter(|n| *n > 0).map(|n| n as u64);
                if let (Some(item), Some(position)) = (row.item, row.ordinal)
                    && schemes.iter().any(|s| s == "album")
                {
                    let (revision, _) =
                        Self::snapshot_on(tx, title.target.library).await?;
                    info.listening = Some(CatalogAlbumResume {
                        revision,
                        item: ItemId(item),
                        position: position as u32,
                        title: row
                            .title
                            .as_deref()
                            .and_then(|s| grid::compact(s, 192)),
                        position_ms: row
                            .bookmark
                            .and_then(|n| u64::try_from(n).ok()),
                    });
                }
            }
            "film.movie" | "tv.episode" => {
                let ms=sqlx::query_scalar!(r#"SELECT CASE
                      WHEN count(coalesce(p.end_ms-p.start_ms,p.duration_ms))=count(*)
                      THEN sum(coalesce(p.end_ms-p.start_ms,p.duration_ms))::bigint END AS "duration?"
                    FROM ferrex.catalog_manifest_parts p
                   WHERE p.library_id=$1 AND p.item_id=$2
                   GROUP BY p.edition_id,p.rendition_id,p.preference
                   ORDER BY bool_and(p.available) DESC,p.preference,p.edition_id,p.rendition_id LIMIT 1"#,library,id)
                    .fetch_optional(&mut *tx).await?.flatten();
                info.duration_ms = ms.filter(|n| *n > 0).map(|n| n as u64);
            }
            "music.recording" => {}
            _ => return Ok(None),
        }
        let parents: &[&str] = match title.kind.as_str() {
            "music.recording" => &["music.release", "music.artist"],
            "music.release" => &["music.artist"],
            "tv.season" => &["tv.series"],
            "tv.episode" => &["tv.series", "tv.season", "tv.franchise"],
            "film.movie" => &["tv.series", "tv.franchise"],
            _ => &[],
        };
        if !parents.is_empty() {
            let links = sqlx::query_file!(
                "src/database/repositories/catalog/parents.sql",
                library,
                id,
                parents as &[&str]
            )
            .fetch_all(&mut *tx)
            .await?;
            if title.kind == "tv.episode" && title.available {
                let mut series =
                    links.iter().filter(|row| row.kind == "tv.series");
                if let (Some(show), None) = (series.next(), series.next()) {
                    info.episode_order = sqlx::query_file!(
                        "src/database/repositories/catalog/episode_order.sql",
                        library,
                        show.id,
                        id,
                        account,
                        &EPISODE_ORDERS as &[&str]
                    )
                    .fetch_optional(&mut *tx)
                    .await?
                    .map(|row| CatalogEpisodeOrder {
                        parent: ItemId(show.id),
                        revision: show.snapshot,
                        scheme: row.scheme,
                        position: row.position as u32,
                    });
                }
            }
            let container = match title.kind.as_str() {
                "tv.episode" => Some("tv.season"),
                "music.recording" => Some("music.release"),
                _ => None,
            };
            if let Some(kind) = container {
                let mut owners = links.iter().filter(|p| p.kind == kind);
                if let (Some(row), None) = (owners.next(), owners.next())
                    && let Some(position) = row.ordinal
                {
                    info.siblings = Some(CatalogSiblingWindow {
                        parent: ItemId(row.id),
                        revision: row.snapshot,
                        position: position as u32,
                    });
                }
            }
            info.parents = links
                .into_iter()
                .map(|r| Summary {
                    target: ItemRef {
                        library: title.target.library,
                        item: ItemId(r.id),
                    },
                    title: r.title,
                    kind: r.kind,
                    revision: r.revision,
                    available: true,
                    cover_revision: r.cover,
                    byline: None,
                    gap_from: None,
                })
                .collect();
        }
        Ok(Some(info))
    }
}
