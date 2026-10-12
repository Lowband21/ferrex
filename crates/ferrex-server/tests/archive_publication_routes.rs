//! Disposable real read-path regression for archive publication and warm reuse.
use anyhow::Result;
use axum::Router;
use axum_test::TestServer;
use ferrex_core::{
    api::{routes::v1, types::content_access::UpdateContentAccessRequest},
    database::repository_ports::media_references::ArchiveKey,
};
use ferrex_model::{LibraryId, MovieBatchId, SeriesID};
use ferrex_server::infra::{
    cache::{MovieBatchesCache, SeriesBundlesCache},
    startup::NoopStartupHooks,
};
use serde_json::{Value, json};
use sha2::Digest;
use sqlx::PgPool;
use std::{net::SocketAddr, sync::Arc, time::Duration};
mod common;
#[path = "fixtures/home_rows.rs"]
mod fixture;
fn hash(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(sha2::Sha256::digest(bytes)[..8].try_into().unwrap())
}
fn path(route: &str, library: uuid::Uuid) -> String {
    route.replace("{id}", &library.to_string())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn archives_publish_changed_sources_atomically_and_reuse_warm_restart_bytes(
    pool: PgPool,
) -> Result<()> {
    let app =
        common::build_test_app_with_hooks(pool.clone(), &NoopStartupHooks)
            .await?;
    let (router, state, _temp) = app.into_parts();
    let router: Router<()> = router.with_state(state.clone());
    let server = TestServer::builder()
        .http_transport()
        .build(router.into_make_service_with_connect_info::<SocketAddr>())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let (owner, token) =
        common::create_test_account(&server, &state, "archive_publication")
            .await?;
    let auth = format!("Bearer {token}");
    let libs = fixture::Libraries::new();
    fixture::seed(&pool, libs, 2, 2, false).await?;
    // Two tiny independent Movie archives and two Series; complete normalized
    // parents keep this a real hydration path, with rich snapshot overlays.
    sqlx::query("INSERT INTO movie_reference_batches(library_id,batch_id,batch_size) VALUES($1,1,1),($1,2,1) ON CONFLICT DO NOTHING").bind(libs.movies).execute(&pool).await?;
    sqlx::query("UPDATE movie_references SET batch_id=2 WHERE id=$1")
        .bind(fixture::id(2))
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) SELECT lpad(to_hex(500000+n),32,'0')::uuid,'poster','/archive-movie-'||n,lpad(to_hex(n),32,'0')::uuid,'movie',100,100,0,0 FROM generate_series(1,2) n").execute(&pool).await?;
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id) SELECT id,library_id,batch_id,tmdb_id,title,lpad(to_hex(500000+tmdb_id),32,'0')::uuid FROM movie_references WHERE library_id=$1").bind(libs.movies).execute(&pool).await?;
    sqlx::query("INSERT INTO tmdb_image_variants(id,image_variant,tmdb_path,media_id,media_type,width,height,vote_avg,vote_cnt) SELECT lpad(to_hex(600000+n),32,'0')::uuid,'poster','/archive-series-'||n,lpad(to_hex(n),32,'0')::uuid,'series',100,100,0,0 FROM generate_series(1,2) n").execute(&pool).await?;
    sqlx::query("INSERT INTO series_metadata(series_id,tmdb_id,name,primary_poster_image_id) SELECT id,tmdb_id,title,lpad(to_hex(600000+tmdb_id-1000000),32,'0')::uuid FROM series WHERE library_id=$1").bind(libs.series).execute(&pool).await?;
    sqlx::query("INSERT INTO season_metadata(season_id,tmdb_id,name,primary_poster_image_id) SELECT id,tmdb_series_id+100,'Season',lpad(to_hex(600000+tmdb_series_id-1000000),32,'0')::uuid FROM season_references WHERE library_id=$1").bind(libs.series).execute(&pool).await?;
    sqlx::query("INSERT INTO episode_metadata(episode_id,tmdb_id,season_number,episode_number,name) SELECT e.id,tmdb_series_id+100+episode_number,season_number,episode_number,'Episode '||episode_number FROM episode_references e JOIN series s ON s.id=e.series_id WHERE s.library_id=$1").bind(libs.series).execute(&pool).await?;
    sqlx::query("UPDATE season_references SET created_at='2021-01-01'::timestamptz WHERE library_id=$1").bind(libs.series).execute(&pool).await?;
    sqlx::query("UPDATE episode_references e SET created_at='2021-01-01'::timestamptz FROM series s WHERE s.id=e.series_id AND s.library_id=$1").bind(libs.series).execute(&pool).await?;
    // Real image UPDATE executes the shared-artwork owner branch too.
    sqlx::query("UPDATE tmdb_image_variants SET vote_cnt=1 WHERE id=$1")
        .bind(fixture::id(600001))
        .execute(&pool)
        .await?;
    let uow = state.unit_of_work();
    uow.content_access
        .update_policy(
            owner,
            owner,
            UpdateContentAccessRequest {
                expected_revision: 1,
                all_libraries: false,
                library_ids: vec![
                    LibraryId(libs.movies),
                    LibraryId(libs.series),
                ],
            },
        )
        .await?;
    let movie_sync = path(v1::libraries::movie_batches::SYNC, libs.movies);
    let series_sync = path(v1::libraries::series_bundles::SYNC, libs.series);
    let response = server
        .post(&movie_sync)
        .add_header("Authorization", &auth)
        .json(&json!({"batches":[]}))
        .await;
    response.assert_status_ok();
    let initial_movie = response.json::<Value>()["data"]["updates"].clone();
    assert_eq!(initial_movie.as_array().unwrap().len(), 2);
    assert!(
        initial_movie
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["version"].as_u64().unwrap() > 1),
        "legacy unhashed version 1 must be invalidated"
    );
    let response = server
        .post(&series_sync)
        .add_header("Authorization", &auth)
        .json(&json!({"bundles":[]}))
        .await;
    response.assert_status_ok();
    let initial_series = response.json::<Value>()["data"]["updates"].clone();
    assert_eq!(initial_series.as_array().unwrap().len(), 2);
    let batch = MovieBatchId::new(1)?;
    let movie_lib = LibraryId(libs.movies);
    let series_lib = LibraryId(libs.series);
    let series = SeriesID(fixture::id(1));
    let first = state
        .movie_batches_cache
        .get_batch(Arc::clone(&uow), movie_lib, batch)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_eq!(
        hash(&first),
        initial_movie[0]["content_hash"].as_u64().unwrap()
    );
    let same = state
        .movie_batches_cache
        .get_batch(Arc::clone(&uow), movie_lib, batch)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_eq!(first.as_ptr(), same.as_ptr(), "warm payload must be reused");
    let first_series = state
        .series_bundles_cache
        .get_series_bundle(Arc::clone(&uow), series_lib, series)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    // No full serialization or payload rewrite on an unchanged warm manifest.
    let before:Vec<(String,String,i64)>=sqlx::query_as("SELECT kind,archive_key,xmin::text::bigint FROM archive_publications WHERE library_id=ANY($1) ORDER BY kind,archive_key").bind(vec![libs.movies,libs.series]).fetch_all(&pool).await?;
    for (route, body) in [
        (&movie_sync, json!({"batches":initial_movie})),
        (&series_sync, json!({"bundles":initial_series})),
    ] {
        let response = server
            .post(route)
            .add_header("Authorization", &auth)
            .json(&body)
            .await;
        response.assert_status_ok();
        assert_eq!(response.json::<Value>()["data"]["updates"], json!([]));
    }
    let after:Vec<(String,String,i64)>=sqlx::query_as("SELECT kind,archive_key,xmin::text::bigint FROM archive_publications WHERE library_id=ANY($1) ORDER BY kind,archive_key").bind(vec![libs.movies,libs.series]).fetch_all(&pool).await?;
    assert_eq!(before, after);
    // Change a rich field absent from the catalog projection plus one Episode.
    sqlx::query("UPDATE media_metadata_snapshots SET payload=jsonb_set(payload,'{tagline}','\"New rich tagline\"') WHERE media_kind='movie' AND media_id=$1").bind(fixture::id(1)).execute(&pool).await?;
    sqlx::query("UPDATE episode_metadata SET overview='Changed episode metadata' WHERE episode_id=$1").bind(fixture::episode(1,1)).execute(&pool).await?;
    let response = server
        .post(&movie_sync)
        .add_header("Authorization", &auth)
        .json(&json!({"batches":initial_movie}))
        .await;
    response.assert_status_ok();
    let changed_movie = response.json::<Value>()["data"]["updates"].clone();
    assert_eq!(changed_movie.as_array().unwrap().len(), 1);
    assert_eq!(changed_movie[0]["batch_id"], 1);
    assert!(
        changed_movie[0]["version"].as_u64()
            > initial_movie[0]["version"].as_u64()
    );
    let response = server
        .post(&series_sync)
        .add_header("Authorization", &auth)
        .json(&json!({"bundles":initial_series}))
        .await;
    response.assert_status_ok();
    let changed_series = response.json::<Value>()["data"]["updates"].clone();
    assert_eq!(changed_series.as_array().unwrap().len(), 1);
    assert_eq!(changed_series[0]["series_id"], series.0.to_string());
    let changed = state
        .movie_batches_cache
        .get_batch(Arc::clone(&uow), movie_lib, batch)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_ne!(first, changed);
    assert_eq!(
        hash(&changed),
        changed_movie[0]["content_hash"].as_u64().unwrap()
    );
    let changed_show = state
        .series_bundles_cache
        .get_series_bundle(Arc::clone(&uow), series_lib, series)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_ne!(first_series, changed_show);
    // Both encodings use the exact same publication, including embedded FB version.
    let movie_item = path(v1::libraries::movie_batches::ITEM, libs.movies)
        .replace("{batch_id}", "1");
    let response = server
        .get(&movie_item)
        .add_header("Authorization", &auth)
        .add_header("Accept", ferrex_flatbuffers::FLATBUFFERS_MIME)
        .await;
    response.assert_status_ok();
    let fb = flatbuffers::root::<
        ferrex_flatbuffers::fb::library::MediaBatchData,
    >(response.as_bytes())?;
    assert_eq!(fb.version(), changed_movie[0]["version"].as_u64().unwrap());
    assert_eq!(fb.items().unwrap().len(), 1);
    let response = server
        .post(&path(v1::libraries::series_bundles::FETCH, libs.series))
        .add_header("Authorization", &auth)
        .add_header("Accept", ferrex_flatbuffers::FLATBUFFERS_MIME)
        .json(&json!({"series_ids":[series.0]}))
        .await;
    response.assert_status_ok();
    let fb = flatbuffers::root::<
        ferrex_flatbuffers::fb::library::SeriesBundleFetchResponse,
    >(response.as_bytes())?;
    assert_eq!(fb.bundles().unwrap().len(), 1);
    assert_eq!(
        fb.bundles().unwrap().get(0).version(),
        changed_series[0]["version"].as_u64().unwrap()
    );
    assert_eq!(fb.bundles().unwrap().get(0).items().unwrap().len(), 5);
    // Simulated server cache restart reloads identical durable bytes and counters.
    let restart = MovieBatchesCache::new();
    let restart_series = SeriesBundlesCache::new();
    let restarted = restart
        .get_batch(Arc::clone(&uow), movie_lib, batch)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_eq!(changed, restarted);
    assert_eq!(
        changed_show,
        restart_series
            .get_series_bundle(Arc::clone(&uow), series_lib, series)
            .await
            .map_err(|s| anyhow::anyhow!("{s}"))?
    );
    // Internal format incompatibility rebuilds even when the source is unchanged.
    sqlx::query("UPDATE archive_publications SET format_revision=0,payload='incompatible'::bytea WHERE library_id=$1 AND kind='movie' AND archive_key='1'").bind(libs.movies).execute(&pool).await?;
    let format_restart = MovieBatchesCache::new();
    let rebuilt = format_restart
        .get_batch(Arc::clone(&uow), movie_lib, batch)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_eq!(changed, rebuilt);
    // Current-format unreadable storage is validated and repaired as well.
    sqlx::query("UPDATE archive_publications SET payload='corrupt'::bytea WHERE library_id=$1 AND kind='movie' AND archive_key='1'").bind(libs.movies).execute(&pool).await?;
    assert_eq!(
        changed,
        MovieBatchesCache::new()
            .get_batch(Arc::clone(&uow), movie_lib, batch)
            .await
            .map_err(|s| anyhow::anyhow!("{s}"))?
    );
    // A stale writer blocked behind an actual source transaction cannot mark
    // the newer revision clean or associate old bytes with a new version.
    sqlx::query("UPDATE media_files SET file_size=file_size+1 WHERE id=$1")
        .bind(fixture::movie_file(1))
        .execute(&pool)
        .await?;
    let old = uow
        .media_refs
        .archive_publications(movie_lib, "movie")
        .await?
        .into_iter()
        .find(|s| s.key == ArchiveKey::Movie(batch))
        .unwrap();
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE media_files SET file_size=file_size+99 WHERE id=$1")
        .bind(fixture::movie_file(1))
        .execute(&mut *tx)
        .await?;
    let writer = Arc::clone(&uow);
    let candidate = ferrex_core::api::types::MovieReferenceBatchResponse {
        library_id: movie_lib,
        batch_id: batch,
        movies: uow
            .media_refs
            .get_movie_references_for_batches(&movie_lib, &[batch])
            .await?,
    };
    let old_bytes =
        rkyv::to_bytes::<rkyv::rancor::Error>(&candidate)?.into_vec();
    let old_token = old.source_revision;
    let mut stale = tokio::spawn(async move {
        writer
            .media_refs
            .publish_archive(
                movie_lib,
                ArchiveKey::Movie(batch),
                old_token,
                hash(&old_bytes),
                &old_bytes,
            )
            .await
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut stale)
            .await
            .is_err()
    );
    tx.commit().await?;
    assert!(stale.await??.is_none());
    let dirty = uow
        .media_refs
        .archive_publications(movie_lib, "movie")
        .await?
        .into_iter()
        .find(|s| s.key == ArchiveKey::Movie(batch))
        .unwrap();
    assert!(!dirty.is_current());
    assert_eq!(dirty.version, old.version);
    let current = state
        .movie_batches_cache
        .get_batch(Arc::clone(&uow), movie_lib, batch)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_ne!(current, changed);
    let final_state = uow
        .media_refs
        .archive_publications(movie_lib, "movie")
        .await?
        .into_iter()
        .find(|s| s.key == ArchiveKey::Movie(batch))
        .unwrap();
    assert!(final_state.is_current());
    assert_eq!(final_state.content_hash, Some(hash(&current)));
    // Reset under the same library identity may reuse batch 1, never its old
    // version for different bytes. Publication history deliberately survives.
    sqlx::query("DELETE FROM libraries WHERE id=$1")
        .bind(libs.movies)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO libraries(id,name,library_type,paths,auto_scan,watch_for_changes) VALUES($1,'Reset','movies',ARRAY['owned-archive-fixture'],false,false)").bind(libs.movies).execute(&pool).await?;
    sqlx::query("INSERT INTO media_files(id,library_id,media_id,media_type,file_path,filename,file_size) VALUES($1,$2,$3,'movie','/archive-reset','reset.mkv',1)").bind(fixture::movie_file(999)).bind(libs.movies).bind(fixture::id(999)).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_references(id,library_id,file_id,tmdb_id,title) VALUES($1,$2,$3,999,'Reset movie')").bind(fixture::id(999)).bind(libs.movies).bind(fixture::movie_file(999)).execute(&pool).await?;
    sqlx::query("INSERT INTO movie_metadata(movie_id,library_id,batch_id,tmdb_id,title,primary_poster_image_id) VALUES($1,$2,1,999,'Reset movie',$3)").bind(fixture::id(999)).bind(libs.movies).bind(fixture::id(500001)).execute(&pool).await?;
    let reset = MovieBatchesCache::new()
        .manifest(uow, movie_lib)
        .await
        .map_err(|s| anyhow::anyhow!("{s}"))?;
    assert_eq!(reset.len(), 1);
    assert_eq!(reset[0].batch_id, batch);
    assert!(reset[0].version > final_state.version);
    Ok(())
}
