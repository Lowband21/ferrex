//! Everything that can play a title: files of this server, and those that
//! origins have.

use super::origins::Kind;
use crate::{
    domain::content_access::AuthorizedCorpus, error::Result, types::LibraryId,
};
use ferrex_model::playback::{
    facts::{MediaFacts, Transfer},
    names,
};
use ferrex_sources::{
    choice::Quality,
    edition::{Cut, Timeline},
    name::language,
    offer::Release,
};
use sqlx::PgPool;
use std::{collections::HashSet, path::PathBuf};
use uuid::Uuid;

/// A title that a file belongs to, and all files that can play it.
#[derive(Debug, Clone)]
pub struct Title {
    /// The film or the episode, as watched marks and positions name it.
    pub id: Uuid,
    /// The file that it goes by.
    pub plays: Uuid,
    /// That one first, then in no order.
    pub sources: Vec<TitleSource>,
}

/// One file that can play a title.
#[derive(Debug, Clone)]
pub struct TitleSource {
    pub file: Uuid,
    pub path: PathBuf,
    /// Who has it. `None` for this server itself.
    pub from: Option<From>,
    /// Which cut it is, and how long.
    pub timeline: Timeline,
    pub quality: Quality,
    /// Codec of the picture, in FFmpeg's words.
    pub video: Option<String>,
    /// What is spoken in it, as far as anybody says so, each once.
    pub languages: Vec<String>,
    /// Bits per second of the whole file.
    pub bit_rate: Option<u64>,
}

impl TitleSource {
    /// Takes in what somebody has found in the file. That is worth more than
    /// anything that its origin says.
    pub fn learn(&mut self, facts: &MediaFacts) {
        if let Some(seconds) = facts.duration {
            self.timeline.duration_ms = Some((seconds * 1000.0).round() as u64);
            self.timeline.measured = true;
        }
        if let Some((quality, codec)) = described(facts) {
            self.quality = quality;
            self.video = Some(codec);
        }
        let spoken = facts.audio.iter().filter(|one| !one.label.commentary);
        let spoken = spoken.filter_map(|one| one.label.language.as_deref());
        let mut known: Vec<String> = Vec::new();
        for one in spoken.map(|one| language(&one.to_lowercase()).to_owned()) {
            if !known.contains(&one) {
                known.push(one);
            }
        }
        if !known.is_empty() {
            self.languages = known;
        }
        self.bit_rate = facts.bit_rate.or(self.bit_rate);
    }
}

/// The origin of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct From {
    pub id: Uuid,
    pub name: String,
    pub kind: Kind,
    /// The administrator's order, the first one lowest.
    pub position: i32,
    pub enabled: bool,
}

/// The title of a file, with what `viewer` may play of it. A file with several
/// episodes plays the first of them that goes by it. `None` for a file without
/// a title.
pub async fn of_file(
    pool: &PgPool,
    file: Uuid,
    viewer: Uuid,
) -> Result<Option<Title>> {
    let viewer = Some(viewer);
    let title = sqlx::query!(
        r#"
        SELECT id AS "id!", file_id AS "plays!", is_film AS "is_film!"
        FROM (
            SELECT film.id, film.file_id, true AS is_film, 0 AS place
            FROM ferrex.media_files file
            JOIN ferrex.movie_references film ON film.id = file.media_id
            WHERE file.id = $1
            UNION ALL
            SELECT episode.id, episode.file_id, false, member.position
            FROM ferrex.episode_file_memberships member
            JOIN ferrex.episode_references episode
                ON episode.id = member.episode_id
            WHERE member.file_id = $1
        ) title
        ORDER BY file_id <> $1, place
        LIMIT 1
        "#,
        file,
    );
    let Some(title) = title.fetch_optional(pool).await? else {
        return Ok(None);
    };
    let known = sources(pool, title.id, title.is_film, title.plays, viewer);
    Ok(Some(Title {
        id: title.id,
        plays: title.plays,
        sources: known.await?,
    }))
}

