//! TMDB has no poster for some films and series. They are in the library like
//! any other, and clients draw something else in its place.

use anyhow::{Context, Result};
use ferrex_console::libraries::Kind;
use ferrex_core::{
    api::{
        routes::v1,
        types::{
            MovieReferenceBatchBundleResponse, MovieReferenceBatchResponse,
            SeriesBundleBundleResponse, SeriesBundleResponse,
            catalog_indices::AllLibraryIndicesResponse,
            media_cards::ResolveMediaCardsResponse,
        },
    },
    database::catalog_projection::{publish, stage_next},
};
use ferrex_flatbuffers::{FLATBUFFERS_MIME, fb};
use rkyv::{rancor::Error, util::AlignedVec};
use scanned::Scanned;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;
#[path = "fixtures/scanned.rs"]
mod scanned;
#[path = "fixtures/tmdb.rs"]
mod tmdb;

const FILM: &str = "Night Train Home";
const SERIES: &str = "Harbour Lights";

/// Titles, and whether each has a poster.
type Seen = Vec<(String, bool)>;

fn seen(expected: &[(&str, bool)]) -> Seen {
    let all = expected.iter();
    all.map(|(title, poster)| ((*title).into(), *poster))
        .collect()
}

/// Whatever is in all libraries, as grids ask for it: the order first, and
/// then the cards.
async fn cards(scanned: &Scanned) -> Result<Seen> {
    let order = json!({
        "schema_version": 1, "request_id": Uuid::now_v7(), "expected": null,
        "filters": {"genres": [], "sort": "title", "order": "ascending"},
    });
    let order: AllLibraryIndicesResponse =
        scanned.post(v1::libraries::ALL_INDICES, order).await?;
    let ids: Vec<_> = order.items.iter().map(|one| one.media_id).collect();
    let cards = json!({
        "schema_version": 1, "request_id": Uuid::now_v7(), "expected": null,
        "media_ids": ids,
    });
    let cards: ResolveMediaCardsResponse =
        scanned.post(v1::media::RESOLVE_CARDS, cards).await?;
    let cards = cards.items.into_iter().filter_map(|card| card.summary);
    let mut cards: Seen = cards
        .map(|card| (card.title, card.poster_iid.is_some()))
        .collect();
    cards.sort();
    Ok(cards)
}

/// Everything in a library, as phones or the desktop take it over.
async fn library(
    scanned: &Scanned,
    route: &str,
    library: Uuid,
    format: &str,
) -> Vec<u8> {
    let path = route.replace("{id}", &library.to_string());
    let answer = scanned
        .console
        .server
        .get(&path)
        .add_header("authorization", &scanned.console.bearer)
        .add_header("accept", format)
        .await;
    answer.assert_status_ok();
    answer.as_bytes().to_vec()
}

async fn on_phones(scanned: &Scanned) -> Result<Seen> {
    let mut seen = Seen::new();
    let films = v1::libraries::movie_batches::COLLECTION;
    let films =
        library(scanned, films, scanned.libraries[0], FLATBUFFERS_MIME).await;
    let films = flatbuffers::root::<fb::library::BatchFetchResponse>(&films)?;
    for batch in films.batches().context("batches")?.iter() {
        for one in batch.items().context("films")?.iter() {
            let film = one.variant_as_movie_reference().context("a film")?;
            let details = film.details().context("details")?;
            let poster = details.primary_poster_iid();
            seen.push((film.title().into(), poster.is_some()));
        }
    }
    let shows = v1::libraries::series_bundles::COLLECTION;
    let shows =
        library(scanned, shows, scanned.libraries[1], FLATBUFFERS_MIME).await;
    let shows =
        flatbuffers::root::<fb::library::SeriesBundleFetchResponse>(&shows)?;
    for bundle in shows.bundles().context("bundles")?.iter() {
        let items = bundle.items().context("episodes")?;
        for one in items.iter() {
            if let Some(series) = one.variant_as_series_reference() {
                let details = series.details().context("details")?;
                let poster = details.primary_poster_iid();
                seen.push((series.title().into(), poster.is_some()));
            }
        }
    }
    seen.sort();
    Ok(seen)
}

