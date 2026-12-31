//! Scanning a library from the start costs people nothing, and neither does
//! deleting it and adding it again.

use anyhow::Result;
use axum::http::Method;
use axum_test::TestServer;
use console::{Console, data};
use ferrex_console::libraries::{
    Kind, LIBRARIES, LIBRARY, Libraries, RESET, Wanted,
};
use ferrex_core::{
    api::routes::v1,
    database::{
        repositories::known_titles,
        repository_ports::{images::VarInput, media_references::CatalogKey},
    },
};
use ferrex_model::{
    EpisodeID, ImageMediaType, ImageSize, LibraryId, MediaFile, MediaID,
    MovieID, SeriesID,
};
use ferrex_server::infra::app_state::AppState;
use futures::future::try_join_all;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    collections::BTreeSet,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};
use uuid::Uuid;

mod common;
#[path = "fixtures/console.rs"]
mod console;

/// Files, and the films that TMDB finds for them. One film has two files.
const FILMS: [(&str, u64, &str); 5] = [
    ("Dune.mkv", 438_631, "Dune"),
    ("Dune 4K.mkv", 438_631, "Dune"),
    ("Heat.mkv", 949, "Heat"),
    ("Solaris.mkv", 593, "Solaris"),
    ("Alien.mkv", 348, "Alien"),
];
const CHANNELS: &str =
    "personal_channels_version=1&collection_source_version=1";

/// Somebody who is signed in.
struct Person<'a> {
    server: &'a TestServer,
    bearer: String,
}

impl Person<'_> {
    async fn send(&self, method: Method, path: &str, body: Value) -> Value {
        let mut request = self.server.method(method.clone(), path);
        if !body.is_null() {
            request = request.json(&body);
        }
        let answer = request.add_header("authorization", &self.bearer).await;
        let said = answer.text();
        assert!(answer.status_code().is_success(), "{method} {path}: {said}");
        let said: Value = serde_json::from_str(&said).unwrap_or_default();
        said["data"].clone()
    }

    async fn get(&self, path: &str) -> Value {
        self.send(Method::GET, path, Value::Null).await
    }

    async fn library(&self, name: &str, kind: Kind, folder: &Path) -> Uuid {
        let wanted = Wanted {
            name: name.into(),
            kind,
            folders: vec![folder.display().to_string()],
            on: true,
            watches: false,
            anime: None,
            lookup: None,
            music_lookup: None,
            regular: false,
            every_minutes: 60,
            seen: None,
        };
        let all = self.send(Method::POST, LIBRARIES, json!(wanted)).await;
        let all: Libraries = serde_json::from_value(all).unwrap();
        all.all.iter().find(|one| one.name == name).unwrap().id
    }

    /// Starts a library over, or deletes it.
    async fn ends(&self, method: Method, path: &str, id: Uuid) {
        let path = path.replace("{id}", &id.to_string());
        self.send(method, &path, Value::Null).await;
    }
}

/// Stands in for a scan that has looked up what the files are.
struct Scan<'a> {
    state: &'a AppState,
    library: Uuid,
    folder: PathBuf,
}

