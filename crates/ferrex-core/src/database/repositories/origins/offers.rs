//! What origins list, whether anybody wants it or not.

use crate::error::Result;
use ferrex_sources::{
    name::Name,
    offer::{Offer, OfferKind, Section, SectionOf},
};
use serde::Serialize;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet, hash_map::Entry};
use uuid::Uuid;

/// Fewer titles than this can go at once without a second thought.
const A_FEW: usize = 20;
/// Longest key and longest name, in bytes, and most sections of one offer. No
/// origin needs more, and one that means harm knows no end.
pub const KEY: usize = 256;
const NAME: usize = 1_000;
const SECTIONS: usize = 100;

/// Films, or series, or the episodes of one series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Films,
    Series,
    /// By the id of the series' offer.
    EpisodesOf(Uuid),
}

impl Which {
    fn kind(self) -> &'static str {
        match self {
            Self::Films => "film",
            Self::Series => "series",
            Self::EpisodesOf(_) => "episode",
        }
    }

    fn series(self) -> Option<Uuid> {
        match self {
            Self::EpisodesOf(series) => Some(series),
            Self::Films | Self::Series => None,
        }
    }
}

impl From<SectionOf> for Which {
    fn from(of: SectionOf) -> Self {
        match of {
            SectionOf::Films => Self::Films,
            SectionOf::Series => Self::Series,
        }
    }
}

/// What became of the offers that somebody read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Kept {
    /// Nobody has seen them before.
    pub added: usize,
    /// Something about them is different, or they have come back.
    pub changed: usize,
}

/// What became of the offers that an origin no longer lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withdrawn {
    /// So many are gone.
    Gone(usize),
    /// So many would be, which is too much to believe. They all stay.
    HeldBack(usize),
}

/// One row, as the statement reads it.
#[derive(Serialize)]
struct Row<'a> {
    key: &'a str,
    season: Option<u16>,
    episode: Option<u16>,
    name: &'a str,
    title: String,
    year: Option<u16>,
    released: Option<chrono::NaiveDate>,
    language: Option<String>,
    cut: Option<serde_json::Value>,
    height: Option<u32>,
    hdr: bool,
    adult: bool,
    sections: Vec<&'a str>,
    tmdb_claim: Option<i64>,
    imdb_claim: Option<&'a str>,
    release: &'a ferrex_sources::offer::Release,
    cover: Option<&'a str>,
    changed_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl<'a> Row<'a> {
    fn of(offer: &'a Offer) -> Option<Self> {
        let fits = !offer.key.is_empty()
            && offer.key.len() <= KEY
            && offer.name.len() <= NAME;
        let name = Name::read(&offer.name);
        if !fits || name.title.is_empty() {
            return None;
        }
        let place = match &offer.kind {
            OfferKind::Film | OfferKind::Series => None,
            OfferKind::Episode {
                season, episode, ..
            } => Some((*season, *episode)),
        };
        // A smallint holds no more, and nobody counts that far.
        if place.is_some_and(|(one, other)| one.max(other) > 32_767) {
            return None;
        }
        let height = offer.release.height.filter(|height| *height > 0);
        Some(Self {
            key: &offer.key,
            season: place.map(|(season, _)| season),
            episode: place.map(|(_, episode)| episode),
            name: &offer.name,
            title: name.title,
            year: offer.year.or(name.year),
            released: offer.released,
            language: name.language,
            cut: name.cut.and_then(|cut| serde_json::to_value(cut).ok()),
            height: height.or(name.height),
            hdr: offer.release.hdr.unwrap_or(name.hdr),
            adult: offer.adult,
            sections: offer
                .sections
                .iter()
                .map(String::as_str)
                .filter(|key| (1..=KEY).contains(&key.len()))
                .take(SECTIONS)
                .collect(),
            tmdb_claim: offer.claims.tmdb.and_then(|id| i64::try_from(id).ok()),
            imdb_claim: offer.claims.imdb.as_deref(),
            release: &offer.release,
            cover: offer.cover.as_deref(),
            changed_at: offer.changed,
        })
    }
}