async fn on_the_desktop(scanned: &Scanned) -> Result<Seen> {
    const RKYV: &str = "application/octet-stream";
    let aligned = |bytes: &[u8]| {
        let mut copy: AlignedVec = AlignedVec::with_capacity(bytes.len());
        copy.extend_from_slice(bytes);
        copy
    };
    let mut seen = Seen::new();
    let films = v1::libraries::movie_batches::COLLECTION;
    let films = library(scanned, films, scanned.libraries[0], RKYV).await;
    let films = rkyv::from_bytes::<MovieReferenceBatchBundleResponse, Error>(
        &aligned(&films),
    )?;
    for batch in films.batches {
        let batch = rkyv::from_bytes::<MovieReferenceBatchResponse, Error>(
            &aligned(&batch.bytes),
        )?;
        seen.extend(batch.movies.into_iter().map(|film| {
            let poster = film.details.primary_poster_iid;
            (film.title.to_string(), poster.is_some())
        }));
    }
    let shows = v1::libraries::series_bundles::COLLECTION;
    let shows = library(scanned, shows, scanned.libraries[1], RKYV).await;
    let shows = rkyv::from_bytes::<SeriesBundleBundleResponse, Error>(
        &aligned(&shows),
    )?;
    for (bundle, _) in shows.bundles {
        let bundle = rkyv::from_bytes::<SeriesBundleResponse, Error>(
            &aligned(&bundle.bytes),
        )?;
        let poster = bundle.series.details.primary_poster_iid;
        seen.push((bundle.series.title.to_string(), poster.is_some()));
    }
    seen.sort();
    Ok(seen)
}

/// Does what the server otherwise does a moment later.
async fn refresh(pool: &PgPool) -> Result<()> {
    let mut connection = pool.acquire().await?;
    while let Some(staged) = stage_next(&mut connection).await? {
        publish(pool, staged).await?;
    }
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_title_without_poster_is_there_like_any_other(
    pool: PgPool,
) -> Result<()> {
    let films = ["Dune (1984)/film.mkv", "Night Train Home (1961)/film.mkv"];
    let shows = ["Harbour Lights/Season 1/Harbour Lights S01E01.mkv"];
    let libraries: [(Kind, &[&str]); 2] =
        [(Kind::Films, &films), (Kind::Series, &shows)];
    let scanned = Scanned::open(&pool, &libraries).await?;
    scanned.rest().await?;
    refresh(&pool).await?;

    let all = seen(&[("Dune", true), (SERIES, false), (FILM, false)]);
    assert_eq!(cards(&scanned).await?, all);
    assert_eq!(on_phones(&scanned).await?, all);
    assert_eq!(on_the_desktop(&scanned).await?, all);
    scanned.scan().await?;
    refresh(&pool).await?;
    assert_eq!(cards(&scanned).await?, all);

    for title in [FILM, SERIES] {
        let words = json!({"text": title, "fields": ["title"]});
        let found: Value = scanned.post(v1::media::SEARCH, words).await?;
        let card = &found["groups"][0]["card"];
        assert_eq!(card["title"], title);
        assert_eq!(card["poster_iid"], Value::Null);
    }

    // Somebody has begun to watch the film.
    sqlx::query(
        "INSERT INTO user_watch_progress (user_id, media_uuid, media_type,
             position, duration, last_watched, updated_at)
         SELECT account.id, film.id, 0, 600, 5040, 1000, 1000
         FROM users account, movie_references film WHERE film.title = $1",
    )
    .bind(FILM)
    .execute(&pool)
    .await?;
    let home: Value = scanned.console.get(v1::home::ROOT).await;
    let begun = &home["rows"][0]["items"][0];
    assert_eq!(begun["title"], FILM, "{home}");
    assert_eq!(begun["poster_iid"], Value::Null);
    Ok(())
}