/// Everything that plays a film, whoever may watch it from there. The file
/// that it goes by comes first.
pub async fn of_film(
    pool: &PgPool,
    film: Uuid,
    plays: Uuid,
) -> Result<Vec<TitleSource>> {
    sources(pool, film, true, plays, None).await
}

/// The file that a film or an episode goes by, and the origin that has it.
/// `None` for anything else, and for a title that somebody may not see.
pub async fn file_of(
    pool: &PgPool,
    corpus: &AuthorizedCorpus,
    title: Uuid,
) -> Result<Option<(Uuid, Option<Uuid>)>> {
    let file = sqlx::query!(
        r#"
        SELECT file.id AS "id!", file.origin_id
        FROM (
            SELECT file_id FROM ferrex.movie_references WHERE id = $1
            UNION ALL
            SELECT file_id FROM ferrex.episode_references WHERE id = $1
        ) title
        JOIN ferrex.media_files file ON file.id = title.file_id
        WHERE file.library_id = ANY($2)
        "#,
        title,
        &libraries(corpus),
    );
    let file = file.fetch_optional(pool).await?;
    Ok(file.map(|file| (file.id, file.origin_id)))
}

/// Who has the episodes of a season or a series that somebody may see. `None`
/// is this server itself.
pub async fn have_episodes(
    pool: &PgPool,
    corpus: &AuthorizedCorpus,
    of: Uuid,
) -> Result<HashSet<Option<Uuid>>> {
    let have = sqlx::query_scalar!(
        "SELECT DISTINCT file.origin_id
         FROM ferrex.episode_references episode
         JOIN ferrex.media_files file ON file.id = episode.file_id
         WHERE (episode.series_id = $1 OR episode.season_id = $1)
           AND file.library_id = ANY($2)
           AND file.is_available AND file.tombstoned_at IS NULL",
        of,
        &libraries(corpus),
    );
    Ok(have.fetch_all(pool).await?.into_iter().collect())
}

fn libraries(corpus: &AuthorizedCorpus) -> Vec<Uuid> {
    corpus
        .library_ids()
        .iter()
        .map(LibraryId::to_uuid)
        .collect()
}

