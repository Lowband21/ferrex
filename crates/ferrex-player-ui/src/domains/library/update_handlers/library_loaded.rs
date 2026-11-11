use crate::{
    domains::{
        auth::types::AuthenticationFlow,
        library::{
            LibrariesLoadState,
            messages::LibraryMessage,
            repo_snapshot::{decode_repo_snapshot, encode_repo_snapshot},
            types::{
                LibrariesBootstrapPayload, MovieBatchInstallCart,
                SeriesBundleInstallCart,
            },
        },
        ui::{
            update_handlers::{
                emit_initial_all_tab_snapshots_combined, init_all_tab_view,
            },
            utils::bump_keep_alive,
        },
    },
    infra::{repository::media_repo::MediaRepo, services::api::ApiService},
    state::State,
};

use ferrex_core::player_prelude::{
    Library, LibraryId, MovieBatchFetchRequest, MovieBatchId,
    MovieBatchSyncRequest, MovieBatchSyncResponse,
    MovieReferenceBatchBundleResponse, SeriesBundleBundleResponse,
    SeriesBundleFetchRequest, SeriesBundleSyncRequest,
    SeriesBundleVersionManifestEntry, SeriesID,
};
use ferrex_model::LibraryType;
use ferrex_player_foundation::repository::{RepositoryError, RepositoryResult};
use ferrex_player_repository::{
    CatalogueFailure, CatalogueOrigin, CatalogueOverlay, CatalogueReceipt,
    OverlayObservation, PlayerDiskMediaRepoCache,
    content_hash_u64_from_integrity,
};
use futures::{StreamExt, stream};
use iced::Task;
use rkyv::rancor::Error as RkyvError;
use rkyv::util::AlignedVec;
use sha2::Digest;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Default)]
struct BootstrapEvidence(
    parking_lot::Mutex<HashMap<LibraryId, CatalogueReceipt>>,
);
impl BootstrapEvidence {
    fn observe(
        &self,
        library_id: LibraryId,
        overlay: CatalogueOverlay,
        version: u64,
        origin: CatalogueOrigin,
    ) {
        let mut receipts = self.0.lock();
        let receipt = receipts.entry(library_id).or_default();
        receipt.observed.retain(|o| o.overlay != overlay);
        receipt.observed.push(OverlayObservation {
            overlay,
            version: (version != 0).then_some(version),
            origin,
        });
    }
    fn remove(&self, library_id: LibraryId, overlay: CatalogueOverlay) {
        self.0
            .lock()
            .entry(library_id)
            .or_default()
            .observed
            .retain(|o| o.overlay != overlay);
    }
    fn finish<T>(
        &self,
        library_id: LibraryId,
        result: anyhow::Result<Vec<T>>,
    ) -> Vec<T> {
        match result {
            Ok(items) => items,
            Err(err) => {
                self.0.lock().entry(library_id).or_default().failures.push(
                    CatalogueFailure {
                        overlay: None,
                        reason: err.to_string(),
                    },
                );
                Vec::new()
            }
        }
    }
    fn receipts(
        &self,
        libraries: &[Library],
        authority: &ferrex_core::domain::content_access::ContentAccessSnapshot,
        origin: CatalogueOrigin,
        movies: &[MovieBatchInstallCart],
        series: &[SeriesBundleInstallCart],
    ) -> HashMap<LibraryId, CatalogueReceipt> {
        let mut receipts = self.0.lock().clone();
        for library in libraries.iter().filter(|l| l.enabled) {
            let receipt = receipts.entry(library.id).or_default();
            receipt.origin = origin;
            receipt.authority = Some(authority.clone());
        }
        for (library, overlay, version) in movies
            .iter()
            .map(|m| {
                (
                    m.library_id,
                    CatalogueOverlay::MovieBatch(m.batch_id),
                    m.version,
                )
            })
            .chain(series.iter().map(|s| {
                (
                    s.library_id,
                    CatalogueOverlay::SeriesBundle(s.series_id),
                    s.version,
                )
            }))
        {
            let receipt = receipts.entry(library).or_default();
            if !receipt.observed.iter().any(|o| o.overlay == overlay) {
                receipt.observed.push(OverlayObservation {
                    overlay,
                    version: (version != 0).then_some(version),
                    origin,
                });
            }
        }
        receipts
    }
}

fn encode_libraries_seed_snapshot(
    libraries: &[Library],
) -> Result<AlignedVec, RkyvError> {
    // The libraries list is metadata-only, but be explicit: the MediaRepo seed
    // should not embed any media references (those are supplied by batches/bundles).
    let mut seed = Vec::with_capacity(libraries.len());
    for library in libraries.iter().cloned() {
        let mut library = library;
        library.media = None;
        seed.push(library);
    }

    rkyv::to_bytes::<RkyvError>(&seed)
}

/// Fetch libraries list (metadata only) from the server.
///
/// This is intentionally separated from the heavier media cache bootstrap so the UI
/// can render library-scoped navigation (tabs) as soon as library metadata is known.
pub async fn fetch_libraries_list(
    api_service: Arc<dyn ApiService>,
) -> anyhow::Result<Vec<Library>> {
    let now = Instant::now();
    let libraries = api_service.fetch_libraries().await?;

    log::info!(
        "[Library] Fetched libraries list: libraries={} elapsed={:?}",
        libraries.len(),
        now.elapsed()
    );

    Ok(libraries)
}

/// Fetch all libraries
pub async fn fetch_libraries(
    api_service: Arc<dyn ApiService>,
    media_repo_cache: Option<Arc<PlayerDiskMediaRepoCache>>,
) -> anyhow::Result<LibrariesBootstrapPayload> {
    let boundary = ferrex_player_repository::catalogue_load_boundary();
    let libraries = fetch_libraries_list(api_service.clone()).await?;
    let mut payload =
        fetch_libraries_bootstrap(api_service, media_repo_cache, libraries)
            .await?;
    payload.catalogue_load_boundary = Some(boundary);
    Ok(payload)
}

/// Bootstrap local media cache overlays (movie batches + series bundles) for the provided libraries.
///
/// This performs the heavier snapshot/cache sync work and is safe to run after
/// `fetch_libraries_list` has already updated UI navigation state.
pub async fn fetch_libraries_bootstrap(
    api_service: Arc<dyn ApiService>,
    media_repo_cache: Option<Arc<PlayerDiskMediaRepoCache>>,
    libraries: Vec<Library>,
) -> anyhow::Result<LibrariesBootstrapPayload> {
    fetch_libraries_bootstrap_with_policy(
        api_service,
        media_repo_cache,
        libraries,
        true,
    )
    .await
}