/// Keeps what an origin lists. Offers of another kind than `which` are left
/// out.
pub async fn keep(
    pool: &PgPool,
    origin: Uuid,
    which: Which,
    offers: &[Offer],
) -> Result<Kept> {
    // Some lists have a title once for every section it is in.
    let mut rows: Vec<Row<'_>> = Vec::with_capacity(offers.len());
    let mut places = HashMap::new();
    let kind = |offer: &&Offer| {
        matches!(
            (&offer.kind, which),
            (OfferKind::Film, Which::Films)
                | (OfferKind::Series, Which::Series)
                | (OfferKind::Episode { .. }, Which::EpisodesOf(_))
        )
    };
    let offers = offers.iter().filter(kind).cloned().map(Offer::tidy);
    let offers: Vec<Offer> = offers.collect();
    for row in offers.iter().filter_map(Row::of) {
        match places.entry(row.key) {
            Entry::Vacant(place) => {
                place.insert(rows.len());
                rows.push(row);
            }
            Entry::Occupied(place) => {
                let sections = &mut rows[*place.get()].sections;
                for one in row.sections {
                    if sections.len() < SECTIONS && !sections.contains(&one) {
                        sections.push(one);
                    }
                }
            }
        }
    }
    if rows.is_empty() {
        return Ok(Kept::default());
    }
    let added = sqlx::query_scalar!(
        r#"
        INSERT INTO ferrex.origin_offers AS offer (
            origin_id, kind, series_id, key, season, episode, name, title,
            year, released, language, cut, height, hdr, adult, sections,
            tmdb_claim, imdb_claim, release, cover, changed_at
        )
        SELECT $1, $2, $3, said.key, said.season, said.episode, said.name,
               said.title, said.year, said.released, said.language, said.cut,
               said.height, said.hdr, said.adult, said.sections,
               said.tmdb_claim, said.imdb_claim,
               jsonb_strip_nulls(said.release), said.cover, said.changed_at
        FROM jsonb_to_recordset($4) AS said (
            key text, season smallint, episode smallint, name text, title text,
            year smallint, released date, language text, cut text,
            height integer, hdr boolean, adult boolean, sections text[],
            tmdb_claim bigint, imdb_claim text, release jsonb,
            cover text, changed_at timestamptz
        )
        ON CONFLICT (origin_id, kind, key) DO UPDATE SET
            series_id = EXCLUDED.series_id, season = EXCLUDED.season,
            episode = EXCLUDED.episode, name = EXCLUDED.name,
            title = EXCLUDED.title, year = EXCLUDED.year,
            released = EXCLUDED.released, language = EXCLUDED.language,
            cut = EXCLUDED.cut, hdr = EXCLUDED.hdr, adult = EXCLUDED.adult,
            -- A list says less than the answer about a single title.
            height = coalesce(EXCLUDED.height, offer.height),
            release = offer.release || EXCLUDED.release,
            sections = EXCLUDED.sections, tmdb_claim = EXCLUDED.tmdb_claim,
            imdb_claim = EXCLUDED.imdb_claim, cover = EXCLUDED.cover,
            changed_at = EXCLUDED.changed_at,
            withdrawn_at = NULL,
            -- With another name or number it can be another film. Who a person
            -- says that it is counts as long as it has the same name.
            matched = CASE
                WHEN ferrex.is_same_offer(offer, EXCLUDED)
                  OR (offer.matched = 'chosen' AND offer.title = EXCLUDED.title)
                THEN offer.matched
                WHEN offer.title = EXCLUDED.title
                 AND offer.year IS NOT DISTINCT FROM EXCLUDED.year
                 AND offer.matched <> 'renamed'
                THEN 'open' ELSE 'renamed' END,
            tmdb_id = CASE
                WHEN ferrex.is_same_offer(offer, EXCLUDED)
                  OR (offer.matched = 'chosen' AND offer.title = EXCLUDED.title)
                THEN offer.tmdb_id END,
            evidence = CASE WHEN ferrex.is_same_offer(offer, EXCLUDED)
                THEN offer.evidence END,
            episodes_at = CASE
                WHEN offer.withdrawn_at IS NULL
                 AND ferrex.is_same_offer(offer, EXCLUDED)
                THEN offer.episodes_at END
        WHERE offer.withdrawn_at IS NOT NULL
           OR NOT ferrex.is_same_offer(offer, EXCLUDED)
           OR (offer.name, offer.adult, offer.sections, offer.cover,
               offer.changed_at, offer.series_id, offer.season, offer.episode)
              IS DISTINCT FROM
              (EXCLUDED.name, EXCLUDED.adult, EXCLUDED.sections,
               EXCLUDED.cover, EXCLUDED.changed_at, EXCLUDED.series_id,
               EXCLUDED.season, EXCLUDED.episode)
           OR NOT offer.release @> EXCLUDED.release
        RETURNING xmax = 0 AS "added!"
        "#,
        origin,
        which.kind(),
        which.series(),
        serde_json::to_value(&rows)?,
    )
    .fetch_all(pool)
    .await?;
    let new = added.iter().filter(|added| **added).count();
    Ok(Kept {
        added: new,
        changed: added.len() - new,
    })
}