impl Scan<'_> {
    async fn id_for(&self, key: CatalogKey<'_>) -> Result<Uuid> {
        Ok(self.state.unit_of_work().media_refs.id_for(key).await?)
    }

    async fn poster(
        &self,
        media_id: Uuid,
        media_type: ImageMediaType,
        path: &str,
    ) -> Result<Uuid> {
        let poster = VarInput {
            media_id,
            media_type,
            tmdb_path: path,
            imz: ImageSize::poster(),
            width: 0,
            height: 0,
            lang: "",
            v_avg: 0.0,
            v_cnt: 0,
            is_primary: true,
        };
        let images = self.state.unit_of_work().images.clone();
        Ok(images.upsert_variant(&poster).await?.iid)
    }

    async fn file(&self, name: &str, of: MediaID) -> Result<MediaFile> {
        let path = self.folder.join(name);
        let library = LibraryId(self.library);
        let mut file =
            MediaFile::new_with_policy(of, path.clone(), library, true)?;
        let key = CatalogKey::File(path.to_str().unwrap());
        file.id = self.id_for(key).await?;
        Ok(file)
    }

    /// Finds films side by side, as a scan does. Returns their ids.
    async fn films(&self, some: &[(&str, u64, &str)]) -> Result<Vec<Uuid>> {
        try_join_all(some.iter().map(|film| self.film(*film))).await
    }

    async fn film(
        &self,
        (name, tmdb_id, title): (&str, u64, &str),
    ) -> Result<Uuid> {
        let library = LibraryId(self.library);
        let id = self.id_for(CatalogKey::Movie { library, tmdb_id }).await?;
        let path = format!("/{tmdb_id}.jpg");
        let poster = self.poster(id, ImageMediaType::Movie, &path).await?;
        let film = json!({
            "id": id,
            "library_id": library,
            "tmdb_id": tmdb_id,
            "title": title,
            "endpoint": "",
            "file": self.file(name, MediaID::Movie(MovieID(id))).await?,
            "details": details("title", title, tmdb_id, poster),
        });
        let film = serde_json::from_value(film)?;
        let refs = self.state.unit_of_work().media_refs.clone();
        Ok(*refs.store_movie_reference(&film).await?.as_uuid())
    }

    /// Finds the first episode of a series. Returns the ids of the series,
    /// the season and the episode.
    async fn episode(&self, name: &str) -> Result<[Uuid; 3]> {
        let refs = self.state.unit_of_work().media_refs.clone();
        let (library, tmdb_id) = (LibraryId(self.library), 1_438);
        let id = self.id_for(CatalogKey::Series { library, tmdb_id }).await?;
        let poster =
            self.poster(id, ImageMediaType::Series, "/wire.jpg").await?;
        let show = json!({
            "id": id,
            "library_id": library,
            "tmdb_id": tmdb_id,
            "title": "The Wire",
            "endpoint": "",
            "details": details("name", "The Wire", tmdb_id, poster),
        });
        let show = serde_json::from_value(show)?;
        let show = *refs.store_series_reference(&show).await?.as_uuid();

        let series = SeriesID(show);
        let key = CatalogKey::Season { series, number: 1 };
        let season = json!({
            "id": self.id_for(key).await?,
            "library_id": library,
            "series_id": show,
            "season_number": 1,
            "tmdb_series_id": tmdb_id,
            "endpoint": "",
            "details": {
                "id": 1, "season_number": 1, "name": "One", "episode_count": 1,
            },
        });
        let season = serde_json::from_value(season)?;
        let season = *refs.store_season_reference(&season).await?.as_uuid();

        let key = CatalogKey::Episode {
            series,
            season: 1,
            number: 1,
        };
        let id = self.id_for(key).await?;
        let of = MediaID::Episode(EpisodeID(id));
        let episode = json!({
            "id": id,
            "library_id": library,
            "series_id": show,
            "season_id": season,
            "season_number": 1,
            "episode_number": 1,
            "tmdb_series_id": tmdb_id,
            "endpoint": "",
            "file": self.file(name, of).await?,
            "details": {
                "id": 1, "season_number": 1, "episode_number": 1,
                "name": "The Target",
            },
        });
        let episode = serde_json::from_value(episode)?;
        let episode = refs.store_episode_reference(&episode).await?;
        Ok([show, season, *episode.as_uuid()])
    }
}

fn details(named: &str, name: &str, tmdb_id: u64, poster: Uuid) -> Value {
    json!({
        named: name,
        "id": tmdb_id,
        "primary_poster_iid": poster,
        "images": {"posters": [], "backdrops": [], "logos": [], "stills": []},
        "cast": [],
        "crew": [],
        "external_ids": {},
    })
}

/// An account that sees every library there is now, and none that comes later.
async fn let_in(pool: &PgPool, account: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE account_content_policies
         SET all_libraries = false, revision = revision + 1
         WHERE account_id = $1",
    )
    .bind(account)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO account_library_grants (account_id, library_id)
         SELECT $1, id FROM libraries ON CONFLICT DO NOTHING",
    )
    .bind(account)
    .execute(pool)
    .await?;
    Ok(())
}

async fn files(pool: &PgPool) -> Result<Vec<(String, Uuid)>> {
    let all = "SELECT file_path, id FROM media_files ORDER BY file_path";
    Ok(sqlx::query_as(all).fetch_all(pool).await?)
}