/// Metadata verification may precede an explicit rich consumer without loading overlays.
pub(crate) async fn fetch_libraries_bootstrap_with_policy(
    api_service: Arc<dyn ApiService>,
    media_repo_cache: Option<Arc<PlayerDiskMediaRepoCache>>,
    libraries: Vec<Library>,
    rich: bool,
) -> anyhow::Result<LibrariesBootstrapPayload> {
    let load_boundary = ferrex_player_repository::catalogue_load_boundary();
    let now = Instant::now();
    let identity = api_service.content_cache_identity().await;
    let retained = media_repo_cache
        .as_ref()
        .filter(|cache| {
            identity.as_ref().is_some_and(|(account, server)| {
                cache.matches_identity(*account, server)
            })
        })
        .and_then(|cache| cache.snapshot());
    let verification_result = api_service.fetch_content_access_snapshot().await;
    let receipt_time = chrono::Utc::now();
    if let Ok(snapshot) = &verification_result
        && snapshot.verified_at > receipt_time
        && snapshot.verified_at - receipt_time <= chrono::Duration::seconds(5)
        && snapshot.expires_at > snapshot.verified_at
    {
        // Match desktop access admission: a slightly faster server clock must
        // not poison catalogue startup with a fresh future receipt on every
        // retry. Wait for these exact bytes, then run the existing identity,
        // lifetime and cache-authority checks. Never authorize before issuance.
        let delay = (snapshot.verified_at - receipt_time).to_std().unwrap()
            + std::time::Duration::from_millis(5);
        log::debug!(
            "Waiting {}ms for catalogue verification timestamp",
            delay.as_millis()
        );
        tokio::time::sleep(delay).await;
    }
    if api_service.content_cache_identity().await != identity {
        anyhow::bail!("Account changed during content access verification");
    }
    let (content_access, online) = match verification_result {
        Ok(snapshot)
            if snapshot.is_current_at(chrono::Utc::now())
                && identity.as_ref().is_none_or(|(account, _)| {
                    *account == snapshot.account_id
                }) =>
        {
            (snapshot, true)
        }
        Err(RepositoryError::StorageError(_)) if retained.is_some() => {
            (retained.unwrap(), false)
        }
        result => {
            if let Some(cache) = media_repo_cache.as_ref() {
                cache.revoke();
            }
            anyhow::bail!(
                "Content access verification unavailable: {result:?}"
            );
        }
    };
    let media_repo_cache = if let Some(cache) = media_repo_cache {
        if online {
            cache.authorize(content_access.clone()).await?;
        }
        Some(Arc::new(cache.for_current_authority(&content_access)?))
    } else {
        None
    };
    let libraries: Vec<_> = libraries
        .into_iter()
        .filter(|library| {
            content_access.permitted_library_ids.contains(&library.id)
        })
        .collect();

    if !rich {
        return Ok(LibrariesBootstrapPayload {
            catalogue_load_boundary: Some(load_boundary),
            catalogue_receipts: Default::default(),
            content_access: Some(content_access),
            libraries,
            movie_batches: vec![],
            series_bundles: vec![],
        });
    }

    let movie_library_ids = libraries
        .iter()
        .filter(|library| {
            library.enabled && library.library_type == LibraryType::Movies
        })
        .map(|library| library.id)
        .collect::<Vec<_>>();

    let series_library_ids = libraries
        .iter()
        .filter(|library| {
            library.enabled && library.library_type == LibraryType::Series
        })
        .map(|library| library.id)
        .collect::<Vec<_>>();

    let evidence = BootstrapEvidence::default();
    let evidence = &evidence;
    if !online {
        let cache = media_repo_cache.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Verified cache unavailable while offline")
        })?;
        let (movie_batches, series_bundles) = load_verified_offline_overlays(
            cache,
            &movie_library_ids,
            &series_library_ids,
            evidence,
        )
        .await?;
        return Ok(LibrariesBootstrapPayload {
            catalogue_load_boundary: Some(load_boundary),
            catalogue_receipts: evidence.receipts(
                &libraries,
                &content_access,
                CatalogueOrigin::VerifiedCache,
                &movie_batches,
                &series_bundles,
            ),
            content_access: Some(content_access),
            libraries,
            movie_batches,
            series_bundles,
        });
    }

    let parallelism: usize = 4;

    let mut used_repo_snapshot = false;
    let mut movie_batches: Vec<MovieBatchInstallCart>;
    let mut series_bundles: Vec<SeriesBundleInstallCart>;

    if let Some(cache) = media_repo_cache.clone()
        && let Some(snapshot_bytes) = cache.read_repo_snapshot().await
    {
        log::debug!(
            "[Library] media repo snapshot loaded: bytes={}",
            snapshot_bytes.len()
        );
        match decode_repo_snapshot(&snapshot_bytes) {
            Ok(snapshot) => {
                used_repo_snapshot = true;
                log::info!(
                    "[Library] media repo snapshot decoded: movie_batches={} series_bundles={}",
                    snapshot.movie_batches.len(),
                    snapshot.series_bundles.len()
                );

                let mut batches_by_library: HashMap<
                    LibraryId,
                    Vec<MovieBatchInstallCart>,
                > = HashMap::new();
                for batch in snapshot.movie_batches {
                    batches_by_library
                        .entry(batch.library_id)
                        .or_default()
                        .push(batch);
                }

                let mut bundles_by_library: HashMap<
                    LibraryId,
                    Vec<SeriesBundleInstallCart>,
                > = HashMap::new();
                for bundle in snapshot.series_bundles {
                    bundles_by_library
                        .entry(bundle.library_id)
                        .or_default()
                        .push(bundle);
                }

                let movie_seed = movie_library_ids
                    .iter()
                    .copied()
                    .map(|library_id| {
                        let seed = batches_by_library
                            .remove(&library_id)
                            .unwrap_or_default();
                        (library_id, seed)
                    })
                    .collect::<Vec<_>>();
                let series_seed = series_library_ids
                    .iter()
                    .copied()
                    .map(|library_id| {
                        let seed = bundles_by_library
                            .remove(&library_id)
                            .unwrap_or_default();
                        (library_id, seed)
                    })
                    .collect::<Vec<_>>();

                let movie_batches_fut = stream::iter(movie_seed.into_iter())
                    .map(|(library_id, seed)| {
                        let api_service = api_service.clone();
                        let cache = cache.clone();
                        async move {
                            evidence.finish(
                                library_id,
                                sync_movie_batches_from_seed(
                                    api_service,
                                    cache,
                                    library_id,
                                    seed,
                                    evidence,
                                )
                                .await,
                            )
                        }
                    })
                    .buffer_unordered(parallelism)
                    .collect::<Vec<_>>();

                let series_bundles_fut = stream::iter(series_seed.into_iter())
                    .map(|(library_id, seed)| {
                        let api_service = api_service.clone();
                        let cache = cache.clone();
                        async move {
                            evidence.finish(
                                library_id,
                                sync_series_bundles_from_seed(
                                    api_service,
                                    cache,
                                    library_id,
                                    seed,
                                    evidence,
                                )
                                .await,
                            )
                        }
                    })
                    .buffer_unordered(parallelism)
                    .collect::<Vec<_>>();

                let (movie_batches_res, series_bundles_res) =
                    tokio::join!(movie_batches_fut, series_bundles_fut);

                movie_batches =
                    movie_batches_res.into_iter().flatten().collect::<Vec<_>>();
                series_bundles = series_bundles_res
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
            }
            Err(err) => {
                log::warn!(
                    "[Library] Media repo snapshot decode failed; err={}; falling back to per-bundle bootstrap",
                    err
                );
                cache.invalidate_repo_snapshot().await;
                movie_batches = Vec::new();
                series_bundles = Vec::new();
            }
        }
    } else {
        movie_batches = Vec::new();
        series_bundles = Vec::new();
    }

    if !used_repo_snapshot {
        let movie_batches_fut = stream::iter(movie_library_ids.into_iter())
            .map(|library_id| {
                let api_service = api_service.clone();
                let cache = media_repo_cache.clone();
                async move {
                    evidence.finish(
                        library_id,
                        bootstrap_movie_batches_for_library(
                            api_service,
                            cache,
                            library_id,
                            evidence,
                        )
                        .await,
                    )
                }
            })
            .buffer_unordered(parallelism)
            .collect::<Vec<_>>();

        let series_bundles_fut = stream::iter(series_library_ids.into_iter())
            .map(|library_id| {
                let api_service = api_service.clone();
                let cache = media_repo_cache.clone();
                async move {
                    evidence.finish(
                        library_id,
                        bootstrap_series_bundles_for_library(
                            api_service,
                            cache,
                            library_id,
                            evidence,
                        )
                        .await,
                    )
                }
            })
            .buffer_unordered(parallelism)
            .collect::<Vec<_>>();

        let (movie_batches_res, series_bundles_res) =
            tokio::join!(movie_batches_fut, series_bundles_fut);

        movie_batches =
            movie_batches_res.into_iter().flatten().collect::<Vec<_>>();
        series_bundles =
            series_bundles_res.into_iter().flatten().collect::<Vec<_>>();
    }

    log::info!(
        "[Library] Bootstrapped overlays: movie_batches={} series_bundles={} elapsed={:?}",
        movie_batches.len(),
        series_bundles.len(),
        now.elapsed(),
    );

    let observations = evidence.receipts(
        &libraries,
        &content_access,
        CatalogueOrigin::Online,
        &movie_batches,
        &series_bundles,
    );
    let fetched_all_observed = observations.iter().all(|(library, receipt)| {
        receipt.failures.is_empty()
            && receipt.observed.iter().all(|o| match o.overlay {
                CatalogueOverlay::MovieBatch(id) => {
                    movie_batches.iter().any(|m| {
                        m.library_id == *library
                            && m.batch_id == id
                            && (m.version != 0).then_some(m.version)
                                == o.version
                    })
                }
                CatalogueOverlay::SeriesBundle(id) => {
                    series_bundles.iter().any(|m| {
                        m.library_id == *library
                            && m.series_id == id
                            && (m.version != 0).then_some(m.version)
                                == o.version
                    })
                }
            })
    });
    if fetched_all_observed && let Some(cache) = media_repo_cache.as_ref() {
        let snapshot_bytes =
            encode_repo_snapshot(&movie_batches, &series_bundles);
        if let Err(err) = cache.put_repo_snapshot(&snapshot_bytes).await {
            log::warn!(
                "[Library] media repo snapshot cache write failed; err={}",
                err
            );
        }
    }

    Ok(LibrariesBootstrapPayload {
        catalogue_load_boundary: Some(load_boundary),
        catalogue_receipts: evidence.receipts(
            &libraries,
            &content_access,
            CatalogueOrigin::Online,
            &movie_batches,
            &series_bundles,
        ),
        content_access: Some(content_access),
        libraries,
        movie_batches,
        series_bundles,
    })
}