async fn sources(
    pool: &PgPool,
    title: Uuid,
    is_film: bool,
    plays: Uuid,
    viewer: Option<Uuid>,
) -> Result<Vec<TitleSource>> {
    let rows = sqlx::query!(
        r#"
        SELECT file.id, file.file_path, file.filename, file.file_size,
               origin.id AS "origin_id?", origin.name AS "origin_name?",
               origin.kind AS "origin_kind?",
               origin.position AS "origin_position?",
               origin.enabled AS "origin_enabled?",
               offer.release AS "release?", offer.cut AS "cut?",
               offer.height AS "height?", offer.hdr AS "hdr?",
               offer.language AS "language?",
               inspection.facts AS "facts?", inspection.source_size AS "looked_at?"
        FROM ferrex.media_files file
        LEFT JOIN ferrex.origins origin ON origin.id = file.origin_id
        LEFT JOIN ferrex.origin_offers offer ON offer.id = file.offer_id
        LEFT JOIN ferrex.media_inspections inspection
            ON inspection.media_file_id = file.id
        WHERE file.is_available AND file.tombstoned_at IS NULL
          AND (file.origin_id IS NULL
               OR origin.removed_at IS NULL AND offer.withdrawn_at IS NULL
                  AND ($4::uuid IS NULL
                       OR ferrex.may_watch_from($4, origin.id)))
          AND CASE WHEN $2 THEN file.media_id = $1 ELSE EXISTS (
              SELECT FROM ferrex.episode_file_memberships member
              WHERE member.file_id = file.id AND member.episode_id = $1) END
        ORDER BY file.id <> $3, file.id
        "#,
        title,
        is_film,
        plays,
        viewer,
    );
    let mut sources = Vec::new();
    for row in rows.fetch_all(pool).await? {
        let from = match (row.origin_id, row.origin_name, row.origin_kind) {
            (Some(id), Some(name), Some(kind)) => Some(From {
                id,
                name,
                kind: Kind::of(&kind)?,
                position: row.origin_position.unwrap_or_default(),
                enabled: row.origin_enabled.unwrap_or_default(),
            }),
            _ => None,
        };
        // Facts about a file that has become another one since say nothing.
        let same = row.looked_at == Some(row.file_size);
        let facts = row.facts.filter(|_| same);
        let facts: Option<MediaFacts> =
            facts.and_then(|facts| serde_json::from_value(facts).ok());
        let said: Release = row
            .release
            .and_then(|release| serde_json::from_value(release).ok())
            .unwrap_or_default();
        let cut = match &from {
            Some(_) => row.cut.and_then(|cut| cut_of(&cut)),
            None => Cut::named_in(tags(&row.filename)),
        };
        let height = row.height.and_then(|one| u32::try_from(one).ok());
        let said_size = said.width.zip(said.height).map(names::lines);
        let mut source = TitleSource {
            file: row.id,
            path: PathBuf::from(row.file_path),
            from,
            timeline: Timeline {
                cut,
                duration_ms: said.duration_ms,
                measured: false,
            },
            quality: Quality {
                height: said_size.or(said.height).or(height),
                hdr: said.hdr.or(row.hdr).unwrap_or(false),
            },
            video: said.video,
            languages: row.language.into_iter().collect(),
            bit_rate: said.bit_rate,
        };
        if let Some(facts) = &facts {
            source.learn(facts);
        }
        sources.push(source);
    }
    Ok(sources)
}

/// A cut as offers are stored with it.
fn cut_of(word: &str) -> Option<Cut> {
    serde_json::from_value(serde_json::Value::from(word)).ok()
}

/// What a viewer has done with a title so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Watched {
    /// The file they picked, if they ever did.
    pub picked: Option<Uuid>,
    /// Where they stopped, in the cut that they watched last first.
    pub stopped: Vec<Stopped>,
}

/// Where somebody stopped in one cut, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stopped {
    pub position: f64,
    /// How long that cut is.
    pub duration: f64,
}

pub async fn watched(
    pool: &PgPool,
    user: Uuid,
    title: Uuid,
) -> Result<Watched> {
    let picked = sqlx::query_scalar!(
        "SELECT file_id FROM ferrex.source_choices
         WHERE user_id = $1 AND media_uuid = $2",
        user,
        title,
    );
    let stopped = sqlx::query!(
        r#"
        SELECT "position" AS "position!", duration AS "duration!"
        FROM (
            SELECT "position", duration, true AS is_last, last_watched
            FROM ferrex.user_watch_progress
            WHERE user_id = $1 AND media_uuid = $2
            UNION ALL
            SELECT "position", duration, false, last_watched
            FROM ferrex.cut_positions
            WHERE user_id = $1 AND media_uuid = $2
        ) stopped
        ORDER BY is_last DESC, last_watched DESC
        "#,
        user,
        title,
    );
    let (picked, stopped) =
        tokio::try_join!(picked.fetch_optional(pool), stopped.fetch_all(pool))?;
    let stopped = stopped.into_iter().map(|row| Stopped {
        position: row.position.into(),
        duration: row.duration.into(),
    });
    Ok(Watched {
        picked,
        stopped: stopped.collect(),
    })
}