/// What Ben has made.
struct Made {
    evenings: String,
    favourites: String,
    lineup: String,
}

impl Made {
    async fn by(ben: &Person<'_>, library: Uuid, films: &[Uuid]) -> Self {
        let [dune, _, heat, _, alien] = films else {
            panic!("{films:?}")
        };
        let place = json!({
            "media_id": dune, "position": 2_000.0, "duration": 9_000.0,
        });
        ben.send(Method::POST, v1::watch::UPDATE_PROGRESS, place)
            .await;
        let seen = v1::watch::MOVIE_WATCHED;
        let seen = seen.replace("{media_id}", &heat.to_string());
        ben.send(Method::POST, &seen, Value::Null).await;

        // One collection is about everything, the other about this library.
        let mut made = Vec::new();
        let only = json!({"type": "library", "library_id": library});
        for (title, about) in
            [("Evenings", json!({"type": "all"})), ("Favourites", only)]
        {
            let new = json!({"title": title, "media_scope": about});
            let path = v1::collections::COLLECTION;
            let new = ben.send(Method::POST, path, new).await;
            let id = &new["collection"]["summary"]["identity"]["id"];
            let id = id.as_str().unwrap().to_owned();
            let items = [dune, heat, alien]
                .map(|id| json!({"media_id": {"Movie": id}}));
            let path = v1::collections::MANUAL_ADD_ITEMS;
            let path = path.replace("{collection_id}", &id);
            ben.send(Method::POST, &path, json!({"items": items})).await;
            made.push(id);
        }
        let favourites = made.pop().unwrap();
        let evenings = made.pop().unwrap();

        let mut picture = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(24, 36, image::Rgb([28, 82, 85]))
            .write_to(&mut picture, image::ImageFormat::Png)
            .unwrap();
        let path = format!("/api/v1/artwork/uploads/{}", Uuid::now_v7());
        let picture = ben
            .server
            .post(&path)
            .add_header("authorization", &ben.bearer)
            .bytes(picture.into_inner().into())
            .await;
        let picture: Value = data(picture.json());
        let whole = json!({"x": 0, "y": 0, "width": 10_000, "height": 10_000});
        let cover = json!({
            "command_id": Uuid::now_v7(),
            "expected_revision": 0,
            "poster": {
                "source": {
                    "kind": "upload", "upload_id": picture["upload_id"],
                },
                "crop": whole,
            },
            "backdrop": null,
            "thumbnail": null,
        });
        let path = format!("/api/v1/artwork/collection/{favourites}");
        ben.send(Method::PUT, &path, cover).await;

        let lineup = json!({
            "title": "Film night",
            "library_id": library,
            "additional_library_ids": [],
            "source": {
                "kind": "manual",
                "media_ids": [{"Movie": heat}, {"Movie": dune}],
            },
        });
        let path = "/api/v1/channels/preview";
        let lineup = ben.send(Method::POST, path, lineup).await;
        let lineup = json!({
            "preview_id": lineup["preview_id"], "command_id": Uuid::now_v7(),
        });
        let lineup = ben.send(Method::POST, "/api/v1/channels", lineup).await;
        let lineup = lineup["id"].as_str().unwrap().to_owned();
        Self {
            evenings,
            favourites,
            lineup,
        }
    }

    /// Everything that Ben finds of it.
    async fn found(&self, ben: &Person<'_>) -> Value {
        let guide = format!("{}?version=1&{CHANNELS}", v1::channels::DIRECTORY);
        let guide = ben.get(&guide).await;
        let guide = guide["entries"].as_array().unwrap().iter();
        let guide: Vec<_> = guide.map(|one| one["title"].clone()).collect();
        json!({
            "goes on": ben.get(v1::watch::CONTINUE).await,
            "seen": ben.get(v1::watch::STATE).await["completed"],
            "evenings": titles(ben, &self.evenings).await,
            "guide": guide,
        })
    }

    async fn cover(&self, ben: &Person<'_>) -> Value {
        let path = format!("/api/v1/artwork/collection/{}", self.favourites);
        ben.get(&path).await
    }

    async fn lineup(&self, ben: &Person<'_>) -> Value {
        ben.get(&format!("/api/v1/channels/{}", self.lineup)).await
    }
}