/// Offline reads use the retained server verification and never initiate a
/// network sync that could prevent already authorized browsing during an outage.
async fn load_verified_offline_overlays(
    cache: &Arc<PlayerDiskMediaRepoCache>,
    movie_libraries: &[LibraryId],
    series_libraries: &[LibraryId],
    evidence: &BootstrapEvidence,
) -> anyhow::Result<(Vec<MovieBatchInstallCart>, Vec<SeriesBundleInstallCart>)>
{
    if let Some(bytes) = cache.read_repo_snapshot().await
        && let Ok(mut snapshot) = decode_repo_snapshot(&bytes)
    {
        snapshot
            .movie_batches
            .retain(|batch| movie_libraries.contains(&batch.library_id));
        snapshot
            .series_bundles
            .retain(|bundle| series_libraries.contains(&bundle.library_id));
        return Ok((snapshot.movie_batches, snapshot.series_bundles));
    }
    let mut movies = Vec::new();
    let mut series = Vec::new();
    for &library_id in movie_libraries {
        for entry in cache.list_movie_batches_for_library(library_id).await {
            evidence.observe(
                library_id,
                CatalogueOverlay::MovieBatch(entry.batch_id),
                entry.version,
                CatalogueOrigin::VerifiedCache,
            );
            if let Ok(bytes) = cache.read_hash(&entry.integrity).await {
                movies.push(MovieBatchInstallCart {
                    library_id,
                    batch_id: entry.batch_id,
                    version: entry.version,
                    cart: aligned_from_slice(&bytes),
                });
            }
        }
    }
    for &library_id in series_libraries {
        for entry in cache.list_series_bundles_for_library(library_id).await {
            evidence.observe(
                library_id,
                CatalogueOverlay::SeriesBundle(entry.series_id),
                entry.version,
                CatalogueOrigin::VerifiedCache,
            );
            if let Ok(bytes) = cache.read_hash(&entry.integrity).await {
                series.push(SeriesBundleInstallCart {
                    library_id,
                    series_id: entry.series_id,
                    version: entry.version,
                    cart: aligned_from_slice(&bytes),
                });
            }
        }
    }
    if cache.snapshot().is_none() {
        anyhow::bail!("Content access changed during offline cache load");
    }
    Ok((movies, series))
}

fn publish_catalogue_repo(
    repo: &parking_lot::RwLock<Option<MediaRepo>>,
    boundary: Option<u64>,
    next: MediaRepo,
) -> RepositoryResult<()> {
    let boundary = boundary.ok_or_else(|| {
        RepositoryError::QueryFailed("Unscoped catalogue load".into())
    })?;
    let mut current = repo.write();
    if current
        .as_ref()
        .is_some_and(|r| r.catalogue_generation() >= boundary)
    {
        return Err(RepositoryError::QueryFailed(
            "Catalogue changed during bootstrap".into(),
        ));
    }
    *current = Some(next);
    Ok(())
}

fn assemble_catalogue_repo(
    libraries: &[Library],
    authority: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    catalogue_receipts: HashMap<LibraryId, CatalogueReceipt>,
    movie_batches: Vec<MovieBatchInstallCart>,
    series_bundles: Vec<SeriesBundleInstallCart>,
) -> RepositoryResult<MediaRepo> {
    assemble_catalogue_repo_with_readiness(
        libraries,
        authority,
        catalogue_receipts,
        movie_batches,
        series_bundles,
    )
    .map(|(repo, _)| repo)
}

fn assemble_catalogue_repo_with_readiness(
    libraries: &[Library],
    authority: &ferrex_core::domain::content_access::ContentAccessSnapshot,
    mut catalogue_receipts: HashMap<LibraryId, CatalogueReceipt>,
    movie_batches: Vec<MovieBatchInstallCart>,
    series_bundles: Vec<SeriesBundleInstallCart>,
) -> RepositoryResult<(MediaRepo, bool)> {
    for receipt in catalogue_receipts.values_mut() {
        receipt.installed.clear();
    }
    let seed = encode_libraries_seed_snapshot(&libraries)
        .map_err(|err| RepositoryError::SerializationError(err.to_string()))?;
    let mut media_repo = MediaRepo::new(seed).map_err(|err| {
        RepositoryError::DeserializationError(err.to_string())
    })?;

    // Install movie batch payloads before initializing Home/carousels so
    // the initial UI snapshots include movies.
    for batch in movie_batches {
        let result = media_repo.install_movie_reference_batch_internal(
            batch.library_id,
            batch.batch_id,
            batch.cart,
        );
        record_overlay_install(
            &mut catalogue_receipts,
            batch.library_id,
            CatalogueOverlay::MovieBatch(batch.batch_id),
            batch.version,
            &result,
        );
        if let Err(err) = result {
            log::warn!(
                "[Library] Failed to install movie batch (library {} batch {} v{}): {}",
                batch.library_id,
                batch.batch_id,
                batch.version,
                err
            );
        }
    }

    // Install series bundle payloads before initializing Home/carousels so
    // the initial UI snapshots include series.
    for bundle in series_bundles {
        let result = media_repo.install_series_bundle_internal(
            bundle.library_id,
            bundle.series_id,
            bundle.cart,
        );
        record_overlay_install(
            &mut catalogue_receipts,
            bundle.library_id,
            CatalogueOverlay::SeriesBundle(bundle.series_id),
            bundle.version,
            &result,
        );
        if let Err(err) = result {
            log::warn!(
                "[Library] Failed to install series bundle (library {} series {} v{}): {}",
                bundle.library_id,
                bundle.series_id,
                bundle.version,
                err
            );
        }
    }

    catalogue_receipts
        .retain(|id, _| libraries.iter().any(|l| l.enabled && l.id == *id));
    for library in libraries.iter().filter(|l| l.enabled) {
        let receipt = catalogue_receipts.entry(library.id).or_default();
        receipt.authority = Some(authority.clone());
        for observed in &receipt.observed {
            if !receipt.installed.iter().any(|i| {
                i.overlay == observed.overlay && i.version == observed.version
            }) && !receipt
                .failures
                .iter()
                .any(|f| f.overlay == Some(observed.overlay))
            {
                receipt.failures.push(CatalogueFailure {
                    overlay: Some(observed.overlay),
                    reason: "Observed payload unavailable at installation"
                        .into(),
                });
            }
        }
    }
    let complete = libraries.iter().filter(|l| l.enabled).all(|l| {
        catalogue_receipts.get(&l.id).is_some_and(|r| {
            r.origin != CatalogueOrigin::Unknown
                && !r.invalidated
                && r.failures.is_empty()
                && r.observed.iter().all(|o| {
                    r.installed.iter().any(|i| {
                        i.overlay == o.overlay && i.version == o.version
                    })
                })
        })
    });
    media_repo.set_catalogue_receipts(catalogue_receipts);
    // Publish all carts and their final local receipt under one lock.
    Ok((media_repo, complete))
}

fn record_overlay_install<T>(
    receipts: &mut HashMap<LibraryId, CatalogueReceipt>,
    library: LibraryId,
    overlay: CatalogueOverlay,
    version: u64,
    result: &RepositoryResult<T>,
) {
    let receipt = receipts.entry(library).or_default();
    match result {
        Ok(_) => {
            let observation = receipt
                .observed
                .iter()
                .find(|o| o.overlay == overlay)
                .cloned()
                .unwrap_or(OverlayObservation {
                    overlay,
                    version: (version != 0).then_some(version),
                    origin: receipt.origin,
                });
            // The actual cart version must agree with the observation, never upgrade evidence by label.
            receipt.installed.push(OverlayObservation {
                version: (version != 0).then_some(version),
                ..observation
            });
        }
        Err(err) => receipt.failures.push(CatalogueFailure {
            overlay: Some(overlay),
            reason: err.to_string(),
        }),
    }
}