/// Where an origin says that the poster of an offer is.
pub async fn cover(
    pool: &PgPool,
    origin: Uuid,
    offer: Uuid,
) -> Result<Option<String>> {
    let cover = sqlx::query_scalar!(
        "SELECT cover FROM ferrex.origin_offers
         WHERE id = $1 AND origin_id = $2 AND withdrawn_at IS NULL",
        offer,
        origin,
    );
    Ok(cover.fetch_optional(pool).await?.flatten())
}

/// Lets go of everything that an origin has listed, because it is over with
/// it for good.
pub async fn withdraw_all(pool: &PgPool, origin: Uuid) -> Result<u64> {
    let gone = sqlx::query!(
        "UPDATE ferrex.origin_offers SET withdrawn_at = now()
         WHERE origin_id = $1 AND withdrawn_at IS NULL",
        origin,
    );
    Ok(gone.execute(pool).await?.rows_affected())
}

/// Lets go of what an origin no longer lists. `present` has the keys of all
/// that it lists, so call this only after a list that came to its end.
///
/// A provider with a fault often answers with a short list. When more than
/// half would go at once, nothing does, unless somebody is `sure`.
pub async fn withdraw(
    pool: &PgPool,
    origin: Uuid,
    which: Which,
    present: &HashSet<String>,
    sure: bool,
) -> Result<Withdrawn> {
    let known = sqlx::query!(
        "SELECT id, key FROM ferrex.origin_offers
         WHERE origin_id = $1 AND kind = $2 AND withdrawn_at IS NULL
           AND series_id IS NOT DISTINCT FROM $3",
        origin,
        which.kind(),
        which.series(),
    )
    .fetch_all(pool)
    .await?;
    let gone: Vec<Uuid> = known
        .iter()
        .filter(|one| !present.contains(&one.key))
        .map(|one| one.id)
        .collect();
    if !sure && gone.len() > A_FEW && gone.len() * 2 > known.len() {
        return Ok(Withdrawn::HeldBack(gone.len()));
    }
    for some in gone.chunks(1_000) {
        sqlx::query!(
            "UPDATE ferrex.origin_offers SET withdrawn_at = now()
             WHERE id = ANY($1) OR series_id = ANY($1)",
            some,
        )
        .execute(pool)
        .await?;
    }
    Ok(Withdrawn::Gone(gone.len()))
}

/// Keeps the sections of an origin in place of those it had before.
pub async fn keep_sections(
    pool: &PgPool,
    origin: Uuid,
    sections: &[Section],
) -> Result<()> {
    let holds = |one: &Section| match one.of {
        SectionOf::Films => "films".to_owned(),
        SectionOf::Series => "series".to_owned(),
    };
    let mut seen = HashSet::new();
    let sections = sections.iter().filter(|one| {
        !one.key.is_empty()
            && one.key.len() <= 256
            && seen.insert((one.of, &one.key))
    });
    let sections: Vec<&Section> = sections.collect();
    let all: Vec<String> = sections.iter().map(|one| holds(one)).collect();
    let keys: Vec<String> =
        sections.iter().map(|one| one.key.clone()).collect();
    let names: Vec<String> =
        sections.iter().map(|one| one.name.clone()).collect();
    let mut transaction = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM ferrex.origin_sections section
         WHERE origin_id = $1 AND NOT EXISTS (
             SELECT FROM unnest($2::text[], $3::text[]) AS now(holds, key)
             WHERE now.holds = section.holds AND now.key = section.key)",
        origin,
        &all,
        &keys,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        "INSERT INTO ferrex.origin_sections
             (origin_id, holds, key, name, position)
         SELECT $1, holds, key, name, place::integer
         FROM unnest($2::text[], $3::text[], $4::text[])
              WITH ORDINALITY AS now(holds, key, name, place)
         ON CONFLICT (origin_id, holds, key) DO UPDATE
         SET name = EXCLUDED.name, position = EXCLUDED.position",
        origin,
        &all,
        &keys,
        &names,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}