async fn titles(ben: &Person<'_>, collection: &str) -> Vec<String> {
    let path = v1::collections::ITEMS.replace("{collection_id}", collection);
    let all = ben.get(&path).await;
    let all = all["items"].as_array().unwrap().iter();
    all.map(|one| one["title"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn people_find_what_they_left(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let (server, state) = (&console.server, &console.state);
    let anna = Person {
        server,
        bearer: console.bearer.clone(),
    };
    let (ben_id, token) =
        common::create_test_account(server, state, "ben").await?;
    let ben = Person {
        server,
        bearer: format!("Bearer {token}"),
    };

    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    let (folder, shows) = (media.join("films"), media.join("shows"));
    fs::create_dir(&folder)?;
    fs::create_dir(&shows)?;
    for (name, ..) in FILMS {
        fs::write(folder.join(name), "a film")?;
    }
    fs::write(shows.join("The Wire S01E01.mkv"), "an episode")?;
    let library = anna.library("Films", Kind::Films, &folder).await;
    let series = anna.library("Shows", Kind::Series, &shows).await;
    let_in(&pool, ben_id).await?;
    let films_there = Scan {
        state,
        library,
        folder: folder.clone(),
    };
    let films = films_there.films(&FILMS).await?;
    assert_eq!(films[0], films[1], "both files are the same film");
    let shows_there = Scan {
        state,
        library: series,
        folder: shows.clone(),
    };
    let episode = shows_there.episode("The Wire S01E01.mkv").await?;

    let made = Made::by(&ben, library, &films).await;
    let follow = json!({
        "command_id": Uuid::now_v7(), "media_id": {"Series": episode[0]},
    });
    let path = format!("{}?{CHANNELS}", v1::channels::FOLLOW);
    ben.send(Method::POST, &path, follow).await;
    // An old app wrote down the file instead of the film.
    sqlx::query(
        "INSERT INTO user_watch_progress (user_id, media_uuid, media_type,
             position, duration, last_watched, updated_at)
         SELECT $1, file_id, 0, 900, 9000, 1, 1
         FROM movie_references WHERE id = $2",
    )
    .bind(ben_id)
    .bind(films[3])
    .execute(&pool)
    .await?;

    let left = made.found(&ben).await;
    let goes_on = left["goes on"].as_array().unwrap().iter();
    let goes_on: BTreeSet<_> =
        goes_on.map(|one| one["title"].as_str().unwrap()).collect();
    assert_eq!(goes_on, BTreeSet::from(["Dune", "Solaris"]), "{left}");
    assert_eq!(left["seen"], json!([films[2]]));
    assert_eq!(left["guide"], json!(["Film night", "Following"]));
    assert_eq!(left["evenings"], json!(["Dune", "Heat", "Alien"]));
    let (cover, lineup) = (made.cover(&ben).await, made.lineup(&ben).await);
    assert!(cover["poster"]["iid"].is_string(), "{cover}");
    let known = files(&pool).await?;

    // Anna asks for it a second time before the scan is through, and one
    // file is gone by then.
    anna.ends(Method::POST, RESET, library).await;
    anna.ends(Method::POST, RESET, series).await;
    let empty = anna.get(LIBRARIES).await;
    let empty: Libraries = serde_json::from_value(empty)?;
    assert!(empty.all.iter().all(|one| one.titles == 0), "{empty:?}");
    assert_eq!(ben.get(v1::watch::CONTINUE).await, json!([]));
    films_there.films(&FILMS[..2]).await?;
    anna.ends(Method::POST, RESET, library).await;
    fs::remove_file(folder.join("Alien.mkv"))?;
    assert_eq!(films_there.films(&FILMS[..4]).await?, films[..4]);
    assert_eq!(shows_there.episode("The Wire S01E01.mkv").await?, episode);

    let mut expected = left.clone();
    expected["evenings"] = json!(["Dune", "Heat"]);
    assert_eq!(made.found(&ben).await, expected);
    assert_eq!(titles(&ben, &made.favourites).await, ["Dune", "Heat"]);
    assert_eq!(made.cover(&ben).await, cover);
    assert_eq!(made.lineup(&ben).await, lineup);
    let mut there = known.clone();
    there.retain(|(path, _)| !path.ends_with("Alien.mkv"));
    assert_eq!(files(&pool).await?, there);
    // An episode's picture is made from the file of the title it belongs to.
    let strays: Vec<String> = sqlx::query_scalar(
        "SELECT tmdb_path FROM tmdb_image_variants i WHERE NOT EXISTS (
             SELECT 1 FROM content_media_libraries t WHERE t.id = i.media_id
         )",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(strays, ["/348.jpg"], "only the film that is gone");

    // Deleted and added again under another name, they are still the same.
    // Only who may see them has to be chosen again, and a collection that
    // was about a library is gone with it.
    anna.ends(Method::DELETE, LIBRARY, library).await;
    anna.ends(Method::DELETE, LIBRARY, series).await;
    assert_eq!(anna.library("Cinema", Kind::Films, &folder).await, library);
    assert_eq!(anna.library("TV", Kind::Series, &shows).await, series);
    assert_eq!(films_there.films(&FILMS[..4]).await?, films[..4]);
    assert_eq!(shows_there.episode("The Wire S01E01.mkv").await?, episode);
    assert_eq!(ben.get(v1::watch::CONTINUE).await, json!([]));
    let_in(&pool, ben_id).await?;
    assert_eq!(made.found(&ben).await, expected);
    assert_eq!(made.lineup(&ben).await, lineup);
    assert_eq!(files(&pool).await?, there);
    Ok(())
}

/// Something else can have an id by the time that its old owner comes back.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn an_id_in_use_is_not_given_away(pool: PgPool) -> Result<()> {
    let console = Console::open(&pool).await?;
    let anna = Person {
        server: &console.server,
        bearer: console.bearer.clone(),
    };
    let media = tempfile::tempdir()?;
    let media = media.path().canonicalize()?;
    let (old, new) = (media.join("old"), media.join("new"));
    fs::create_dir(&old)?;
    fs::create_dir(&new)?;
    let (one, other) = (old.join("a.mkv"), old.join("b.mkv"));
    fs::write(&one, "a film")?;
    let library = anna.library("Films", Kind::Films, &old).await;
    let state = &console.state;
    let scan = Scan {
        state,
        library,
        folder: old.clone(),
    };
    let film = scan.film(("a.mkv", 949, "Heat")).await?;
    let file = files(&pool).await?[0].1;
    anna.ends(Method::POST, RESET, library).await;
    assert_eq!(scan.film(("a.mkv", 949, "Heat")).await?, film);

    // The file is moved, the film turns out to be another one, and the
    // library gets another folder. Then each of the old ones is there again.
    let [from, to] = [&one, &other].map(|path| path.to_str().unwrap());
    let files_of = state.unit_of_work().media_files_write.clone();
    files_of.move_by_path(LibraryId(library), from, to).await?;
    sqlx::query("UPDATE movie_references SET tmdb_id = 1")
        .execute(&pool)
        .await?;
    let again = scan.film(("a.mkv", 949, "Heat")).await?;
    assert_ne!(again, film);
    let ids: BTreeSet<_> =
        files(&pool).await?.into_iter().map(|(_, id)| id).collect();
    assert!(ids.len() == 2 && ids.contains(&file), "{ids:?}");
    anna.ends(Method::DELETE, LIBRARY, library).await;
    assert_eq!(anna.library("Films", Kind::Films, &old).await, library);
    sqlx::query("UPDATE libraries SET paths = ARRAY[$1]")
        .bind(new.to_str())
        .execute(&pool)
        .await?;
    assert_ne!(anna.library("More", Kind::Films, &old).await, library);
    Ok(())
}

/// What a scan fills, with a row for each. Some come with the row of another.
const FOUND: [(&str, &str); 27] = [
    (
        "folder_inventory",
        "(library_id, folder_path, folder_type) VALUES ($1, '/f', 'root')",
    ),
    (
        "scan_cursors",
        "(library_id, path_hash, folder_path_norm, listing_hash) VALUES ($1, 1, '/f', '')",
    ),
    (
        "scan_state",
        "(library_id, scan_type, status) VALUES ($1, 'full', 'completed')",
    ),
    (
        "series_scan_state",
        "(library_id, series_root_path, status) VALUES ($1, '/f', 'seeded')",
    ),
    (
        "library_sorted_indices",
        "(library_id, sort_field, sort_order, media_ids) VALUES ($1, 'title', 'ascending', '{}')",
    ),
    (
        "library_scan_runs",
        "(scan_id, library_id, mode, correlation_id) VALUES ($1, $1, 'manual', $1)",
    ),
    (
        "scan_start_command_receipts",
        "(caller_id, command_id, library_id, mode, scan_id, disposition, admitted_status) SELECT id, $1, $1, 'manual', $1, 'created', 'pending' FROM users",
    ),
    (
        "orchestrator_jobs",
        "(library_id, kind, payload, priority, state, dedupe_key) VALUES ($1, 3, '{}', 1, 'ready', 'a')",
    ),
    (
        "media_problems",
        "(library_id, path, code, kind, message, source, finding) VALUES ($1, '/f', 'a', 'folder', 'a', 'a', true)",
    ),
    (
        "match_decisions",
        "(library_id, subject, path, said, candidates, how, grade, reasons, waits_since, measured, compared) VALUES ($1, 'film', '/f/b', '{}', '[]', 'none', 'unmatched', '{}', now(), false, false)",
    ),
    (
        "file_watch_events",
        "(library_id, root_path, event_type, file_path, path_key, idempotency_key) VALUES ($1, '/f', 'created', '/f', '/f', 'a')",
    ),
    (
        "file_watch_consumer_offsets",
        "(library_id, group_name) VALUES ($1, 'a')",
    ),
    (
        "intelligence_media_context",
        "(library_id, media_id, media_type, title, content_hash) VALUES ($1, $1, 'movie', 'a', repeat('0', 64))",
    ),
    (
        "intelligence_search_documents",
        "(library_id, media_id, media_type, document_kind, title, search_text, content_hash) VALUES ($1, $1, 'movie', 'title', 'a', 'a', repeat('0', 64))",
    ),
    (
        "media_files",
        "(library_id, id, media_id, media_type, file_path, filename, file_size) VALUES ($1, $1, $1, 'movie', '/f/a', 'a', 1)",
    ),
    (
        "trailers",
        "(library_id, file_id, seen_in) VALUES ($1, $1, '/f')",
    ),
    (
        "movie_references",
        "(library_id, id, file_id, tmdb_id, title) VALUES ($1, $1, $1, 1, 'A')",
    ),
    ("movie_reference_batches", ""),
    ("movie_reference_batch_cursor", ""),
    (
        "movie_sort_positions",
        "SELECT * FROM jsonb_populate_record(NULL::movie_sort_positions, (SELECT jsonb_object_agg(attname, 1) FROM pg_attribute WHERE attrelid = 'movie_sort_positions'::regclass AND attnum > 0) || jsonb_build_object('movie_id', $1::uuid, 'library_id', $1::uuid, 'updated_at', now()))",
    ),
    (
        "series",
        "(library_id, id, tmdb_id, title) VALUES ($1, $1, 1, 'A')",
    ),
    (
        "season_references",
        "(library_id, series_id, season_number, tmdb_series_id) VALUES ($1, $1, 1, 1)",
    ),
    // Import enqueues a marker job. The feature also needs a marker
    // map, inserted below after the file has been created.
    ("playback_marker_jobs", ""),
    ("playback_marker_features", ""),
    (
        "playback_marker_themes",
        "(library_id, series_id, season, original, start_ms, end_ms, signature)
         VALUES ($1, $1, 1, $1, 0, 100, 'a')",
    ),
    (
        "profile_video_transfers",
        "(library_id, account_id, item_id, file_id, policy_revision, corpus_revision,
          manifest_revision, asset_revision, root_path, relative_path, byte_len,
          modified_ns, media_type, duration_ms, watch_key, last_watch, device_revision)
         SELECT $1, id, $1, $1, 1, 1, 1, 1, '/f', 'a', 1, 1, 'video/mp4', 100, 'a', '{}', 0
         FROM users",
    ),
    (
        "series_bundle_versioning",
        "(library_id, series_id) VALUES ($1, $1)",
    ),
];
/// What people made, what the server made for them, and what only libraries
/// have that cannot be scanned from the start.
/// The profile catalogue has its own scanner. Marker settings, pending
/// imports and the space counter belong to the library. Jobs, features,
/// themes and transfers tied to a file or series are covered by FOUND.
const STAYS: [&str; 33] = [
    "account_library_grants",
    "broadcast_roots",
    "catalog_assets",
    "catalog_changes",
    "catalog_deferred_matches",
    "catalog_items",
    "catalog_listening_links",
    "catalog_listening_transfers",
    "catalog_pictures",
    "catalog_play_queues",
    "catalog_playlists",
    "catalog_position_receipts",
    "catalog_provider_images",
    "catalog_publications",
    "catalog_queue_moves",
    "catalog_scans",
    "catalog_viewer_heads",
    "catalog_walks",
    "collection_definitions",
    "collection_shelf_placements",
    "intelligence_artifact_sources",
    "intelligence_artifacts",
    "intelligence_runs",
    "lab_snapshots",
    "match_verdicts",
    "origin_rules",
    "playback_marker_imports",
    "playback_marker_settings",
    "playback_marker_storage",
    "private_library_members",
    "reviewed_watch_links",
    "share_libraries",
    "watch_link_previews",
];