/// Handles LibrariesLoaded message
#[cfg_attr(
    any(
        feature = "profile-with-puffin",
        feature = "profile-with-tracy",
        feature = "profile-with-tracing"
    ),
    profiling::function
)]
pub fn install_libraries_bootstrap_payload(
    state: &mut State,
    payload: LibrariesBootstrapPayload,
) -> RepositoryResult<()> {
    install_libraries_bootstrap_with_readiness(state, payload).map(|_| ())
}

pub(crate) fn install_libraries_bootstrap_with_readiness(
    state: &mut State,
    payload: LibrariesBootstrapPayload,
) -> RepositoryResult<bool> {
    let LibrariesBootstrapPayload {
        content_access,
        catalogue_receipts,
        catalogue_load_boundary,
        mut libraries,
        mut movie_batches,
        mut series_bundles,
    } = payload;
    let authority = content_access.ok_or_else(|| {
        RepositoryError::QueryFailed(
            "Content access verification required".into(),
        )
    })?;
    let account = match &state.domains.auth.state.auth_flow {
        AuthenticationFlow::Authenticated { user, .. }
            if state.is_authenticated =>
        {
            Some(user.id)
        }
        _ => None,
    };
    if account != Some(authority.account_id)
        || !authority.is_current_at(chrono::Utc::now())
    {
        return Err(RepositoryError::QueryFailed(
            "Catalog belongs to a different or expired session".into(),
        ));
    }
    if let Some(current) = state.content_access.as_ref() {
        if current.server_id != authority.server_id
            || current.policy_revision != authority.policy_revision
            || current.corpus_revision != authority.corpus_revision
            || current.permitted_library_ids != authority.permitted_library_ids
        {
            return Err(RepositoryError::QueryFailed(
                "Content access changed during catalog loading".into(),
            ));
        }
    } else {
        let verified_cache = state
            .disk_media_repo_cache
            .as_ref()
            .filter(|cache| {
                cache.matches_identity(authority.account_id, &state.server_url)
            })
            .and_then(|cache| cache.snapshot());
        if verified_cache.as_ref().is_none_or(|snapshot| {
            snapshot.server_id != authority.server_id
                || snapshot.policy_revision != authority.policy_revision
                || snapshot.corpus_revision != authority.corpus_revision
        }) {
            return Err(RepositoryError::QueryFailed(
                "Current session content verification required".into(),
            ));
        }
        state.content_access = Some(authority.clone());
    }
    libraries.retain(|library| {
        authority.permitted_library_ids.contains(&library.id)
    });
    movie_batches.retain(|batch| {
        authority.permitted_library_ids.contains(&batch.library_id)
    });
    series_bundles.retain(|bundle| {
        authority.permitted_library_ids.contains(&bundle.library_id)
    });

    // Create and populate MediaRepo with library metadata first so admin
    // views can render library cards, while media content comes from
    // movie batches / series bundles.
    let (media_repo, complete) = assemble_catalogue_repo_with_readiness(
        &libraries,
        &authority,
        catalogue_receipts,
        movie_batches,
        series_bundles,
    )?;
    publish_catalogue_repo(
        &state.media_repo,
        catalogue_load_boundary,
        media_repo,
    )?;
    state.domains.library.state.libraries = libraries.clone();
    state.tab_manager.set_libraries(&libraries);

    // Initialize All-tab (curated + per-library) and emit initial snapshots
    init_all_tab_view(state);
    emit_initial_all_tab_snapshots_combined(state);
    // Keep UI active briefly to ensure initial poster loads/animations are processed
    bump_keep_alive(state);

    // Refresh the All tab
    state.tab_manager.refresh_active_tab();

    Ok(complete)
}

pub fn handle_libraries_loaded(
    state: &mut State,
    result: Result<LibrariesBootstrapPayload, String>,
) -> Task<LibraryMessage> {
    match result {
        Ok(payload) => {
            if let Err(err) =
                install_libraries_bootstrap_payload(state, payload)
            {
                log::error!(
                    "[Library] Failed to seed MediaRepo with libraries metadata: {err}"
                );
                state.domains.library.state.load_state =
                    LibrariesLoadState::Failed {
                        last_error: err.to_string(),
                    };
                state.loading = false;
                return Task::none();
            }

            // Mark load succeeded for the current session
            let user_id = match &state.domains.auth.state.auth_flow {
                AuthenticationFlow::Authenticated { user, .. } => Some(user.id),
                _ => None,
            };
            state.domains.library.state.load_state =
                LibrariesLoadState::Succeeded {
                    user_id,
                    server_url: state.server_url.clone(),
                };

            state.loading = false;
            Task::none()
        }
        Err(e) => {
            log::error!(
                "[Library] Failed to load libraries (server_url={}): {}",
                state.server_url,
                e
            );
            state.domains.library.state.load_state =
                LibrariesLoadState::Failed { last_error: e };
            state.loading = false;
            Task::none()
        }
    }
}

const FULL_BUNDLE_FETCH_THRESHOLD: usize = 256;
const CACHE_BLOB_READ_PARALLELISM: usize = 4;

async fn current_movie_batch_manifest(
    api_service: &Arc<dyn ApiService>,
    library_id: LibraryId,
    cached_ids: impl IntoIterator<Item = MovieBatchId>,
) -> anyhow::Result<MovieBatchSyncResponse> {
    // Versions can be reused across different payloads. Ask the existing sync
    // endpoint for the full small manifest, then compare content hashes before
    // reusing bytes. An empty client manifest requests every current batch.
    let mut manifest = api_service
        .sync_movie_reference_batches(
            library_id,
            MovieBatchSyncRequest { batches: Vec::new() },
        )
        .await?;
    anyhow::ensure!(
        manifest.library_id == library_id && manifest.removals.is_empty(),
        "Invalid complete movie batch manifest for library {library_id}"
    );
    let mut current_ids = HashSet::with_capacity(manifest.updates.len());
    for entry in &manifest.updates {
        anyhow::ensure!(
            current_ids.insert(entry.batch_id),
            "Duplicate movie batch in complete manifest for library {library_id}"
        );
    }
    manifest.removals = cached_ids
        .into_iter()
        .filter(|id| !current_ids.contains(id))
        .collect();
    Ok(manifest)
}

async fn bootstrap_movie_batches_for_library(
    api_service: Arc<dyn ApiService>,
    cache: Option<Arc<PlayerDiskMediaRepoCache>>,
    library_id: LibraryId,
    evidence: &BootstrapEvidence,
) -> anyhow::Result<Vec<MovieBatchInstallCart>> {
    if let Some(cache) = cache {
        bootstrap_movie_batches_with_cache(
            api_service,
            cache,
            library_id,
            evidence,
        )
        .await
    } else {
        let cart = api_service
            .fetch_movie_reference_batch_bundle(library_id)
            .await?;
        extract_movie_batches_from_bundle_cart(library_id, 0, &cart)
    }
}

