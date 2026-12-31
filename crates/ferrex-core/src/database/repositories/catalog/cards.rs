//! Project an ordered set of already authorized occurrences in one read.
//! Deliberately exclude synopses and the full metadata and playback payloads.
use super::{grid::compact, *};
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub(super) async fn cards_on<'a>(
        tx: &mut PgConnection,
        account: Uuid,
        hidden: &std::collections::HashSet<(Uuid, Uuid)>,
        entries: impl Iterator<Item = (&'a Summary, Option<EditionId>)> + Send,
    ) -> Result<Vec<CatalogCard>> {
        let mut libraries = Vec::new();
        let mut ids = Vec::new();
        let mut editions = Vec::new();
        let mut show_still = Vec::new();
        for (title, edition) in entries {
            let target = title.target;
            show_still.push(
                title.available
                    && !hidden.contains(&(target.library.0, target.item.0)),
            );
            libraries.push(target.library.0);
            ids.push(target.item.0);
            editions.push(edition.map(|e| e.0));
        }
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query_file!(
            "src/database/repositories/catalog/cards.sql",
            &libraries,
            &ids,
            &editions as &[Option<Uuid>],
            account,
            &show_still,
        )
        .fetch_all(tx)
        .await?;
        if rows.len() != ids.len() {
            return Err(conflict());
        }
        let mut cards = Vec::with_capacity(rows.len());
        for row in rows {
            if row.ord != cards.len() as i64 + 1 {
                return Err(conflict());
            }
            let credit = if row.kind == "music.recording" {
                let mut lead = row.artist.or(row.lead);
                if let (Some(first), Some(second)) = (&mut lead, row.second) {
                    first.push_str(", ");
                    first.push_str(&second);
                }
                lead
            } else {
                row.lead.or(row.artist)
            };
            let card = CatalogCard {
                still: grid::still(row.still, row.sw, row.sh),
                year: row.year.and_then(|v| v.parse().ok()),
                artist: credit.and_then(|s| compact(&s, 192)),
                album: row.album.and_then(|s| compact(&s, 192)),
                track: row.track.and_then(|v| v.parse().ok()),
                disc: row.disc.and_then(|v| v.parse().ok()),
                video: row.video.as_deref() == Some("true"),
                duration_ms: row
                    .tag_ms
                    .and_then(|v| v.parse().ok())
                    .or_else(|| {
                        row.duration_ms.and_then(|v| u64::try_from(v).ok())
                    })
                    .filter(|v| *v > 0),
                series: row.series.and_then(|s| compact(&s, 192)),
                episode: row
                    .number
                    .filter(|s| CatalogCard::episode_number(s))
                    .or_else(|| {
                        row.absolute.filter(|s| CatalogCard::episode_number(s))
                    }),
                season: row.season.and_then(|v| v.parse().ok()),
                synopsis: None,
                genres: row
                    .genres
                    .into_iter()
                    .filter_map(|s| compact(&s, 96))
                    .collect(),
                quality: row.quality.and_then(|s| compact(&s, 192)),
                plays: row.plays.max(0) as u64,
                position_ms: row
                    .position_ms
                    .and_then(|n| u64::try_from(n).ok()),
                finished: row.finished,
                favorite: row.favorite,
                rating: row.rating.clamp(0, 5) as u8,
            };
            cards.push(card);
        }
        Ok(cards)
    }
}