/// The library itself stays, so nothing goes with it by itself.
#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn a_new_scan_starts_from_nothing(pool: PgPool) -> Result<()> {
    let about_libraries: BTreeSet<String> = sqlx::query_scalar(
        "SELECT conrelid::regclass::text FROM pg_constraint
         WHERE contype = 'f' AND confrelid = 'libraries'::regclass",
    )
    .fetch_all(&pool)
    .await?
    .into_iter()
    .collect();
    let decided = FOUND.iter().map(|(table, _)| *table).chain(STAYS);
    let decided: BTreeSet<_> = decided.map(String::from).collect();
    assert_eq!(
        about_libraries, decided,
        "decide whether starting a library over empties the new table, and \
         let known_titles::start_over do so"
    );

    sqlx::query("INSERT INTO users (username, display_name) VALUES ('a', 'A')")
        .execute(&pool)
        .await?;
    let library = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO libraries (id, name, library_type, paths, last_scan)
         VALUES ($1, 'Films', 'movies', ARRAY['/f'], now())",
    )
    .bind(library)
    .execute(&pool)
    .await?;
    for (table, row) in FOUND.iter().filter(|(_, row)| !row.is_empty()) {
        let row = format!("INSERT INTO {table} {row}");
        sqlx::query(&row).bind(library).execute(&pool).await?;
    }
    sqlx::query(
        "INSERT INTO playback_markers(file_id,media_id,source_stamp,duration_ms)
         VALUES ($1,$1,'a',100)",
    )
    .bind(library)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO playback_marker_features(file_id,library_id,series_id,season,episode,source_stamp,opening)
         VALUES ($1,$1,$1,1,1,'a','data')",
    )
    .bind(library)
    .execute(&pool)
    .await?;
    let rows = async |table: &str| -> Result<i64> {
        let count = format!("SELECT count(*) FROM {table}");
        Ok(sqlx::query_scalar(&count).fetch_one(&pool).await?)
    };
    for (table, _) in FOUND {
        assert_eq!(rows(table).await?, 1, "{table}");
    }

    let corpus = "SELECT corpus_revision FROM content_access_server";
    let before: i64 = sqlx::query_scalar(corpus).fetch_one(&pool).await?;
    let mut tx = pool.begin().await?;
    let id = LibraryId(library);
    assert!(known_titles::start_over(&mut tx, id).await?);
    let nobody = LibraryId(Uuid::now_v7());
    assert!(!known_titles::start_over(&mut tx, nobody).await?);
    tx.commit().await?;
    for (table, _) in FOUND {
        assert_eq!(rows(table).await?, 0, "{table}");
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT bytes FROM playback_marker_storage WHERE library_id=$1"
        )
        .bind(library)
        .fetch_one(&pool)
        .await?,
        0,
        "the counter survives, but the deleted feature releases its space",
    );
    let after: i64 = sqlx::query_scalar(corpus).fetch_one(&pool).await?;
    assert!(after > before, "apps have to ask for everything again");
    Ok(())
}