async fn sync_movie_batches_from_seed(
    api_service: Arc<dyn ApiService>,
    cache: Arc<PlayerDiskMediaRepoCache>,
    library_id: LibraryId,
    mut installed: Vec<MovieBatchInstallCart>,
    evidence: &BootstrapEvidence,
) -> anyhow::Result<Vec<MovieBatchInstallCart>> {
    for entry in &installed {
        evidence.observe(
            library_id,
            CatalogueOverlay::MovieBatch(entry.batch_id),
            entry.version,
            CatalogueOrigin::VerifiedCache,
        );
    }

    let sync_started = Instant::now();
    let sync = current_movie_batch_manifest(
        &api_service,
        library_id,
        installed.iter().map(|entry| entry.batch_id),
    )
    .await?;
    for id in &sync.removals {
        evidence.remove(library_id, CatalogueOverlay::MovieBatch(*id));
    }
    for update in &sync.updates {
        evidence.observe(
            library_id,
            CatalogueOverlay::MovieBatch(update.batch_id),
            update.version,
            CatalogueOrigin::Online,
        );
    }
    log::debug!(
        "[Library] movie batch sync complete; library={} removals={} updates={} elapsed={:?}",
        library_id,
        sync.removals.len(),
        sync.updates.len(),
        sync_started.elapsed()
    );

    let mut dirty_index = false;
    if !sync.removals.is_empty() {
        cache.remove_movie_batches(library_id, &sync.removals).await;
        installed.retain(|c| !sync.removals.contains(&c.batch_id));
        dirty_index = true;
    }

    let total_updates = sync.updates.len();
    let mut fetch_updates_by_id: HashMap<MovieBatchId, u64> = HashMap::new();

    if total_updates > 0 {
        let mut installed_pos_by_id = HashMap::with_capacity(installed.len());
        for (idx, entry) in installed.iter().enumerate() {
            installed_pos_by_id.insert(entry.batch_id, idx);
        }

        for update in sync.updates {
            let should_skip_fetch = update.content_hash.and_then(|hash| {
                installed_pos_by_id
                    .get(&update.batch_id)
                    .copied()
                    .map(|idx| {
                        content_hash_u64(installed[idx].cart.as_slice()) == hash
                    })
            }) == Some(true);

            if should_skip_fetch {
                if let Some(idx) =
                    installed_pos_by_id.get(&update.batch_id).copied()
                {
                    installed[idx].version = update.version;
                }
                if cache
                    .set_movie_batch_version(
                        library_id,
                        update.batch_id,
                        update.version,
                    )
                    .await
                {
                    dirty_index = true;
                }
                continue;
            }

            fetch_updates_by_id.insert(update.batch_id, update.version);
        }
    }

    let skipped_by_hash =
        total_updates.saturating_sub(fetch_updates_by_id.len());
    if total_updates > 0 {
        log::debug!(
            "[Library] movie batch updates resolved; library={} updates_total={} skipped_by_hash={} to_fetch={}",
            library_id,
            total_updates,
            skipped_by_hash,
            fetch_updates_by_id.len()
        );
    }

    if !fetch_updates_by_id.is_empty() {
        installed.retain(|c| !fetch_updates_by_id.contains_key(&c.batch_id));

        let update_ids =
            fetch_updates_by_id.keys().copied().collect::<Vec<_>>();
        let fetched = if update_ids.len() >= FULL_BUNDLE_FETCH_THRESHOLD {
            let full_fetch_started = Instant::now();
            let cart = api_service
                .fetch_movie_reference_batch_bundle(library_id)
                .await?;
            log::debug!(
                "[Library] movie batch full bundle fetch complete; library={} bytes={} elapsed={:?}",
                library_id,
                cart.len(),
                full_fetch_started.elapsed()
            );
            extract_movie_batches_from_bundle_cart_filtered(
                library_id,
                &fetch_updates_by_id,
                &cart,
            )?
        } else {
            let partial_fetch_started = Instant::now();
            let cart = api_service
                .fetch_movie_reference_batches(
                    library_id,
                    MovieBatchFetchRequest {
                        batch_ids: update_ids,
                    },
                )
                .await?;
            log::debug!(
                "[Library] movie batch partial fetch complete; library={} bytes={} elapsed={:?}",
                library_id,
                cart.len(),
                partial_fetch_started.elapsed()
            );
            extract_movie_batches_from_bundle_cart_filtered(
                library_id,
                &fetch_updates_by_id,
                &cart,
            )?
        };

        for batch in &fetched {
            if cache
                .put_movie_batch(
                    library_id,
                    batch.batch_id,
                    batch.version,
                    batch.cart.as_slice(),
                )
                .await
                .is_ok()
            {
                dirty_index = true;
            }
        }

        installed.extend(fetched);
    }

    installed.sort_by_key(|c| c.batch_id.as_u32());

    if dirty_index && let Err(err) = cache.persist_index().await {
        log::warn!(
            "[Library] media repo cache index persist failed (movie batches); err={}",
            err
        );
    }

    Ok(installed)
}

async fn bootstrap_movie_batches_with_cache(
    api_service: Arc<dyn ApiService>,
    cache: Arc<PlayerDiskMediaRepoCache>,
    library_id: LibraryId,
    evidence: &BootstrapEvidence,
) -> anyhow::Result<Vec<MovieBatchInstallCart>> {
    let cached_entries = cache.list_movie_batches_for_library(library_id).await;

    let mut dirty_index = false;
    let mut installed = Vec::new();

    let mut cached_versions_by_id =
        HashMap::with_capacity(cached_entries.len());
    for entry in &cached_entries {
        evidence.observe(
            library_id,
            CatalogueOverlay::MovieBatch(entry.batch_id),
            entry.version,
            CatalogueOrigin::VerifiedCache,
        );
        cached_versions_by_id.insert(entry.batch_id, entry.version);
    }

    let sync_started = Instant::now();
    let sync = current_movie_batch_manifest(
        &api_service,
        library_id,
        cached_entries.iter().map(|entry| entry.batch_id),
    )
    .await?;
    for id in &sync.removals {
        evidence.remove(library_id, CatalogueOverlay::MovieBatch(*id));
    }
    for update in &sync.updates {
        evidence.observe(
            library_id,
            CatalogueOverlay::MovieBatch(update.batch_id),
            update.version,
            CatalogueOrigin::Online,
        );
    }
    log::debug!(
        "[Library] movie batch sync complete; library={} removals={} updates={} elapsed={:?}",
        library_id,
        sync.removals.len(),
        sync.updates.len(),
        sync_started.elapsed()
    );

    if !sync.removals.is_empty() {
        cache.remove_movie_batches(library_id, &sync.removals).await;
        dirty_index = true;
    }

    let total_updates = sync.updates.len();
    let mut bumped_versions_by_id: HashMap<MovieBatchId, u64> = HashMap::new();
    let mut fetch_updates_by_id: HashMap<MovieBatchId, u64> = HashMap::new();

    if total_updates > 0 {
        let mut cached_integrity_hash_by_id =
            HashMap::with_capacity(cached_versions_by_id.len());
        for entry in &cached_entries {
            if let Some(hash) =
                content_hash_u64_from_integrity(&entry.integrity)
            {
                cached_integrity_hash_by_id.insert(entry.batch_id, hash);
            }
        }

        for update in sync.updates {
            let should_skip_fetch = update.content_hash.and_then(|hash| {
                cached_integrity_hash_by_id
                    .get(&update.batch_id)
                    .copied()
                    .map(|local_hash| local_hash == hash)
            }) == Some(true);

            if should_skip_fetch {
                bumped_versions_by_id.insert(update.batch_id, update.version);
                if cache
                    .set_movie_batch_version(
                        library_id,
                        update.batch_id,
                        update.version,
                    )
                    .await
                {
                    dirty_index = true;
                }
                continue;
            }

            fetch_updates_by_id.insert(update.batch_id, update.version);
        }
    }

    let mut skip_cached_reads = HashSet::new();
    skip_cached_reads.extend(sync.removals.iter().copied());
    skip_cached_reads.extend(fetch_updates_by_id.keys().copied());

    let skipped_by_hash =
        total_updates.saturating_sub(fetch_updates_by_id.len());
    if total_updates > 0 {
        log::debug!(
            "[Library] movie batch updates resolved; library={} updates_total={} skipped_by_hash={} to_fetch={}",
            library_id,
            total_updates,
            skipped_by_hash,
            fetch_updates_by_id.len()
        );
    }

    let cached_reads_started = Instant::now();
    let cached_read_results = stream::iter(
        cached_entries
            .into_iter()
            .filter(|entry| !skip_cached_reads.contains(&entry.batch_id)),
    )
    .map(|entry| {
        let cache = cache.clone();
        let bumped_version =
            bumped_versions_by_id.get(&entry.batch_id).copied();
        async move {
            let bytes = cache.read_hash(&entry.integrity).await;
            (
                entry.batch_id,
                bumped_version.unwrap_or(entry.version),
                bytes,
            )
        }
    })
    .buffer_unordered(CACHE_BLOB_READ_PARALLELISM)
    .collect::<Vec<_>>()
    .await;

    let mut read_failures = Vec::new();
    let mut cached_bytes_total: usize = 0;
    for (batch_id, cached_version, bytes) in cached_read_results {
        match bytes {
            Ok(bytes) => {
                cached_bytes_total =
                    cached_bytes_total.saturating_add(bytes.len());
                installed.push(MovieBatchInstallCart {
                    library_id,
                    batch_id,
                    version: cached_version,
                    cart: aligned_from_slice(&bytes),
                });
            }
            Err(err) => {
                log::warn!(
                    "[Library] movie batch cache read failed; library={} batch={} err={}",
                    library_id,
                    batch_id,
                    err
                );
                read_failures.push(batch_id);
                let expected_version = cached_versions_by_id
                    .get(&batch_id)
                    .copied()
                    .unwrap_or(cached_version);
                let expected_version = bumped_versions_by_id
                    .get(&batch_id)
                    .copied()
                    .unwrap_or(expected_version);
                fetch_updates_by_id
                    .entry(batch_id)
                    .or_insert(expected_version);
                dirty_index = true;
            }
        }
    }

    if !read_failures.is_empty() {
        cache.remove_movie_batches(library_id, &read_failures).await;
    }

    log::debug!(
        "[Library] movie batch cache reads complete; library={} installed_cached={} cached_bytes={} read_failures={} elapsed={:?}",
        library_id,
        installed.len(),
        cached_bytes_total,
        read_failures.len(),
        cached_reads_started.elapsed()
    );

    if !fetch_updates_by_id.is_empty() {
        let update_ids =
            fetch_updates_by_id.keys().copied().collect::<Vec<_>>();
        let fetched = if update_ids.len() >= FULL_BUNDLE_FETCH_THRESHOLD {
            let full_fetch_started = Instant::now();
            let cart = api_service
                .fetch_movie_reference_batch_bundle(library_id)
                .await?;
            log::debug!(
                "[Library] movie batch full bundle fetch complete; library={} bytes={} elapsed={:?}",
                library_id,
                cart.len(),
                full_fetch_started.elapsed()
            );
            extract_movie_batches_from_bundle_cart_filtered(
                library_id,
                &fetch_updates_by_id,
                &cart,
            )?
        } else {
            let partial_fetch_started = Instant::now();
            let cart = api_service
                .fetch_movie_reference_batches(
                    library_id,
                    MovieBatchFetchRequest {
                        batch_ids: update_ids,
                    },
                )
                .await?;
            log::debug!(
                "[Library] movie batch partial fetch complete; library={} bytes={} elapsed={:?}",
                library_id,
                cart.len(),
                partial_fetch_started.elapsed()
            );
            extract_movie_batches_from_bundle_cart_filtered(
                library_id,
                &fetch_updates_by_id,
                &cart,
            )?
        };

        for batch in &fetched {
            if cache
                .put_movie_batch(
                    library_id,
                    batch.batch_id,
                    batch.version,
                    batch.cart.as_slice(),
                )
                .await
                .is_ok()
            {
                dirty_index = true;
            }
        }

        installed.extend(fetched);
    }

    installed.sort_by_key(|c| c.batch_id.as_u32());

    if dirty_index && let Err(err) = cache.persist_index().await {
        log::warn!(
            "[Library] media repo cache index persist failed (movie batches); err={}",
            err
        );
    }

    Ok(installed)
}