/// Remembers the file that a viewer picked for a title. It counts on all of
/// their devices, until they pick another one.
pub async fn pick(
    pool: &PgPool,
    user: Uuid,
    title: Uuid,
    file: Uuid,
) -> Result<()> {
    sqlx::query!(
        "INSERT INTO ferrex.source_choices (user_id, media_uuid, file_id)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id, media_uuid) DO UPDATE
         SET file_id = EXCLUDED.file_id, chosen_at = now()",
        user,
        title,
        file,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// What follows the year in a file name. A film can be called like a cut.
fn tags(filename: &str) -> &str {
    let bytes = filename.as_bytes();
    let is_year = |at: usize| {
        bytes[at..at + 4].iter().all(u8::is_ascii_digit)
            && matches!(&bytes[at..at + 2], b"18" | b"19" | b"20")
            && at
                .checked_sub(1)
                .is_none_or(|at| !bytes[at].is_ascii_digit())
            && bytes.get(at + 4).is_none_or(|one| !one.is_ascii_digit())
    };
    let last = bytes.len().saturating_sub(3);
    (0..last)
        .rev()
        .find(|at| is_year(*at))
        .map_or("", |at| &filename[at + 4..])
}

fn described(facts: &MediaFacts) -> Option<(Quality, String)> {
    let video = facts.main_video()?;
    let quality = Quality {
        // A wide film that fills such a screen has as many as any other.
        height: Some(names::lines(video.display_size())),
        hdr: video.transfer != Transfer::Sdr || video.needs_dolby_vision(),
    };
    Some((quality, video.codec.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_in_a_file_counts_more_than_what_is_said_about_it() {
        let mut one = TitleSource {
            file: Uuid::nil(),
            path: "film.mkv".into(),
            from: None,
            timeline: Timeline {
                cut: None,
                duration_ms: Some(7_020_000),
                measured: false,
            },
            quality: Quality::default(),
            video: None,
            languages: vec!["en".into()],
            bit_rate: Some(8_000_000),
        };
        let facts = serde_json::json!({
            "container": "matroska", "duration": 7019.4, "start": 0.0,
            "video": [{
                "index": 0, "codec": "hevc", "width": 3840, "height": 1600,
                "bit_depth": 10, "chroma": "4:2:0",
                "pixel_format": "yuv420p10le", "transfer": "pq",
            }],
            "audio": [], "subtitles": [],
        });
        one.learn(&serde_json::from_value(facts.clone()).unwrap());
        assert_eq!(one.languages, ["en"], "the file does not say");
        let sound = |index, language: &str, commentary| {
            serde_json::json!({
                "index": index, "codec": "ac3", "channels": 6,
                "sample_rate": 48_000, "language": language,
                "commentary": commentary,
            })
        };
        let mut facts = facts;
        facts["audio"] = serde_json::json!([
            sound(1, "ger", false),
            sound(2, "eng", false),
            sound(3, "deu", false),
            sound(4, "fre", true),
        ]);
        one.learn(&serde_json::from_value(facts).unwrap());
        assert_eq!(one.languages, ["de", "en"]);
        assert_eq!(one.timeline.duration_ms, Some(7_019_400));
        assert!(one.timeline.measured && one.quality.hdr);
        assert_eq!(one.quality.height, Some(2160), "a wide 4K film");
        assert_eq!(one.video.as_deref(), Some("hevc"));
        assert_eq!(one.bit_rate, Some(8_000_000), "nobody counted it");
    }

    #[test]
    fn a_cut_is_only_named_after_the_year() {
        let cut = |name| Cut::named_in(tags(name));
        assert_eq!(
            cut("Blade Runner (1982) Director's Cut 2160p.mkv"),
            Some(Cut::Directors)
        );
        assert_eq!(cut("The Final Cut (2004).mkv"), None);
        assert_eq!(cut("2001 A Space Odyssey 1968 IMAX.mkv"), Some(Cut::Imax));
        assert_eq!(cut("Extended.mkv"), None);
        assert_eq!(cut("Olé 1999 uncut.mkv"), Some(Cut::Unrated));
        assert_eq!(cut("20"), None);
        assert_eq!(cut_of("fan_edit"), Some(Cut::FanEdit));
    }
}