async fn bootstrap_series_bundles_for_library(
    api_service: Arc<dyn ApiService>,
    cache: Option<Arc<PlayerDiskMediaRepoCache>>,
    library_id: LibraryId,
    evidence: &BootstrapEvidence,
) -> anyhow::Result<Vec<SeriesBundleInstallCart>> {
    if let Some(cache) = cache {
        bootstrap_series_bundles_with_cache(
            api_service,
            cache,
            library_id,
            evidence,
        )
        .await
    } else {
        let cart = api_service.fetch_series_bundle_bundle(library_id).await?;
        extract_series_bundles_from_bundle_cart(library_id, 0, &cart)
    }
}

async fn sync_series_bundles_from_seed(
    api_service: Arc<dyn ApiService>,
    cache: Arc<PlayerDiskMediaRepoCache>,
    library_id: LibraryId,
    mut installed: Vec<SeriesBundleInstallCart>,
    evidence: &BootstrapEvidence,
) -> anyhow::Result<Vec<SeriesBundleInstallCart>> {
    let mut manifest = Vec::with_capacity(installed.len());
    for entry in &installed {
        evidence.observe(
            library_id,
            CatalogueOverlay::SeriesBundle(entry.series_id),
            entry.version,
            CatalogueOrigin::VerifiedCache,
        );
        manifest.push(SeriesBundleVersionManifestEntry {
            series_id: entry.series_id,
            version: entry.version,
        });
    }

    let sync_started = Instant::now();
    let sync = api_service
        .sync_series_bundles(
            library_id,
            SeriesBundleSyncRequest { bundles: manifest },
        )
        .await?;
    for id in &sync.removals {
        evidence.remove(library_id, CatalogueOverlay::SeriesBundle(*id));
    }
    for update in &sync.updates {
        evidence.observe(
            library_id,
            CatalogueOverlay::SeriesBundle(update.series_id),
            update.version,
            CatalogueOrigin::Online,
        );
    }
    log::debug!(
        "[Library] series bundle sync complete; library={} removals={} updates={} elapsed={:?}",
        library_id,
        sync.removals.len(),
        sync.updates.len(),
        sync_started.elapsed()
    );

    let mut dirty_index = false;
    if !sync.removals.is_empty() {
        cache
            .remove_series_bundles(library_id, &sync.removals)
            .await;
        installed.retain(|c| !sync.removals.contains(&c.series_id));
        dirty_index = true;
    }

    let mut updates_by_id = HashMap::new();
    for update in sync.updates {
        updates_by_id.insert(update.series_id, update.version);
    }

    if !updates_by_id.is_empty() {
        installed.retain(|c| !updates_by_id.contains_key(&c.series_id));

        let update_ids = updates_by_id.keys().copied().collect::<Vec<_>>();
        let partial_fetch_started = Instant::now();
        let cart = api_service
            .fetch_series_bundles(
                library_id,
                SeriesBundleFetchRequest {
                    series_ids: update_ids,
                },
            )
            .await?;
        log::debug!(
            "[Library] series bundle partial fetch complete; library={} bytes={} elapsed={:?}",
            library_id,
            cart.len(),
            partial_fetch_started.elapsed()
        );
        let fetched = extract_series_bundles_from_bundle_cart_filtered(
            library_id,
            &updates_by_id,
            &cart,
        )?;

        for bundle in &fetched {
            if cache
                .put_series_bundle(
                    library_id,
                    bundle.series_id,
                    bundle.version,
                    bundle.cart.as_slice(),
                )
                .await
                .is_ok()
            {
                dirty_index = true;
            }
        }

        installed.extend(fetched);
    }

    installed.sort_by_key(|c| c.series_id.to_uuid());

    if dirty_index && let Err(err) = cache.persist_index().await {
        log::warn!(
            "[Library] media repo cache index persist failed (series bundles); err={}",
            err
        );
    }

    Ok(installed)
}

async fn bootstrap_series_bundles_with_cache(
    api_service: Arc<dyn ApiService>,
    cache: Arc<PlayerDiskMediaRepoCache>,
    library_id: LibraryId,
    evidence: &BootstrapEvidence,
) -> anyhow::Result<Vec<SeriesBundleInstallCart>> {
    let cached_entries =
        cache.list_series_bundles_for_library(library_id).await;

    let mut dirty_index = false;
    let mut installed = Vec::new();

    let mut manifest = Vec::with_capacity(cached_entries.len());
    let mut cached_versions_by_id =
        HashMap::with_capacity(cached_entries.len());
    for entry in &cached_entries {
        evidence.observe(
            library_id,
            CatalogueOverlay::SeriesBundle(entry.series_id),
            entry.version,
            CatalogueOrigin::VerifiedCache,
        );
        manifest.push(SeriesBundleVersionManifestEntry {
            series_id: entry.series_id,
            version: entry.version,
        });
        cached_versions_by_id.insert(entry.series_id, entry.version);
    }

    let sync_started = Instant::now();
    let sync = api_service
        .sync_series_bundles(
            library_id,
            SeriesBundleSyncRequest { bundles: manifest },
        )
        .await?;
    for id in &sync.removals {
        evidence.remove(library_id, CatalogueOverlay::SeriesBundle(*id));
    }
    for update in &sync.updates {
        evidence.observe(
            library_id,
            CatalogueOverlay::SeriesBundle(update.series_id),
            update.version,
            CatalogueOrigin::Online,
        );
    }
    log::debug!(
        "[Library] series bundle sync complete; library={} removals={} updates={} elapsed={:?}",
        library_id,
        sync.removals.len(),
        sync.updates.len(),
        sync_started.elapsed()
    );

    if !sync.removals.is_empty() {
        cache
            .remove_series_bundles(library_id, &sync.removals)
            .await;
        dirty_index = true;
    }

    let mut updates_by_id = HashMap::new();
    for update in sync.updates {
        updates_by_id.insert(update.series_id, update.version);
    }

    let mut skip_cached_reads = HashSet::new();
    skip_cached_reads.extend(sync.removals.iter().copied());
    skip_cached_reads.extend(updates_by_id.keys().copied());

    let cached_reads_started = Instant::now();
    let cached_read_results = stream::iter(
        cached_entries
            .into_iter()
            .filter(|entry| !skip_cached_reads.contains(&entry.series_id)),
    )
    .map(|entry| {
        let cache = cache.clone();
        async move {
            let bytes = cache.read_hash(&entry.integrity).await;
            (entry.series_id, entry.version, bytes)
        }
    })
    .buffer_unordered(CACHE_BLOB_READ_PARALLELISM)
    .collect::<Vec<_>>()
    .await;

    let mut read_failures = Vec::new();
    let mut cached_bytes_total: usize = 0;
    for (series_id, cached_version, bytes) in cached_read_results {
        match bytes {
            Ok(bytes) => {
                cached_bytes_total =
                    cached_bytes_total.saturating_add(bytes.len());
                installed.push(SeriesBundleInstallCart {
                    library_id,
                    series_id,
                    version: cached_version,
                    cart: aligned_from_slice(&bytes),
                });
            }
            Err(err) => {
                log::warn!(
                    "[Library] series bundle cache read failed; library={} series={} err={}",
                    library_id,
                    series_id,
                    err
                );
                read_failures.push(series_id);
                let expected_version = cached_versions_by_id
                    .get(&series_id)
                    .copied()
                    .unwrap_or(cached_version);
                updates_by_id.entry(series_id).or_insert(expected_version);
                dirty_index = true;
            }
        }
    }

    if !read_failures.is_empty() {
        cache
            .remove_series_bundles(library_id, &read_failures)
            .await;
    }

    log::debug!(
        "[Library] series bundle cache reads complete; library={} installed_cached={} cached_bytes={} read_failures={} elapsed={:?}",
        library_id,
        installed.len(),
        cached_bytes_total,
        read_failures.len(),
        cached_reads_started.elapsed()
    );

    if !updates_by_id.is_empty() {
        let update_ids = updates_by_id.keys().copied().collect::<Vec<_>>();
        let partial_fetch_started = Instant::now();
        let cart = api_service
            .fetch_series_bundles(
                library_id,
                SeriesBundleFetchRequest {
                    series_ids: update_ids,
                },
            )
            .await?;
        log::debug!(
            "[Library] series bundle partial fetch complete; library={} bytes={} elapsed={:?}",
            library_id,
            cart.len(),
            partial_fetch_started.elapsed()
        );
        let fetched = extract_series_bundles_from_bundle_cart_filtered(
            library_id,
            &updates_by_id,
            &cart,
        )?;

        for bundle in &fetched {
            if cache
                .put_series_bundle(
                    library_id,
                    bundle.series_id,
                    bundle.version,
                    bundle.cart.as_slice(),
                )
                .await
                .is_ok()
            {
                dirty_index = true;
            }
        }

        installed.extend(fetched);
    }

    installed.sort_by_key(|c| c.series_id.to_uuid());

    if dirty_index && let Err(err) = cache.persist_index().await {
        log::warn!(
            "[Library] media repo cache index persist failed (series bundles); err={}",
            err
        );
    }

    Ok(installed)
}

fn extract_movie_batches_from_bundle_cart(
    expected_library_id: LibraryId,
    default_version: u64,
    cart: &AlignedVec,
) -> anyhow::Result<Vec<MovieBatchInstallCart>> {
    extract_movie_batches_from_bundle_cart_filtered(
        expected_library_id,
        &HashMap::new(),
        cart,
    )
    .map(|mut items| {
        for item in &mut items {
            if item.version == 0 {
                item.version = default_version;
            }
        }
        items
    })
}

fn extract_movie_batches_from_bundle_cart_filtered(
    expected_library_id: LibraryId,
    versions: &HashMap<MovieBatchId, u64>,
    cart: &AlignedVec,
) -> anyhow::Result<Vec<MovieBatchInstallCart>> {
    let archived = rkyv::access::<
        rkyv::Archived<MovieReferenceBatchBundleResponse>,
        RkyvError,
    >(cart)?;

    if archived.library_id.as_uuid() != expected_library_id.to_uuid() {
        anyhow::bail!(
            "Movie batch bundle library_id mismatch: expected {} got {}",
            expected_library_id,
            archived.library_id.as_uuid()
        );
    }

    let mut out = Vec::new();
    for batch in archived.batches.iter() {
        let batch_id = MovieBatchId::new(batch.batch_id.0.into())?;
        if !versions.is_empty() && !versions.contains_key(&batch_id) {
            continue;
        }

        let version = versions.get(&batch_id).copied().unwrap_or(0);
        let aligned = aligned_from_slice(batch.bytes.as_slice());
        out.push(MovieBatchInstallCart {
            library_id: expected_library_id,
            batch_id,
            version,
            cart: aligned,
        });
    }
    Ok(out)
}

fn extract_series_bundles_from_bundle_cart(
    expected_library_id: LibraryId,
    default_version: u64,
    cart: &AlignedVec,
) -> anyhow::Result<Vec<SeriesBundleInstallCart>> {
    extract_series_bundles_from_bundle_cart_filtered(
        expected_library_id,
        &HashMap::new(),
        cart,
    )
    .map(|mut items| {
        for item in &mut items {
            if item.version == 0 {
                item.version = default_version;
            }
        }
        items
    })
}

fn extract_series_bundles_from_bundle_cart_filtered(
    expected_library_id: LibraryId,
    versions: &HashMap<SeriesID, u64>,
    cart: &AlignedVec,
) -> anyhow::Result<Vec<SeriesBundleInstallCart>> {
    let archived = rkyv::access::<
        rkyv::Archived<SeriesBundleBundleResponse>,
        RkyvError,
    >(cart)?;

    if archived.library_id.as_uuid() != expected_library_id.to_uuid() {
        anyhow::bail!(
            "Series bundle bundle library_id mismatch: expected {} got {}",
            expected_library_id,
            archived.library_id.as_uuid()
        );
    }

    let mut out = Vec::new();
    for entry in archived.bundles.iter() {
        let series_id = SeriesID(entry.0.series_id.to_uuid());
        if !versions.is_empty() && !versions.contains_key(&series_id) {
            continue;
        }

        let version = versions.get(&series_id).copied().unwrap_or(0);
        let aligned = aligned_from_slice(entry.0.bytes.as_slice());
        out.push(SeriesBundleInstallCart {
            library_id: expected_library_id,
            series_id,
            version,
            cart: aligned,
        });
    }

    Ok(out)
}

fn content_hash_u64(bytes: &[u8]) -> u64 {
    let digest = sha2::Sha256::digest(bytes);
    u64::from_be_bytes(
        digest[..8]
            .try_into()
            .expect("sha256 digest must be at least 8 bytes"),
    )
}

fn aligned_from_slice(bytes: &[u8]) -> AlignedVec {
    let mut aligned = AlignedVec::with_capacity(bytes.len());
    aligned.extend_from_slice(bytes);
    if aligned.capacity() > aligned.len() * 2 {
        aligned.shrink_to_fit();
    }
    aligned
}

#[cfg(test)]
mod movie_sync_tests;

#[cfg(test)]
mod catalogue_bootstrap_tests {
    use super::*;
    use ferrex_core::{
        domain::content_access::ContentAccessSnapshot,
        player_prelude::{
            MovieReferenceBatchBlob, MovieReferenceBatchResponse,
        },
    };
    use ferrex_model::LibraryLikeMut;
    use ferrex_player_repository::LocalCatalogueStatus;
    fn fixture() -> (Library, ContentAccessSnapshot) {
        let library = Library::new(
            "Movies".into(),
            LibraryType::Movies,
            vec!["/tmp".into()],
        );
        let now = chrono::Utc::now();
        let grant = ContentAccessSnapshot {
            account_id: uuid::Uuid::now_v7(),
            server_id: uuid::Uuid::now_v7(),
            policy_revision: 1,
            corpus_revision: 1,
            permitted_library_ids: vec![library.id],
            verified_at: now,
            expires_at: now + chrono::Duration::hours(1),
        };
        (library, grant)
    }
    #[tokio::test]
    async fn catalogue_verification_waits_for_same_receipt_without_granting_early()
     {
        use ferrex_player_api::testing::TestApiService;
        use std::time::Duration;

        let (library, mut grant) = fixture();
        grant.verified_at =
            chrono::Utc::now() + chrono::Duration::milliseconds(200);
        let api = Arc::new(TestApiService::new("http://127.0.0.1:9"));
        api.set_content_access_snapshot(Some(grant.clone()));
        let request = fetch_libraries_bootstrap_with_policy(
            api.clone(),
            None,
            vec![library.clone()],
            false,
        );
        tokio::pin!(request);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), request.as_mut())
                .await
                .is_err(),
            "catalogue verification must wait, never grant early or discard a near-future receipt"
        );
        let payload = tokio::time::timeout(Duration::from_secs(1), request)
            .await
            .unwrap()
            .unwrap();
        let accepted = payload.content_access.unwrap();
        assert!(accepted.is_current_at(chrono::Utc::now()));
        assert_eq!(accepted.verified_at, grant.verified_at);
        assert_eq!(accepted.expires_at, grant.expires_at);
        assert_eq!(payload.libraries.len(), 1);

        // A large clock error or structurally invalid lifetime remains a
        // prompt failure. Waiting must not turn either into an offline grant.
        for invalid_lifetime in [false, true] {
            let mut rejected = grant.clone();
            rejected.verified_at = chrono::Utc::now()
                + chrono::Duration::seconds(if invalid_lifetime {
                    1
                } else {
                    10
                });
            if invalid_lifetime {
                rejected.expires_at = rejected.verified_at;
            }
            api.set_content_access_snapshot(Some(rejected));
            assert!(
                tokio::time::timeout(
                    Duration::from_millis(100),
                    fetch_libraries_bootstrap_with_policy(
                        api.clone(),
                        None,
                        vec![library.clone()],
                        false,
                    )
                )
                .await
                .unwrap()
                .is_err()
            );
        }
    }

    #[test]
    fn catalogue_delayed_bootstrap_cannot_replace_newer_local_generation() {
        let (library, grant) = fixture();
        let current = assemble_catalogue_repo(
            std::slice::from_ref(&library),
            &grant,
            HashMap::new(),
            vec![],
            vec![],
        )
        .unwrap();
        let lock = parking_lot::RwLock::new(Some(current));
        let boundary = ferrex_player_repository::catalogue_load_boundary();
        let delayed = assemble_catalogue_repo(
            std::slice::from_ref(&library),
            &grant,
            HashMap::new(),
            vec![],
            vec![],
        )
        .unwrap();
        lock.write()
            .as_mut()
            .unwrap()
            .set_catalogue_receipts(HashMap::new());
        let newer = lock.read().as_ref().unwrap().catalogue_generation();
        assert!(
            publish_catalogue_repo(&lock, Some(boundary), delayed).is_err()
        );
        assert_eq!(lock.read().as_ref().unwrap().catalogue_generation(), newer);
        let boundary = ferrex_player_repository::catalogue_load_boundary();
        let replacement = assemble_catalogue_repo(
            std::slice::from_ref(&library),
            &grant,
            HashMap::new(),
            vec![],
            vec![],
        )
        .unwrap();
        publish_catalogue_repo(&lock, Some(boundary), replacement).unwrap();
        assert!(lock.read().as_ref().unwrap().catalogue_generation() > newer);
    }

    #[test]
    fn catalogue_partial_response_and_failed_install_preserve_observed_receipts()
     {
        let (library, grant) = fixture();
        let evidence = BootstrapEvidence::default();
        let good = MovieBatchId::new(1).unwrap();
        let missing = MovieBatchId::new(2).unwrap();
        let bad = MovieBatchId::new(3).unwrap();
        for id in [good, missing, bad] {
            evidence.observe(
                library.id,
                CatalogueOverlay::MovieBatch(id),
                7,
                CatalogueOrigin::Online,
            );
        }
        let good_bytes =
            rkyv::to_bytes::<RkyvError>(&MovieReferenceBatchResponse {
                library_id: library.id,
                batch_id: good,
                movies: vec![],
            })
            .unwrap();
        // Real bundle extraction: requested batch 2 is omitted; batch 3 is malformed.
        let response =
            rkyv::to_bytes::<RkyvError>(&MovieReferenceBatchBundleResponse {
                library_id: library.id,
                batches: vec![
                    MovieReferenceBatchBlob {
                        batch_id: good,
                        bytes: good_bytes.to_vec(),
                    },
                    MovieReferenceBatchBlob {
                        batch_id: bad,
                        bytes: vec![1, 2, 3],
                    },
                ],
            })
            .unwrap();
        let carts = extract_movie_batches_from_bundle_cart_filtered(
            library.id,
            &HashMap::from([(good, 7), (missing, 7), (bad, 7)]),
            &response,
        )
        .unwrap();
        let receipts = evidence.receipts(
            std::slice::from_ref(&library),
            &grant,
            CatalogueOrigin::Online,
            &carts,
            &[],
        );
        let repo = assemble_catalogue_repo(
            std::slice::from_ref(&library),
            &grant,
            receipts,
            carts,
            vec![],
        )
        .unwrap();
        let snapshot = repo.local_catalogue_snapshot(&grant, None).unwrap();
        let receipt = &snapshot.receipts[&library.id];
        assert_eq!(receipt.observed.len(), 3);
        assert_eq!(receipt.installed.len(), 1);
        assert_eq!(
            receipt.installed[0].overlay,
            CatalogueOverlay::MovieBatch(good)
        );
        assert_eq!(receipt.installed[0].version, Some(7));
        assert_eq!(receipt.failures.len(), 2);
        assert!(
            receipt
                .failures
                .iter()
                .any(|f| f.overlay
                    == Some(CatalogueOverlay::MovieBatch(missing)))
        );
        assert!(
            receipt
                .failures
                .iter()
                .any(|f| f.overlay == Some(CatalogueOverlay::MovieBatch(bad)))
        );
        assert_eq!(receipt.status(), LocalCatalogueStatus::Partial);
        assert!(snapshot.records.is_empty());
    }
    #[test]
    fn catalogue_empty_and_failed_cache_fetch_are_distinct_and_never_complete()
    {
        let (library, grant) = fixture();
        let empty = assemble_catalogue_repo(
            std::slice::from_ref(&library),
            &grant,
            HashMap::new(),
            vec![],
            vec![],
        )
        .unwrap();
        let empty_snapshot =
            empty.local_catalogue_snapshot(&grant, None).unwrap();
        assert_eq!(
            empty_snapshot.receipts[&library.id].status(),
            LocalCatalogueStatus::UnknownExhaustiveness
        );
        let evidence = BootstrapEvidence::default();
        evidence.observe(
            library.id,
            CatalogueOverlay::MovieBatch(MovieBatchId::new(1).unwrap()),
            9,
            CatalogueOrigin::VerifiedCache,
        );
        let fetched: Vec<MovieBatchInstallCart> = evidence
            .finish(library.id, Err(anyhow::anyhow!("cache blob unavailable")));
        let receipts = evidence.receipts(
            std::slice::from_ref(&library),
            &grant,
            CatalogueOrigin::VerifiedCache,
            &fetched,
            &[],
        );
        let failed = assemble_catalogue_repo(
            std::slice::from_ref(&library),
            &grant,
            receipts,
            fetched,
            vec![],
        )
        .unwrap();
        let snapshot = failed.local_catalogue_snapshot(&grant, None).unwrap();
        let receipt = &snapshot.receipts[&library.id];
        assert_eq!(receipt.origin, CatalogueOrigin::VerifiedCache);
        assert_eq!(receipt.observed[0].origin, CatalogueOrigin::VerifiedCache);
        assert!(receipt.installed.is_empty());
        assert_eq!(receipt.status(), LocalCatalogueStatus::Partial);
        assert!(snapshot.generation > empty_snapshot.generation);
    }
}
